//! Main menu, settings screen, OpenRails folder browser and pause menu.
//! Mouse and keyboard both work. Every screen is laid out to fit a
//! 1280x720 window (the game's logical size): 720, 1080 and 1440 tall
//! displays all show the same layout without cutting anything off.

use super::ui::*;
use super::*;

pub(super) fn list_header(
    parent: &mut ChildSpawnerCommands,
    title: String,
    prev: MenuAction,
    next: MenuAction,
) {
    parent
        .spawn(Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(6),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(title),
                TextFont::from_font_size(15.5),
                TextColor(ACCENT),
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            small_button(row, "<", prev);
            small_button(row, ">", next);
        });
}

pub(super) fn setting_row(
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
                column_gap: px(8),
                padding: UiRect::axes(px(8), px(3)),
                border_radius: BorderRadius::all(px(7)),
                ..default()
            },
            BackgroundColor(ROW_BG),
        ))
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                TextFont::from_font_size(14.5),
                TextColor(TEXT_MAIN),
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            small_button(row, "-", minus);
            row.spawn((
                Text::new(""),
                TextFont::from_font_size(14.5),
                TextColor(ACCENT),
                label,
                Node {
                    width: px(104),
                    justify_content: JustifyContent::Center,
                    flex_shrink: 0.0,
                    ..default()
                },
                TextLayout::justify(Justify::Center),
            ));
            small_button(row, "+", plus);
        });
}

pub(super) fn build_settings(root: &mut ChildSpawnerCommands) {
    heading(root, "SETTINGS", 30.0, ACCENT);

    root.spawn((
        Node {
            width: px(1160),
            max_width: percent(98),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexStart,
            column_gap: px(16),
            padding: UiRect::all(px(12)),
            border_radius: BorderRadius::all(px(14)),
            ..default()
        },
        BackgroundColor(PANEL),
    ))
    .with_children(|panel| {
        // Left: options.
        panel
            .spawn(Node {
                width: px(500),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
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
                    "FSR upscaling",
                    MenuLabel::Fsr,
                    MenuAction::ToggleFsr,
                    MenuAction::ToggleFsr,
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

                // OpenRails folder: picked with the folder browser.
                left.spawn((
                    Node {
                        width: percent(100),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        padding: UiRect::axes(px(8), px(6)),
                        border_radius: BorderRadius::all(px(8)),
                        margin: UiRect {
                            top: px(4),
                            ..default()
                        },
                        ..default()
                    },
                    BackgroundColor(ROW_BG),
                ))
                .with_children(|boxrow| {
                    boxrow
                        .spawn(Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: px(8),
                            ..default()
                        })
                        .with_children(|line| {
                            line.spawn((
                                Text::new("OpenRails folder"),
                                TextFont::from_font_size(14.5),
                                TextColor(TEXT_MAIN),
                                Node {
                                    flex_grow: 1.0,
                                    ..default()
                                },
                            ));
                            plain_button(line, "Browse...", MenuAction::BrowseFolder, true);
                            small_button(line, "Reload", MenuAction::ReloadFolder);
                        });
                    boxrow
                        .spawn(Node {
                            width: percent(100),
                            height: px(25),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|wrap| {
                            wrap.spawn((
                                Text::new(""),
                                TextFont::from_font_size(11.5),
                                TextColor(TEXT_DIM),
                                MenuLabel::FolderInput,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });
                    boxrow
                        .spawn(Node {
                            width: percent(100),
                            height: px(42),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|wrap| {
                            wrap.spawn((
                                Text::new(""),
                                TextFont::from_font_size(11.5),
                                TextColor(ACCENT),
                                MenuLabel::OpenRails,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });
                });
                left.spawn((
                    Text::new("Browse picks the folder with Routes and Trains (or one route folder). Speed assist only slows the train; it never stops it. AWS gives a horn and sunflower lamp at Caution or Danger; X cancels it."),
                    TextFont::from_font_size(11.5),
                    TextColor(TEXT_DIM),
                    Node {
                        width: percent(100),
                        ..default()
                    },
                ));
                left.spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    column_gap: px(10),
                    margin: UiRect {
                        top: px(4),
                        ..default()
                    },
                    ..default()
                })
                .with_children(|row| {
                    plain_button(row, "Back", MenuAction::Screen(MenuScreen::Main), true);
                    row.spawn((
                        Text::new("Keys: B browse · G quality · -/= volume · ,/. sensitivity · L assist · K AWS · F7/F8 time · Y weather · F5 reload."),
                        TextFont::from_font_size(11.5),
                        TextColor(TEXT_DIM),
                        Node {
                            flex_grow: 1.0,
                            ..default()
                        },
                    ));
                });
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
                right.spawn((
                    Text::new("CONTROLS"),
                    TextFont::from_font_size(17.0),
                    TextColor(ACCENT),
                ));
                right.spawn((
                    Text::new(CONTROLS_TEXT),
                    TextFont::from_font_size(12.0),
                    TextColor(TEXT_MAIN),
                    Node {
                        width: percent(100),
                        ..default()
                    },
                ));
            });
    });
}

pub(super) fn build_browser(root: &mut ChildSpawnerCommands, browser: &FolderBrowser) {
    heading(root, "OPENRAILS FOLDER", 30.0, ACCENT);

    root.spawn((
        Node {
            width: px(1000),
            max_width: percent(98),
            flex_direction: FlexDirection::Column,
            row_gap: px(7),
            padding: UiRect::all(px(13)),
            border_radius: BorderRadius::all(px(14)),
            ..default()
        },
        BackgroundColor(PANEL),
    ))
    .with_children(|panel| {
        panel
            .spawn(Node {
                width: percent(100),
                height: px(38),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|wrap| {
                wrap.spawn((
                    Text::new(""),
                    TextFont::from_font_size(14.5),
                    TextColor(ACCENT),
                    MenuLabel::BrowserPath,
                    Node {
                        width: percent(100),
                        ..default()
                    },
                ));
            });
        panel
            .spawn(Node {
                width: percent(100),
                height: px(34),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|wrap| {
                wrap.spawn((
                    Text::new(""),
                    TextFont::from_font_size(12.5),
                    TextColor(TEXT_DIM),
                    MenuLabel::BrowserMessage,
                    Node {
                        width: percent(100),
                        ..default()
                    },
                ));
            });

        panel
            .spawn((
                Node {
                    width: percent(100),
                    height: px(312),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    padding: UiRect::all(px(6)),
                    border_radius: BorderRadius::all(px(8)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(LIST_BG),
            ))
            .with_children(|list| {
                if browser.entries.is_empty() {
                    list.spawn((
                        Text::new("No folders to show. Use 'Up one level' or Cancel."),
                        TextFont::from_font_size(14.0),
                        TextColor(TEXT_DIM),
                    ));
                }
                let count = browser.entries.len();
                let start = browser.scroll.min(count.saturating_sub(1));
                for index in start..(start + BROWSER_ROWS).min(count) {
                    let entry = &browser.entries[index];
                    let marker = if entry.has_trk {
                        "   [route found here]"
                    } else if entry.has_routes {
                        "   [Routes folder]"
                    } else {
                        ""
                    };
                    let name = if entry.is_parent {
                        entry.name.clone()
                    } else {
                        format!("{}/{}{}", entry.path.display(), "", marker)
                    };
                    row_button(
                        list,
                        &truncate(&name, 120),
                        MenuAction::BrowserEnter(index),
                        index == browser.selected,
                    );
                }
            });

        heading(
            panel,
            "Click a folder to open it.  Up/Down: pick · Enter: open · Space: use this folder · Backspace: up · Esc: cancel.",
            11.5,
            TEXT_DIM,
        );

        panel
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                column_gap: px(12),
                ..default()
            })
            .with_children(|row| {
                plain_button(row, "Up one level", MenuAction::BrowserUp, false);
                plain_button(row, "Use this folder", MenuAction::BrowserSelect, true);
                plain_button(row, "Cancel", MenuAction::BrowserCancel, false);
            });
    });
}
