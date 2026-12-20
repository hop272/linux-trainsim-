//! Main menu, settings screen, OpenRails folder browser and pause menu.
//! Mouse and keyboard both work. Every screen is laid out to fit a
//! 1280x720 window (the game's logical size): 720, 1080 and 1440 tall
//! displays all show the same layout without cutting anything off.

use bevy::ui_widgets::{ActivateOnPress, Button};

use crate::{
    route::{RouteCatalog, RouteSource},
    settings::Settings,
    trains::TrainCatalog,
};

use super::settings_ui::list_header;
use super::*;

pub(super) fn heading(parent: &mut ChildSpawnerCommands, text: &str, size: f32, color: Color) {
    parent.spawn((
        Text::new(text),
        TextFont::from_font_size(size),
        TextColor(color),
        Node {
            max_width: percent(100),
            ..default()
        },
        TextLayout::justify(Justify::Center),
    ));
}

pub(super) fn plain_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    primary: bool,
) -> Entity {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MenuButton {
                action,
                primary,
                selected: false,
            },
            Node {
                min_width: px(44),
                padding: UiRect::axes(px(13), px(5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(8)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(if primary { PRIMARY } else { BUTTON }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(15.0),
                TextColor(TEXT_MAIN),
            ));
        })
        .id()
}

pub(super) fn small_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
) -> Entity {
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
                min_width: px(26),
                height: px(24),
                padding: UiRect::axes(px(8), px(1)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(6)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(BUTTON),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(14.0),
                TextColor(TEXT_MAIN),
            ));
        })
        .id()
}

/// Full-width button used in the pause panel and report page.
pub(super) fn panel_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    primary: bool,
) -> Entity {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MenuButton {
                action,
                primary,
                selected: false,
            },
            Node {
                width: percent(100),
                padding: UiRect::axes(px(14), px(5)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(8)),
                ..default()
            },
            BackgroundColor(if primary { PRIMARY } else { BUTTON }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(16.0),
                TextColor(TEXT_MAIN),
            ));
        })
        .id()
}

/// Selectable list row. Selected rows get a warm highlight.
pub(super) fn row_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    selected: bool,
) -> Entity {
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MenuButton {
                action,
                primary: false,
                selected,
            },
            Node {
                width: percent(100),
                min_height: px(27),
                padding: UiRect::axes(px(9), px(3)),
                align_items: AlignItems::Center,
                border_radius: BorderRadius::all(px(6)),
                overflow: Overflow::clip(),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(if selected { SELECTED } else { BUTTON }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from_font_size(15.0),
                TextColor(if selected { ACCENT } else { TEXT_MAIN }),
            ));
        })
        .id()
}

pub(super) fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub(super) fn row_style() -> Node {
    Node {
        width: percent(100),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: px(8),
        padding: UiRect::axes(px(10), px(4)),
        border_radius: BorderRadius::all(px(8)),
        ..default()
    }
}

pub(super) fn label_cell(parent: &mut ChildSpawnerCommands, text: &str, width: f32) {
    parent.spawn((
        Text::new(text.to_string()),
        TextFont::from_font_size(15.0),
        TextColor(ACCENT),
        Node {
            width: px(width),
            flex_shrink: 0.0,
            ..default()
        },
    ));
}

pub(super) fn build_main(
    root: &mut ChildSpawnerCommands,
    settings: &Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
) {
    heading(root, "LINUX TRAINSIM", 34.0, ACCENT);
    heading(
        root,
        "Pick a route, a train and a drive mode. No timetable is forced; speed limits only warn.",
        14.0,
        TEXT_DIM,
    );

    root.spawn((
        Node {
            width: px(1240),
            max_width: percent(99),
            flex_direction: FlexDirection::Column,
            row_gap: px(7),
            padding: UiRect::all(px(13)),
            border_radius: BorderRadius::all(px(14)),
            ..default()
        },
        BackgroundColor(PANEL),
    ))
    .with_children(|panel| {
        // Route and train lists side by side.
        panel
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::FlexStart,
                column_gap: px(12),
                ..default()
            })
            .with_children(|cols| {
                // Route list.
                cols.spawn(Node {
                    flex_grow: 1.2,
                    flex_basis: px(0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    ..default()
                })
                .with_children(|col| {
                    let count = routes.routes.len();
                    list_header(
                        col,
                        format!(
                            "ROUTE  ({}/{})",
                            if count == 0 {
                                0
                            } else {
                                settings.selected_route + 1
                            },
                            count
                        ),
                        MenuAction::CycleRoute(-1),
                        MenuAction::CycleRoute(1),
                    );
                    col.spawn((
                        Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(2),
                            padding: UiRect::all(px(5)),
                            border_radius: BorderRadius::all(px(8)),
                            ..default()
                        },
                        BackgroundColor(LIST_BG),
                    ))
                    .with_children(|list| {
                        if count == 0 {
                            list.spawn((
                                Text::new("No routes available."),
                                TextFont::from_font_size(14.0),
                                TextColor(TEXT_DIM),
                            ));
                        }
                        let start = list_window_start(settings.selected_route, count, LIST_ROWS);
                        for index in start..(start + LIST_ROWS).min(count) {
                            let route = &routes.routes[index];
                            let openrails = matches!(route.source, RouteSource::OpenRails(_));
                            let name = if openrails {
                                format!("{}  [OpenRails]", truncate(&route.name, 44))
                            } else {
                                truncate(&route.name, 56)
                            };
                            row_button(
                                list,
                                &name,
                                MenuAction::SelectRoute(index),
                                index == settings.selected_route.min(count.saturating_sub(1)),
                            );
                        }
                        if count > LIST_ROWS {
                            let last = (start + LIST_ROWS).min(count);
                            list.spawn((
                                Text::new(format!(
                                    "showing {}..{} of {} (click < > or use Left/Right)",
                                    start + 1,
                                    last,
                                    count
                                )),
                                TextFont::from_font_size(11.0),
                                TextColor(TEXT_DIM),
                            ));
                        }
                    });
                    col.spawn((Node {
                        width: percent(100),
                        height: px(46),
                        overflow: Overflow::clip(),
                        ..default()
                    },))
                        .with_children(|wrap| {
                            wrap.spawn((
                                Text::new(""),
                                TextFont::from_font_size(12.5),
                                TextColor(TEXT_DIM),
                                TextLayout::justify(Justify::Left),
                                MenuLabel::RouteDesc,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });
                });

                // Train list.
                cols.spawn(Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    ..default()
                })
                .with_children(|col| {
                    let count = trains.trains.len();
                    list_header(
                        col,
                        format!(
                            "TRAIN  ({}/{})",
                            if count == 0 {
                                0
                            } else {
                                settings.selected_train + 1
                            },
                            count
                        ),
                        MenuAction::CycleTrain(-1),
                        MenuAction::CycleTrain(1),
                    );
                    col.spawn((
                        Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(2),
                            padding: UiRect::all(px(5)),
                            border_radius: BorderRadius::all(px(8)),
                            ..default()
                        },
                        BackgroundColor(LIST_BG),
                    ))
                    .with_children(|list| {
                        if count == 0 {
                            list.spawn((
                                Text::new("No trains available."),
                                TextFont::from_font_size(14.0),
                                TextColor(TEXT_DIM),
                            ));
                        }
                        let start = list_window_start(settings.selected_train, count, LIST_ROWS);
                        for index in start..(start + LIST_ROWS).min(count) {
                            let train = &trains.trains[index];
                            let name = if train.name.contains("(OpenRails)") {
                                let plain = train.name.replace(" (OpenRails)", "");
                                format!("{}  [OpenRails]", truncate(&plain, 42))
                            } else {
                                truncate(&train.name, 54)
                            };
                            row_button(
                                list,
                                &name,
                                MenuAction::SelectTrain(index),
                                index == settings.selected_train.min(count.saturating_sub(1)),
                            );
                        }
                        if count > LIST_ROWS {
                            let last = (start + LIST_ROWS).min(count);
                            list.spawn((
                                Text::new(format!(
                                    "showing {}..{} of {} (click < > or use Up/Down)",
                                    start + 1,
                                    last,
                                    count
                                )),
                                TextFont::from_font_size(11.0),
                                TextColor(TEXT_DIM),
                            ));
                        }
                    });
                    col.spawn((Node {
                        width: percent(100),
                        height: px(46),
                        overflow: Overflow::clip(),
                        ..default()
                    },))
                        .with_children(|wrap| {
                            wrap.spawn((
                                Text::new(""),
                                TextFont::from_font_size(12.5),
                                TextColor(TEXT_DIM),
                                TextLayout::justify(Justify::Left),
                                MenuLabel::TrainDesc,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });
                });
            });

        // Drive mode.
        panel
            .spawn((row_style(), BackgroundColor(ROW_BG)))
            .with_children(|row| {
                label_cell(row, "MODE", 64.0);
                plain_button(row, "<", MenuAction::CycleMode(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(15.0),
                    TextColor(TEXT_MAIN),
                    MenuLabel::ModeName,
                    Node {
                        flex_grow: 1.0,
                        ..default()
                    },
                ));
                plain_button(row, ">", MenuAction::CycleMode(1), false);
            });
        panel
            .spawn(Node {
                width: percent(100),
                height: px(30),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|wrap| {
                wrap.spawn((
                    Text::new(""),
                    TextFont::from_font_size(12.5),
                    TextColor(TEXT_DIM),
                    MenuLabel::ModeDesc,
                    Node {
                        width: percent(100),
                        ..default()
                    },
                ));
            });

        // Explore start point and direction.
        panel
            .spawn((row_style(), BackgroundColor(ROW_BG)))
            .with_children(|row| {
                label_cell(row, "START", 64.0);
                plain_button(row, "<", MenuAction::CycleStart(-1), false);
                row.spawn((
                    Text::new(""),
                    TextFont::from_font_size(15.0),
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
                    TextFont::from_font_size(14.0),
                    TextColor(ACCENT),
                    Node {
                        margin: UiRect::left(px(12)),
                        ..default()
                    },
                ));
                row.spawn((
                    Button,
                    ActivateOnPress,
                    MenuButton {
                        action: MenuAction::ToggleDirection,
                        primary: false,
                        selected: false,
                    },
                    Node {
                        padding: UiRect::axes(px(13), px(5)),
                        justify_content: JustifyContent::Center,
                        border_radius: BorderRadius::all(px(8)),
                        ..default()
                    },
                    BackgroundColor(BUTTON),
                ))
                .with_children(|b| {
                    b.spawn((
                        Text::new("Forward"),
                        TextFont::from_font_size(15.0),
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
                align_items: AlignItems::Center,
                column_gap: px(12),
                margin: UiRect {
                    top: px(2),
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
            TextFont::from_font_size(12.5),
            TextColor(TEXT_DIM),
            MenuLabel::ResumeInfo,
            Node {
                width: percent(100),
                ..default()
            },
        ));
    });

    heading(
        root,
        "Mouse: click a route or train.  Keys: Left/Right route, Up/Down train, M mode, [ / ] start, V direction, Enter start, F9 resume, F2 settings, Esc quit.",
        12.0,
        TEXT_DIM,
    );
}
