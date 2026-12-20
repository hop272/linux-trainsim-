//! Main menu, settings screen and pause menu. Mouse and keyboard both work.

use bevy::{
    app::AppExit,
    ecs::system::SystemParam,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::hover::Hovered,
    prelude::*,
    ui::Pressed,
    ui_widgets::{Activate, ActivateOnPress, Button},
};

use crate::{
    camera::CameraRig,
    drive::{self, DriveMode},
    route::{RouteCatalog, TrackPath},
    save::{self, PendingLoad, SaveData, SaveNotice, SaveSlotState, SessionClock},
    settings::{AppState, Paused, Settings, format_time_of_day},
    train::TrainState,
    trains::TrainCatalog,
};

#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScreen {
    #[default]
    Main,
    Settings,
}

#[derive(Resource, Default, Debug)]
pub struct MenuDirty(pub bool);

/// Result text of the last OpenRails folder scan (F5 in Settings).
#[derive(Resource, Default, Debug)]
pub struct OpenRailsScan(pub String);

/// Text-entry state for the OpenRails folder path in Settings.
#[derive(Resource, Default, Debug)]
pub struct FolderEdit {
    pub active: bool,
    pub text: String,
}

#[derive(Component)]
pub struct MenuRoot;

#[derive(Component)]
pub struct PauseRoot;

#[derive(Component)]
pub struct MenuCamera;

#[derive(Debug, Clone, Copy)]
enum MenuAction {
    CycleRoute(i32),
    CycleTrain(i32),
    CycleMode(i32),
    CycleStart(i32),
    ToggleDirection,
    Screen(MenuScreen),
    CycleQuality(i32),
    Volume(f32),
    Sensitivity(f32),
    ToggleEnforce,
    ToggleAws,
    TimeStep(i32),
    CycleWeather(i32),
    EditFolder,
    SaveFolder,
    CancelFolder,
    Start,
    ResumeSaved,
    SaveSession,
    Resume,
    Restart,
    BackToMenu,
    Quit,
}

#[derive(Component)]
pub struct MenuButton {
    action: MenuAction,
    primary: bool,
}

#[derive(Component, Clone, Copy)]
pub enum MenuLabel {
    RouteName,
    RouteDesc,
    TrainName,
    TrainDesc,
    ModeName,
    ModeDesc,
    StartPoint,
    Direction,
    Quality,
    Volume,
    Sensitivity,
    Enforce,
    Aws,
    TimeOfDay,
    Weather,
    OpenRails,
    FolderInput,
    ResumeInfo,
    SaveNoticeLabel,
}

const BG: Color = Color::srgb(0.035, 0.055, 0.085);
const PANEL: Color = Color::srgba(0.055, 0.095, 0.15, 0.96);
const ROW_BG: Color = Color::srgba(0.09, 0.14, 0.22, 0.9);
const BUTTON: Color = Color::srgb(0.11, 0.17, 0.26);
const BUTTON_HOVER: Color = Color::srgb(0.17, 0.26, 0.39);
const BUTTON_PRESSED: Color = Color::srgb(0.24, 0.36, 0.52);
const PRIMARY: Color = Color::srgb(0.74, 0.43, 0.07);
const PRIMARY_HOVER: Color = Color::srgb(0.90, 0.56, 0.12);
const PRIMARY_PRESSED: Color = Color::srgb(0.56, 0.31, 0.04);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.75, 0.84);
const ACCENT: Color = Color::srgb(0.96, 0.72, 0.24);

const CONTROLS_TEXT: &str = "\
DRIVING
W / Up        throttle up
S / Down      throttle down
A / Left      release brake
D / Right     apply brake
R             reverser: Forward, Neutral, Reverse
Space         horn
Esc           pause / resume

CAMERAS
1  Cab         2  Chase       3  Side
4  Overhead    5  Trackside   6  Free
C             cab / chase
B             snap behind train
T             next trackside spot
Right mouse   look in cab / orbit in chase
Wheel         zoom
Q / E         free camera down / up

MENU
Left / Right  pick route
Up / Down     pick train
M             drive mode
[ / ]         Explore start point
V             Explore direction
Enter         start
F9            resume last save
F2            settings
Esc           back / quit

PAUSE
Esc / Enter   resume
F6            save session
Backspace     restart

SPEED LIMITS
Current limit and next limit show bottom left.
Over the limit the speed turns amber, then red.
Overspeed only warns; the light brake assist can
be switched off in Settings (L). It never stops you.

TIME AND WEATHER
F7 / F8   time of day back / forward (30 min)
Y         weather: clear, rain, fog
Pause menu: time and weather buttons

OPENRAILS
Settings: click Edit path, type or paste a route or
ROUTES folder, press Enter (or Apply) to load, F5
reloads. Routes (.trk) and trains (.eng, .wag) load;
.w scenery draws as simple trees, bushes and
buildings (first 50-200 near the line); roads are
only counted.";

// --- Lifecycle --------------------------------------------------------------

pub fn enter_menu(
    mut commands: Commands,
    mut settings: ResMut<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut slot: ResMut<SaveSlotState>,
) {
    slot.refresh();
    settings.sanitize();
    if !routes.routes.is_empty() {
        settings.selected_route %= routes.routes.len();
    }
    if !trains.trains.is_empty() {
        settings.selected_train %= trains.trains.len();
    }
    *screen = MenuScreen::Main;
    dirty.0 = true;
    commands.spawn((MenuCamera, Camera2d));
}

pub fn exit_menu(
    mut commands: Commands,
    roots: Query<Entity, Or<(With<MenuRoot>, With<MenuCamera>)>>,
    mut dirty: ResMut<MenuDirty>,
) {
    for entity in &roots {
        commands.entity(entity).despawn();
    }
    dirty.0 = false;
}

// --- Building the UI --------------------------------------------------------

pub fn refresh_menu(
    mut commands: Commands,
    dirty: Res<MenuDirty>,
    screen: Res<MenuScreen>,
    roots: Query<Entity, With<MenuRoot>>,
) {
    if !dirty.0 {
        return;
    }
    for entity in &roots {
        commands.entity(entity).despawn();
    }
    commands
        .spawn((
            MenuRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                row_gap: px(18),
                ..default()
            },
            BackgroundColor(BG),
        ))
        .with_children(|root| match *screen {
            MenuScreen::Main => build_main(root),
            MenuScreen::Settings => build_settings(root),
        });
}

impl MenuDirty {
    fn changed(&mut self) {
        self.0 = true;
    }
}

fn heading(parent: &mut ChildSpawnerCommands, text: &str, size: f32, color: Color) {
    parent.spawn((
        Text::new(text),
        TextFont::from_font_size(size),
        TextColor(color),
    ));
}

fn plain_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    primary: bool,
) -> Entity {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MenuButton { action, primary },
            Node {
                min_width: px(56),
                padding: UiRect::axes(px(18), px(10)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(10)),
                ..default()
            },
            BackgroundColor(if primary { PRIMARY } else { BUTTON }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(21.0),
                TextColor(TEXT_MAIN),
            ));
        })
        .id()
}

fn build_main(root: &mut ChildSpawnerCommands) {
    heading(root, "LINUX TRAINSIM", 64.0, ACCENT);
    heading(
        root,
        "Pick a route, a train and a drive mode. No timetable is forced; speed limits only warn.",
        22.0,
        TEXT_DIM,
    );

    root.spawn((
        Node {
            width: px(860),
            flex_direction: FlexDirection::Column,
            row_gap: px(12),
            padding: UiRect::all(px(22)),
            border_radius: BorderRadius::all(px(16)),
            ..default()
        },
        BackgroundColor(PANEL),
    ))
    .with_children(|panel| {
        // Route selector.
        panel
            .spawn((
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(12),
                    padding: UiRect::axes(px(12), px(8)),
                    border_radius: BorderRadius::all(px(10)),
                    ..default()
                },
                BackgroundColor(ROW_BG),
            ))
            .with_children(|row| {
                row.spawn((
                    Text::new("ROUTE"),
                    TextFont::from_font_size(24.0),
                    TextColor(ACCENT),
                    Node {
                        width: px(120),
                        ..default()
                    },
                ));
                plain_button(row, "<", MenuAction::CycleRoute(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(24.0),
                    TextColor(TEXT_MAIN),
                    MenuLabel::RouteName,
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                plain_button(row, ">", MenuAction::CycleRoute(1), false);
            });
        panel.spawn((
            Text::new(""),
            TextFont::from_font_size(17.0),
            TextColor(TEXT_DIM),
            MenuLabel::RouteDesc,
        ));

        // Train selector.
        panel
            .spawn((
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(12),
                    padding: UiRect::axes(px(12), px(8)),
                    border_radius: BorderRadius::all(px(10)),
                    margin: UiRect {
                        top: px(8),
                        ..default()
                    },
                    ..default()
                },
                BackgroundColor(ROW_BG),
            ))
            .with_children(|row| {
                row.spawn((
                    Text::new("TRAIN"),
                    TextFont::from_font_size(24.0),
                    TextColor(ACCENT),
                    Node {
                        width: px(120),
                        ..default()
                    },
                ));
                plain_button(row, "<", MenuAction::CycleTrain(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(24.0),
                    TextColor(TEXT_MAIN),
                    MenuLabel::TrainName,
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                plain_button(row, ">", MenuAction::CycleTrain(1), false);
            });
        panel.spawn((
            Text::new(""),
            TextFont::from_font_size(17.0),
            TextColor(TEXT_DIM),
            MenuLabel::TrainDesc,
        ));

        // Drive mode selector.
        panel
            .spawn((
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(12),
                    padding: UiRect::axes(px(12), px(8)),
                    border_radius: BorderRadius::all(px(10)),
                    margin: UiRect {
                        top: px(8),
                        ..default()
                    },
                    ..default()
                },
                BackgroundColor(ROW_BG),
            ))
            .with_children(|row| {
                row.spawn((
                    Text::new("MODE"),
                    TextFont::from_font_size(24.0),
                    TextColor(ACCENT),
                    Node {
                        width: px(120),
                        ..default()
                    },
                ));
                plain_button(row, "<", MenuAction::CycleMode(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(24.0),
                    TextColor(TEXT_MAIN),
                    MenuLabel::ModeName,
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                plain_button(row, ">", MenuAction::CycleMode(1), false);
            });
        panel.spawn((
            Text::new(""),
            TextFont::from_font_size(17.0),
            TextColor(TEXT_DIM),
            MenuLabel::ModeDesc,
        ));

        // Explore Route start point and direction.
        panel
            .spawn((
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    padding: UiRect::axes(px(12), px(8)),
                    border_radius: BorderRadius::all(px(10)),
                    margin: UiRect {
                        top: px(8),
                        ..default()
                    },
                    ..default()
                },
                BackgroundColor(ROW_BG),
            ))
            .with_children(|row| {
                row.spawn((
                    Text::new("START"),
                    TextFont::from_font_size(22.0),
                    TextColor(ACCENT),
                    Node {
                        width: px(120),
                        ..default()
                    },
                ));
                plain_button(row, "<", MenuAction::CycleStart(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(22.0),
                    TextColor(TEXT_MAIN),
                    MenuLabel::StartPoint,
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                plain_button(row, ">", MenuAction::CycleStart(1), false);
                row.spawn((
                    Text::new("DIRECTION"),
                    TextFont::from_font_size(22.0),
                    TextColor(ACCENT),
                ));
                row.spawn((
                    Button,
                    ActivateOnPress,
                    MenuButton {
                        action: MenuAction::ToggleDirection,
                        primary: false,
                    },
                    Node {
                        padding: UiRect::axes(px(14), px(8)),
                        justify_content: JustifyContent::Center,
                        border_radius: BorderRadius::all(px(10)),
                        ..default()
                    },
                    BackgroundColor(BUTTON),
                ))
                .with_children(|b| {
                    b.spawn((
                        Text::new("Forward"),
                        TextFont::from_font_size(22.0),
                        TextColor(TEXT_MAIN),
                        MenuLabel::Direction,
                    ));
                });
            });

        // Main actions.
        panel
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                column_gap: px(16),
                margin: UiRect {
                    top: px(14),
                    ..default()
                },
                ..default()
            })
            .with_children(|row| {
                plain_button(row, "START DRIVING", MenuAction::Start, true);
                plain_button(row, "RESUME", MenuAction::ResumeSaved, false);
                plain_button(
                    row,
                    "Settings",
                    MenuAction::Screen(MenuScreen::Settings),
                    false,
                );
                plain_button(row, "Quit", MenuAction::Quit, false);
            });
        panel.spawn((
            Text::new(""),
            TextFont::from_font_size(16.0),
            TextColor(TEXT_DIM),
            MenuLabel::ResumeInfo,
        ));
    });

    heading(
        root,
        "Mouse: click.  Keys: Left/Right route, Up/Down train, M mode, [ / ] start, V direction, Enter start, F9 resume, F2 settings, Esc quit.",
        17.0,
        TEXT_DIM,
    );
}

fn setting_row(
    parent: &mut ChildSpawnerCommands,
    caption: &str,
    label: MenuLabel,
    minus: MenuAction,
    plus: MenuAction,
) {
    parent
        .spawn((
            Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(10),
                padding: UiRect::axes(px(8), px(6)),
                border_radius: BorderRadius::all(px(8)),
                ..default()
            },
            BackgroundColor(ROW_BG),
        ))
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                TextFont::from_font_size(22.0),
                TextColor(TEXT_MAIN),
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            plain_button(row, "-", minus, false);
            row.spawn((
                Text::new(""),
                TextFont::from_font_size(22.0),
                TextColor(ACCENT),
                label,
                Node {
                    min_width: px(110),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
            ));
            plain_button(row, "+", plus, false);
        });
}

fn build_settings(root: &mut ChildSpawnerCommands) {
    heading(root, "SETTINGS", 54.0, ACCENT);

    root.spawn((
        Node {
            width: px(1120),
            flex_direction: FlexDirection::Row,
            column_gap: px(24),
            padding: UiRect::all(px(22)),
            border_radius: BorderRadius::all(px(16)),
            ..default()
        },
        BackgroundColor(PANEL),
    ))
    .with_children(|panel| {
        // Left: options.
        panel
            .spawn(Node {
                width: px(470),
                flex_direction: FlexDirection::Column,
                row_gap: px(12),
                ..default()
            })
            .with_children(|left| {
                setting_row(
                    left,
                    "Graphics quality",
                    MenuLabel::Quality,
                    MenuAction::CycleQuality(-1),
                    MenuAction::CycleQuality(1),
                );
                setting_row(
                    left,
                    "Sound volume",
                    MenuLabel::Volume,
                    MenuAction::Volume(-0.1),
                    MenuAction::Volume(0.1),
                );
                setting_row(
                    left,
                    "Mouse sensitivity",
                    MenuLabel::Sensitivity,
                    MenuAction::Sensitivity(-0.1),
                    MenuAction::Sensitivity(0.1),
                );
                setting_row(
                    left,
                    "Speed limit assist",
                    MenuLabel::Enforce,
                    MenuAction::ToggleEnforce,
                    MenuAction::ToggleEnforce,
                );
                setting_row(
                    left,
                    "AWS signal warning",
                    MenuLabel::Aws,
                    MenuAction::ToggleAws,
                    MenuAction::ToggleAws,
                );
                setting_row(
                    left,
                    "Time of day",
                    MenuLabel::TimeOfDay,
                    MenuAction::TimeStep(-1),
                    MenuAction::TimeStep(1),
                );
                setting_row(
                    left,
                    "Weather",
                    MenuLabel::Weather,
                    MenuAction::CycleWeather(-1),
                    MenuAction::CycleWeather(1),
                );
                // OpenRails folder: manual text entry, no folder browser.
                left.spawn((
                    Node {
                        width: percent(100),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(6),
                        padding: UiRect::axes(px(8), px(6)),
                        border_radius: BorderRadius::all(px(8)),
                        ..default()
                    },
                    BackgroundColor(ROW_BG),
                ))
                .with_children(|row| {
                    row.spawn(Node {
                        width: percent(100),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: px(8),
                        ..default()
                    })
                    .with_children(|line| {
                        line.spawn((
                            Text::new("OpenRails folder"),
                            TextFont::from_font_size(22.0),
                            TextColor(TEXT_MAIN),
                            Node {
                                flex_grow: 1.0,
                                ..default()
                            },
                        ));
                        plain_button(line, "Edit path", MenuAction::EditFolder, false);
                        plain_button(line, "Apply", MenuAction::SaveFolder, false);
                    });
                    row.spawn((
                        Text::new(""),
                        TextFont::from_font_size(17.0),
                        TextColor(ACCENT),
                        MenuLabel::FolderInput,
                    ));
                });
                left.spawn((
                    Text::new("Click Edit path, type or paste the folder path, then Enter to save and load it, or Esc to cancel. F5 loads it again."),
                    TextFont::from_font_size(15.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new(
                        "Low quality is for laptops with integrated graphics: fewer trees, no shadows and smaller textures. High quality adds more trees, smoke and sharper shadows.",
                    ),
                    TextFont::from_font_size(16.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new("Speed limit assist On: after 3 s more than 5 km/h over the limit, a light brake (notch 2 at most) slows the train back to the limit. It never stops the train. Off: overspeed only shows a warning."),
                    TextFont::from_font_size(15.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new("AWS signal warning On: passing a Caution or Danger signal sounds a horn and shows the sunflower lamp on the HUD. Press X while driving to cancel it. Off by default: signals only show."),
                    TextFont::from_font_size(15.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new("Keys: G quality, - / = volume, , / . sensitivity, L limit assist, K AWS warning, F7 / F8 time of day, Y weather, F5 load OpenRails folder, Esc back."),
                    TextFont::from_font_size(16.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new("OpenRails folder: not set"),
                    TextFont::from_font_size(16.0),
                    TextColor(ACCENT),
                    MenuLabel::OpenRails,
                ));
                plain_button(left, "Back", MenuAction::Screen(MenuScreen::Main), true);
            });

        // Right: controls list.
        panel
            .spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                ..default()
            })
            .with_children(|right| {
                heading(right, "CONTROLS", 24.0, ACCENT);
                right.spawn((
                    Text::new(CONTROLS_TEXT),
                    TextFont::from_font_size(15.0),
                    TextColor(TEXT_MAIN),
                ));
            });
    });
}

// --- Labels -----------------------------------------------------------------

pub fn update_menu_labels(
    settings: Res<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    scan: Res<OpenRailsScan>,
    slot: Res<SaveSlotState>,
    notice: Res<SaveNotice>,
    edit: Res<FolderEdit>,
    mut labels: Query<(&mut Text, &MenuLabel)>,
) {
    for (mut text, label) in &mut labels {
        match label {
            MenuLabel::RouteName => {
                if let Some(route) = routes.routes.get(settings.selected_route) {
                    text.0 = route.name.clone();
                }
            }
            MenuLabel::RouteDesc => {
                if let Some(route) = routes.routes.get(settings.selected_route) {
                    text.0 = route.description.clone();
                }
            }
            MenuLabel::TrainName => {
                if let Some(train) = trains.trains.get(settings.selected_train) {
                    text.0 = train.name.clone();
                }
            }
            MenuLabel::TrainDesc => {
                if let Some(train) = trains.trains.get(settings.selected_train) {
                    text.0 = train.description.clone();
                }
            }
            MenuLabel::ModeName => text.0 = settings.drive_mode.label().to_string(),
            MenuLabel::ModeDesc => {
                text.0 = match settings.drive_mode {
                    DriveMode::Explore => {
                        "Free drive on any route: pick a start point and direction. No timetable, no speed limit enforcement unless you turn it on.".to_string()
                    }
                    DriveMode::Timetable => {
                        "Timetable mode is a stub for now: no timetable is loaded and nothing forces a schedule. Start point and direction are ignored.".to_string()
                    }
                };
            }
            MenuLabel::StartPoint => {
                let pct = settings.explore_start * 100.0;
                text.0 = format!(
                    "{} ({:.0}%)",
                    drive::start_label(settings.explore_start),
                    pct
                );
            }
            MenuLabel::Direction => {
                text.0 = if settings.explore_reverse {
                    "Reverse".to_string()
                } else {
                    "Forward".to_string()
                };
            }
            MenuLabel::Quality => text.0 = settings.quality.label().to_string(),
            MenuLabel::Volume => {
                text.0 = format!("{:.0}%", settings.master_volume * 100.0);
            }
            MenuLabel::Sensitivity => text.0 = format!("{:.2}x", settings.mouse_sensitivity),
            MenuLabel::Enforce => {
                text.0 = if settings.enforce_speed_limit {
                    "On".to_string()
                } else {
                    "Off (warn)".to_string()
                };
            }
            MenuLabel::Aws => {
                text.0 = if settings.aws_enabled {
                    "On".to_string()
                } else {
                    "Off".to_string()
                };
            }
            MenuLabel::TimeOfDay => {
                text.0 = format_time_of_day(settings.time_of_day);
            }
            MenuLabel::Weather => text.0 = settings.weather.label().to_string(),
            MenuLabel::OpenRails => {
                let folder = settings.openrails_folder.trim();
                let mut line = if folder.is_empty() {
                    "OpenRails folder: not set (use Edit path above)".to_string()
                } else {
                    format!(
                        "OpenRails folder: {folder}  ({} routes, {} trains loaded)",
                        routes
                            .routes
                            .iter()
                            .filter(|r| matches!(r.source, crate::route::RouteSource::OpenRails(_)))
                            .count(),
                        trains
                            .trains
                            .iter()
                            .filter(|t| t.name.contains("(OpenRails)"))
                            .count()
                    )
                };
                if !scan.0.is_empty() {
                    line.push_str("  |  ");
                    line.push_str(&scan.0);
                }
                text.0 = line;
            }
            MenuLabel::FolderInput => {
                let folder = settings.openrails_folder.trim();
                text.0 = if edit.active {
                    format!("{}_", edit.text)
                } else if folder.is_empty() {
                    "(not set) - click Edit path and type a folder path".to_string()
                } else {
                    folder.to_string()
                };
            }
            MenuLabel::ResumeInfo => {
                text.0 = match (&slot.summary, &slot.error) {
                    (Some(summary), _) => format!("Resume last save: {summary}"),
                    (None, Some(error)) => format!("Save slot: {error}"),
                    _ => "No saved session yet.".to_string(),
                };
            }
            MenuLabel::SaveNoticeLabel => {
                text.0 = if notice.0.is_empty() {
                    "No save made this session yet.".to_string()
                } else {
                    notice.0.clone()
                };
            }
        }
    }
}

// --- Actions ----------------------------------------------------------------

fn cycle_route(settings: &mut Settings, routes: &RouteCatalog, step: i32) {
    if routes.routes.is_empty() {
        return;
    }
    let count = routes.routes.len() as i32;
    settings.selected_route = (settings.selected_route as i32 + step).rem_euclid(count) as usize;
}

fn cycle_train(settings: &mut Settings, trains: &TrainCatalog, step: i32) {
    if trains.trains.is_empty() {
        return;
    }
    let count = trains.trains.len() as i32;
    settings.selected_train = (settings.selected_train as i32 + step).rem_euclid(count) as usize;
}

/// Session resources needed by the resume and save actions. Bundled so the
/// menu systems stay under Bevy's parameter limit.
#[derive(SystemParam)]
pub struct SessionRefs<'w> {
    pending: ResMut<'w, PendingLoad>,
    slot: ResMut<'w, SaveSlotState>,
    notice: ResMut<'w, SaveNotice>,
    track: Res<'w, TrackPath>,
    state: Res<'w, TrainState>,
    rig: Res<'w, CameraRig>,
    clock: Res<'w, SessionClock>,
}

/// Everything a menu action may read or change.
struct ActionCtx<'a> {
    settings: &'a mut Settings,
    routes: &'a mut RouteCatalog,
    trains: &'a mut TrainCatalog,
    edit: &'a mut FolderEdit,
    scan: &'a mut OpenRailsScan,
    screen: &'a mut MenuScreen,
    dirty: &'a mut MenuDirty,
    paused: &'a mut Paused,
    next: &'a mut NextState<AppState>,
    pending: &'a mut PendingLoad,
    slot: &'a mut SaveSlotState,
    notice: &'a mut SaveNotice,
    track: &'a TrackPath,
    state: &'a TrainState,
    rig: &'a CameraRig,
    clock: &'a SessionClock,
    quit: bool,
}

/// Label text is shown on the main menu, in Settings and in the pause menu.
pub fn labels_visible(state: Res<State<AppState>>) -> bool {
    matches!(state.get(), AppState::Menu | AppState::Playing)
}

/// Save the running session to the save file and report the result.
fn save_session(
    settings: &Settings,
    track: &TrackPath,
    state: &TrainState,
    rig: &CameraRig,
    clock: &SessionClock,
    notice: &mut SaveNotice,
    slot: &mut SaveSlotState,
) {
    let data = SaveData::capture(settings, track, state, rig, clock.elapsed_s);
    match save::write_save(&data) {
        Ok(()) => {
            notice.0 = format!("Session saved: {}", data.summary());
            info!("Session saved to {}", save::save_path().display());
            slot.refresh();
        }
        Err(error) => {
            notice.0 = format!("Save failed: {error}");
            warn!("Save failed: {error}");
        }
    }
}

fn rescan_folder(
    settings: &Settings,
    routes: &mut RouteCatalog,
    trains: &mut TrainCatalog,
    scan: &mut OpenRailsScan,
) {
    let folder = settings.openrails_folder.trim().to_string();
    if folder.is_empty() {
        scan.0 = "No OpenRails folder set: click Edit path and type one".to_string();
        return;
    }
    let path = std::path::Path::new(&folder);
    if !path.exists() {
        scan.0 = format!("Folder not found: {folder}");
        return;
    }
    let added_routes = crate::openrails::add_openrails(routes, path);
    let extra = crate::openrails::load_trains(path);
    let added_trains = extra.len();
    trains.trains.extend(extra);
    scan.0 = format!("Loaded {added_routes} route(s) and {added_trains} train(s)");
    info!("OpenRails rescan: {}", scan.0);
}

fn apply_action(action: MenuAction, ctx: &mut ActionCtx) {
    let settings = &mut *ctx.settings;
    let routes = &mut *ctx.routes;
    let trains = &mut *ctx.trains;
    let edit = &mut *ctx.edit;
    let scan = &mut *ctx.scan;
    let screen = &mut *ctx.screen;
    let dirty = &mut *ctx.dirty;
    let paused = &mut *ctx.paused;
    let next = &mut *ctx.next;
    match action {
        MenuAction::CycleRoute(step) => cycle_route(settings, routes, step),
        MenuAction::CycleTrain(step) => cycle_train(settings, trains, step),
        MenuAction::CycleMode(step) => {
            settings.drive_mode = settings.drive_mode.next(step);
        }
        MenuAction::CycleStart(step) => drive::cycle_start(settings, step),
        MenuAction::ToggleDirection => settings.explore_reverse = !settings.explore_reverse,
        MenuAction::Screen(target) => {
            *screen = target;
            dirty.changed();
        }
        MenuAction::CycleQuality(step) => settings.quality = settings.quality.next(step),
        MenuAction::Volume(delta) => {
            settings.master_volume = (settings.master_volume + delta).clamp(0.0, 1.0);
        }
        MenuAction::Sensitivity(delta) => {
            settings.mouse_sensitivity = (settings.mouse_sensitivity + delta).clamp(0.2, 4.0);
        }
        MenuAction::ToggleEnforce => {
            settings.enforce_speed_limit = !settings.enforce_speed_limit;
        }
        MenuAction::ToggleAws => {
            settings.aws_enabled = !settings.aws_enabled;
        }
        MenuAction::TimeStep(step) => {
            settings.time_of_day = (settings.time_of_day
                + step as f32 * crate::environment::TIME_STEP_HOURS)
                .rem_euclid(24.0);
        }
        MenuAction::CycleWeather(step) => {
            settings.weather = settings.weather.next(step);
        }
        MenuAction::EditFolder => {
            edit.active = true;
            edit.text = settings.openrails_folder.clone();
        }
        MenuAction::SaveFolder => {
            settings.openrails_folder = edit.text.trim().to_string();
            edit.active = false;
            rescan_folder(settings, routes, trains, scan);
        }
        MenuAction::CancelFolder => {
            edit.active = false;
        }
        MenuAction::Start => next.set(AppState::Playing),
        MenuAction::ResumeSaved => match save::read_save() {
            Ok(data) => {
                if let Some(index) = routes.routes.iter().position(|r| r.name == data.route_name) {
                    settings.selected_route = index;
                }
                if let Some(index) = trains.trains.iter().position(|t| t.name == data.train_name) {
                    settings.selected_train = index;
                }
                settings.drive_mode = DriveMode::from_key(&data.drive_mode);
                info!("Resuming saved session: {}", data.summary());
                ctx.pending.0 = Some(data);
                next.set(AppState::Playing);
            }
            Err(error) => {
                warn!("Resume refused: {error}");
                ctx.slot.summary = None;
                ctx.slot.error = Some(error);
            }
        },
        MenuAction::SaveSession => {
            save_session(
                settings, ctx.track, ctx.state, ctx.rig, ctx.clock, ctx.notice, ctx.slot,
            );
        }
        MenuAction::Resume => paused.0 = false,
        MenuAction::Restart => {
            paused.0 = false;
            next.set(AppState::Restarting);
        }
        MenuAction::BackToMenu => {
            paused.0 = false;
            next.set(AppState::Menu);
        }
        MenuAction::Quit => {
            ctx.quit = true;
        }
    }
}

/// Change button colours to show hover and press.
pub fn update_button_colors(
    mut buttons: Query<(
        &MenuButton,
        &mut BackgroundColor,
        Option<&Hovered>,
        Option<&Pressed>,
    )>,
) {
    for (button, mut color, hovered, pressed) in &mut buttons {
        let held = pressed.is_some();
        let hover = hovered.is_some_and(|h| h.0) || held;
        let base = match (button.primary, hover, held) {
            (true, _, true) => PRIMARY_PRESSED,
            (true, true, false) => PRIMARY_HOVER,
            (true, false, false) => PRIMARY,
            (false, _, true) => BUTTON_PRESSED,
            (false, true, false) => BUTTON_HOVER,
            (false, false, false) => BUTTON,
        };
        if color.0 != base {
            color.0 = base;
        }
    }
}

/// Runs when a menu button is clicked (or activated with Enter/Space).
pub fn on_menu_activate(
    activate: On<Activate>,
    buttons: Query<&MenuButton>,
    mut settings: ResMut<Settings>,
    mut routes: ResMut<RouteCatalog>,
    mut trains: ResMut<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    mut exit: MessageWriter<AppExit>,
    mut session: SessionRefs,
    mut edit: ResMut<FolderEdit>,
    mut scan: ResMut<OpenRailsScan>,
) {
    let Ok(button) = buttons.get(activate.entity) else {
        return;
    };
    let session = &mut session;
    let mut ctx = ActionCtx {
        settings: &mut settings,
        routes: &mut routes,
        trains: &mut trains,
        edit: &mut edit,
        scan: &mut scan,
        screen: &mut screen,
        dirty: &mut dirty,
        paused: &mut paused,
        next: &mut next,
        pending: &mut session.pending,
        slot: &mut session.slot,
        notice: &mut session.notice,
        track: &session.track,
        state: &session.state,
        rig: &session.rig,
        clock: &session.clock,
        quit: false,
    };
    apply_action(button.action, &mut ctx);
    if ctx.quit {
        exit.write(AppExit::Success);
    }
    settings.sanitize();
    settings.save();
}

pub fn menu_keyboard(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<Settings>,
    mut routes: ResMut<RouteCatalog>,
    mut trains: ResMut<TrainCatalog>,
    mut scan: ResMut<OpenRailsScan>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    mut exit: MessageWriter<AppExit>,
    mut session: SessionRefs,
    mut edit: ResMut<FolderEdit>,
    mut key_events: MessageReader<KeyboardInput>,
) {
    // Typing a folder path takes all keys while the field is active.
    if *screen == MenuScreen::Settings && edit.active {
        let mut confirm = false;
        let mut cancel = false;
        for event in key_events.read() {
            if event.state != ButtonState::Pressed {
                continue;
            }
            match event.key_code {
                KeyCode::Enter | KeyCode::NumpadEnter => confirm = true,
                KeyCode::Escape => cancel = true,
                KeyCode::Backspace => {
                    edit.text.pop();
                }
                KeyCode::Space => edit.text.push(' '),
                _ => {
                    if let Key::Character(chars) = &event.logical_key {
                        for ch in chars.chars() {
                            if !ch.is_control() && edit.text.len() < 400 {
                                edit.text.push(ch);
                            }
                        }
                    }
                }
            }
        }
        if confirm {
            settings.openrails_folder = edit.text.trim().to_string();
            edit.active = false;
            rescan_folder(&settings, &mut routes, &mut trains, &mut scan);
            settings.save();
        } else if cancel {
            edit.active = false;
        }
        return;
    }
    // Keep the key reader current when the field is not active.
    for _ in key_events.read() {}
    let session = &mut session;
    macro_rules! act {
        ($action:expr) => {{
            let mut ctx = ActionCtx {
                settings: &mut settings,
                routes: &mut routes,
                trains: &mut trains,
                edit: &mut edit,
                scan: &mut scan,
                screen: &mut screen,
                dirty: &mut dirty,
                paused: &mut paused,
                next: &mut next,
                pending: &mut session.pending,
                slot: &mut session.slot,
                notice: &mut session.notice,
                track: &session.track,
                state: &session.state,
                rig: &session.rig,
                clock: &session.clock,
                quit: false,
            };
            apply_action($action, &mut ctx);
            if ctx.quit {
                exit.write(AppExit::Success);
            }
        }};
    }
    let mut changed = false;
    match *screen {
        MenuScreen::Main => {
            if keys.just_pressed(KeyCode::ArrowLeft) {
                cycle_route(&mut settings, &routes, -1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowRight) {
                cycle_route(&mut settings, &routes, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowUp) {
                cycle_train(&mut settings, &trains, -1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowDown) {
                cycle_train(&mut settings, &trains, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyM) {
                settings.drive_mode = settings.drive_mode.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::BracketLeft) {
                drive::cycle_start(&mut settings, -1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::BracketRight) {
                drive::cycle_start(&mut settings, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyV) {
                settings.explore_reverse = !settings.explore_reverse;
                changed = true;
            }
            if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                act!(MenuAction::Start);
            }
            if keys.just_pressed(KeyCode::F9) {
                act!(MenuAction::ResumeSaved);
            }
            if keys.just_pressed(KeyCode::F2) || keys.just_pressed(KeyCode::Tab) {
                act!(MenuAction::Screen(MenuScreen::Settings));
            }
            if keys.just_pressed(KeyCode::Escape) {
                exit.write(AppExit::Success);
            }
        }
        MenuScreen::Settings => {
            if keys.just_pressed(KeyCode::Escape) || keys.just_pressed(KeyCode::Backspace) {
                act!(MenuAction::Screen(MenuScreen::Main));
            }
            if keys.just_pressed(KeyCode::KeyG) {
                settings.quality = settings.quality.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Minus) {
                settings.master_volume = (settings.master_volume - 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Equal) {
                settings.master_volume = (settings.master_volume + 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Comma) {
                settings.mouse_sensitivity = (settings.mouse_sensitivity - 0.1).clamp(0.2, 4.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Period) {
                settings.mouse_sensitivity = (settings.mouse_sensitivity + 0.1).clamp(0.2, 4.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyL) {
                settings.enforce_speed_limit = !settings.enforce_speed_limit;
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyK) {
                settings.aws_enabled = !settings.aws_enabled;
                changed = true;
            }
            if keys.just_pressed(KeyCode::F7) {
                settings.time_of_day = (settings.time_of_day - 0.5).rem_euclid(24.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::F8) {
                settings.time_of_day = (settings.time_of_day + 0.5).rem_euclid(24.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyY) {
                settings.weather = settings.weather.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::F5) {
                rescan_folder(&settings, &mut routes, &mut trains, &mut scan);
                changed = true;
            }
        }
    }
    if changed {
        settings.sanitize();
        settings.save();
    }
}

// --- Pause menu -------------------------------------------------------------

pub fn toggle_pause(keys: Res<ButtonInput<KeyCode>>, mut paused: ResMut<Paused>) {
    if keys.just_pressed(KeyCode::Escape) {
        paused.0 = !paused.0;
    }
}

pub fn pause_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    settings: Res<Settings>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    rig: Res<CameraRig>,
    clock: Res<SessionClock>,
    mut notice: ResMut<SaveNotice>,
    mut slot: ResMut<SaveSlotState>,
) {
    if !paused.0 {
        return;
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        paused.0 = false;
    }
    if keys.just_pressed(KeyCode::Backspace) {
        paused.0 = false;
        next.set(AppState::Restarting);
    }
    if keys.just_pressed(KeyCode::F6) {
        save_session(
            &settings,
            &track,
            &state,
            &rig,
            &clock,
            &mut notice,
            &mut slot,
        );
    }
}

pub fn sync_pause_ui(
    mut commands: Commands,
    paused: Res<Paused>,
    roots: Query<Entity, With<PauseRoot>>,
) {
    if paused.0 && roots.is_empty() {
        commands
            .spawn((
                PauseRoot,
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0),
                    top: px(0),
                    width: percent(100),
                    height: percent(100),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.01, 0.02, 0.04, 0.62)),
            ))
            .with_children(|overlay| {
                overlay
                    .spawn((
                        Node {
                            width: px(460),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Stretch,
                            row_gap: px(12),
                            padding: UiRect::all(px(26)),
                            border_radius: BorderRadius::all(px(16)),
                            ..default()
                        },
                        BackgroundColor(PANEL),
                    ))
                    .with_children(|panel| {
                        panel.spawn((
                            Text::new("PAUSED"),
                            TextFont::from_font_size(40.0),
                            TextColor(ACCENT),
                            Node {
                                margin: UiRect::bottom(px(4)),
                                ..default()
                            },
                        ));
                        plain_button(panel, "Resume", MenuAction::Resume, true);
                        plain_button(panel, "Save session", MenuAction::SaveSession, false);
                        panel
                            .spawn(Node {
                                flex_direction: FlexDirection::Row,
                                column_gap: px(8),
                                ..default()
                            })
                            .with_children(|row| {
                                plain_button(row, "Time -", MenuAction::TimeStep(-1), false);
                                plain_button(row, "Time +", MenuAction::TimeStep(1), false);
                                plain_button(row, "Weather", MenuAction::CycleWeather(1), false);
                            });
                        panel.spawn((
                            Text::new(""),
                            TextFont::from_font_size(17.0),
                            TextColor(TEXT_DIM),
                            MenuLabel::TimeOfDay,
                        ));
                        panel.spawn((
                            Text::new(""),
                            TextFont::from_font_size(17.0),
                            TextColor(TEXT_DIM),
                            MenuLabel::Weather,
                        ));
                        plain_button(panel, "Restart", MenuAction::Restart, false);
                        plain_button(panel, "Main menu", MenuAction::BackToMenu, false);
                        plain_button(panel, "Quit", MenuAction::Quit, false);
                        panel.spawn((
                            Text::new(""),
                            TextFont::from_font_size(15.0),
                            TextColor(ACCENT),
                            MenuLabel::SaveNoticeLabel,
                        ));
                        panel.spawn((
                            Text::new(
                                "Esc or Enter: resume.  F6: save session.  Backspace: restart.",
                            ),
                            TextFont::from_font_size(15.0),
                            TextColor(TEXT_DIM),
                        ));
                    });
            });
    } else if !paused.0 {
        for entity in &roots {
            commands.entity(entity).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_cycles_stay_in_range() {
        let routes = RouteCatalog::builtin();
        let trains = TrainCatalog::builtin();
        let mut settings = Settings::default();
        cycle_route(&mut settings, &routes, -1);
        assert_eq!(settings.selected_route, routes.routes.len() - 1);
        cycle_route(&mut settings, &routes, 1);
        assert_eq!(settings.selected_route, 0);
        cycle_train(&mut settings, &trains, 1);
        assert_eq!(settings.selected_train, 1 % trains.trains.len());
    }
}
