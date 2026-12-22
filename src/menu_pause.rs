//! Main menu, settings screen, OpenRails folder browser and pause menu.
//! Mouse and keyboard both work. Every screen is laid out to fit a
//! 1280x720 window (the game's logical size): 720, 1080 and 1440 tall
//! displays all show the same layout without cutting anything off.

use bevy::{
    input::mouse::MouseWheel,
    ui_widgets::{ActivateOnPress, Button},
};

use crate::{
    camera::CameraRig,
    route::{RouteCatalog, TrackPath},
    save::{PendingLoad, SaveNotice, SaveSlotState, SessionClock},
    settings::{AppState, Paused, Settings},
    train::TrainState,
    trains::TrainCatalog,
};

use super::actions::{load_saved_session, save_session};
use super::ui::*;
use super::*;

// --- Pause menu -------------------------------------------------------------

pub fn toggle_pause(
    keys: Res<ButtonInput<KeyCode>>,
    mut paused: ResMut<Paused>,
    mut report: ResMut<ReportPage>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        if paused.0 && report.open {
            report.open = false;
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
        {
            report.open = false;
        }
        if keys.just_pressed(KeyCode::Backspace) {
            report.open = false;
        }
        return;
    }
    for _ in wheel.read() {}
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        paused.0 = false;
    }
    if keys.just_pressed(KeyCode::F10) {
        report.open = true;
        report.start_line = 0;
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
    roots: Query<Entity, With<PauseRoot>>,
    mut last: Local<Option<(bool, usize)>>,
) {
    let want = if paused.0 {
        Some((report.open, report.start_line))
    } else {
        None
    };
    if paused.0 {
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
    let Some((report_open, _)) = want else {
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
            BackgroundColor(Color::srgba(0.01, 0.02, 0.04, 0.62)),
        ))
        .with_children(|overlay| {
            if report_open {
                build_report_panel(overlay);
            } else {
                build_pause_panel(overlay);
            }
        });
}

pub(super) fn build_pause_panel(overlay: &mut ChildSpawnerCommands) {
    overlay
        .spawn((
            Node {
                width: px(560),
                max_width: percent(98),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(6),
                padding: UiRect::all(px(18)),
                border_radius: BorderRadius::all(px(16)),
                ..default()
            },
            BackgroundColor(PANEL),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("PAUSED"),
                TextFont::from_font_size(30.0),
                TextColor(ACCENT),
                TextLayout::justify(Justify::Center),
                Node {
                    width: percent(100),
                    margin: UiRect::bottom(px(2)),
                    ..default()
                },
            ));
            panel_button(panel, "Resume", MenuAction::Resume, true);
            panel_button(panel, "Save session (F6)", MenuAction::SaveSession, false);
            panel_button(panel, "Load saved session (F9)", MenuAction::ResumeSaved, false);
            panel_button(panel, "Content report (F10)", MenuAction::ToggleReport, false);
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|row| {
                    flex_button(row, "Time -", MenuAction::TimeStep(-1));
                    flex_button(row, "Time +", MenuAction::TimeStep(1));
                    flex_button(row, "Weather", MenuAction::CycleWeather(1));
                });
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::Center,
                    column_gap: px(18),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new(""),
                        TextFont::from_font_size(13.0),
                        TextColor(TEXT_DIM),
                        MenuLabel::TimeOfDay,
                    ));
                    row.spawn((
                        Text::new(""),
                        TextFont::from_font_size(13.0),
                        TextColor(TEXT_DIM),
                        MenuLabel::Weather,
                    ));
                });
            panel_button(panel, "Restart (Backspace)", MenuAction::Restart, false);
            panel_button(panel, "Main menu", MenuAction::BackToMenu, false);
            panel_button(panel, "Quit", MenuAction::Quit, false);
            panel
                .spawn(Node {
                    width: percent(100),
                    height: px(32),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|wrap| {
                    wrap.spawn((
                        Text::new(""),
                        TextFont::from_font_size(12.5),
                        TextColor(ACCENT),
                        MenuLabel::SaveNoticeLabel,
                        Node {
                            width: percent(100),
                            ..default()
                        },
                    ));
                });
            panel.spawn((
                Text::new("Esc/Enter: resume.  F6: save.  F9: load saved session.  F10: report.  Backspace: restart."),
                TextFont::from_font_size(12.0),
                TextColor(TEXT_DIM),
                Node {
                    width: percent(100),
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
            MenuButton {
                action,
                primary: false,
                selected: false,
            },
            Node {
                flex_grow: 1.0,
                padding: UiRect::axes(px(8), px(5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(8)),
                ..default()
            },
            BackgroundColor(BUTTON),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(15.0),
                TextColor(TEXT_MAIN),
            ));
        });
}

pub(super) fn build_report_panel(overlay: &mut ChildSpawnerCommands) {
    overlay
        .spawn((
            Node {
                width: px(1100),
                max_width: percent(98),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                row_gap: px(6),
                padding: UiRect::all(px(14)),
                border_radius: BorderRadius::all(px(16)),
                ..default()
            },
            BackgroundColor(PANEL),
        ))
        .with_children(|panel| {
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new("CONTENT REPORT"),
                        TextFont::from_font_size(24.0),
                        TextColor(ACCENT),
                        Node {
                            flex_grow: 1.0,
                            ..default()
                        },
                    ));
                    row.spawn((
                        Text::new(""),
                        TextFont::from_font_size(12.5),
                        TextColor(TEXT_DIM),
                        MenuLabel::ReportStatus,
                    ));
                });
            panel.spawn((
                Node {
                    width: percent(100),
                    height: px(356),
                    overflow: Overflow::clip(),
                    padding: UiRect::all(px(6)),
                    border_radius: BorderRadius::all(px(8)),
                    ..default()
                },
                BackgroundColor(LIST_BG),
            ))
            .with_children(|wrap| {
                wrap.spawn((
                    Text::new(""),
                    TextFont::from_font_size(12.0),
                    TextColor(TEXT_MAIN),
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
                    column_gap: px(8),
                    ..default()
                })
                .with_children(|row| {
                    flex_button(row, "Scroll up", MenuAction::ReportPage(-1));
                    flex_button(row, "Scroll down", MenuAction::ReportPage(1));
                    flex_button(row, "Back", MenuAction::ReportClose);
                });
            panel.spawn((
                Text::new("Up/Down: 1 line · PageUp/PageDown: 18 lines · Wheel: scroll · Esc/Enter/F10: back. The log has the same lines."),
                TextFont::from_font_size(12.0),
                TextColor(TEXT_DIM),
                Node {
                    width: percent(100),
                    ..default()
                },
            ));
        });
}
