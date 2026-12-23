//! OpenRails-style start screen and shared classic Windows-Forms controls.

use bevy::ui_widgets::{ActivateOnPress, Button};

use crate::{route::RouteCatalog, settings::Settings, trains::TrainCatalog};

use super::*;

/// Plain heading, left aligned black text (dialog captions).
pub(super) fn heading(parent: &mut ChildSpawnerCommands, text: &str, size: f32, color: Color) {
    parent.spawn((
        Text::new(text),
        text_font(size),
        TextColor(color),
        Node {
            max_width: percent(100),
            ..default()
        },
        TextLayout::justify(Justify::Left),
    ));
}

fn styled_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    style: ButtonStyle,
    selected: bool,
    width: f32,
    height: f32,
    text_size: f32,
    bold: bool,
) -> Entity {
    let base = match style {
        ButtonStyle::Primary => PRIMARY,
        ButtonStyle::Field => FIELD_BG,
        ButtonStyle::Row => {
            if selected {
                SELECTED
            } else {
                LIST_BG
            }
        }
        ButtonStyle::Backdrop => Color::srgba(0.0, 0.0, 0.0, 0.001),
        ButtonStyle::Button => BUTTON,
    };
    parent
        .spawn((
            Button,
            ActivateOnPress,
            MenuButton {
                action,
                style,
                selected,
            },
            Node {
                width: if style == ButtonStyle::Field || style == ButtonStyle::Row {
                    percent(100)
                } else {
                    Val::Auto
                },
                min_width: if style == ButtonStyle::Field || style == ButtonStyle::Row {
                    Val::Auto
                } else {
                    px(width)
                },
                height: px(height),
                padding: match style {
                    ButtonStyle::Field | ButtonStyle::Row => UiRect::ZERO,
                    _ => UiRect::axes(px(10), px(2)),
                },
                justify_content: match style {
                    ButtonStyle::Row => JustifyContent::FlexStart,
                    _ => JustifyContent::Center,
                },
                align_items: AlignItems::Center,
                border: if style == ButtonStyle::Row {
                    UiRect::ZERO
                } else {
                    UiRect::all(px(1))
                },
                flex_shrink: 0.0,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(base),
            BorderColor::all(if style == ButtonStyle::Field {
                Color::srgb(0.50, 0.62, 0.75)
            } else {
                BUTTON_BORDER
            }),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                if bold {
                    bold_font(text_size)
                } else {
                    text_font(text_size)
                },
                TextColor(if selected {
                    Color::srgb(1.0, 1.0, 1.0)
                } else {
                    TEXT_MAIN
                }),
                if style == ButtonStyle::Row {
                    Node {
                        margin: UiRect::left(px(6)),
                        ..default()
                    }
                } else {
                    Node::default()
                },
                TextLayout::justify(Justify::Left),
            ));
        })
        .id()
}

pub(super) fn plain_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    primary: bool,
) -> Entity {
    styled_button(
        parent,
        label,
        action,
        if primary {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Button
        },
        false,
        if primary { 108.0 } else { 92.0 },
        if primary { 36.0 } else { 26.0 },
        13.0,
        primary,
    )
}

pub(super) fn small_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
) -> Entity {
    styled_button(
        parent,
        label,
        action,
        ButtonStyle::Button,
        false,
        24.0,
        23.0,
        12.0,
        false,
    )
}

/// Full-width classic button used in dialogs.
pub(super) fn panel_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    primary: bool,
) -> Entity {
    styled_button(
        parent,
        label,
        action,
        if primary {
            ButtonStyle::Primary
        } else {
            ButtonStyle::Button
        },
        false,
        92.0,
        27.0,
        12.5,
        primary,
    )
}

/// Selectable list row. Selected rows get the Windows blue highlight.
pub(super) fn row_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: MenuAction,
    selected: bool,
) -> Entity {
    styled_button(
        parent,
        label,
        action,
        ButtonStyle::Row,
        selected,
        0.0,
        24.0,
        12.5,
        false,
    )
}

/// Shared field face in the Windows combo box look: current choice on the
/// left and the arrow button on the right. `action` either opens the real
/// drop-down list or cycles a plain field.
fn field_face(
    parent: &mut ChildSpawnerCommands,
    caption: &str,
    label: MenuLabel,
    action: MenuAction,
) -> Entity {
    parent
        .spawn(Node {
            width: px(340),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|row| {
            row.spawn((Text::new(caption), text_font(12.0), TextColor(TEXT_MAIN)));
            row.spawn((
                Button,
                ActivateOnPress,
                MenuButton {
                    action,
                    style: ButtonStyle::Field,
                    selected: false,
                },
                Node {
                    width: percent(100),
                    height: px(24),
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(FIELD_BG),
                BorderColor::all(Color::srgb(0.50, 0.62, 0.75)),
            ))
            .with_children(|field| {
                field.spawn((
                    Text::new(""),
                    text_font(12.0),
                    TextColor(TEXT_MAIN),
                    label,
                    Node {
                        flex_grow: 1.0,
                        margin: UiRect::left(px(5)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                ));
                field
                    .spawn((
                        Node {
                            width: px(19),
                            height: percent(100),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border: UiRect::left(px(1)),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        BackgroundColor(BUTTON),
                        BorderColor::all(BUTTON_BORDER),
                    ))
                    .with_children(|arrow| {
                        arrow.spawn((Text::new("▾"), text_font(9.0), TextColor(TEXT_MAIN)));
                    });
            });
        })
        .id()
}

/// Plain field that cycles its value on click (Time and Weather).
fn cycle_row(
    parent: &mut ChildSpawnerCommands,
    caption: &str,
    label: MenuLabel,
    action: MenuAction,
) {
    field_face(parent, caption, label, action);
}

/// Real drop-down field: the field opens a list of every choice.
fn combo_row(
    parent: &mut ChildSpawnerCommands,
    caption: &str,
    field: combo::ComboField,
    label: MenuLabel,
    combos: &combo::ComboState,
) {
    parent
        .spawn(Node {
            width: px(340),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|row| {
            row.spawn((Text::new(caption), text_font(12.0), TextColor(TEXT_MAIN)));
            row.spawn((
                Button,
                ActivateOnPress,
                MenuButton {
                    action: MenuAction::OpenCombo(field),
                    style: ButtonStyle::Field,
                    selected: false,
                },
                Node {
                    width: percent(100),
                    height: px(24),
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(FIELD_BG),
                BorderColor::all(Color::srgb(0.50, 0.62, 0.75)),
            ))
            .with_children(|field_node| {
                field_node.spawn((
                    Text::new(""),
                    text_font(12.0),
                    TextColor(TEXT_MAIN),
                    label,
                    Node {
                        flex_grow: 1.0,
                        margin: UiRect::left(px(5)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                ));
                field_node
                    .spawn((
                        Node {
                            width: px(19),
                            height: percent(100),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border: UiRect::left(px(1)),
                            flex_shrink: 0.0,
                            ..default()
                        },
                        BackgroundColor(BUTTON),
                        BorderColor::all(BUTTON_BORDER),
                    ))
                    .with_children(|arrow| {
                        arrow.spawn((Text::new("▾"), text_font(9.0), TextColor(TEXT_MAIN)));
                    });
            });

            if combos.open == Some(field) {
                let items = combos.items(field);
                let len = items.len();
                let start = combos.scroll.min(len.saturating_sub(1));
                let end = (start + combo::COMBO_ROWS).min(len);
                row.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(43),
                        width: percent(100),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(px(2)),
                        border: UiRect::all(px(1)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BackgroundColor(LIST_BG),
                    BorderColor::all(Color::srgb(0.50, 0.62, 0.75)),
                    GlobalZIndex(20),
                ))
                .with_children(|list| {
                    if items.is_empty() {
                        list.spawn((
                            Text::new("No choices"),
                            text_font(12.0),
                            TextColor(TEXT_DIM),
                            Node {
                                margin: UiRect::axes(px(6), px(3)),
                                ..default()
                            },
                        ));
                    }
                    for index in start..end {
                        let label = truncate(&items[index].label, 56);
                        styled_button(
                            list,
                            &label,
                            MenuAction::PickCombo(index),
                            ButtonStyle::Row,
                            index == combos.selected,
                            0.0,
                            24.0,
                            12.5,
                            false,
                        );
                    }
                });
            }
        });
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
        padding: UiRect::axes(px(6), px(3)),
        ..default()
    }
}

pub(super) fn label_cell(parent: &mut ChildSpawnerCommands, text: &str, width: f32) {
    parent.spawn((
        Text::new(text.to_string()),
        text_font(12.0),
        TextColor(TEXT_MAIN),
        Node {
            width: px(width),
            flex_shrink: 0.0,
            ..default()
        },
    ));
}

fn details_line(parent: &mut ChildSpawnerCommands, label: MenuLabel, bold: bool, size: f32) {
    parent.spawn((
        Text::new(""),
        if bold {
            bold_font(size)
        } else {
            text_font(size)
        },
        TextColor(TEXT_MAIN),
        TextLayout::justify(Justify::Left),
        label,
        Node {
            width: percent(100),
            ..default()
        },
    ));
}

/// OpenRails MainForm layout: labels and drop-down style fields on the left,
/// a white details panel on the right, and the Start / Options / Content
/// buttons along the bottom.
pub(super) fn build_main(
    root: &mut ChildSpawnerCommands,
    _settings: &Settings,
    _routes: &RouteCatalog,
    _trains: &TrainCatalog,
    combos: &combo::ComboState,
) {
    // Full-screen click catcher: a click anywhere outside the open list
    // closes it. It sits above the form but below the list.
    if combos.open.is_some() {
        root.spawn((
            Button,
            ActivateOnPress,
            MenuButton {
                action: MenuAction::DismissCombo,
                style: ButtonStyle::Backdrop,
                selected: false,
            },
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.001)),
            GlobalZIndex(5),
        ));
    }
    root.spawn(Node {
        width: percent(100),
        height: percent(100),
        flex_direction: FlexDirection::Column,
        padding: UiRect::axes(px(18), px(16)),
        row_gap: px(10),
        ..default()
    })
    .with_children(|form| {
        form.spawn(Node {
            width: percent(100),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Stretch,
            column_gap: px(14),
            ..default()
        })
        .with_children(|cols| {
            // Left column: route, activity, train and the old OpenRails
            // starting fields, in the same order and wording.
            cols.spawn(Node {
                width: px(340),
                flex_direction: FlexDirection::Column,
                row_gap: px(7),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|left| {
                combo_row(left, "Route:", combo::ComboField::Route, MenuLabel::RouteName, combos);
                combo_row(
                    left,
                    "Activity:",
                    combo::ComboField::Activity,
                    MenuLabel::ActivityName,
                    combos,
                );
                combo_row(
                    left,
                    "Locomotive / consist:",
                    combo::ComboField::Train,
                    MenuLabel::TrainName,
                    combos,
                );
                combo_row(
                    left,
                    "Starting at:",
                    combo::ComboField::Start,
                    MenuLabel::StartPoint,
                    combos,
                );
                combo_row(
                    left,
                    "Heading to:",
                    combo::ComboField::Heading,
                    MenuLabel::Direction,
                    combos,
                );
                cycle_row(left, "Time:", MenuLabel::TimeOfDay, MenuAction::TimeStep(1));
                cycle_row(left, "Weather:", MenuLabel::Weather, MenuAction::CycleWeather(1));

                left.spawn((
                    Text::new("Click a box to open its list.  Up/Down: move.  Enter: pick.  Esc: close.  Type a letter: jump.  Left/Right: route.  M: activity.  [ / ]: start.  V: direction."),
                    text_font(11.0),
                    TextColor(TEXT_DIM),
                    Node {
                        margin: UiRect::top(px(6)),
                        width: percent(100),
                        ..default()
                    },
                ));
            });

            // Right column: white details panel, plain rows, thin border.
            cols.spawn((
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    height: percent(100),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    padding: UiRect::all(px(10)),
                    border: UiRect::all(px(1)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(LIST_BG),
                BorderColor::all(BORDER),
            ))
            .with_children(|details| {
                details_line(details, MenuLabel::DetailsRouteTitle, true, 13.0);
                details_line(details, MenuLabel::DetailsRouteDesc, false, 12.5);
                details_line(details, MenuLabel::DetailsActivityTitle, true, 13.0);
                details_line(details, MenuLabel::DetailsActivityDesc, false, 12.5);
                details_line(details, MenuLabel::DetailsTrainTitle, true, 13.0);
                details_line(details, MenuLabel::DetailsTrainDesc, false, 12.5);
                details_line(details, MenuLabel::DetailsTrainSpecs, false, 12.5);
                details_line(details, MenuLabel::DetailsPath, false, 12.5);
                details_line(details, MenuLabel::DetailsContent, false, 12.0);
            });
        });

        // Bottom bar: brand on the left, OpenRails main buttons on the right.
        form.spawn(Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FlexEnd,
            column_gap: px(8),
            ..default()
        })
        .with_children(|bar| {
            bar.spawn(Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                row_gap: px(1),
                ..default()
            })
            .with_children(|brand| {
                brand.spawn((
                    Text::new("linux-trainsim"),
                    bold_font(18.0),
                    TextColor(Color::srgb(0.50, 0.50, 0.50)),
                ));
                brand.spawn((
                    Text::new(""),
                    text_font(10.5),
                    TextColor(TEXT_DIM),
                    MenuLabel::ResumeInfo,
                ));
            });
            plain_button(
                bar,
                "Key Commands",
                MenuAction::Screen(MenuScreen::Help),
                false,
            );
            plain_button(bar, "Content...", MenuAction::BrowseFolder, false);
            plain_button(
                bar,
                "Options...",
                MenuAction::Screen(MenuScreen::Settings),
                false,
            );
            plain_button(bar, "Resume/ Replay...", MenuAction::ResumeSaved, false);
            plain_button(bar, "Open World Mode", MenuAction::OpenWorldMap, false);
            plain_button(bar, "Start", MenuAction::Start, true);
        });

        form.spawn((
            Text::new("Enter: Start   F2: Options   F1: Key Commands   F9: Resume/ Replay...   Esc: Quit"),
            text_font(10.5),
            TextColor(TEXT_DIM),
        ));
    });
}
