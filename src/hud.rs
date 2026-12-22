//! Quiet OpenRails-style driving display.
//!
//! OpenRails draws the in-game HUD as small outlined Arial text in the corner
//! of the view, with no boxes or cards. This display does the same: a short
//! left-aligned column in the top-left corner with route, next station, speed,
//! throttle, brake, direction, clock, position/direction speed limit, next
//! signal, forces and status. A quiet route mini map and compass sit bottom
//! right. The FPS counter is off by default. One message line at the bottom
//! carries notices such as "Route ready" and "Cab not found" instead of a
//! pop-up window.
//!
//! The layout is computed from the real window size and from measured
//! Liberation Sans text advances. Text wraps inside its own column before it
//! can reach another HUD item. The same layout function drives the rendered
//! HUD and the unit tests.

use bevy::ecs::system::ParamSet;
use bevy::prelude::*;
use bevy::text::{FontSize, TextLayout};
use bevy::window::PrimaryWindow;

#[path = "hud_layout.rs"]
mod layout;
use layout::*;

use crate::{
    camera::CameraRig,
    route::TrackPath,
    save::SessionClock,
    settings::{Settings, UiHidden},
    signals::{AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
    trains::TrainKind,
    ui_theme::{bold_font, text_font},
};

#[derive(Component)]
pub struct HudRoot;

#[derive(Component)]
pub struct MapRoot;

#[derive(Component)]
#[allow(dead_code)]
pub struct MessageLineRoot;

#[derive(Component)]
pub struct MessageLineText;

#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HudField {
    Route,
    Next,
    Speed,
    Throttle,
    Brake,
    Direction,
    Time,
    Limit,
    Signal,
    Warning,
    Notice,
    Forces,
    Status,
    Electric,
    Fps,
    Compass,
}

impl HudField {
    fn row_index(self) -> Option<usize> {
        match self {
            HudField::Route => Some(0),
            HudField::Next => Some(1),
            HudField::Speed => Some(2),
            HudField::Throttle => Some(3),
            HudField::Brake => Some(4),
            HudField::Direction => Some(5),
            HudField::Time => Some(6),
            HudField::Limit => Some(7),
            HudField::Signal => Some(8),
            HudField::Forces => Some(9),
            HudField::Status => Some(10),
            _ => None,
        }
    }
}

/// Which piece of the HUD an entity is. `apply_hud_layout` uses this to place
/// every element from the computed [`HudLayout`].
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HudPart {
    HudRoot,
    Row(usize),
    Caption(usize),
    Value(HudField),
    Extra(usize),
    FpsRoot,
    FpsText,
    MapRoot,
    MapTitle,
    MapCompass,
    MapRose,
    CompassNeedle,
    CompassN,
    MapCanvas,
    MapLine,
    MapMarker,
    MessageRoot,
    MessageText,
}

/// Base map coordinates for a mini map line segment, in the unscaled 180x112
/// mini map space. The layout scales these to the window.
#[derive(Component, Clone, Copy)]
pub struct MapLine {
    pub left: f32,
    pub top: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Component)]
pub(crate) struct MapTrainMarker;

#[derive(Component)]
pub(crate) struct CompassNeedle;

#[derive(Component)]
pub(crate) struct FpsRoot;

/// Player HUD options. The FPS counter is off by default and turns on with
/// F3. Z overrides the electric supply warning for electric trains.
#[derive(Resource, Debug, Clone)]
pub struct HudState {
    pub show_fps: bool,
    pub fps: f32,
    pub electric_override: bool,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            show_fps: false,
            fps: 0.0,
            electric_override: false,
        }
    }
}

/// The single on-screen message line. New messages replace the old one on the
/// same line; it fades away after a few seconds.
#[derive(Resource, Default, Debug, Clone)]
pub struct MessageLine {
    pub text: String,
    pub remaining: f32,
}

impl MessageLine {
    pub fn show(&mut self, text: impl Into<String>, seconds: f32) {
        self.text = text.into();
        self.remaining = seconds;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.remaining = 0.0;
    }
}

const HUD_TEXT: Color = Color::srgb(1.0, 1.0, 1.0);
const HUD_DIM: Color = Color::srgb(0.82, 0.82, 0.82);
const HUD_AMBER: Color = Color::srgb(1.0, 0.72, 0.20);
const HUD_RED: Color = Color::srgb(1.0, 0.42, 0.36);

/// Last computed layout. Updated every frame from the window size and text.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct HudLayoutRes(pub HudLayout);

impl Default for HudLayoutRes {
    fn default() -> Self {
        Self(HudLayout::compute(BASE_W, BASE_H, &HudContent::default()))
    }
}

/// Mini map projection from real route X/Z into map pixels. North is +Z and
/// up on the map; +X is to the left (west), which keeps left curves left.
#[derive(Resource, Debug, Clone)]
pub struct MiniMapGeom {
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
    scale: f32,
    off_x: f32,
    off_y: f32,
}

impl MiniMapGeom {
    fn from_track(track: &TrackPath, width: f32, height: f32) -> Self {
        let count = 160usize;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for i in 0..=count {
            let s = track.length * i as f32 / count as f32;
            let p = track.sample(s).position;
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_z = min_z.min(p.z);
            max_z = max_z.max(p.z);
        }
        if !min_x.is_finite() || !min_z.is_finite() {
            min_x = 0.0;
            max_x = 1.0;
            min_z = 0.0;
            max_z = 1.0;
        }
        let pad = 6.0;
        let dx = (max_x - min_x).max(1.0);
        let dz = (max_z - min_z).max(1.0);
        let scale = ((width - pad * 2.0) / dx).min((height - pad * 2.0) / dz);
        let off_x = (width - dx * scale) * 0.5;
        let off_y = (height - dz * scale) * 0.5;
        Self {
            min_x,
            max_x,
            min_z,
            max_z,
            scale,
            off_x,
            off_y,
        }
    }

    fn project(&self, x: f32, z: f32) -> (f32, f32) {
        (
            self.off_x + (self.max_x - x) * self.scale,
            self.off_y + (self.max_z - z) * self.scale,
        )
    }
}

fn hud_caption(
    parent: &mut ChildSpawnerCommands,
    index: usize,
    caption: &str,
) {
    parent.spawn((
        HudPart::Caption(index),
        Text::new(caption),
        text_font(12.0),
        TextColor(HUD_DIM),
        TextLayout::no_wrap(),
        shadow(),
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(0),
            ..default()
        },
    ));
}

fn hud_value(
    parent: &mut ChildSpawnerCommands,
    initial: &str,
    field: HudField,
) -> Entity {
    parent
        .spawn((
            HudPart::Value(field),
            field,
            Text::new(initial),
            bold_font(13.0),
            TextColor(HUD_TEXT),
            TextLayout::no_wrap(),
            shadow(),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                ..default()
            },
        ))
        .id()
}

fn hud_row(
    parent: &mut ChildSpawnerCommands,
    index: usize,
    caption: &str,
    initial: &str,
    field: HudField,
) {
    parent
        .spawn((
            HudPart::Row(index),
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                ..default()
            },
        ))
        .with_children(|row| {
            hud_caption(row, index, caption);
            hud_value(row, initial, field);
        });
}

fn hud_extra(parent: &mut ChildSpawnerCommands, index: usize, bold: bool, color: Color) {
    parent.spawn((
        HudPart::Extra(index),
        Text::new(""),
        if bold {
            bold_font(13.0)
        } else {
            text_font(12.0)
        },
        TextColor(color),
        TextLayout::no_wrap(),
        shadow(),
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(10),
            width: px(0),
            height: px(0),
            ..default()
        },
    ));
}

/// Driving keys for the HUD options: F3 turns the FPS counter on or off,
/// Z turns the electric supply warning override on or off.
pub fn hud_input(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut hud: ResMut<HudState>,
) {
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 {
        let instant = 1.0 / dt.clamp(0.0001, 0.25);
        if hud.fps <= 0.0 {
            hud.fps = instant;
        } else {
            hud.fps = hud.fps * 0.9 + instant * 0.1;
        }
    }
    if keys.just_pressed(KeyCode::F3) {
        hud.show_fps = !hud.show_fps;
        info!(
            "FPS counter: {}",
            if hud.show_fps { "on" } else { "off" }
        );
    }
    if keys.just_pressed(KeyCode::KeyZ) {
        hud.electric_override = !hud.electric_override;
        info!(
            "Electric supply warning override: {}",
            if hud.electric_override { "on" } else { "off" }
        );
    }
}

pub fn setup_hud(mut commands: Commands, track: Res<TrackPath>) {
    let geom = MiniMapGeom::from_track(&track, MAP_W, MAP_H);
    let points: Vec<(f32, f32)> = (0..=160)
        .map(|i| {
            let s = track.length * i as f32 / 160.0;
            let p = track.sample(s).position;
            geom.project(p.x, p.z)
        })
        .collect();

    // One small text column, top left, no background panel. Every item is
    // absolutely positioned by `apply_hud_layout` from measured text.
    commands
        .spawn((
            HudRoot,
            HudPart::HudRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
                ..default()
            },
            Visibility::Inherited,
        ))
        .with_children(|hud| {
            hud_row(hud, 0, "ROUTE", "--", HudField::Route);
            hud_row(hud, 1, "NEXT", "--", HudField::Next);
            hud_row(hud, 2, "SPEED", "0 km/h", HudField::Speed);
            hud_row(hud, 3, "THROTTLE", "0 %", HudField::Throttle);
            hud_row(hud, 4, "BRAKE", "0 %", HudField::Brake);
            hud_row(hud, 5, "DIRECTION", "Forward", HudField::Direction);
            hud_row(hud, 6, "TIME", "00:00:00", HudField::Time);
            hud_row(hud, 7, "LIMIT", "--", HudField::Limit);
            hud_row(hud, 8, "SIGNAL", "None", HudField::Signal);
            hud_row(hud, 9, "FORCES", "trac 0 kN  brk 0 kN", HudField::Forces);
            hud_row(
                hud,
                10,
                "STATUS",
                "FWD  |  Grade +0.0%  |  Chase cam",
                HudField::Status,
            );
            // Only shown when there is something to say; no blank captions.
            hud_extra(hud, 0, true, HUD_RED);
            hud_extra(hud, 1, true, HUD_RED);
            hud_extra(hud, 2, false, HUD_AMBER);
        });

    // FPS counter, off by default, top right. Plain outlined text.
    commands
        .spawn((
            FpsRoot,
            HudPart::FpsRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|box_| {
            box_.spawn((
                HudPart::FpsText,
                HudField::Fps,
                Text::new("FPS --"),
                text_font(11.5),
                TextColor(HUD_DIM),
                TextLayout::no_wrap(),
                shadow(),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    ..default()
                },
            ));
        });

    // Route mini map and compass, bottom right. Quiet outlined text and a
    // plain line from the real route geometry, with no panel or card.
    commands
        .spawn((
            MapRoot,
            HudPart::MapRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                ..default()
            },
            Visibility::Inherited,
        ))
        .with_children(|panel| {
            panel.spawn((
                HudPart::MapTitle,
                Text::new("ROUTE MAP"),
                text_font(11.0),
                TextColor(HUD_TEXT),
                TextLayout::no_wrap(),
                shadow(),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    ..default()
                },
            ));
            panel.spawn((
                HudPart::MapCompass,
                HudField::Compass,
                Text::new("HDG 000 N"),
                text_font(11.0),
                TextColor(HUD_DIM),
                TextLayout::no_wrap(),
                shadow(),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    ..default()
                },
            ));
            // Small compass rose: N is up, needle turns with heading.
            panel
                .spawn((
                    HudPart::MapRose,
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(0),
                        width: px(COMPASS_BASE),
                        height: px(COMPASS_BASE),
                        border_radius: BorderRadius::all(px(12)),
                        border: UiRect::all(px(1)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BorderColor::all(Color::srgba(0.82, 0.82, 0.82, 0.55)),
                ))
                .with_children(|rose| {
                    rose.spawn((
                        CompassNeedle,
                        HudPart::CompassNeedle,
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(10),
                            top: px(3),
                            width: px(2),
                            height: px(18),
                            ..default()
                        },
                        BackgroundColor(HUD_AMBER),
                        UiTransform::from_rotation(Rot2::IDENTITY),
                    ));
                    rose.spawn((
                        HudPart::CompassN,
                        Text::new("N"),
                        text_font(7.0),
                        TextColor(HUD_TEXT),
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(9),
                            top: px(0),
                            ..default()
                        },
                    ));
                });
            panel
                .spawn((
                    HudPart::MapCanvas,
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(0),
                        width: px(MAP_W),
                        height: px(MAP_H),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                ))
                .with_children(|canvas| {
                    for pair in points.windows(2) {
                        let (x0, y0) = pair[0];
                        let (x1, y1) = pair[1];
                        let dx = x1 - x0;
                        let dy = y1 - y0;
                        let len = (dx * dx + dy * dy).sqrt();
                        if len < 0.2 {
                            continue;
                        }
                        let mx = (x0 + x1) * 0.5;
                        let my = (y0 + y1) * 0.5;
                        let rotation = Rot2::radians(dy.atan2(dx));
                        // Thin dark underlay keeps the line readable on snow.
                        canvas.spawn((
                            HudPart::MapLine,
                            MapLine {
                                left: mx - len * 0.5,
                                top: my - 1.4,
                                w: len,
                                h: 2.8,
                            },
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(mx - len * 0.5),
                                top: px(my - 1.4),
                                width: px(len),
                                height: px(2.8),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                            UiTransform::from_rotation(rotation),
                        ));
                        canvas.spawn((
                            HudPart::MapLine,
                            MapLine {
                                left: mx - len * 0.5,
                                top: my - 0.7,
                                w: len,
                                h: 1.4,
                            },
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(mx - len * 0.5),
                                top: px(my - 0.7),
                                width: px(len),
                                height: px(1.4),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.95, 0.95, 0.95, 0.9)),
                            UiTransform::from_rotation(rotation),
                        ));
                    }
                    canvas.spawn((
                        MapTrainMarker,
                        HudPart::MapMarker,
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(0),
                            top: px(0),
                            width: px(7),
                            height: px(7),
                            border_radius: BorderRadius::all(px(3.5)),
                            ..default()
                        },
                        BackgroundColor(HUD_AMBER),
                    ));
                });
        });

    // Single quiet message line at the bottom. Hidden while empty or paused.
    commands
        .spawn((
            MessageLineRoot,
            HudPart::MessageRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
                ..default()
            },
            Visibility::Inherited,
        ))
        .with_children(|root| {
            root.spawn((
                MessageLineText,
                HudPart::MessageText,
                Text::new(""),
                text_font(12.0),
                TextColor(HUD_TEXT),
                TextLayout::no_wrap(),
                shadow(),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: px(0),
                    height: px(0),
                    ..default()
                },
                Visibility::Hidden,
            ));
        });

    commands.insert_resource(geom);
    commands.insert_resource(HudLayoutRes::default());
}

/// Place every HUD item from the computed layout. Runs after `update_hud`,
/// which writes the raw text values for this frame.
pub fn apply_hud_layout(
    window: Query<&Window, With<PrimaryWindow>>,
    message: Res<MessageLine>,
    mut layout_res: ResMut<HudLayoutRes>,
    mut sets: ParamSet<(
        Query<(&Text, &HudField)>,
        Query<(
            &HudPart,
            &mut Node,
            Option<&mut Text>,
            Option<&mut TextFont>,
            Option<&MapLine>,
        )>,
    )>,
) {
    let Some(window) = window.iter().next() else {
        return;
    };
    let mut content = HudContent::default();
    content.message = message.text.clone();
    for (text, field) in &sets.p0() {
        match field {
            HudField::Route => content.rows[0].1 = text.0.clone(),
            HudField::Next => content.rows[1].1 = text.0.clone(),
            HudField::Speed => content.rows[2].1 = text.0.clone(),
            HudField::Throttle => content.rows[3].1 = text.0.clone(),
            HudField::Brake => content.rows[4].1 = text.0.clone(),
            HudField::Direction => content.rows[5].1 = text.0.clone(),
            HudField::Time => content.rows[6].1 = text.0.clone(),
            HudField::Limit => content.rows[7].1 = text.0.clone(),
            HudField::Signal => content.rows[8].1 = text.0.clone(),
            HudField::Forces => content.rows[9].1 = text.0.clone(),
            HudField::Status => content.rows[10].1 = text.0.clone(),
            HudField::Warning => content.warnings[0] = text.0.clone(),
            HudField::Electric => content.warnings[1] = text.0.clone(),
            HudField::Notice => content.warnings[2] = text.0.clone(),
            HudField::Fps => content.fps = text.0.clone(),
            HudField::Compass => content.compass = text.0.clone(),
        }
    }
    let layout = HudLayout::compute(window.width(), window.height(), &content);
    let scale = layout.scale;
    let map_root = layout.map.root;
    let map_changed = layout.map_scale != layout_res.0.map_scale;
    layout_res.0 = layout.clone();

    for (part, mut node, text, font, map_line) in &mut sets.p1() {
        let mut text = text;
        let mut font = font;
        match *part {
            HudPart::HudRoot | HudPart::MessageRoot => {
                node.position_type = PositionType::Absolute;
                node.left = px(0);
                node.top = px(0);
                node.width = percent(100);
                node.height = percent(100);
            }
            HudPart::Row(index) => {
                if let Some(row) = layout.rows.get(index) {
                    node.position_type = PositionType::Absolute;
                    node.left = px(row.row_rect.x);
                    node.top = px(row.row_rect.y);
                    node.width = px(row.row_rect.w);
                    node.height = px(row.row_rect.h);
                }
            }
            HudPart::Caption(index) => {
                if let (Some(row), Some(font)) = (layout.rows.get(index), font.as_mut()) {
                    node.position_type = PositionType::Absolute;
                    node.left = px(row.caption_rect.x - row.row_rect.x);
                    node.top = px(row.caption_rect.y - row.row_rect.y);
                    node.width = px(row.caption_rect.w);
                    node.height = px(row.caption_rect.h);
                    font.font_size = FontSize::Px(layout.caption_size);
                    if let Some(text) = text.as_mut() {
                        if text.0 != row.caption {
                            text.0 = row.caption.clone();
                        }
                    }
                }
            }
            HudPart::Value(field) => {
                if let Some(index) = field.row_index() {
                    if let Some(row) = layout.rows.get(index) {
                        node.position_type = PositionType::Absolute;
                        node.left = px(row.value_rect.x - row.row_rect.x);
                        node.top = px(row.value_rect.y - row.row_rect.y);
                        node.width = px(row.value_rect.w);
                        node.height = px(row.value_rect.h);
                        if let Some(font) = font.as_mut() {
                            font.font_size = FontSize::Px(layout.value_size);
                        }
                        if let Some(text) = text.as_mut() {
                            if text.0 != row.value {
                                text.0 = row.value.clone();
                            }
                        }
                    }
                }
            }
            HudPart::Extra(index) => {
                if let Some(extra) = layout.extras.get(index) {
                    node.position_type = PositionType::Absolute;
                    node.left = px(extra.rect.x);
                    node.top = px(extra.rect.y);
                    node.width = px(extra.rect.w);
                    node.height = px(extra.rect.h);
                    if let Some(font) = font.as_mut() {
                        font.font_size = FontSize::Px(if index == 2 {
                            layout.notice_size
                        } else {
                            layout.value_size
                        });
                    }
                    if let Some(text) = text.as_mut() {
                        if text.0 != extra.text {
                            text.0 = extra.text.clone();
                        }
                    }
                }
            }
            HudPart::FpsRoot => {
                node.position_type = PositionType::Absolute;
                node.left = px(layout.fps.x);
                node.top = px(layout.fps.y);
                node.width = px(layout.fps.w);
                node.height = px(layout.fps.h);
            }
            HudPart::FpsText => {
                node.position_type = PositionType::Absolute;
                node.left = px(0);
                node.top = px(0);
                node.width = px(layout.fps.w);
                node.height = px(layout.fps.h);
                if let Some(font) = font.as_mut() {
                    font.font_size = FontSize::Px(layout.fps_size);
                }
            }
            HudPart::MapRoot => {
                node.position_type = PositionType::Absolute;
                node.left = px(map_root.x);
                node.top = px(map_root.y);
                node.width = px(map_root.w);
                node.height = px(map_root.h);
            }
            HudPart::MapTitle => {
                let rect = layout.map.title;
                node.position_type = PositionType::Absolute;
                node.left = px(rect.x - map_root.x);
                node.top = px(rect.y - map_root.y);
                node.width = px(rect.w);
                node.height = px(rect.h);
                if let Some(font) = font.as_mut() {
                    font.font_size = FontSize::Px(layout.small_size);
                }
            }
            HudPart::MapCompass => {
                let rect = layout.map.compass;
                node.position_type = PositionType::Absolute;
                node.left = px(rect.x - map_root.x);
                node.top = px(rect.y - map_root.y);
                node.width = px(rect.w);
                node.height = px(rect.h);
                if let Some(font) = font.as_mut() {
                    font.font_size = FontSize::Px(layout.small_size);
                }
                if let Some(text) = text.as_mut() {
                    if text.0 != layout.compass_text {
                        text.0 = layout.compass_text.clone();
                    }
                }
            }
            HudPart::MapRose => {
                let rect = layout.map.rose;
                node.position_type = PositionType::Absolute;
                node.left = px(rect.x - map_root.x);
                node.top = px(rect.y - map_root.y);
                node.width = px(rect.w);
                node.height = px(rect.h);
                node.border_radius = BorderRadius::all(px(12.0 * scale));
            }
            HudPart::CompassNeedle => {
                node.position_type = PositionType::Absolute;
                node.left = px(10.0 * scale);
                node.top = px(3.0 * scale);
                node.width = px(2.0 * scale);
                node.height = px(18.0 * scale);
            }
            HudPart::CompassN => {
                node.position_type = PositionType::Absolute;
                node.left = px(9.0 * scale);
                node.top = px(0.0);
                if let Some(font) = font.as_mut() {
                    font.font_size = FontSize::Px(7.0 * scale);
                }
            }
            HudPart::MapCanvas => {
                let rect = layout.map.canvas;
                node.position_type = PositionType::Absolute;
                node.left = px(rect.x - map_root.x);
                node.top = px(rect.y - map_root.y);
                node.width = px(rect.w);
                node.height = px(rect.h);
            }
            HudPart::MapLine => {
                if map_changed {
                    if let Some(line) = map_line {
                        node.left = px(line.left * scale);
                        node.top = px(line.top * scale);
                        node.width = px(line.w * scale);
                        node.height = px(line.h * scale);
                    }
                }
            }
            HudPart::MapMarker => {
                node.width = px(7.0 * scale);
                node.height = px(7.0 * scale);
                node.border_radius = BorderRadius::all(px(3.5 * scale));
            }
            HudPart::MessageText => {
                let rect = layout.message;
                node.position_type = PositionType::Absolute;
                node.left = px(rect.x);
                node.top = px(rect.y);
                node.width = px(rect.w.max(1.0));
                node.height = px(rect.h);
                if let Some(font) = font.as_mut() {
                    font.font_size = FontSize::Px(layout.notice_size);
                }
                if let Some(text) = text.as_mut() {
                    if text.0 != layout.message_text {
                        text.0 = layout.message_text.clone();
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    camera_rig: Res<CameraRig>,
    settings: Res<Settings>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    _clock: Res<SessionClock>,
    hud: Res<HudState>,
    geom: Res<MiniMapGeom>,
    hidden: Res<UiHidden>,
    paused: Res<crate::settings::Paused>,
    layout: Res<HudLayoutRes>,
    mut fields: Query<(&mut Text, &mut TextColor, &HudField)>,
    mut marker: Query<&mut Node, (With<MapTrainMarker>, Without<CompassNeedle>)>,
    mut needle: Query<&mut UiTransform, With<CompassNeedle>>,
    mut fps_root: Query<&mut Visibility, With<FpsRoot>>,
) {
    let speed_kmh = state.speed_kmh();

    // Speed limit: current limit for the position and travel direction, and
    // the next change ahead in that direction. Reads the route speed posts
    // and track speed data.
    let forward = state.reverser != Reverser::Reverse;
    let current_limit = track.speed_limit_for(state.s_front, state.consist_length, forward);
    let next = track.next_limit_for(state.s_front, state.consist_length, forward);
    let excess = speed_kmh - current_limit;

    let speed_text = format!("{speed_kmh:.0} km/h");
    let throttle_on = state.throttle.clamp(0, MAX_THROTTLE);
    let brake_on = state.brake.clamp(0, MAX_BRAKE);
    let throttle_text = format!("{:.0} %", state.throttle_fraction() * 100.0);
    let brake_text = format!("{:.0} %", state.brake_fraction() * 100.0);
    let direction_text = match state.reverser {
        Reverser::Forward => "Forward",
        Reverser::Neutral => "Neutral",
        Reverser::Reverse => "Reverse",
    }
    .to_string();

    // OpenRails shows the in-game clock as HH:MM:SS. It follows the sim's
    // own clock and the F7/F8 time controls, and is saved with the session.
    let hours = settings.time_of_day.rem_euclid(24.0);
    let secs = (hours * 3600.0).floor() as u32 % (24 * 3600);
    let time_text = format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);

    let limit_text = match next {
        Some((distance, limit, _)) if current_limit > 0.0 => format!(
            "{current_limit:.0} km/h  >  {limit:.0} in {:.0} m",
            distance.max(0.0)
        ),
        _ if current_limit > 0.0 => format!("{current_limit:.0} km/h"),
        _ => "--".to_string(),
    };

    let (signal_text, signal_colour) = match (signals.next_index, signals.next_aspect) {
        (Some(_), Some(aspect)) => (
            format!(
                "{}  {:.0} m",
                aspect.label(),
                signals.next_distance_m.max(0.0)
            ),
            aspect.colour(),
        ),
        _ => ("None".to_string(), HUD_DIM),
    };

    let route_text = track.name.clone();
    let next_station_text = match track.next_station(state.s_front) {
        Some(station) => {
            let ahead = (station.at_m - state.s_front).max(0.0);
            format!("{}  ({ahead:.0} m)", station.name)
        }
        None => "--".to_string(),
    };

    let lead_car = state.runtime.cars.first();
    let slip_or_skid = if state.runtime.any_wheel_slip {
        "WHEEL SLIP"
    } else if state.runtime.any_brake_skid {
        "BRAKE SKID"
    } else {
        ""
    };
    let mut warning_text = if excess > 0.5 {
        if excess > 5.0 {
            format!(
                "OVERSPEED  +{excess:.0} km/h ({})",
                if settings.enforce_speed_limit {
                    "light brake assist"
                } else {
                    "warning only"
                }
            )
        } else {
            format!("OVERSPEED  +{excess:.0} km/h")
        }
    } else {
        String::new()
    };
    if !slip_or_skid.is_empty() {
        if warning_text.is_empty() {
            warning_text = slip_or_skid.to_string();
        } else {
            warning_text = format!("{warning_text}  |  {slip_or_skid}");
        }
    }
    let forces_text = if let Some(car) = lead_car {
        let coupler = car.coupler_force_n / 1000.0;
        format!(
            "trac {:.0} kN  brk {:.0} kN  grav {:.0} kN  res {:.0} kN  curve {:.0} kN  cpl {:.0} kN  cyl {:.0}/{:.0} psi  pipe {:.0} psi  {}",
            car.traction_force_n / 1000.0,
            car.brake_force_n / 1000.0,
            car.gravity_force_n / 1000.0,
            car.resistance_force_n / 1000.0,
            car.curve_force_n / 1000.0,
            coupler,
            state.runtime.air.brake_cylinder_psi(0),
            car.physics.max_cylinder_pressure_psi,
            state.runtime.air.brake_pipe_psi(0),
            state.runtime.weather.name(),
        )
    } else {
        "no vehicle".to_string()
    };
    let sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
    let grade = sample.grade_percent;
    let at_front_limit = state.s_front >= track.length - 0.05;
    let at_rear_limit = state.s_front <= state.lower_bound() + 0.05;
    let status_text = if at_front_limit && state.throttle > 0 && state.reverser != Reverser::Reverse {
        format!(
            "END OF LINE  |  {}  |  {}  |  Grade {:+.1}%",
            state.reverser.label(),
            camera_rig.mode.label(),
            grade
        )
    } else if at_rear_limit && state.throttle > 0 && state.reverser != Reverser::Forward {
        format!(
            "START OF LINE  |  {}  |  {}  |  Grade {:+.1}%",
            state.reverser.label(),
            camera_rig.mode.label(),
            grade
        )
    } else {
        format!(
            "{}  |  Grade {:+.1}%  |  {}",
            state.reverser.label(),
            grade,
            camera_rig.mode.label()
        )
    };

    // Electric trains need a route power supply. Use the OpenRails `.trk`
    // Electrified / MaxLineVoltage data; Z overrides the warning.
    let electric_train = state.train.kind == TrainKind::Electric;
    let electric_text = if electric_train && !track.electrified {
        if hud.electric_override {
            "ELECTRIC: NO POWER - OVERRIDE (Z)".to_string()
        } else {
            "ELECTRIC: NO POWER (Z override)".to_string()
        }
    } else {
        String::new()
    };
    let electric_warning = electric_train && !track.electrified && !hud.electric_override;

    let notice_text = if aws.active {
        "AWS: SUNFLOWER - X".to_string()
    } else {
        signals.notice.clone()
    };

    // Mini map and compass read the real track geometry and train heading.
    let loco_sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
    let heading = loco_sample.heading;
    let bearing = (-heading).to_degrees().rem_euclid(360.0);
    let compass_dirs = ["N", "NW", "W", "SW", "S", "SE", "E", "NE"];
    let compass_index = (((bearing + 22.5) / 45.0).floor() as usize) % 8;
    let compass_text = format!(
        "HDG {:03} {}",
        (bearing.round() as u32) % 360,
        compass_dirs[compass_index]
    );
    let (map_x, map_y) = geom.project(loco_sample.position.x, loco_sample.position.z);
    let map_scale = layout.0.map_scale;
    for mut node in &mut marker {
        node.left = px(map_x * map_scale - 3.5 * map_scale);
        node.top = px(map_y * map_scale - 3.5 * map_scale);
    }
    for mut xf in &mut needle {
        xf.rotation = Rot2::radians(-heading);
    }
    for mut vis in &mut fps_root {
        *vis = if hud.show_fps && !hidden.0 && !paused.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }

    let speed_colour = if excess > 5.0 {
        HUD_RED
    } else if excess > 0.5 {
        HUD_AMBER
    } else {
        HUD_TEXT
    };
    let limit_colour = if excess > 5.0 {
        HUD_RED
    } else if excess > 0.5 {
        HUD_AMBER
    } else {
        HUD_TEXT
    };
    let throttle_colour = if throttle_on > 0 {
        HUD_TEXT
    } else {
        HUD_DIM
    };
    let brake_colour = if brake_on > 0 {
        HUD_TEXT
    } else {
        HUD_DIM
    };

    let fps_text = format!("FPS {:.0}", hud.fps.max(0.0));

    for (mut text, mut color, field) in &mut fields {
        match field {
            HudField::Route => {
                text.0 = route_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Next => {
                text.0 = next_station_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Speed => {
                text.0 = speed_text.clone();
                color.0 = speed_colour;
            }
            HudField::Throttle => {
                text.0 = throttle_text.clone();
                color.0 = throttle_colour;
            }
            HudField::Brake => {
                text.0 = brake_text.clone();
                color.0 = brake_colour;
            }
            HudField::Direction => {
                text.0 = direction_text.clone();
                color.0 = HUD_TEXT;
            }
            HudField::Time => {
                text.0 = time_text.clone();
                color.0 = HUD_TEXT;
            }
            HudField::Limit => {
                text.0 = limit_text.clone();
                color.0 = limit_colour;
            }
            HudField::Signal => {
                text.0 = signal_text.clone();
                color.0 = signal_colour;
            }
            HudField::Warning => {
                text.0 = warning_text.clone();
                color.0 = if warning_text.is_empty() {
                    Color::NONE
                } else if excess > 5.0 {
                    HUD_RED
                } else {
                    HUD_AMBER
                };
            }
            HudField::Electric => {
                text.0 = electric_text.clone();
                color.0 = if electric_warning { HUD_RED } else { HUD_AMBER };
            }
            HudField::Notice => {
                text.0 = notice_text.clone();
                color.0 = if notice_text.trim().is_empty() {
                    Color::NONE
                } else if aws.active {
                    HUD_AMBER
                } else {
                    HUD_TEXT
                };
            }
            HudField::Forces => {
                text.0 = forces_text.clone();
                color.0 = if state.runtime.any_wheel_slip || state.runtime.any_brake_skid {
                    HUD_AMBER
                } else {
                    HUD_DIM
                };
            }
            HudField::Status => {
                text.0 = status_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Fps => {
                text.0 = fps_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Compass => {
                text.0 = compass_text.clone();
                color.0 = HUD_DIM;
            }
        }
    }
}

/// Tick the message line timer and hide the text when empty.
pub fn update_message_line(
    time: Res<Time>,
    hidden: Res<UiHidden>,
    paused: Res<crate::settings::Paused>,
    mut message: ResMut<MessageLine>,
    mut lines: Query<(&mut Text, &mut Visibility), With<MessageLineText>>,
) {
    if message.remaining > 0.0 {
        message.remaining -= time.delta_secs();
        if message.remaining <= 0.0 {
            message.clear();
        }
    }
    for (mut text, mut visibility) in &mut lines {
        text.0 = message.text.clone();
        *visibility = if message.text.is_empty() || hidden.0 || paused.0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
    }
}

/// Hide or show the whole driving HUD (F12) for clean screenshots.
pub fn update_hud_visibility(
    hidden: Res<UiHidden>,
    paused: Res<crate::settings::Paused>,
    mut roots: Query<
        &mut Visibility,
        Or<(With<HudRoot>, With<MapRoot>, With<MessageLineRoot>)>,
    >,
) {
    for mut visibility in &mut roots {
        *visibility = if hidden.0 || paused.0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
    }
}

/// F12 toggles the on-screen display in a driving session.
pub fn toggle_ui_hidden(
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<crate::settings::AppState>>,
    mut hidden: ResMut<UiHidden>,
) {
    if *state.get() == crate::settings::AppState::Playing && keys.just_pressed(KeyCode::F12) {
        hidden.0 = !hidden.0;
    }
}
