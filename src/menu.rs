//! Main menu, settings screen and pause menu. Mouse and keyboard both work.

use bevy::{
    app::AppExit,
    picking::hover::Hovered,
    prelude::*,
    ui::Pressed,
    ui_widgets::{Activate, ActivateOnPress, Button},
};

use crate::{
    route::RouteCatalog,
    settings::{AppState, Paused, Settings},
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
    Screen(MenuScreen),
    CycleQuality(i32),
    Volume(f32),
    Sensitivity(f32),
    Start,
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
    Quality,
    Volume,
    Sensitivity,
    OpenRails,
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
Enter         start
F2            settings
Esc           back / quit

OPENRAILS
Put a route or ROUTES folder path in the openrails_folder
setting of settings.ron, then press F5 in Settings to
load its routes (.trk) and trains (.eng, .wag).";

// --- Lifecycle --------------------------------------------------------------

pub fn enter_menu(
    mut commands: Commands,
    mut settings: ResMut<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
) {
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
        "Pick a route and a train. There is no timetable and no speed limit.",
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
                plain_button(
                    row,
                    "Settings",
                    MenuAction::Screen(MenuScreen::Settings),
                    false,
                );
                plain_button(row, "Quit", MenuAction::Quit, false);
            });
    });

    heading(
        root,
        "Mouse: click.  Keyboard: Left/Right route, Up/Down train, Enter start, F2 settings, Esc quit.",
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
                left.spawn((
                    Text::new(
                        "Low quality is for laptops with integrated graphics: fewer trees, no shadows and smaller textures. High quality adds more trees, smoke and sharper shadows.",
                    ),
                    TextFont::from_font_size(16.0),
                    TextColor(TEXT_DIM),
                ));
                left.spawn((
                    Text::new("Keys: G quality, - / = volume, , / . sensitivity, F5 load OpenRails folder, Esc back."),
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
            MenuLabel::Quality => text.0 = settings.quality.label().to_string(),
            MenuLabel::Volume => {
                text.0 = format!("{:.0}%", settings.master_volume * 100.0);
            }
            MenuLabel::Sensitivity => text.0 = format!("{:.2}x", settings.mouse_sensitivity),
            MenuLabel::OpenRails => {
                let folder = settings.openrails_folder.trim();
                let mut line = if folder.is_empty() {
                    "OpenRails folder: not set (edit openrails_folder in settings.ron)".to_string()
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

fn apply_action(
    action: MenuAction,
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
    screen: &mut MenuScreen,
    dirty: &mut MenuDirty,
    paused: &mut Paused,
    next: &mut NextState<AppState>,
    exit: &mut MessageWriter<AppExit>,
) {
    match action {
        MenuAction::CycleRoute(step) => cycle_route(settings, routes, step),
        MenuAction::CycleTrain(step) => cycle_train(settings, trains, step),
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
        MenuAction::Start => next.set(AppState::Playing),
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
            exit.write(AppExit::Success);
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
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(button) = buttons.get(activate.entity) else {
        return;
    };
    apply_action(
        button.action,
        &mut settings,
        &routes,
        &trains,
        &mut screen,
        &mut dirty,
        &mut paused,
        &mut next,
        &mut exit,
    );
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
) {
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
            if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                apply_action(
                    MenuAction::Start,
                    &mut settings,
                    &routes,
                    &trains,
                    &mut screen,
                    &mut dirty,
                    &mut paused,
                    &mut next,
                    &mut exit,
                );
            }
            if keys.just_pressed(KeyCode::F2) || keys.just_pressed(KeyCode::Tab) {
                apply_action(
                    MenuAction::Screen(MenuScreen::Settings),
                    &mut settings,
                    &routes,
                    &trains,
                    &mut screen,
                    &mut dirty,
                    &mut paused,
                    &mut next,
                    &mut exit,
                );
            }
            if keys.just_pressed(KeyCode::Escape) {
                exit.write(AppExit::Success);
            }
        }
        MenuScreen::Settings => {
            if keys.just_pressed(KeyCode::Escape) || keys.just_pressed(KeyCode::Backspace) {
                apply_action(
                    MenuAction::Screen(MenuScreen::Main),
                    &mut settings,
                    &routes,
                    &trains,
                    &mut screen,
                    &mut dirty,
                    &mut paused,
                    &mut next,
                    &mut exit,
                );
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
            if keys.just_pressed(KeyCode::F5) {
                let folder = settings.openrails_folder.trim().to_string();
                if folder.is_empty() {
                    scan.0 = "No OpenRails folder set: edit openrails_folder in settings.ron".to_string();
                } else {
                    let path = std::path::Path::new(&folder);
                    let added_routes = crate::openrails::add_openrails(&mut routes, path);
                    let extra = crate::openrails::load_trains(path);
                    let added_trains = extra.len();
                    trains.trains.extend(extra);
                    scan.0 = format!("Loaded {added_routes} route(s) and {added_trains} train(s)");
                    info!("OpenRails rescan: {}", scan.0);
                }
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
                        plain_button(panel, "Restart", MenuAction::Restart, false);
                        plain_button(panel, "Main menu", MenuAction::BackToMenu, false);
                        plain_button(panel, "Quit", MenuAction::Quit, false);
                        panel.spawn((
                            Text::new("Esc or Enter: resume.  Backspace: restart."),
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
