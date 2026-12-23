//! OpenRails-style pause window, Help (Key Commands) page and content report.
//!
//! The pause window follows OpenRails' QuitWindow: a black panel with a thin
//! white border, the centred title "Pause Menu", and white text rows separated
//! by thin white lines. Colours and wording follow the OpenRails source.

use bevy::{
    input::mouse::MouseWheel,
    picking::hover::Hovered,
    ui::Pressed,
    ui_widgets::{ActivateOnPress, Button},
};

use crate::{
    camera::CameraRig,
    route::{RouteCatalog, TrackPath},
    save::{PendingLoad, SaveNotice, SaveSlotState, SessionClock},
    settings::{AppState, Paused, Settings, UiHidden},
    train::TrainState,
    trains::TrainCatalog,
};

use super::actions::{load_saved_session, save_session};
use super::*;

const PAUSE_BG: Color = Color::srgba(0.0, 0.0, 0.0, 0.97);
const PAUSE_WHITE: Color = Color::srgb(1.0, 1.0, 1.0);
const PAUSE_DIM: Color = Color::srgb(0.72, 0.72, 0.72);
const PAUSE_LINE: Color = Color::srgb(0.92, 0.92, 0.92);

// --- Pause menu -------------------------------------------------------------

pub fn toggle_pause(
    keys: Res<ButtonInput<KeyCode>>,
    mut paused: ResMut<Paused>,
    mut report: ResMut<ReportPage>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        if paused.0 && report.open {
            report.open = false;
        } else if paused.0 && report.help_open {
            report.help_open = false;
        } else {
            paused.0 = !paused.0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn pause_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    mut paused: ResMut<Paused>,
    mut report: ResMut<ReportPage>,
    mut next: ResMut<NextState<AppState>>,
    mut settings: ResMut<Settings>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    rig: Res<CameraRig>,
    clock: Res<SessionClock>,
    mut notice: ResMut<SaveNotice>,
    mut slot: ResMut<SaveSlotState>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut pending: ResMut<PendingLoad>,
) {
    if !paused.0 {
        for _ in wheel.read() {}
        return;
    }
    if report.open {
        let mut step = 0i64;
        if keys.just_pressed(KeyCode::ArrowDown) {
            step += 1;
        }
        if keys.just_pressed(KeyCode::ArrowUp) {
            step -= 1;
        }
        if keys.just_pressed(KeyCode::PageDown) {
            step += 18;
        }
        if keys.just_pressed(KeyCode::PageUp) {
            step -= 18;
        }
        for event in wheel.read() {
            if event.y < 0.0 {
                step += 2;
            } else if event.y > 0.0 {
                step -= 2;
            }
        }
        if step != 0 {
            report.start_line = (report.start_line as i64 + step).max(0) as usize;
        }
        if keys.just_pressed(KeyCode::F10)
            || keys.just_pressed(KeyCode::Enter)
            || keys.just_pressed(KeyCode::NumpadEnter)
            || keys.just_pressed(KeyCode::Backspace)
        {
            report.open = false;
        }
        return;
    }
    if report.help_open {
        for _ in wheel.read() {}
        if keys.just_pressed(KeyCode::F1)
            || keys.just_pressed(KeyCode::Enter)
            || keys.just_pressed(KeyCode::NumpadEnter)
            || keys.just_pressed(KeyCode::Backspace)
        {
            report.help_open = false;
        }
        return;
    }
    for _ in wheel.read() {}
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        paused.0 = false;
    }
    if keys.just_pressed(KeyCode::F10) {
        report.open = true;
        report.help_open = false;
        report.start_line = 0;
    }
    if keys.just_pressed(KeyCode::F1) {
        report.help_open = true;
        report.open = false;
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
    if keys.just_pressed(KeyCode::F9) {
        match load_saved_session(&mut settings, &routes, &trains, &mut pending, &mut slot) {
            Ok(()) => {
                paused.0 = false;
                next.set(AppState::Loading);
            }
            Err(error) => {
                warn!("Resume refused: {error}");
                notice.0 = format!("Resume refused: {error}");
                slot.error = Some(error);
            }
        }
    }
}

/// Driving keys that work without opening the pause menu: F6 saves the
/// whole session, F9 loads it back. F3 (FPS), Z (electric override), F7/F8
/// (time) and Y (weather) are handled by their own driving systems.
#[allow(clippy::too_many_arguments)]
pub fn driving_keys(
    keys: Res<ButtonInput<KeyCode>>,
    paused: Res<Paused>,
    mut settings: ResMut<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    rig: Res<CameraRig>,
    clock: Res<SessionClock>,
    mut pending: ResMut<PendingLoad>,
    mut notice: ResMut<SaveNotice>,
    mut slot: ResMut<SaveSlotState>,
    mut next: ResMut<NextState<AppState>>,
) {
    if paused.0 {
        return;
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
    if keys.just_pressed(KeyCode::F9) {
        match load_saved_session(&mut settings, &routes, &trains, &mut pending, &mut slot) {
            Ok(()) => {
                notice.0 = "Loading saved session...".to_string();
                next.set(AppState::Loading);
            }
            Err(error) => {
                warn!("Resume refused: {error}");
                notice.0 = format!("Resume refused: {error}");
                slot.error = Some(error);
            }
        }
    }
}

pub fn sync_pause_ui(
    mut commands: Commands,
    paused: Res<Paused>,
    report: Res<ReportPage>,
    hidden: Res<UiHidden>,
    kind: Res<crate::openworld::SessionKind>,
    roots: Query<Entity, With<PauseRoot>>,
    mut last: Local<Option<(bool, usize, bool, bool)>>,
) {
    let open_world = *kind == crate::openworld::SessionKind::OpenWorld;
    let want = if paused.0 && !hidden.0 {
        Some((report.open, report.start_line, report.help_open, open_world))
    } else {
        None
    };
    if want.is_some() {
        if !roots.is_empty() && *last == want {
            return;
        }
    } else if roots.is_empty() {
        *last = None;
        return;
    }
    for entity in &roots {
        commands.entity(entity).despawn();
    }
    *last = want;
    let Some((report_open, _, help_open, open_world)) = want else {
        return;
    };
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
                padding: UiRect::all(px(8)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.12)),
        ))
        .with_children(|overlay| {
            if report_open {
                build_report_panel(overlay);
            } else if help_open {
                build_pause_help_panel(overlay);
            } else {
                build_pause_panel(overlay, open_world);
            }
        });
}

/// Black OpenRails pause window row: white centred text, white thin separator.
fn pause_row(parent: &mut ChildSpawnerCommands, label: &str, action: MenuAction) -> Entity {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            PauseButton,
            MenuButton {
                action,
                style: ButtonStyle::Button,
                selected: false,
            },
            Node {
                width: percent(100),
                height: px(33),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::bottom(px(1)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
            BorderColor::all(PAUSE_LINE),
        ))
        .with_children(|b| {
            b.spawn((Text::new(label), text_font(13.5), TextColor(PAUSE_WHITE)));
        })
        .id()
}

/// Style of the black OpenRails pause window: thin white border, square
/// corners, no rounding or shadow.
fn pause_panel_style(width: f32) -> Node {
    Node {
        width: px(width),
        max_width: percent(96),
        max_height: percent(94),
        flex_direction: FlexDirection::Column,
        align_items: AlignItems::Stretch,
        border: UiRect::all(px(1)),
        overflow: Overflow::clip(),
        ..default()
    }
}

fn pause_title(panel: &mut ChildSpawnerCommands, title: &str) {
    panel.spawn((
        Text::new(title),
        text_font(13.5),
        TextColor(PAUSE_WHITE),
        TextLayout::justify(Justify::Center),
        Node {
            width: percent(100),
            padding: UiRect::axes(px(10), px(7)),
            border: UiRect::bottom(px(1)),
            ..default()
        },
        BorderColor::all(PAUSE_LINE),
    ));
}

/// Left column of the pause window: the usual game buttons and save notice.
fn pause_action_rows(panel: &mut ChildSpawnerCommands) {
    pause_row(panel, "Continue playing (Esc)", MenuAction::Resume);
    pause_row(panel, "Save your game (F6)", MenuAction::SaveSession);
    pause_row(panel, "Load saved session (F9)", MenuAction::ResumeSaved);
    pause_row(panel, "Key Commands (F1)", MenuAction::ToggleHelp);
    pause_row(panel, "Content report (F10)", MenuAction::ToggleReport);
    pause_row(panel, "Restart (Backspace)", MenuAction::Restart);
    pause_row(panel, "Main menu", MenuAction::BackToMenu);
    pause_row(panel, "Quit linux-trainsim (Alt + F4)", MenuAction::Quit);
    panel.spawn((
        Text::new(""),
        text_font(11.0),
        TextColor(PAUSE_DIM),
        TextLayout::justify(Justify::Center),
        MenuLabel::SaveNoticeLabel,
        Node {
            width: percent(100),
            padding: UiRect::axes(px(8), px(5)),
            ..default()
        },
    ));
}

fn pause_small_button(parent: &mut ChildSpawnerCommands, label: &str, action: MenuAction) {
    let width = if label.len() > 2 { 40.0 } else { 24.0 };
    parent
        .spawn((
            Button,
            ActivateOnPress,
            PauseButton,
            MenuButton {
                action,
                style: ButtonStyle::Button,
                selected: false,
            },
            Node {
                width: px(width),
                height: px(22),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
            BorderColor::all(PAUSE_LINE),
        ))
        .with_children(|b| {
            b.spawn((Text::new(label), text_font(11.0), TextColor(PAUSE_WHITE)));
        });
}

/// Caption + value + minus/plus row in the pause window, with an optional
/// direct `Live` button.
fn pause_setting_row(
    parent: &mut ChildSpawnerCommands,
    caption: &str,
    label: MenuLabel,
    minus: MenuAction,
    plus: MenuAction,
    live: Option<MenuAction>,
) {
    parent
        .spawn(Node {
            width: percent(100),
            height: px(29),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(4),
            padding: UiRect::axes(px(8), px(0)),
            border: UiRect::bottom(px(1)),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                text_font(11.5),
                TextColor(PAUSE_WHITE),
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            if let Some(action) = live {
                pause_small_button(row, "Live", action);
            }
            pause_small_button(row, "-", minus);
            row.spawn((
                Text::new(""),
                text_font(11.5),
                TextColor(PAUSE_WHITE),
                label,
                TextLayout::justify(Justify::Center),
                Node {
                    width: px(128),
                    flex_shrink: 0.0,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
            ));
            pause_small_button(row, "+", plus);
        });
}

fn pause_info_row(parent: &mut ChildSpawnerCommands, caption: &str, label: MenuLabel) {
    parent
        .spawn(Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(6),
            padding: UiRect::axes(px(8), px(3)),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                text_font(10.5),
                TextColor(PAUSE_DIM),
                Node {
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            row.spawn((
                Text::new(""),
                text_font(10.5),
                TextColor(PAUSE_WHITE),
                label,
                Node {
                    flex_grow: 1.0,
                    overflow: Overflow::clip(),
                    ..default()
                },
            ));
        });
}

fn pause_section_title(panel: &mut ChildSpawnerCommands, title: &str) {
    panel.spawn((
        Text::new(title),
        text_font(12.0),
        TextColor(PAUSE_WHITE),
        TextLayout::justify(Justify::Left),
        Node {
            width: percent(100),
            padding: UiRect::axes(px(8), px(4)),
            border: UiRect::bottom(px(1)),
            flex_shrink: 0.0,
            ..default()
        },
        BorderColor::all(PAUSE_LINE),
    ));
}

/// Right column shown in Open World: the Weather and Time sections.
fn pause_openworld_sections(panel: &mut ChildSpawnerCommands) {
    pause_section_title(panel, "Open World - Time");
    pause_setting_row(
        panel,
        "Time mode",
        MenuLabel::OwTimeMode,
        MenuAction::OwTimeMode(-1),
        MenuAction::OwTimeMode(1),
        Some(MenuAction::OwTimeLive),
    );
    pause_setting_row(
        panel,
        "Fixed hour",
        MenuLabel::OwTimeHour,
        MenuAction::OwFixedHour(-1),
        MenuAction::OwFixedHour(1),
        None,
    );
    pause_setting_row(
        panel,
        "Start hour",
        MenuLabel::OwTimeStart,
        MenuAction::OwStartHour(-1),
        MenuAction::OwStartHour(1),
        None,
    );
    pause_setting_row(
        panel,
        "Clock speed",
        MenuLabel::OwTimeSpeed,
        MenuAction::OwTimeSpeed(-1),
        MenuAction::OwTimeSpeed(1),
        None,
    );
    pause_info_row(panel, "Now", MenuLabel::OwTimeNow);
    pause_section_title(panel, "Open World - Weather");
    pause_setting_row(
        panel,
        "Weather",
        MenuLabel::OwWeatherMode,
        MenuAction::OwWeatherCycle(-1),
        MenuAction::OwWeatherCycle(1),
        Some(MenuAction::OwWeatherLive),
    );
    pause_setting_row(
        panel,
        "Wind",
        MenuLabel::OwWeatherWind,
        MenuAction::OwWind(-1),
        MenuAction::OwWind(1),
        None,
    );
    pause_setting_row(
        panel,
        "Visibility",
        MenuLabel::OwWeatherVisibility,
        MenuAction::OwVisibility(-1),
        MenuAction::OwVisibility(1),
        None,
    );
    pause_info_row(panel, "Weather now", MenuLabel::OwWeatherNow);
    panel.spawn((
        Text::new("Live returns to real time and the real weather report. Changes save at once."),
        text_font(10.5),
        TextColor(PAUSE_DIM),
        TextLayout::justify(Justify::Left),
        Node {
            width: percent(100),
            padding: UiRect::axes(px(8), px(5)),
            ..default()
        },
    ));
}

pub(super) fn build_pause_panel(overlay: &mut ChildSpawnerCommands, open_world: bool) {
    overlay
        .spawn((
            pause_panel_style(if open_world { 720.0 } else { 360.0 }),
            BackgroundColor(PAUSE_BG),
            BorderColor::all(PAUSE_WHITE),
        ))
        .with_children(|panel| {
            pause_title(panel, "Pause Menu");
            if open_world {
                panel
                    .spawn(Node {
                        width: percent(100),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::FlexStart,
                        ..default()
                    })
                    .with_children(|cols| {
                        cols.spawn(Node {
                            width: px(300),
                            flex_shrink: 0.0,
                            flex_direction: FlexDirection::Column,
                            ..default()
                        })
                        .with_children(|left| pause_action_rows(left));
                        cols.spawn((
                            Node {
                                flex_grow: 1.0,
                                flex_basis: px(0),
                                flex_direction: FlexDirection::Column,
                                border: UiRect::left(px(1)),
                                ..default()
                            },
                            BorderColor::all(PAUSE_LINE),
                        ))
                        .with_children(|right| pause_openworld_sections(right));
                    });
            } else {
                pause_action_rows(panel);
            }
        });
}

fn build_pause_help_panel(overlay: &mut ChildSpawnerCommands) {
    let (left_text, right_text) = key_column_texts();
    overlay
        .spawn((
            pause_panel_style(900.0),
            BackgroundColor(PAUSE_BG),
            BorderColor::all(PAUSE_WHITE),
        ))
        .with_children(|panel| {
            pause_title(panel, "Help - Key Commands");
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    column_gap: px(18),
                    padding: UiRect::axes(px(14), px(10)),
                    border: UiRect::bottom(px(1)),
                    ..default()
                })
                .with_children(|cols| {
                    cols.spawn(Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        ..default()
                    })
                    .with_children(|col| {
                        col.spawn((
                            Text::new(left_text),
                            text_font(11.0),
                            TextColor(PAUSE_WHITE),
                            Node {
                                width: percent(100),
                                ..default()
                            },
                        ));
                    });
                    cols.spawn(Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        ..default()
                    })
                    .with_children(|col| {
                        col.spawn((
                            Text::new(right_text),
                            text_font(11.0),
                            TextColor(PAUSE_WHITE),
                            Node {
                                width: percent(100),
                                ..default()
                            },
                        ));
                    });
                });
            panel.spawn((
                Text::new("Esc or F1: back to the Pause Menu"),
                text_font(11.0),
                TextColor(PAUSE_DIM),
                TextLayout::justify(Justify::Center),
                Node {
                    width: percent(100),
                    padding: UiRect::axes(px(8), px(5)),
                    ..default()
                },
            ));
        });
}

pub(super) fn flex_button(parent: &mut ChildSpawnerCommands, label: &str, action: MenuAction) {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            PauseButton,
            MenuButton {
                action,
                style: ButtonStyle::Button,
                selected: false,
            },
            Node {
                flex_grow: 1.0,
                padding: UiRect::axes(px(8), px(5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
            BorderColor::all(PAUSE_WHITE),
        ))
        .with_children(|b| {
            b.spawn((Text::new(label), text_font(12.0), TextColor(PAUSE_WHITE)));
        });
}

pub(super) fn build_report_panel(overlay: &mut ChildSpawnerCommands) {
    overlay
        .spawn((
            pause_panel_style(1040.0),
            BackgroundColor(PAUSE_BG),
            BorderColor::all(PAUSE_WHITE),
        ))
        .with_children(|panel| {
            pause_title(panel, "Content Report");
            panel.spawn((
                Text::new(""),
                text_font(11.0),
                TextColor(PAUSE_DIM),
                TextLayout::justify(Justify::Right),
                MenuLabel::ReportStatus,
                Node {
                    width: percent(100),
                    padding: UiRect::axes(px(10), px(4)),
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BorderColor::all(PAUSE_LINE),
            ));
            panel
                .spawn(Node {
                    width: percent(100),
                    height: px(430),
                    overflow: Overflow::clip(),
                    padding: UiRect::all(px(10)),
                    ..default()
                })
                .with_children(|wrap| {
                    wrap.spawn((
                        Text::new(""),
                        text_font(11.0),
                        TextColor(PAUSE_WHITE),
                        TextLayout::justify(Justify::Left),
                        MenuLabel::ReportText,
                        Node {
                            width: percent(100),
                            ..default()
                        },
                    ));
                });
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(0),
                    border: UiRect::top(px(1)),
                    ..default()
                })
                .with_children(|row| {
                    flex_button(row, "Scroll up", MenuAction::ReportPage(-1));
                    flex_button(row, "Scroll down", MenuAction::ReportPage(1));
                    flex_button(row, "Back", MenuAction::ReportClose);
                });
            panel.spawn((
                Text::new("Up/Down: 1 line.  PageUp/PageDown: 18 lines.  Mouse wheel: scroll.  Esc, Enter or F10: back."),
                text_font(10.5),
                TextColor(PAUSE_DIM),
                TextLayout::justify(Justify::Center),
                Node {
                    width: percent(100),
                    padding: UiRect::axes(px(8), px(5)),
                    ..default()
                },
            ));
        });
}

/// Hover/press colours for the black OpenRails pause rows.
pub fn update_pause_button_colors(
    mut buttons: Query<
        (&mut BackgroundColor, Option<&Hovered>, Option<&Pressed>),
        With<PauseButton>,
    >,
) {
    for (mut color, hovered, pressed) in &mut buttons {
        let held = pressed.is_some();
        let hover = hovered.is_some_and(|h| h.0) || held;
        let base = if held {
            Color::srgb(0.27, 0.27, 0.27)
        } else if hover {
            Color::srgb(0.16, 0.16, 0.16)
        } else {
            Color::srgb(0.0, 0.0, 0.0)
        };
        if color.0 != base {
            color.0 = base;
        }
    }
}
