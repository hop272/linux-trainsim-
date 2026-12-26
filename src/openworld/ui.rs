//! Open World map screen: full-screen map, search, start and end picker,
//! route preview, train choice and the Start Driving button.
//!
//! The screen is built inside the main menu (`MenuScreen::OpenWorldMap`) and
//! uses its own look, separate from the OpenRails-style main menu.

use bevy::asset::RenderAssetUsages;
use bevy::input::ButtonInput;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui::widget::{ImageNode, NodeImageMode};
use bevy::ui_widgets::{Activate, ActivateOnPress, Button};
use bevy::window::PrimaryWindow;

use crate::menu::{MenuDirty, MenuScreen};
use crate::openworld::basemap::Basemap;
use crate::openworld::fetch::{FetchPurpose, FetchResult, NetClient, NetJob};
use crate::openworld::graph::DRIVE_SNAP_STATION_M;
use crate::openworld::map::{
    MAP_H, MAP_W, NEED_DATA_PREFIX, NO_RAIL_DATA_PREFIX, OpenWorldUi, PickTarget, PreviewJob,
    PreviewPlanner, PreviewResult, PreviewState, lonlat_to_merc,
};
use crate::openworld::map_data::{Bbox, RailData, TILE_DEG, haversine_m};
use crate::openworld::tiles::MapTiles;
use crate::openworld::{
    DEM_CREDIT, LatLon, NATURAL_EARTH_CREDIT, NOMINATIM_CREDIT, OSM_CREDIT, PlacePoint,
    SHORT_CREDITS, WEATHER_CREDIT,
};
use crate::settings::Settings;
use crate::trains::TrainCatalog;
use crate::ui_theme::{bold_font, text_font};

/// True once the driving session builder exists. Until then Start Driving
/// stays disabled with a clear note so it can never start a broken session.
pub const DRIVE_READY: bool = true;

const BG: Color = Color::srgb(0.047, 0.078, 0.110);
const PANEL: Color = Color::srgb(0.075, 0.114, 0.152);
const PANEL_LINE: Color = Color::srgb(0.165, 0.235, 0.300);
const TOP_BAR: Color = Color::srgb(0.063, 0.100, 0.137);
const FIELD: Color = Color::srgb(0.035, 0.063, 0.090);
const BTN: Color = Color::srgb(0.118, 0.180, 0.235);
const BTN_ACTIVE: Color = Color::srgb(0.090, 0.420, 0.620);
const BTN_START: Color = Color::srgb(0.110, 0.560, 0.330);
const BTN_OFF: Color = Color::srgb(0.130, 0.160, 0.190);
const TEXT: Color = Color::srgb(0.902, 0.933, 0.961);
const TEXT_DIM: Color = Color::srgb(0.560, 0.640, 0.720);
const TEXT_GOOD: Color = Color::srgb(0.420, 0.900, 0.600);
const TEXT_WARN: Color = Color::srgb(1.0, 0.760, 0.360);
const TEXT_ERROR: Color = Color::srgb(1.0, 0.440, 0.400);

#[derive(Resource, Default)]
pub struct MapBasemap(pub Option<std::sync::Arc<Basemap>>);

/// Map image painter worker. The UI thread puts the newest scene in `latest`
/// and wakes the thread; the thread paints the pixels and sends the finished
/// buffer back, so pan and zoom never wait for a repaint. Only the newest
/// scene is kept: stale drag positions are skipped instead of queued.
#[derive(Resource)]
pub struct MapPainter {
    pub latest: std::sync::Arc<(std::sync::Mutex<MapPaintSlot>, std::sync::Condvar)>,
    pub rx: std::sync::Mutex<std::sync::mpsc::Receiver<MapPainted>>,
    /// A scene is being painted; do not submit another one until it returns.
    pub busy: bool,
    /// Count of finished paints received by the UI thread.
    pub painted: u64,
    /// Duration of the last paint on the worker and the wait for it.
    pub last_paint_ms: f32,
    pub last_wait_ms: f32,
    /// Time the UI thread spent building the last submitted scene.
    pub last_submit_ms: f32,
    submit_at: Option<std::time::Instant>,
    /// Shared rail snapshot, rebuilt only when the rail data changes.
    rail: Option<std::sync::Arc<crate::openworld::map_data::RailData>>,
    rail_key: (usize, usize, usize),
}

pub struct MapPaintSlot {
    pub latest: Option<crate::openworld::map::MapScene>,
}

pub struct MapPainted {
    pub pixels: Vec<u8>,
    pub paint_ms: f32,
}

impl Default for MapPainter {
    fn default() -> Self {
        use std::sync::{Arc, Condvar, Mutex};
        let latest = Arc::new((Mutex::new(MapPaintSlot { latest: None }), Condvar::new()));
        let (tx, rx) = std::sync::mpsc::channel::<MapPainted>();
        let worker = latest.clone();
        let _ = std::thread::Builder::new()
            .name("ow-mappaint".into())
            .spawn(move || {
                loop {
                    let scene = {
                        let (lock, cv) = &*worker;
                        let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while slot.latest.is_none() {
                            slot = cv.wait(slot).unwrap_or_else(|e| e.into_inner());
                        }
                        slot.latest.take().unwrap()
                    };
                    let mut out =
                        vec![0u8; crate::openworld::map::MAP_W * crate::openworld::map::MAP_H * 4];
                    let t = std::time::Instant::now();
                    crate::openworld::map::paint(&scene, &mut out);
                    let paint_ms = t.elapsed().as_secs_f32() * 1000.0;
                    crate::openworld::map::map_timing(&format!(
                        "paint worker done in {:.1} ms (zoom {:.1} ways {})",
                        paint_ms,
                        scene.view.zoom,
                        scene.rail.ways.len()
                    ));
                    if tx
                        .send(MapPainted {
                            pixels: out,
                            paint_ms,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        Self {
            latest,
            rx: Mutex::new(rx),
            busy: false,
            painted: 0,
            last_paint_ms: 0.0,
            last_wait_ms: 0.0,
            last_submit_ms: 0.0,
            submit_at: None,
            rail: None,
            rail_key: (usize::MAX, usize::MAX, usize::MAX),
        }
    }
}

impl MapPainter {
    /// Return a shared rail snapshot for a scene, rebuilding it only when
    /// the rail data itself changes. Pan and zoom reuse the same Arc, so the
    /// UI thread never clones all the ways and stations per frame.
    pub fn rail_snapshot(
        &mut self,
        rail: &crate::openworld::map_data::RailData,
    ) -> std::sync::Arc<crate::openworld::map_data::RailData> {
        let key = (rail.boxes.len(), rail.ways.len(), rail.stations.len());
        if self.rail_key != key || self.rail.is_none() {
            self.rail = Some(std::sync::Arc::new(rail.clone()));
            self.rail_key = key;
        }
        self.rail.clone().expect("rail snapshot set")
    }

    /// Hand a scene to the worker thread. Returns false when a paint is
    /// already in flight (the caller keeps `image_dirty` set).
    pub fn submit(&mut self, mut scene: crate::openworld::map::MapScene) -> bool {
        if self.busy {
            return false;
        }
        let submit_started = std::time::Instant::now();
        // Share the rail snapshot between repaints until the data changes.
        let key = (
            scene.rail.boxes.len(),
            scene.rail.ways.len(),
            scene.rail.stations.len(),
        );
        if self.rail_key != key || self.rail.is_none() {
            self.rail = Some(scene.rail.clone());
            self.rail_key = key;
        }
        if let Some(rail) = &self.rail {
            scene.rail = rail.clone();
        }
        let (lock, cv) = &*self.latest;
        let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.last_submit_ms = submit_started.elapsed().as_secs_f32() * 1000.0;
        slot.latest = Some(scene);
        cv.notify_one();
        self.busy = true;
        self.submit_at = Some(std::time::Instant::now());
        true
    }

    /// Take the newest finished buffer, if any.
    pub fn take(&mut self) -> Option<Vec<u8>> {
        let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut newest = None;
        while let Ok(buf) = rx.try_recv() {
            newest = Some(buf);
        }
        if let Some(done) = newest {
            self.busy = false;
            self.painted += 1;
            self.last_paint_ms = done.paint_ms;
            self.last_wait_ms = self
                .submit_at
                .take()
                .map(|t| t.elapsed().as_secs_f32() * 1000.0)
                .unwrap_or(0.0);
            return Some(done.pixels);
        }
        None
    }
}

/// Basemap load in progress. The file read and parse run on a worker thread
/// so the map screen never blocks the UI thread when it first opens.
#[derive(Resource, Default)]
pub struct MapBasemapLoading(
    pub std::sync::Mutex<Option<std::sync::mpsc::Receiver<Option<Basemap>>>>,
);

#[derive(Component)]
pub struct MapViewport;

#[derive(Component)]
pub struct MapButton {
    pub action: MapAction,
    pub active: bool,
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum MapLabel {
    StartText,
    EndText,
    PickHint,
    SearchText,
    SearchHint,
    SearchResults,
    PreviewText,
    WarningText,
    StatusText,
    StartHint,
    Credits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapAction {
    Back,
    SetStart,
    SetEnd,
    Swap,
    Clear,
    Search,
    SearchResult(usize),
    ZoomIn,
    ZoomOut,
    Shortcut(usize),
    Train(usize),
    StartDriving,
    Retry,
}

trait PxVal {
    fn val(self) -> f32;
}
impl PxVal for f32 {
    fn val(self) -> f32 {
        self
    }
}
impl PxVal for i32 {
    fn val(self) -> f32 {
        self as f32
    }
}
impl PxVal for u32 {
    fn val(self) -> f32 {
        self as f32
    }
}
fn px(v: impl PxVal) -> Val {
    Val::Px(v.val())
}
fn pct(v: impl PxVal) -> Val {
    Val::Percent(v.val())
}

fn map_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MapAction,
    active: bool,
    bg: Color,
    width: Val,
    height: f32,
    size: f32,
    bold: bool,
) {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MapButton { action, active },
            Node {
                width,
                height: px(height),
                padding: UiRect::axes(px(8), px(1)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                flex_shrink: 0.0,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(bg),
            BorderColor::all(if active {
                Color::srgb(0.35, 0.75, 0.95)
            } else {
                PANEL_LINE
            }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                if bold {
                    bold_font(size)
                } else {
                    text_font(size)
                },
                TextColor(TEXT),
            ));
        });
}

fn label(parent: &mut ChildSpawnerCommands, id: MapLabel, text: &str, size: f32, colour: Color) {
    parent.spawn((
        id,
        Text::new(text),
        text_font(size),
        TextColor(colour),
        Node {
            width: pct(100),
            ..default()
        },
    ));
}

fn caption(parent: &mut ChildSpawnerCommands, text: &str) {
    parent.spawn((
        Text::new(text),
        bold_font(10.5),
        TextColor(TEXT_DIM),
        Node {
            margin: UiRect::top(px(3)),
            ..default()
        },
    ));
}

/// Build the full-screen map screen inside the menu root.
pub fn build_map_screen(
    root: &mut ChildSpawnerCommands,
    ui: &OpenWorldUi,
    trains: &TrainCatalog,
    settings: &Settings,
) {
    root.spawn((
        Node {
            width: pct(100),
            height: pct(100),
            flex_direction: FlexDirection::Column,
            ..default()
        },
        BackgroundColor(BG),
    ))
    .with_children(|screen| {
        // Top bar.
        screen
            .spawn((
                Node {
                    width: pct(100),
                    height: px(40),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    padding: UiRect::axes(px(12), px(2)),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(TOP_BAR),
                BorderColor::all(PANEL_LINE),
            ))
            .with_children(|bar| {
                bar.spawn((
                    Text::new("OPEN WORLD MODE"),
                    bold_font(16.0),
                    TextColor(TEXT),
                ));
                bar.spawn((
                    Text::new("Real map · real railway · built live while you drive"),
                    text_font(11.0),
                    TextColor(TEXT_DIM),
                    Node {
                        flex_grow: 1.0,
                        margin: UiRect::left(px(6)),
                        ..default()
                    },
                ));
                map_button(bar, "Back to Menu", MapAction::Back, false, BTN, px(118.0), 26.0, 12.0, false);
            });

        // Body: map on the left, panel on the right.
        screen
            .spawn(Node {
                width: pct(100),
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
                column_gap: px(8),
                padding: UiRect::all(px(8)),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|body| {
                // Map view.
                body.spawn(Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    height: pct(100),
                    position_type: PositionType::Relative,
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .insert(BorderColor::all(PANEL_LINE))
                .with_children(|map| {
                    if let Some(handle) = ui.image.clone() {
                        map.spawn((
                            MapViewport,
                            Node {
                                width: pct(100),
                                height: pct(100),
                                ..default()
                            },
                            ImageNode {
                                image: handle,
                                image_mode: NodeImageMode::Stretch,
                                ..default()
                            },
                        ));
                    } else {
                        map.spawn((
                            MapViewport,
                            Node {
                                width: pct(100),
                                height: pct(100),
                                ..default()
                            },
                            BackgroundColor(BG),
                        ));
                    }
                    map.spawn((
                        Text::new("Drag to pan · wheel to zoom · search or click the map to set start and end"),
                        text_font(10.5),
                        TextColor(Color::srgb(0.85, 0.90, 0.95)),
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(10),
                            bottom: px(8),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.02, 0.04, 0.06, 0.72)),
                    ));
                    // Zoom buttons over the map, top right.
                    map.spawn(Node {
                        position_type: PositionType::Absolute,
                        right: px(8),
                        top: px(8),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        ..default()
                    })
                    .with_children(|z| {
                        map_button(z, "+", MapAction::ZoomIn, false, BTN, px(30.0), 28.0, 16.0, true);
                        map_button(z, "–", MapAction::ZoomOut, false, BTN, px(30.0), 28.0, 16.0, true);
                    });
                });

                // Right panel.
                body.spawn((
                    Node {
                        width: px(398),
                        height: pct(100),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        padding: UiRect::all(px(9)),
                        border: UiRect::all(px(1)),
                        overflow: Overflow::clip(),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    BackgroundColor(PANEL),
                    BorderColor::all(PANEL_LINE),
                ))
                .with_children(|panel| {
                    caption(panel, "ROUTE");
                    label(panel, MapLabel::StartText, "", 12.0, TEXT);
                    label(panel, MapLabel::EndText, "", 12.0, TEXT);
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: px(5),
                            ..default()
                        })
                        .with_children(|row| {
                            map_button(
                                row,
                                "Set start",
                                MapAction::SetStart,
                                ui.pick == Some(PickTarget::Start),
                                if ui.pick == Some(PickTarget::Start) { BTN_ACTIVE } else { BTN },
                                px(86.0),
                                25.0,
                                12.0,
                                false,
                            );
                            map_button(
                                row,
                                "Set end",
                                MapAction::SetEnd,
                                ui.pick == Some(PickTarget::End),
                                if ui.pick == Some(PickTarget::End) { BTN_ACTIVE } else { BTN },
                                px(80.0),
                                25.0,
                                12.0,
                                false,
                            );
                            map_button(row, "Swap", MapAction::Swap, false, BTN, px(56.0), 25.0, 12.0, false);
                            map_button(row, "Clear", MapAction::Clear, false, BTN, px(56.0), 25.0, 12.0, false);
                        });
                    label(panel, MapLabel::PickHint, "", 11.0, TEXT_WARN);

                    caption(panel, "SEARCH (RAILWAY STATIONS)");
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: px(5),
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|row| {
                            row.spawn((
                                Node {
                                    flex_grow: 1.0,
                                    height: px(26),
                                    padding: UiRect::axes(px(7), px(2)),
                                    align_items: AlignItems::Center,
                                    border: UiRect::all(px(1)),
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                BackgroundColor(FIELD),
                                BorderColor::all(PANEL_LINE),
                            ))
                            .with_children(|field| {
                                field.spawn((
                                    MapLabel::SearchText,
                                    Text::new(""),
                                    text_font(12.0),
                                    TextColor(TEXT),
                                ));
                            });
                            map_button(row, "Search", MapAction::Search, false, BTN_ACTIVE, px(66.0), 26.0, 12.0, false);
                        });
                    label(panel, MapLabel::SearchHint, "Type a station name, then press Enter.", 10.5, TEXT_DIM);
                    if ui.search_results.is_empty() {
                        panel.spawn((
                            MapLabel::SearchResults,
                            Text::new(""),
                            text_font(11.0),
                            TextColor(TEXT),
                            Node {
                                width: pct(100),
                                ..default()
                            },
                        ));
                    } else {
                        for (i, result) in ui.search_results.iter().take(4).enumerate() {
                            let area = if result.display_name.trim().is_empty() {
                                if result.kind.is_empty() {
                                    String::new()
                                } else {
                                    result.kind.clone()
                                }
                            } else {
                                result.display_name.clone()
                            };
                            let dist = if result.distance_m < 1000.0 {
                                format!("{:.0} m", result.distance_m.max(0.0))
                            } else {
                                format!("{:.1} km", result.distance_m / 1000.0)
                            };
                            let name = if area.trim().is_empty() {
                                format!("{} — {}", result.name, dist)
                            } else {
                                format!(
                                    "{} — {} — {}",
                                    result.name,
                                    truncate(&area, 34),
                                    dist
                                )
                            };
                            map_button(
                                panel,
                                &name,
                                MapAction::SearchResult(i),
                                false,
                                BTN,
                                pct(100),
                                23.0,
                                11.0,
                                false,
                            );
                        }
                    }

                    caption(panel, "ROUTE PREVIEW");
                    label(panel, MapLabel::PreviewText, "", 11.5, TEXT);
                    label(panel, MapLabel::WarningText, "", 11.0, TEXT_WARN);
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: px(5),
                            margin: UiRect::top(px(2)),
                            ..default()
                        })
                        .with_children(|row| {
                            map_button(
                                row,
                                "Retry",
                                MapAction::Retry,
                                false,
                                BTN,
                                px(78.0),
                                24.0,
                                11.5,
                                false,
                            );
                        });

                    caption(panel, "SHORTCUTS");
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: px(5),
                            row_gap: px(4),
                            ..default()
                        })
                        .with_children(|row| {
                            for (i, pin) in ui.pins.iter().take(4).enumerate() {
                                map_button(row, &pin.name, MapAction::Shortcut(i), false, BTN, Val::Auto, 24.0, 11.5, false);
                            }
                        });

                    caption(panel, "TRAIN");
                    panel
                        .spawn(Node {
                            flex_direction: FlexDirection::Row,
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: px(4),
                            row_gap: px(3),
                            ..default()
                        })
                        .with_children(|row| {
                            for (i, train) in trains.trains.iter().enumerate() {
                                let selected = i == settings.selected_train;
                                map_button(
                                    row,
                                    &truncate(&train.name, 26),
                                    MapAction::Train(i),
                                    selected,
                                    if selected { BTN_ACTIVE } else { BTN },
                                    Val::Auto,
                                    23.0,
                                    11.0,
                                    selected,
                                );
                            }
                        });

                    let ready = DRIVE_READY && ui.can_start(!trains.trains.is_empty());
                    panel
                        .spawn(Node {
                            margin: UiRect::top(px(4)),
                            width: pct(100),
                            ..default()
                        })
                        .with_children(|row| {
                            map_button(
                                row,
                                "START DRIVING",
                                MapAction::StartDriving,
                                ready,
                                if ready { BTN_START } else { BTN_OFF },
                                pct(100),
                                34.0,
                                14.5,
                                true,
                            );
                        });
                    label(panel, MapLabel::StartHint, "", 10.5, TEXT_DIM);
                    label(panel, MapLabel::StatusText, "", 11.0, TEXT_ERROR);

                    panel.spawn(Node {
                        flex_grow: 1.0,
                        ..default()
                    });
                    let mut data_credits = String::new();
                    if super::nwr::nwr_data_present() {
                        data_credits.push('\n');
                        data_credits.push_str(super::nwr::NWR_CREDIT);
                    }
                    if super::os::os_data_present() {
                        data_credits.push('\n');
                        data_credits.push_str(super::os::OS_CREDIT);
                    }
                    label(
                        panel,
                        MapLabel::Credits,
                        &format!(
                            "{OSM_CREDIT}\n{NOMINATIM_CREDIT}  ·  {NATURAL_EARTH_CREDIT}{data_credits}\n{DEM_CREDIT}\n{WEATHER_CREDIT}"
                        ),
                        9.5,
                        TEXT_DIM,
                    );
                });
            });
    });
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// --- Resource setup ---------------------------------------------------------

/// Load the basemap and create the map image the first time the menu needs
/// it. Runs before the menu refresh so the screen can use the image handle.
pub fn ensure_map_resources(
    mut images: ResMut<Assets<Image>>,
    mut ui: ResMut<OpenWorldUi>,
    mut base: ResMut<MapBasemap>,
    mut loading: ResMut<MapBasemapLoading>,
) {
    if ui.image.is_none() {
        let image = Image::new_fill(
            Extent3d {
                width: MAP_W as u32,
                height: MAP_H as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[12, 24, 38, 255],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        ui.image = Some(images.add(image));
        ui.image_dirty = true;
    }
    if base.0.is_none() {
        let mut slot = loading.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = slot.as_ref() {
            match rx.try_recv() {
                Ok(loaded) => {
                    let ok = loaded.is_some();
                    base.0 = loaded.map(std::sync::Arc::new);
                    *slot = None;
                    ui.image_dirty = true;
                    super::timing(if ok {
                        "basemap ready"
                    } else {
                        "basemap failed"
                    });
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    *slot = None;
                }
            }
        } else {
            crate::openworld::map::map_timing("basemap load started");
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new()
                .name("ow-basemap".into())
                .spawn(move || {
                    let t = std::time::Instant::now();
                    let loaded = Basemap::load();
                    crate::openworld::map::map_timing(&format!(
                        "basemap parsed in {:.1} ms",
                        t.elapsed().as_secs_f32() * 1000.0
                    ));
                    let _ = tx.send(loaded);
                });
            *slot = Some(rx);
        }
    }
    if ui.pins.is_empty() {
        ui.pins = crate::openworld::builtin_pins();
        ui.dirty_text = true;
    }
}

// --- Actions ----------------------------------------------------------------

/// Station-only search. Runs against the local station index (cached and
/// loaded rail tiles), so it never waits on the network. Returns true when
/// the result list changed and the panel needs rebuilding.
pub(crate) fn start_search(ui: &mut OpenWorldUi, net: &NetClient) -> bool {
    let query = ui.search_query.trim().to_string();
    let had_results = !ui.search_results.is_empty();
    ui.search_loading = false;
    if query.is_empty() {
        ui.search_results.clear();
        ui.search_note.clear();
        ui.search_error = "Type a railway station name first.".to_string();
        ui.dirty_text = true;
        return had_results;
    }
    let t = std::time::Instant::now();
    let center = ui.view.lonlat_at_norm(0.5, 0.5);
    let (results, fallback, known) = net.search_stations(&query, center, 4);
    crate::openworld::map::map_timing(&format!(
        "station search '{}' in {:.2} ms: {} result(s), {} known, fallback {}",
        query,
        t.elapsed().as_secs_f32() * 1000.0,
        results.len(),
        known,
        fallback
    ));
    let area_key = ui.view.visible_bbox().key();
    // Load the station seed for the visible map area once, even when the
    // global cache already has stations from other places. That keeps the
    // search over every source loaded for this area, including OS stations.
    let want_seed = known == 0 || fallback || ui.stations_area != Some(area_key);
    let mut asked = false;
    if want_seed && ui.stations_area != Some(area_key) {
        ui.stations_area = Some(area_key);
        net.send(NetJob::Stations {
            bbox: ui.view.visible_bbox(),
        });
        asked = true;
    }
    if known == 0 {
        ui.search_results.clear();
        ui.search_error.clear();
        ui.search_note = if asked {
            "No railway stations are loaded for this area yet. Searching the map for stations…"
                .to_string()
        } else {
            ui.search_error =
                "No railway stations were found in this area. Pan to another area and search again."
                    .to_string();
            String::new()
        };
        ui.dirty_text = true;
        return had_results;
    }
    ui.search_results = results;
    if ui.search_results.is_empty() {
        if asked {
            ui.search_error.clear();
            ui.search_note = format!(
                "No stations found for '{}' yet. Searching stations for this map area…",
                query
            );
        } else {
            ui.search_note.clear();
            ui.search_error = format!("No stations found for '{}'.", query);
        }
    } else {
        ui.search_error.clear();
        ui.search_note.clear();
    }
    ui.dirty_text = true;
    true
}

fn focus_on(ui: &mut OpenWorldUi, p: LatLon, zoom: f64) {
    ui.view.center = lonlat_to_merc(p.lon, p.lat);
    ui.view.center = crate::openworld::map::clamp_center(
        ui.view.center,
        crate::openworld::map::zoom_to_span(zoom),
    );
    ui.view.zoom = zoom;
    ui.image_dirty = true;
}

/// Handle clicks on map screen buttons.
#[allow(clippy::too_many_arguments)]
pub fn on_map_activate(
    activate: On<Activate>,
    buttons: Query<&MapButton>,
    mut ui: ResMut<OpenWorldUi>,
    net: Res<NetClient>,
    mut settings: ResMut<Settings>,
    trains: Res<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut kind: ResMut<crate::openworld::SessionKind>,
    mut next: ResMut<NextState<crate::AppState>>,
    time: Res<Time>,
) {
    let Ok(button) = buttons.get(activate.entity) else {
        return;
    };
    match button.action {
        MapAction::Back => {
            *screen = MenuScreen::Main;
            dirty.0 = true;
            ui.pick = None;
            ui.dragging = None;
            ui.status.clear();
        }
        MapAction::SetStart => {
            ui.pick = if ui.pick == Some(PickTarget::Start) {
                None
            } else {
                Some(PickTarget::Start)
            };
            ui.image_dirty = true;
            ui.dirty_text = true;
        }
        MapAction::SetEnd => {
            ui.pick = if ui.pick == Some(PickTarget::End) {
                None
            } else {
                Some(PickTarget::End)
            };
            ui.image_dirty = true;
            ui.dirty_text = true;
        }
        MapAction::Swap => {
            let old_start = ui.start.take();
            let old_end = ui.end.take();
            ui.start = old_end;
            ui.end = old_start;
            ui.preview_key = None;
            ui.preview_waiting_data = false;
            ui.image_dirty = true;
            ui.dirty_text = true;
        }
        MapAction::Clear => {
            ui.start = None;
            ui.end = None;
            ui.pick = None;
            ui.preview = PreviewState::Idle;
            ui.preview_key = None;
            ui.preview_pending = false;
            ui.preview_no_rail = false;
            ui.preview_fetching.clear();
            ui.preview_waiting_data = false;
            ui.preview_stage.clear();
            ui.search_marker = None;
            ui.status.clear();
            ui.image_dirty = true;
            ui.dirty_text = true;
        }
        MapAction::Search => {
            if start_search(&mut ui, &net) {
                dirty.0 = true;
            }
        }
        MapAction::SearchResult(i) => {
            if let Some(result) = ui.search_results.get(i).cloned() {
                ui.search_marker = Some(result.pos);
                let zoom = ui.view.zoom.max(13.0);
                focus_on(&mut ui, result.pos, zoom);
                ui.last_view_change = time.elapsed_secs() as f64;
                let target = match ui.pick {
                    Some(t) => t,
                    None if ui.start.is_none() => PickTarget::Start,
                    None => PickTarget::End,
                };
                ui.set_point(target, result.pos);
                let point = match target {
                    PickTarget::Start => ui.start.as_mut(),
                    PickTarget::End => ui.end.as_mut(),
                };
                if let Some(point) = point {
                    if point.name.is_empty() {
                        point.name = result.name.clone();
                    }
                }
                ui.search_results.clear();
                ui.search_note.clear();
                ui.search_error.clear();
                ui.dirty_text = true;
                dirty.0 = true;
            }
        }
        MapAction::ZoomIn => {
            ui.view.zoom_at(1.0, Some((0.5, 0.5)));
            ui.last_view_change = time.elapsed_secs() as f64;
            ui.image_dirty = true;
        }
        MapAction::ZoomOut => {
            ui.view.zoom_at(-1.0, Some((0.5, 0.5)));
            ui.last_view_change = time.elapsed_secs() as f64;
            ui.image_dirty = true;
        }
        MapAction::Shortcut(i) => {
            if let Some(pin) = ui.pins.get(i).cloned() {
                let start = LatLon::new(pin.start.0, pin.start.1);
                let end = LatLon::new(pin.end.0, pin.end.1);
                ui.start = Some(PlacePoint {
                    picked: start,
                    snapped: start,
                    name: if pin.start_name.is_empty() {
                        "Start".to_string()
                    } else {
                        pin.start_name.clone()
                    },
                    snap_m: f64::NAN,
                });
                ui.end = Some(PlacePoint {
                    picked: end,
                    snapped: end,
                    name: if pin.end_name.is_empty() {
                        "End".to_string()
                    } else {
                        pin.end_name.clone()
                    },
                    snap_m: f64::NAN,
                });
                ui.pick = None;
                ui.preview = PreviewState::Idle;
                ui.preview_key = None;
                ui.status.clear();
                let mid = LatLon::new((start.lat + end.lat) * 0.5, (start.lon + end.lon) * 0.5);
                let dist_km = haversine_m(start, end) / 1000.0;
                let zoom = (dist_km * 2.2).max(0.6).log2();
                focus_on(&mut ui, mid, zoom.clamp(8.5, 13.0));
                ui.last_view_change = time.elapsed_secs() as f64;
                ui.dirty_text = true;
            }
        }
        MapAction::Train(i) => {
            if i < trains.trains.len() {
                settings.selected_train = i;
                ui.dirty_text = true;
                dirty.0 = true;
            }
        }
        MapAction::Retry => {
            retry_route(&mut ui, &net);
        }
        MapAction::StartDriving => {
            if ui.can_start(!trains.trains.is_empty()) && DRIVE_READY {
                ui.fail_start(String::new());
                if let (Some(a), Some(b)) = (ui.start.as_ref(), ui.end.as_ref()) {
                    crate::openworld::save_last_area(a.snapped, b.snapped);
                }
                *kind = crate::openworld::SessionKind::OpenWorld;
                *screen = MenuScreen::Main;
                dirty.0 = true;
                next.set(crate::AppState::Loading);
            } else if matches!(&ui.preview, PreviewState::Failed(_))
                || ui.start.is_none()
                || ui.end.is_none()
            {
                ui.status =
                    "Set a start and an end on a connected standard gauge line first.".to_string();
            } else if matches!(&ui.preview, PreviewState::Loading) {
                ui.status = NEED_DATA_PREFIX.to_string();
            } else if let PreviewState::Ready(plan) = &ui.preview {
                if !plan.can_drive() {
                    ui.status = format!(
                        "The start point is {:.0} m and the end point is {:.0} m from the nearest track. The limit to start driving is {:.0} m.",
                        plan.start_snap_m, plan.end_snap_m, DRIVE_SNAP_STATION_M
                    );
                }
            }
        }
    }
}

/// Retry the route preview. The next map frame plans from cached rails and,
/// when tiles are missing, fetches them and plans again on its own.
fn retry_route(ui: &mut OpenWorldUi, _net: &NetClient) {
    ui.preview = PreviewState::Idle;
    ui.preview_key = None;
    ui.preview_pending = false;
    ui.preview_no_rail = false;
    ui.preview_fetching.clear();
    ui.preview_waiting_data = false;
    ui.preview_started = None;
    ui.preview_stage.clear();
    ui.status.clear();
    ui.rail_error.clear();
    ui.map_rail_key = None;
    ui.map_rail_pending = false;
    ui.rail_loading = false;
    ui.rail_failures = 0;
    ui.last_view_change = 0.0;
    ui.dirty_text = true;
    ui.image_dirty = true;
}

// --- Per-frame map systems --------------------------------------------------

/// One map frame: pointer, zoom, keyboard, network results, requests and
/// image redraw. Runs only while the menu is open.
#[allow(clippy::too_many_arguments)]
pub fn map_frame(
    time: Res<Time>,
    mut ui: ResMut<OpenWorldUi>,
    base: Res<MapBasemap>,
    tiles: Res<MapTiles>,
    mut painter: ResMut<MapPainter>,
    mut images: ResMut<Assets<Image>>,
    net: Res<NetClient>,
    planner: Res<PreviewPlanner>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    window: Query<&Window, With<PrimaryWindow>>,
    viewport: Query<(&ComputedNode, &UiGlobalTransform), With<MapViewport>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    mut keys: MessageReader<KeyboardInput>,
) {
    // Viewport rectangle in logical window pixels. Bevy UI's global
    // transform stores the node centre in physical pixels.
    ui.map_rect = viewport.iter().next().map(|(node, tf)| {
        let inv = node.inverse_scale_factor;
        let size = node.size() * inv;
        let (_, _, center) = tf.to_scale_angle_translation();
        let center = center * inv;
        (
            center.x - size.x * 0.5,
            center.y - size.y * 0.5,
            center.x + size.x * 0.5,
            center.y + size.y * 0.5,
        )
    });

    let on_map = *screen == MenuScreen::OpenWorldMap;
    {
        static MAP_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if on_map && !MAP_SEEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
            super::timing("map screen open");
            crate::openworld::map::map_timing("map frame first runs on map screen");
        }
    }
    let mut go_back = false;
    let now = time.elapsed_secs() as f64;
    let cursor = window.iter().next().and_then(|w| w.cursor_position());
    let rect = ui.map_rect;
    let rect_wh = rect.map(|r| ((r.2 - r.0).max(1.0), (r.3 - r.1).max(1.0)));
    let cursor_norm = |c: Vec2, r: (f32, f32, f32, f32), wh: (f32, f32)| -> Option<(f64, f64)> {
        if c.x < r.0 || c.x > r.2 || c.y < r.1 || c.y > r.3 {
            return None;
        }
        Some((((c.x - r.0) / wh.0) as f64, ((c.y - r.1) / wh.1) as f64))
    };

    if on_map {
        // Fitted NWR map rail ways arrive from a background reader.
        if let Some(rx) = ui.nwr_ways_rx.as_ref() {
            let received = rx
                .lock()
                .map(|rx| rx.try_recv())
                .unwrap_or(Err(std::sync::mpsc::TryRecvError::Disconnected));
            match received {
                Ok((key, ways)) => {
                    ui.nwr_ways = std::sync::Arc::new(ways);
                    ui.nwr_ways_key = Some(key);
                    ui.nwr_ways_rx = None;
                    ui.image_dirty = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    ui.nwr_ways_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        // Mouse wheel zoom around the cursor.
        for ev in wheel.read() {
            if let (Some(c), Some(r), Some(wh)) = (cursor, rect, rect_wh) {
                if let Some(anchor) = cursor_norm(c, r, wh) {
                    let delta = match ev.unit {
                        bevy::input::mouse::MouseScrollUnit::Line => ev.y as f64 * 0.6,
                        bevy::input::mouse::MouseScrollUnit::Pixel => ev.y as f64 * 0.02,
                    };
                    if delta.abs() > 1e-6 {
                        ui.view.zoom_at(delta, Some(anchor));
                        ui.last_view_change = now;
                        ui.image_dirty = true;
                    }
                }
            }
        }
        // Pan with a left-button drag; a click without drag sets a point.
        if let (Some(c), Some(r), Some(wh)) = (cursor, rect, rect_wh) {
            let inside = cursor_norm(c, r, wh).is_some();
            if mouse.just_pressed(MouseButton::Left) && inside {
                ui.dragging = Some((c, c, false));
            }
            if mouse.pressed(MouseButton::Left) {
                if let Some((press, last, moved)) = ui.dragging {
                    if moved {
                        let delta = c - last;
                        if delta.length() > 0.0 {
                            ui.view
                                .pan_norm((delta.x / wh.0) as f64, (delta.y / wh.1) as f64);
                            ui.last_view_change = now;
                            ui.image_dirty = true;
                        }
                        ui.dragging = Some((press, c, true));
                    } else if (c - press).length() > 5.0 {
                        ui.dragging = Some((press, c, true));
                    }
                }
            }
            if mouse.just_released(MouseButton::Left) {
                if let Some((_, _, moved)) = ui.dragging.take() {
                    if !moved {
                        if let Some((u, v)) = cursor_norm(c, r, wh) {
                            if let Some(target) = ui.pick {
                                let p = ui.view.lonlat_at_norm(u, v);
                                ui.set_point(target, p);
                                ui.last_view_change = now;
                            }
                        }
                    }
                }
            }
        } else {
            ui.dragging = None;
        }
        // Keyboard: search text, Enter to search, Backspace, Escape to go back.
        let mut trigger_search = false;
        for ev in keys.read() {
            if ev.state != bevy::input::ButtonState::Pressed {
                continue;
            }
            if ev.repeat && !matches!(ev.logical_key, Key::Backspace) {
                continue;
            }
            match &ev.logical_key {
                Key::Character(text) => {
                    for ch in text.chars() {
                        if (ch.is_ascii_alphanumeric() || " -'&.,/".contains(ch))
                            && ui.search_query.chars().count() < 64
                        {
                            ui.search_query.push(ch);
                            ui.dirty_text = true;
                        }
                    }
                }
                Key::Space => {
                    if ui.search_query.chars().count() < 64 {
                        ui.search_query.push(' ');
                        ui.dirty_text = true;
                    }
                }
                Key::Backspace => {
                    ui.search_query.pop();
                    ui.dirty_text = true;
                }
                Key::Enter => trigger_search = true,
                Key::Escape => go_back = true,
                _ => {}
            }
        }
        if trigger_search && start_search(&mut ui, &net) {
            dirty.0 = true;
        }
    } else {
        // Drain input so it does not pile up while another screen is open.
        for _ in wheel.read() {}
        for _ in keys.read() {}
        ui.dragging = None;
    }

    // Route preview planner results (off-thread planning).
    for result in planner.poll() {
        if ui.preview_key != Some(result.key) {
            ui.preview_pending = false;
            continue;
        }
        ui.preview_pending = false;
        apply_preview_result(&mut ui, result, &net);
        ui.image_dirty = true;
        ui.dirty_text = true;
    }

    // Network results.
    for result in net.poll() {
        match result {
            FetchResult::Rail {
                bbox,
                purpose,
                result,
                cached,
            } => {
                let key = bbox.key();
                let was_preview_fetch =
                    if let Some(i) = ui.preview_fetching.iter().position(|k| *k == key) {
                        ui.preview_fetching.remove(i);
                        true
                    } else {
                        false
                    };
                match result {
                    Ok(data) => {
                        super::timing(&format!(
                            "rail result ({:?}) cached={cached} ways={} stations={}",
                            purpose,
                            data.ways.len(),
                            data.stations.len()
                        ));
                        let t_merge = std::time::Instant::now();
                        ui.rail.merge(data);
                        crate::openworld::map::map_timing(&format!(
                            "rail merged ({:?}) in {:.1} ms",
                            purpose,
                            t_merge.elapsed().as_secs_f32() * 1000.0
                        ));
                        match purpose {
                            FetchPurpose::Map => {
                                ui.rail_loading = false;
                                ui.rail_error.clear();
                                ui.map_rail_pending = false;
                                ui.rail_failures = 0;
                            }
                            FetchPurpose::Preview => {
                                if cached {
                                    ui.status.clear();
                                }
                                if ui.preview_key.is_none() {
                                    ui.rail_error.clear();
                                }
                            }
                        }
                        if ui.preview_key.is_none()
                            && ui.preview_fetching.is_empty()
                            && !ui.map_rail_pending
                        {
                            ui.rail_loading = false;
                        }
                        ui.image_dirty = true;
                        ui.dirty_text = true;
                    }
                    Err(error) => {
                        let plain = crate::openworld::fetch::plain_map_error(&error);
                        match purpose {
                            FetchPurpose::Map => {
                                ui.rail_loading = false;
                                ui.map_rail_pending = false;
                                ui.map_rail_key = None;
                                // Wait longer before trying the public server
                                // again so a busy service is not hammered.
                                ui.rail_failures = ui.rail_failures.saturating_add(1);
                                let extra =
                                    2.0 + 3.0 * (ui.rail_failures.min(6) as f64 - 1.0).max(0.0);
                                ui.last_view_change = now + extra;
                                ui.rail_error = plain.clone();
                                if ui.preview_no_rail
                                    || (ui.preview_waiting_data && was_preview_fetch)
                                {
                                    ui.preview = PreviewState::Failed(plain);
                                    ui.preview_pending = false;
                                    ui.preview_no_rail = false;
                                    ui.preview_waiting_data = false;
                                    ui.preview_fetching.clear();
                                    ui.preview_started = None;
                                    ui.preview_stage.clear();
                                }
                            }
                            FetchPurpose::Preview => {
                                if ui.preview_key.is_none() {
                                    // A single clicked area could not be fetched.
                                    // Remember the failed tile so it does not
                                    // retry every frame until the user clicks
                                    // another area.
                                    if was_preview_fetch {
                                        ui.rail_error = plain;
                                        ui.map_rail_key = Some(key);
                                    }
                                    if ui.preview_fetching.is_empty() && !ui.map_rail_pending {
                                        ui.rail_loading = false;
                                    }
                                } else if ui.preview_waiting_data || was_preview_fetch {
                                    ui.preview = PreviewState::Failed(plain);
                                    ui.preview_pending = false;
                                    ui.preview_no_rail = false;
                                    ui.preview_waiting_data = false;
                                    ui.preview_fetching.clear();
                                    ui.preview_started = None;
                                    ui.preview_stage.clear();
                                }
                            }
                        }
                        ui.dirty_text = true;
                    }
                }
            }
            FetchResult::Stations { bbox, result, .. } => {
                match result {
                    Ok(data) => {
                        crate::openworld::map::map_timing(&format!(
                            "station seed ready: {} stations, {} places",
                            data.stations.len(),
                            data.places.len()
                        ));
                        if ui.stations_area != Some(bbox.key()) {
                            ui.stations_area = Some(bbox.key());
                        }
                    }
                    Err(error) => {
                        crate::openworld::map::map_timing(&format!("station seed failed: {error}"));
                        ui.stations_area = None;
                        if ui.search_results.is_empty() {
                            ui.search_error = format!("Station search failed: {error}");
                        }
                    }
                }
                if !ui.search_query.trim().is_empty() && start_search(&mut ui, &net) {
                    dirty.0 = true;
                }
                ui.dirty_text = true;
            }
            FetchResult::Search { query, result, .. } => {
                if query == ui.search_query.trim() || ui.search_loading {
                    ui.search_loading = false;
                    match result {
                        Ok(results) => {
                            ui.search_results = results;
                            ui.search_error = if ui.search_results.is_empty() {
                                "No railway stations found. Try another name.".to_string()
                            } else {
                                String::new()
                            };
                            dirty.0 = true;
                        }
                        Err(error) => {
                            ui.search_results.clear();
                            ui.search_error = error;
                            ui.dirty_text = true;
                        }
                    }
                }
            }
        }
    }

    // A route waiting on tiles plans again once every tile fetch returned.
    if ui.preview_waiting_data
        && ui.preview_fetching.is_empty()
        && matches!(ui.preview, PreviewState::Loading)
    {
        ui.preview = PreviewState::Idle;
        ui.preview_key = None;
        ui.preview_pending = false;
        ui.preview_no_rail = false;
        ui.preview_waiting_data = false;
        ui.preview_started = None;
        ui.preview_stage.clear();
        if !ui.map_rail_pending {
            ui.rail_loading = false;
        }
        ui.dirty_text = true;
    }

    if !on_map {
        return;
    }
    if go_back {
        *screen = MenuScreen::Main;
        dirty.0 = true;
        ui.pick = None;
        ui.dragging = None;
        return;
    }

    // NWR map rail overlay: the fitted Track Model links near the same view
    // tile. Read on a background thread so opening or panning the map stays
    // responsive; the map repaints when they arrive.
    if ui.view.zoom >= 8.5 && now - ui.last_view_change > 0.2 && ui.nwr_ways_rx.is_none() {
        let c = ui.view.lonlat_at_norm(0.5, 0.5);
        let tile = Bbox::tile_at(c.lat, c.lon, TILE_DEG);
        let key = tile.key();
        if ui.nwr_ways_key != Some(key) {
            let (tx, rx) = std::sync::mpsc::channel();
            ui.nwr_ways_rx = Some(std::sync::Mutex::new(rx));
            let spawned = std::thread::Builder::new()
                .name("ow-map-nwr".into())
                .spawn(move || {
                    let ways = super::nwr::map_ways_near(tile);
                    let _ = tx.send((key, ways));
                });
            if spawned.is_err() {
                ui.nwr_ways_rx = None;
            }
        }
    }

    // Visible rail overlay: one small tile around the centre of the view
    // (0.25 degree, about 28 x 17 km), fetched after a short pause. One
    // tile is a fast Overpass reply, it is kept in the disk cache, and it is
    // the same tile the route preview asks for, so a route inside the view
    // needs no second fetch. Panning to another tile fetches that tile.
    if ui.view.zoom >= 8.5 && !ui.map_rail_pending && now - ui.last_view_change > 0.2 {
        let c = ui.view.lonlat_at_norm(0.5, 0.5);
        let tile = Bbox::tile_at(c.lat, c.lon, TILE_DEG);
        let key = tile.key();
        if ui.map_rail_key != Some(key) {
            ui.map_rail_key = Some(key);
            if !ui.rail.covers(&tile) {
                ui.map_rail_pending = true;
                ui.rail_loading = true;
                ui.rail_error.clear();
                super::timing(&format!(
                    "rail job sent (map) tile {:.2},{:.2},{:.2},{:.2}",
                    tile.south, tile.west, tile.north, tile.east
                ));
                net.send(NetJob::Rail {
                    bbox: tile,
                    purpose: FetchPurpose::Map,
                });
            }
        }
    }

    // Fetch the tile under a chosen point even before both ends exist, so a
    // click in an unloaded area starts loading right away.
    if ui.start.is_none() || ui.end.is_none() {
        let mut wanted: Vec<Bbox> = Vec::new();
        for point in [ui.start.as_ref(), ui.end.as_ref()].into_iter().flatten() {
            let tile = Bbox::tile_at(point.picked.lat, point.picked.lon, TILE_DEG);
            if !ui.rail.covers(&tile) && !wanted.contains(&tile) {
                wanted.push(tile);
            }
        }
        let mut sent_any = false;
        for tile in wanted {
            let key = tile.key();
            if ui.preview_fetching.contains(&key) || ui.map_rail_key == Some(key) {
                continue;
            }
            ui.preview_fetching.push(key);
            ui.rail_error.clear();
            ui.rail_loading = true;
            net.send(NetJob::Rail {
                bbox: tile,
                purpose: FetchPurpose::Preview,
            });
            sent_any = true;
        }
        if sent_any {
            ui.dirty_text = true;
        }
    }

    // Route preview request. The tiles depend only on the two points, not on
    // the current view, so a far away end loads without panning the map.
    if let (Some(start), Some(end)) = (ui.start.as_ref(), ui.end.as_ref()) {
        let (sp, ep) = (start.picked, end.picked);
        let key = (
            (sp.lat * 1e4).round() as i64,
            (sp.lon * 1e4).round() as i64,
            (ep.lat * 1e4).round() as i64,
            (ep.lon * 1e4).round() as i64,
            1,
        );
        if ui.preview_key != Some(key) && !ui.preview_pending {
            ui.preview_key = Some(key);
            // Planning runs off the UI thread from cached OSM rails (and the
            // NWR Track Model in Britain). Missing route tiles are fetched
            // automatically and the preview plans again when they arrive.
            super::timing("preview start (cached rails)");
            ui.preview = PreviewState::Loading;
            ui.preview_pending = true;
            ui.preview_no_rail = false;
            ui.preview_waiting_data = false;
            if !ui.map_rail_pending {
                ui.rail_loading = false;
            }
            ui.preview_started = Some(now);
            ui.preview_stage = "Planning route from cached rail data…".to_string();
            submit_preview(&ui, &planner);
            ui.dirty_text = true;
        }
    } else if ui.preview_key.is_some() {
        ui.preview_key = None;
        ui.preview = PreviewState::Idle;
        ui.preview_pending = false;
        ui.preview_no_rail = false;
        ui.preview_waiting_data = false;
        ui.preview_started = None;
        ui.preview_stage.clear();
        ui.image_dirty = true;
    }

    // Redraw the map image when something changed. The pixels are painted
    // on the worker thread (ow-mappaint): the UI thread only hands over a
    // snapshot of the view and takes the newest finished buffer, so a drag
    // or a zoom never waits for a repaint. The 20 fps limit is only a
    // fallback while dragging: one paint is in flight at a time.
    if let Some(buf) = painter.take() {
        if let Some(handle) = ui.image.clone() {
            if let Some(mut img) = images.get_mut(&handle) {
                img.data = Some(buf);
            }
        }
    }
    if ui.image_dirty && !painter.busy && ui.image.is_some() {
        let t_submit = std::time::Instant::now();
        let preview = match &ui.preview {
            PreviewState::Ready(plan) => Some(std::sync::Arc::new(plan.clone())),
            _ => None,
        };
        let rail = painter.rail_snapshot(&ui.rail);
        let scene = crate::openworld::map::MapScene {
            view: ui.view,
            base: base.0.clone(),
            rail,
            nwr_ways: ui.nwr_ways.clone(),
            preview,
            tiles: Some(tiles.store.clone()),
            start: ui.start.as_ref().map(|s| s.snapped),
            end: ui.end.as_ref().map(|s| s.snapped),
            marker: ui.search_marker,
        };
        if painter.submit(scene) {
            crate::openworld::map::map_timing(&format!(
                "submit scene in {:.1} ms (clone {:.1} ms, rail ways {} stations {})",
                t_submit.elapsed().as_secs_f32() * 1000.0,
                painter.last_submit_ms,
                ui.rail.ways.len(),
                ui.rail.stations.len()
            ));
            ui.image_dirty = false;
            ui.last_paint = now;
        }
    }
}

/// Hand the route preview plan to the worker thread.
fn submit_preview(ui: &OpenWorldUi, planner: &PreviewPlanner) {
    let (Some(start), Some(end)) = (ui.start.as_ref(), ui.end.as_ref()) else {
        return;
    };
    let Some(key) = ui.preview_key else {
        return;
    };
    let start_name = display_name(start, "start");
    let end_name = display_name(end, "end");
    let (line, rest) = route_tiles(start.picked, end.picked);
    planner.submit(PreviewJob {
        key,
        from: start.picked,
        to: end.picked,
        start_name,
        end_name,
        rail: ui.rail.clone(),
        line,
        rest,
    });
}

fn apply_preview_result(ui: &mut OpenWorldUi, result: PreviewResult, net: &NetClient) {
    let start_name = ui
        .start
        .as_ref()
        .map(|p| display_name(p, "start"))
        .unwrap_or_else(|| "start".to_string());
    let end_name = ui
        .end
        .as_ref()
        .map(|p| display_name(p, "end"))
        .unwrap_or_else(|| "end".to_string());
    match result.result {
        Ok(plan) => {
            if let Some(s) = ui.start.as_mut() {
                s.snapped = plan.start;
                s.snap_m = plan.start_snap_m;
                if s.name.is_empty() {
                    s.name = plan
                        .stations
                        .first()
                        .cloned()
                        .unwrap_or_else(|| start_name.clone());
                }
            }
            if let Some(e) = ui.end.as_mut() {
                e.snapped = plan.end;
                e.snap_m = plan.end_snap_m;
                if e.name.is_empty() {
                    e.name = plan
                        .stations
                        .last()
                        .cloned()
                        .unwrap_or_else(|| end_name.clone());
                }
            }
            ui.status.clear();
            ui.preview = PreviewState::Ready(plan);
            ui.preview_pending = false;
            ui.preview_no_rail = false;
            ui.preview_waiting_data = false;
            ui.preview_fetching.clear();
            if !ui.map_rail_pending {
                ui.rail_loading = false;
            }
            ui.preview_started = None;
            ui.preview_stage.clear();
            crate::openworld::map::map_timing(&format!(
                "preview planned off-frame in {:.1} ms (ways {})",
                result.elapsed_ms, result.ways
            ));
            super::timing(&format!(
                "preview ready: {:.2} km, {} station(s), snap {:.0} m / {:.0} m; START DRIVING {}",
                ui.preview.plan().map(|p| p.length_km()).unwrap_or(0.0),
                ui.preview.plan().map(|p| p.stations.len()).unwrap_or(0),
                ui.preview.plan().map(|p| p.start_snap_m).unwrap_or(0.0),
                ui.preview.plan().map(|p| p.end_snap_m).unwrap_or(0.0),
                if ui.preview.plan().map(|p| p.can_drive()).unwrap_or(false) {
                    "on"
                } else {
                    "off"
                }
            ));
        }
        Err(message) => {
            super::timing(&format!("preview failed off-frame: {message}"));
            if message.starts_with(NEED_DATA_PREFIX) {
                // Fetch the missing route tiles, then plan again when all are
                // back. Keep the status line on "getting data" meanwhile.
                ui.preview = PreviewState::Loading;
                ui.preview_pending = false;
                ui.preview_no_rail = false;
                ui.preview_waiting_data = true;
                ui.preview_stage = NEED_DATA_PREFIX.to_string();
                let waiting = request_route_tiles(ui, net);
                if waiting == 0 && ui.preview_fetching.is_empty() {
                    ui.preview = PreviewState::Idle;
                    ui.preview_key = None;
                    ui.preview_waiting_data = false;
                    ui.preview_no_rail = false;
                    ui.preview_started = None;
                    ui.preview_stage.clear();
                    if !ui.map_rail_pending {
                        ui.rail_loading = false;
                    }
                }
            } else if message.starts_with(NO_RAIL_DATA_PREFIX) {
                ui.preview_no_rail = true;
                ui.preview = PreviewState::Failed(NO_RAIL_DATA_PREFIX.to_string());
                ui.preview_pending = false;
                ui.preview_waiting_data = false;
                ui.preview_fetching.clear();
                ui.preview_started = None;
                ui.preview_stage.clear();
                if !ui.map_rail_pending {
                    ui.rail_loading = false;
                }
            } else {
                ui.preview_no_rail = false;
                ui.preview = PreviewState::Failed(message);
                ui.preview_pending = false;
                ui.preview_waiting_data = false;
                ui.preview_fetching.clear();
                ui.preview_started = None;
                ui.preview_stage.clear();
                if !ui.map_rail_pending {
                    ui.rail_loading = false;
                }
            }
        }
    }
    ui.image_dirty = true;
    ui.dirty_text = true;
}

/// The rail tiles that a route needs. The first list holds the tiles that
/// the straight line between the two points crosses, in travel order: a
/// long route asks for these first and not for every tile in the box
/// around it, so the number of requests stays small. Tiles next to the
/// line are added when the line runs within 0.01 degrees of a tile edge,
/// because the track can curve either way. The second list holds the other
/// tiles of the box around the route, used only when no path is found yet.
pub(crate) fn route_tiles(
    a: crate::openworld::LatLon,
    b: crate::openworld::LatLon,
) -> (Vec<Bbox>, Vec<Bbox>) {
    let steps = ((haversine_m(a, b) / 3000.0).ceil() as usize).clamp(1, 400);
    let mut line: Vec<Bbox> = Vec::new();
    let mut add = |lat: f64, lon: f64| {
        let tile = Bbox::tile_at(lat, lon, TILE_DEG);
        let mut lats = vec![tile];
        if lat - tile.south < 0.01 {
            lats.push(Bbox::tile_at(tile.south - 0.001, lon, TILE_DEG));
        }
        if tile.north - lat < 0.01 {
            lats.push(Bbox::tile_at(tile.north + 0.001, lon, TILE_DEG));
        }
        for t in lats {
            let mut boxes = vec![t];
            if lon - t.west < 0.01 {
                boxes.push(Bbox::tile_at(lat, t.west - 0.001, TILE_DEG));
            }
            if t.east - lon < 0.01 {
                boxes.push(Bbox::tile_at(lat, t.east + 0.001, TILE_DEG));
            }
            for x in boxes {
                if !line.contains(&x) {
                    line.push(x);
                }
            }
        }
    };
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        add(a.lat + (b.lat - a.lat) * t, a.lon + (b.lon - a.lon) * t);
    }
    // Only the tiles directly beside the line, one step to each side. Never
    // take the whole box around the route: that preloads a corridor.
    let dlat = b.lat - a.lat;
    let dlon = b.lon - a.lon;
    let span = (dlat * dlat + dlon * dlon).sqrt();
    let (plat, plon) = if span > 1e-12 {
        (-dlon / span, dlat / span)
    } else {
        (1.0, 0.0)
    };
    let side_steps = ((haversine_m(a, b) / 8000.0).ceil() as usize).clamp(1, 160);
    let off = TILE_DEG * 0.75;
    let mut rest: Vec<Bbox> = Vec::new();
    for i in 0..=side_steps {
        let t = i as f64 / side_steps as f64;
        let lat = a.lat + dlat * t;
        let lon = a.lon + dlon * t;
        for sign in [-1.0, 1.0] {
            let x = Bbox::tile_at(lat + sign * plat * off, lon + sign * plon * off, TILE_DEG);
            if !line.contains(&x) && !rest.contains(&x) {
                rest.push(x);
            }
        }
    }
    (line, rest)
}

/// Tiles the route still needs in memory: first the line tiles, then (only
/// when the whole line is covered and no route was found) the side tiles.
pub(crate) fn missing_route_tiles(rail: &RailData, line: &[Bbox], rest: &[Bbox]) -> Vec<Bbox> {
    let mut out: Vec<Bbox> = Vec::new();
    for tile in line {
        if !rail.covers(tile) && !out.contains(tile) {
            out.push(*tile);
        }
    }
    if out.is_empty() {
        for tile in rest {
            if !rail.covers(tile) && !out.contains(tile) {
                out.push(*tile);
            }
        }
    }
    out
}

/// Send a fetch for each missing route tile and count tiles that are being
/// fetched (including ones already in flight from an earlier request).
fn request_route_tiles(ui: &mut OpenWorldUi, net: &NetClient) -> usize {
    let (Some(start), Some(end)) = (ui.start.as_ref(), ui.end.as_ref()) else {
        return 0;
    };
    let (line, rest) = route_tiles(start.picked, end.picked);
    let missing = missing_route_tiles(&ui.rail, &line, &rest);
    let mut count = 0;
    for tile in missing {
        let key = tile.key();
        if ui.preview_fetching.contains(&key) {
            count += 1;
            continue;
        }
        ui.preview_fetching.push(key);
        if ui.map_rail_pending && ui.map_rail_key == Some(key) {
            count += 1;
            continue;
        }
        super::timing(&format!(
            "rail job sent (route) tile {:.2},{:.2},{:.2},{:.2}",
            tile.south, tile.west, tile.north, tile.east
        ));
        net.send(NetJob::Rail {
            bbox: tile,
            purpose: FetchPurpose::Preview,
        });
        count += 1;
    }
    count
}

pub fn display_name(point: &PlacePoint, fallback: &str) -> String {
    if point.name.trim().is_empty() {
        fallback.to_string()
    } else {
        point.name.clone()
    }
}

/// Refresh the map screen text labels.
pub fn update_map_labels(
    ui: Res<OpenWorldUi>,
    trains: Res<TrainCatalog>,
    time: Res<Time>,
    mut labels: Query<(&mut Text, &mut TextColor, &MapLabel)>,
) {
    let ready = DRIVE_READY && ui.can_start(!trains.trains.is_empty());
    for (mut text, mut color, id) in &mut labels {
        let (new_text, new_color) = match id {
            MapLabel::StartText => {
                let s = match &ui.start {
                    None => "Start: not set — click Set start, then click the map".to_string(),
                    Some(p) if ui.pick == Some(PickTarget::Start) => {
                        format!(
                            "Start: {} — click the map to move it",
                            display_name(p, "start")
                        )
                    }
                    Some(p) if p.name.is_empty() => {
                        format!(
                            "Start: map point ({:.4}, {:.4})",
                            p.picked.lat, p.picked.lon
                        )
                    }
                    Some(p) => format!("Start: {}", display_name(p, "start")),
                };
                (s, TEXT)
            }
            MapLabel::EndText => {
                let s = match &ui.end {
                    None => "End: not set — click Set end, then click the map".to_string(),
                    Some(p) if ui.pick == Some(PickTarget::End) => {
                        format!("End: {} — click the map to move it", display_name(p, "end"))
                    }
                    Some(p) if p.name.is_empty() => {
                        format!("End: map point ({:.4}, {:.4})", p.picked.lat, p.picked.lon)
                    }
                    Some(p) => format!("End: {}", display_name(p, "end")),
                };
                (s, TEXT)
            }
            MapLabel::PickHint => {
                let s = match ui.pick {
                    Some(PickTarget::Start) => "Click the map to set the START point.".to_string(),
                    Some(PickTarget::End) => "Click the map to set the END point.".to_string(),
                    None => String::new(),
                };
                (s, TEXT_WARN)
            }
            MapLabel::SearchText => {
                if ui.search_query.is_empty() {
                    ("Type here…".to_string(), TEXT_DIM)
                } else if ui.search_loading {
                    (format!("{}  (searching…)", ui.search_query), TEXT_DIM)
                } else {
                    (ui.search_query.clone(), TEXT)
                }
            }
            MapLabel::SearchHint => {
                if !ui.search_error.is_empty() {
                    (ui.search_error.clone(), TEXT_ERROR)
                } else if !ui.search_note.is_empty() {
                    (ui.search_note.clone(), TEXT_WARN)
                } else if ui.search_loading {
                    ("Searching railway stations…".to_string(), TEXT_DIM)
                } else if !ui.search_results.is_empty() {
                    (
                        "Click a station to move the map and set the next point.".to_string(),
                        TEXT_DIM,
                    )
                } else {
                    (
                        "Type a station name, then press Enter or Search.".to_string(),
                        TEXT_DIM,
                    )
                }
            }
            MapLabel::SearchResults => (String::new(), TEXT),
            MapLabel::PreviewText => match &ui.preview {
                PreviewState::Idle => (
                    "Set a start and an end to see the real railway route between them."
                        .to_string(),
                    TEXT_DIM,
                ),
                PreviewState::Loading => {
                    let stage = if ui.preview_stage.is_empty() {
                        "Planning route from cached rail data…"
                    } else {
                        ui.preview_stage.as_str()
                    };
                    let elapsed = ui
                        .preview_started
                        .map(|t| (time.elapsed_secs_f64() - t).max(0.0))
                        .unwrap_or(0.0);
                    (format!("{stage} {elapsed:.1} s"), TEXT_DIM)
                }
                PreviewState::Failed(_) if ui.preview_no_rail => {
                    (NO_RAIL_DATA_PREFIX.to_string(), TEXT_ERROR)
                }
                PreviewState::Failed(_) => ("No drivable route.".to_string(), TEXT_ERROR),
                PreviewState::Ready(plan) => {
                    let stations = if plan.stations.is_empty() {
                        "none tagged nearby".to_string()
                    } else {
                        plan.stations.join("  →  ")
                    };
                    let speed = plan
                        .maxspeed_kmh
                        .map(|v| format!("{:.0} km/h", v))
                        .unwrap_or_else(|| "not tagged".to_string());
                    let mut lines = vec![
                        format!(
                            "Length: {:.2} km by rail  ·  {} track(s)  ·  {} OSM way(s)",
                            plan.length_km(),
                            plan.tracks_max,
                            plan.way_count
                        ),
                        format!("Stations: {}", stations),
                        format!(
                            "Snap: start {:.0} m, end {:.0} m  ·  speed tag: {}",
                            plan.start_snap_m, plan.end_snap_m, speed
                        ),
                        format!(
                            "Electrified: {} ({:.0}%)",
                            if plan.electrified {
                                "yes"
                            } else {
                                "partly or no"
                            },
                            plan.electrified_fraction * 100.0
                        ),
                    ];
                    if !plan.can_drive() {
                        lines.push(format!(
                            "The start point is {:.0} m and the end point is {:.0} m from the nearest track. The limit to start driving is {:.0} m. Pick a closer point or a station.",
                            plan.start_snap_m, plan.end_snap_m, DRIVE_SNAP_STATION_M
                        ));
                    }
                    (lines.join("\n"), TEXT)
                }
            },
            MapLabel::WarningText => {
                let mut parts: Vec<String> = Vec::new();
                match &ui.preview {
                    PreviewState::Failed(message) => {
                        parts.push(message.clone());
                    }
                    PreviewState::Ready(plan) => {
                        for w in &plan.warnings {
                            parts.push(w.clone());
                        }
                    }
                    _ => {}
                }
                if !ui.rail_error.is_empty() {
                    parts.push(format!("Map data: {}", ui.rail_error));
                }
                if ui.rail_loading && ui.rail_error.is_empty() {
                    parts.push(NEED_DATA_PREFIX.to_string());
                }
                let colour = if parts.iter().any(|p| p.starts_with("Map data:")) {
                    TEXT_ERROR
                } else {
                    TEXT_WARN
                };
                (parts.join("\n"), colour)
            }
            MapLabel::StartHint => {
                let s = if ui.can_start(!trains.trains.is_empty()) && !DRIVE_READY {
                    "Route is ready. The world builder arrives in the next stage of this branch."
                        .to_string()
                } else if ready {
                    "The world is built on this computer while you drive. Data is fetched only for this route and saved in the local cache.".to_string()
                } else if matches!(ui.preview, PreviewState::Ready(_)) {
                    "Start Driving is off until both ends are on connected standard gauge track."
                        .to_string()
                } else {
                    "The world is built on this computer while you drive. Data is fetched only for this route and saved in the local cache.".to_string()
                };
                (s, TEXT_DIM)
            }
            MapLabel::StatusText => (ui.status.clone(), TEXT_ERROR),
            MapLabel::Credits => {
                let mut credits = SHORT_CREDITS.to_string();
                if super::nwr::nwr_data_present() {
                    credits.push_str("  |  ");
                    credits.push_str(super::nwr::NWR_CREDIT);
                }
                if super::os::os_data_present() {
                    credits.push_str("  |  ");
                    credits.push_str(super::os::OS_CREDIT);
                }
                (credits, TEXT_DIM)
            }
        };
        if text.0 != new_text {
            text.0 = new_text;
        }
        if color.0 != new_color {
            color.0 = new_color;
        }
    }
}

/// Keep the map buttons' colours in step with the live state. In particular
/// START DRIVING turns green as soon as a ready plan exists, without needing
/// a full screen rebuild.
pub fn update_map_buttons(
    ui: Res<OpenWorldUi>,
    trains: Res<TrainCatalog>,
    settings: Res<Settings>,
    mut buttons: Query<(&MapButton, &mut BackgroundColor, &mut BorderColor)>,
) {
    let ready = DRIVE_READY && ui.can_start(!trains.trains.is_empty());
    for (button, mut bg, mut border) in &mut buttons {
        let active = match button.action {
            MapAction::StartDriving => ready,
            MapAction::SetStart => ui.pick == Some(PickTarget::Start),
            MapAction::SetEnd => ui.pick == Some(PickTarget::End),
            MapAction::Train(i) => i == settings.selected_train,
            _ => continue,
        };
        let new_bg = if button.action == MapAction::StartDriving {
            if active { BTN_START } else { BTN_OFF }
        } else if active {
            BTN_ACTIVE
        } else {
            BTN
        };
        if bg.0 != new_bg {
            bg.0 = new_bg;
        }
        *border = BorderColor::all(if active {
            Color::srgb(0.35, 0.75, 0.95)
        } else {
            PANEL_LINE
        });
    }
}
