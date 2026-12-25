//! Options dialog, Content folder browser and Key Commands page, styled like
//! the OpenRails Windows Forms dialogs: light grey, white list boxes, thin
//! borders and plain small black text.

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
                bold_font(12.5),
                TextColor(TEXT_MAIN),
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
                height: px(31),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(6),
                padding: UiRect::axes(px(6), px(2)),
                border: UiRect::bottom(px(1)),
                ..default()
            },
            BorderColor::all(Color::srgb(0.88, 0.88, 0.88)),
        ))
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                text_font(12.0),
                TextColor(TEXT_MAIN),
                Node {
                    flex_grow: 1.0,
                    ..default()
                },
            ));
            small_button(row, "-", minus);
            row.spawn((
                Text::new(""),
                text_font(12.0),
                TextColor(TEXT_MAIN),
                label,
                Node {
                    width: px(140),
                    justify_content: JustifyContent::Center,
                    flex_shrink: 0.0,
                    ..default()
                },
                TextLayout::justify(Justify::Center),
            ));
            small_button(row, "+", plus);
        });
}

/// Bold section heading inside the Options panel.
fn section_title(parent: &mut ChildSpawnerCommands, title: &str) {
    parent.spawn((
        Text::new(title),
        bold_font(12.5),
        TextColor(TEXT_MAIN),
        Node {
            width: percent(100),
            margin: UiRect::top(px(4)),
            padding: UiRect::axes(px(6), px(4)),
            border: UiRect::bottom(px(1)),
            ..default()
        },
        BorderColor::all(Color::srgb(0.82, 0.82, 0.82)),
    ));
}

/// Full-width readout row: caption on the left, live value on the right.
fn info_row(parent: &mut ChildSpawnerCommands, caption: &str, label: MenuLabel) {
    parent
        .spawn(Node {
            width: percent(100),
            min_height: px(26),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(6),
            padding: UiRect::axes(px(6), px(2)),
            ..default()
        })
        .with_children(|row| {
            row.spawn((
                Text::new(caption),
                bold_font(11.5),
                TextColor(TEXT_MAIN),
                Node {
                    width: px(120),
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            row.spawn((
                Text::new(""),
                text_font(11.5),
                TextColor(TEXT_DIM),
                label,
                Node {
                    flex_grow: 1.0,
                    overflow: Overflow::clip(),
                    ..default()
                },
            ));
        });
}

fn dialog_title(root: &mut ChildSpawnerCommands, title: &str) {
    root.spawn((
        Text::new(title),
        bold_font(17.0),
        TextColor(TEXT_MAIN),
        Node {
            margin: UiRect::bottom(px(8)),
            ..default()
        },
    ));
}

pub(super) fn build_settings(
    root: &mut ChildSpawnerCommands,
    os_download: &crate::openworld::os::OsDownload,
) {
    root.spawn(Node {
        width: percent(100),
        height: percent(100),
        flex_direction: FlexDirection::Column,
        padding: UiRect::axes(px(20), px(16)),
        ..default()
    })
    .with_children(|dialog| {
        dialog_title(dialog, "Options");

        dialog
            .spawn((
                Node {
                    width: percent(100),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Row,
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(LIST_BG),
                BorderColor::all(BORDER),
            ))
            .with_children(|panel| {
                // Left: options, plain rows.
                panel
                    .spawn(Node {
                        width: px(520),
                        flex_shrink: 0.0,
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::axes(px(12), px(10)),
                        row_gap: px(1),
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
                            "RCAS sharpening",
                            MenuLabel::Sharpen,
                            MenuAction::ToggleSharpen,
                            MenuAction::ToggleSharpen,
                        );
                        setting_row(
                            left,
                            "Sharpen strength",
                            MenuLabel::SharpenAmount,
                            MenuAction::SharpenAmount(-crate::settings::SHARPEN_AMOUNT_STEP),
                            MenuAction::SharpenAmount(crate::settings::SHARPEN_AMOUNT_STEP),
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
                            "Speed units",
                            MenuLabel::SpeedUnit,
                            MenuAction::CycleSpeedUnit(-1),
                            MenuAction::CycleSpeedUnit(1),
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
                        setting_row(
                            left,
                            "Use OSM in Open World",
                            MenuLabel::OwUseOsm,
                            MenuAction::ToggleOwOsm,
                            MenuAction::ToggleOwOsm,
                        );

                        // OpenRails content folder: picked with the browser.
                        left.spawn(Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(4),
                            padding: UiRect::axes(px(6), px(8)),
                            border: UiRect::bottom(px(1)),
                            ..default()
                        })
                        .with_children(|boxrow| {
                            boxrow
                                .spawn(Node {
                                    width: percent(100),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: px(6),
                                    ..default()
                                })
                                .with_children(|line| {
                                    line.spawn((
                                        Text::new("OpenRails content folder"),
                                        text_font(12.0),
                                        TextColor(TEXT_MAIN),
                                        Node {
                                            flex_grow: 1.0,
                                            ..default()
                                        },
                                    ));
                                    plain_button(line, "Browse...", MenuAction::BrowseFolder, true);
                                    plain_button(line, "Reload", MenuAction::ReloadFolder, false);
                                });
                            boxrow.spawn((
                                Text::new(""),
                                text_font(11.0),
                                TextColor(TEXT_DIM),
                                MenuLabel::FolderInput,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                            boxrow.spawn((
                                Text::new(""),
                                text_font(11.0),
                                TextColor(TEXT_DIM),
                                MenuLabel::OpenRails,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });

                        // OS Open Zoomstack maps data: download, progress and credit.
                        let os_status = os_download.status();
                        left.spawn(Node {
                            width: percent(100),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(4),
                            padding: UiRect::axes(px(6), px(8)),
                            border: UiRect::bottom(px(1)),
                            ..default()
                        })
                        .with_children(|boxrow| {
                            boxrow
                                .spawn(Node {
                                    width: percent(100),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: px(6),
                                    ..default()
                                })
                                .with_children(|line| {
                                    line.spawn((
                                        Text::new("OS maps data"),
                                        text_font(12.0),
                                        TextColor(TEXT_MAIN),
                                        Node {
                                            flex_grow: 1.0,
                                            ..default()
                                        },
                                    ));
                                    use crate::openworld::os::OsPhase;
                                    match os_status.phase {
                                        OsPhase::Confirm { .. } => {
                                            plain_button(
                                                line,
                                                "Yes, download",
                                                MenuAction::ConfirmOsDownload,
                                                true,
                                            );
                                            plain_button(
                                                line,
                                                "Cancel",
                                                MenuAction::CancelOsDownload,
                                                false,
                                            );
                                        }
                                        OsPhase::Downloading => {
                                            plain_button(
                                                line,
                                                "Stop",
                                                MenuAction::StopOsDownload,
                                                true,
                                            );
                                        }
                                        OsPhase::Probing | OsPhase::Unpacking => {
                                            line.spawn((
                                                Text::new("Working..."),
                                                text_font(11.0),
                                                TextColor(TEXT_DIM),
                                            ));
                                        }
                                        OsPhase::Stopped => {
                                            plain_button(
                                                line,
                                                "Resume",
                                                MenuAction::ResumeOsDownload,
                                                true,
                                            );
                                        }
                                        OsPhase::Failed { can_resume, .. } => {
                                            if can_resume {
                                                plain_button(
                                                    line,
                                                    "Resume",
                                                    MenuAction::ResumeOsDownload,
                                                    true,
                                                );
                                            } else {
                                                plain_button(
                                                    line,
                                                    "Download OS maps data",
                                                    MenuAction::StartOsDownload,
                                                    true,
                                                );
                                            }
                                        }
                                        _ => {
                                            plain_button(
                                                line,
                                                "Download OS maps data",
                                                MenuAction::StartOsDownload,
                                                true,
                                            );
                                        }
                                    }
                                });
                            boxrow.spawn((
                                Text::new(""),
                                text_font(11.0),
                                TextColor(TEXT_DIM),
                                MenuLabel::OsStatus,
                                Node {
                                    width: percent(100),
                                    ..default()
                                },
                            ));
                        });

                        left.spawn((
                            Text::new("Speed assist only slows the train; it never stops it. AWS sounds a horn at Caution or Danger; X cancels it. F7/F8 changes the time, Y changes the weather while driving."),
                            text_font(11.0),
                            TextColor(TEXT_DIM),
                            Node {
                                width: percent(100),
                                margin: UiRect::top(px(6)),
                                ..default()
                            },
                        ));
                    });

                // Right: short key summary and pointer to Key Commands.
                panel
                    .spawn((
                        Node {
                            flex_grow: 1.0,
                            flex_direction: FlexDirection::Column,
                            row_gap: px(6),
                            padding: UiRect::axes(px(14), px(10)),
                            border: UiRect::left(px(1)),
                            ..default()
                        },
                        BorderColor::all(Color::srgb(0.88, 0.88, 0.88)),
                    ))
                    .with_children(|right| {
                        section_title(right, "Open World - Time");
                        setting_row(
                            right,
                            "Time (Live / Fixed / Running)",
                            MenuLabel::OwTimeMode,
                            MenuAction::OwTimeMode(-1),
                            MenuAction::OwTimeMode(1),
                        );
                        setting_row(
                            right,
                            "Fixed hour (24 hour clock)",
                            MenuLabel::OwTimeHour,
                            MenuAction::OwFixedHour(-1),
                            MenuAction::OwFixedHour(1),
                        );
                        setting_row(
                            right,
                            "Running start hour",
                            MenuLabel::OwTimeStart,
                            MenuAction::OwStartHour(-1),
                            MenuAction::OwStartHour(1),
                        );
                        setting_row(
                            right,
                            "Running speed",
                            MenuLabel::OwTimeSpeed,
                            MenuAction::OwTimeSpeed(-1),
                            MenuAction::OwTimeSpeed(1),
                        );
                        info_row(right, "Now", MenuLabel::OwTimeNow);
                        plain_button(right, "Use live time", MenuAction::OwTimeLive, false);

                        section_title(right, "Open World - Weather");
                        setting_row(
                            right,
                            "Weather (Live or preset)",
                            MenuLabel::OwWeatherMode,
                            MenuAction::OwWeatherCycle(-1),
                            MenuAction::OwWeatherCycle(1),
                        );
                        setting_row(
                            right,
                            "Wind",
                            MenuLabel::OwWeatherWind,
                            MenuAction::OwWind(-1),
                            MenuAction::OwWind(1),
                        );
                        setting_row(
                            right,
                            "Visibility",
                            MenuLabel::OwWeatherVisibility,
                            MenuAction::OwVisibility(-1),
                            MenuAction::OwVisibility(1),
                        );
                        info_row(right, "Weather now", MenuLabel::OwWeatherNow);
                        plain_button(right, "Use live weather", MenuAction::OwWeatherLive, false);

                        right.spawn((
                            Text::new("Open World time and weather drive the sky, sun and moon, clouds, fog, light, rain, snow, wet ground, water, headlights and signal lights. Live returns to real time and the Open-Meteo report. OW_TIME and OW_WEATHER still override on top. While driving, F7/F8 step the fixed hour and Y steps the weather."),
                            text_font(11.0),
                            TextColor(TEXT_DIM),
                            Node {
                                width: percent(100),
                                margin: UiRect::top(px(8)),
                                ..default()
                            },
                        ));

                        // Network Rail Track Model: state, rail data site link
                        // and the zip importer (pick a zip from Downloads).
                        section_title(right, "Network Rail Track Model");
                        right
                            .spawn(Node {
                                width: percent(100),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                column_gap: px(6),
                                padding: UiRect::axes(px(6), px(2)),
                                ..default()
                            })
                            .with_children(|line| {
                                plain_button(line, "Rail data site", MenuAction::OpenNwrSite, true);
                                plain_button(
                                    line,
                                    "Choose Track Model zip",
                                    MenuAction::ChooseNwrZip,
                                    true,
                                );
                            });
                        right.spawn((
                            Text::new(crate::openworld::nwr::NWR_DOWNLOAD_HELP),
                            text_font(10.5),
                            TextColor(TEXT_DIM),
                            Node {
                                width: percent(100),
                                padding: UiRect::axes(px(6), px(2)),
                                ..default()
                            },
                        ));
                        right.spawn((
                            Text::new(""),
                            text_font(10.5),
                            TextColor(TEXT_DIM),
                            MenuLabel::NwrStatus,
                            Node {
                                width: percent(100),
                                padding: UiRect::axes(px(6), px(2)),
                                ..default()
                            },
                        ));
                    });
            });

        dialog
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(10),
                margin: UiRect::top(px(10)),
                ..default()
            })
            .with_children(|row| {
                plain_button(row, "OK", MenuAction::Screen(MenuScreen::Main), true);
                row.spawn((
                    Text::new("Esc or Backspace: back.  Tab: back."),
                    text_font(11.0),
                    TextColor(TEXT_DIM),
                ));
            });
    });
}

pub(super) fn build_browser(root: &mut ChildSpawnerCommands, browser: &FolderBrowser) {
    root.spawn(Node {
        width: percent(100),
        height: percent(100),
        flex_direction: FlexDirection::Column,
        padding: UiRect::axes(px(20), px(16)),
        ..default()
    })
    .with_children(|dialog| {
        let zip_mode = browser.mode == BrowserMode::NwrZip;
        dialog_title(dialog, if zip_mode { "Choose Track Model zip" } else { "Content" });

        dialog.spawn((
            Text::new(""),
            text_font(12.0),
            TextColor(TEXT_MAIN),
            MenuLabel::BrowserPath,
            Node {
                width: percent(100),
                padding: UiRect::axes(px(6), px(5)),
                margin: UiRect::bottom(px(4)),
                border: UiRect::all(px(1)),
                overflow: Overflow::clip(),
                ..default()
            },
        ));

        dialog.spawn((
            Text::new(""),
            text_font(11.0),
            TextColor(TEXT_DIM),
            MenuLabel::BrowserMessage,
            Node {
                width: percent(100),
                height: px(20),
                overflow: Overflow::clip(),
                ..default()
            },
        ));

        dialog
            .spawn((
                Node {
                    width: percent(100),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    row_gap: px(0),
                    padding: UiRect::all(px(2)),
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(LIST_BG),
                BorderColor::all(Color::srgb(0.50, 0.62, 0.75)),
            ))
            .with_children(|list| {
                if browser.entries.is_empty() {
                    list.spawn((
                        Text::new(if zip_mode {
                            "No folders or zip files to show. Use 'Up one level' or Cancel."
                        } else {
                            "No folders to show. Use 'Up one level' or Cancel."
                        }),
                        text_font(12.0),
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
                    } else if zip_mode {
                        if entry.is_zip {
                            entry.name.clone()
                        } else {
                            format!("{}/", entry.name)
                        }
                    } else {
                        format!("{}{}", entry.path.display(), marker)
                    };
                    row_button(
                        list,
                        &truncate(&name, 120),
                        MenuAction::BrowserEnter(index),
                        index == browser.selected,
                    );
                }
            });

        dialog.spawn((
            Text::new(if zip_mode {
                "Click a folder to open it.  Click a .zip file to choose it.  Up/Down: pick.  Enter: open or choose.  Space: choose.  Backspace: up.  Esc: cancel."
            } else {
                "Click a folder to open it.  Up/Down: pick.  Enter: open.  Space: use this folder.  Backspace: up.  Esc: cancel."
            }),
            text_font(11.0),
            TextColor(TEXT_DIM),
            Node {
                margin: UiRect::top(px(6)),
                ..default()
            },
        ));

        dialog
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::FlexEnd,
                column_gap: px(8),
                margin: UiRect::top(px(8)),
                ..default()
            })
            .with_children(|row| {
                plain_button(row, "Up one level", MenuAction::BrowserUp, false);
                plain_button(
                    row,
                    if zip_mode { "Use this zip" } else { "Use this folder" },
                    MenuAction::BrowserSelect,
                    true,
                );
                plain_button(row, "Cancel", MenuAction::BrowserCancel, false);
            });
    });
}

/// Key Commands page, opened from the start screen and the pause menu.
pub(super) fn build_help(root: &mut ChildSpawnerCommands) {
    let (left_text, right_text) = key_column_texts();
    root.spawn(Node {
        width: percent(100),
        height: percent(100),
        flex_direction: FlexDirection::Column,
        padding: UiRect::axes(px(20), px(16)),
        ..default()
    })
    .with_children(|dialog| {
        dialog_title(dialog, "Help");

        dialog
            .spawn((
                Node {
                    width: percent(100),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Row,
                    column_gap: px(16),
                    padding: UiRect::all(px(12)),
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(LIST_BG),
                BorderColor::all(BORDER),
            ))
            .with_children(|panel| {
                panel
                    .spawn(Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        ..default()
                    })
                    .with_children(|col| {
                        col.spawn((
                            Text::new("Key Commands"),
                            bold_font(13.0),
                            TextColor(TEXT_MAIN),
                        ));
                        col.spawn((
                            Text::new(left_text),
                            text_font(11.0),
                            TextColor(TEXT_MAIN),
                            Node {
                                width: percent(100),
                                ..default()
                            },
                        ));
                    });
                panel
                    .spawn(Node {
                        flex_grow: 1.0,
                        flex_basis: px(0),
                        flex_direction: FlexDirection::Column,
                        row_gap: px(4),
                        ..default()
                    })
                    .with_children(|col| {
                        col.spawn((
                            Text::new(right_text),
                            text_font(11.0),
                            TextColor(TEXT_MAIN),
                            Node {
                                width: percent(100),
                                ..default()
                            },
                        ));
                    });
            });

        dialog
            .spawn(Node {
                width: percent(100),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(10),
                margin: UiRect::top(px(10)),
                ..default()
            })
            .with_children(|row| {
                plain_button(row, "OK", MenuAction::Screen(MenuScreen::Main), true);
                row.spawn((
                    Text::new("Esc: back to the start screen."),
                    text_font(11.0),
                    TextColor(TEXT_DIM),
                ));
            });
    });
}
