//! Quiet OpenRails-style driving display.
//!
//! OpenRails draws the in-game HUD as small outlined Arial text in the corner
//! of the view, with no boxes or cards. This display does the same: a short
//! left-aligned column in the top-left corner with speed, throttle, brake,
//! direction, time, speed limit and the next signal. It stays out of the
//! middle of the view. One message line at the bottom carries notices such as
//! "Route ready" and "Cab not found" instead of a pop-up window.

use bevy::prelude::*;

use crate::{
    route::TrackPath,
    save::SessionClock,
    settings::{Settings, UiHidden},
    signals::{AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
    ui_theme::{bold_font, text_font},
};

#[derive(Component)]
pub struct HudRoot;

#[derive(Component)]
pub struct MessageLineRoot;

#[derive(Component)]
pub struct MessageLineText;

#[derive(Component)]
pub(crate) enum HudField {
    Speed,
    Throttle,
    Brake,
    Direction,
    Time,
    Limit,
    Signal,
    Warning,
    Notice,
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

fn shadow() -> TextShadow {
    TextShadow {
        offset: Vec2::new(1.0, 1.0),
        color: Color::srgba(0.0, 0.0, 0.0, 0.85),
    }
}

fn hud_row(parent: &mut ChildSpawnerCommands, caption: &str, value: &str, field: HudField) {
    parent
        .spawn(Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(8),
            ..default()
        })
        .with_children(|row_cmd| {
            row_cmd.spawn((
                Text::new(caption),
                text_font(12.0),
                TextColor(HUD_DIM),
                shadow(),
                Node {
                    width: px(86),
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            row_cmd.spawn((
                Text::new(value),
                bold_font(13.0),
                TextColor(HUD_TEXT),
                shadow(),
                field,
            ));
        });
}

pub fn setup_hud(mut commands: Commands, _track: Res<TrackPath>) {
    // One small text column, top left, no background panel.
    commands
        .spawn((
            HudRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                top: px(10),
                flex_direction: FlexDirection::Column,
                row_gap: px(1),
                ..default()
            },
            Visibility::Inherited,
        ))
        .with_children(|hud| {
            hud_row(hud, "SPEED", "0 km/h", HudField::Speed);
            hud_row(hud, "THROTTLE", "0 %", HudField::Throttle);
            hud_row(hud, "BRAKE", "0 %", HudField::Brake);
            hud_row(hud, "DIRECTION", "Forward", HudField::Direction);
            hud_row(hud, "TIME", "00:00:00", HudField::Time);
            hud_row(hud, "LIMIT", "--", HudField::Limit);
            hud_row(hud, "SIGNAL", "None", HudField::Signal);
            // Only shown when there is something to say; no blank captions.
            hud.spawn((
                Text::new(""),
                bold_font(13.0),
                TextColor(HUD_RED),
                shadow(),
                HudField::Warning,
            ));
            hud.spawn((
                Text::new(""),
                text_font(12.0),
                TextColor(HUD_AMBER),
                shadow(),
                HudField::Notice,
            ));
        });

    // Single message line at the bottom, plain outlined text, no box.
    commands
        .spawn((
            MessageLineRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                right: px(0),
                bottom: px(14),
                justify_content: JustifyContent::Center,
                ..default()
            },
            Visibility::Inherited,
        ))
        .with_children(|line| {
            line.spawn((
                MessageLineText,
                Text::new(""),
                text_font(13.5),
                TextColor(HUD_TEXT),
                shadow(),
                TextLayout::justify(Justify::Center),
                Visibility::Hidden,
            ));
        });
}

pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    clock: Res<SessionClock>,
    mut fields: Query<(&mut Text, &mut TextColor, &HudField)>,
) {
    let speed_kmh = state.speed_kmh();
    let current_limit = track.speed_limit_at(state.s_front).limit_kmh;
    let excess = speed_kmh - current_limit;

    let speed_text = format!("{speed_kmh:.0} km/h");
    let throttle_text = format!("{:.0} %", state.throttle_fraction() * 100.0);
    let brake_text = format!("{:.0} %", state.brake_fraction() * 100.0);
    let direction_text = match state.reverser {
        Reverser::Forward => "Forward",
        Reverser::Neutral => "Neutral",
        Reverser::Reverse => "Reverse",
    }
    .to_string();

    // OpenRails shows the in-game clock as HH:MM:SS.
    let hours = (settings.time_of_day + clock.elapsed_s as f32 / 3600.0).rem_euclid(24.0);
    let secs = (hours * 3600.0).floor() as u32 % (24 * 3600);
    let time_text = format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60);

    let limit_text = if current_limit > 0.0 {
        format!("{current_limit:.0} km/h")
    } else {
        "--".to_string()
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

    let warning_text = if excess > 0.5 {
        format!("OVERSPEED  +{excess:.0} km/h")
    } else {
        String::new()
    };

    let notice_text = if aws.active {
        "AWS: SUNFLOWER - X".to_string()
    } else {
        signals.notice.clone()
    };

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
    let throttle_colour = if state.throttle.clamp(0, MAX_THROTTLE) > 0 {
        HUD_TEXT
    } else {
        HUD_DIM
    };
    let brake_colour = if state.brake.clamp(0, MAX_BRAKE) > 0 {
        HUD_TEXT
    } else {
        HUD_DIM
    };

    for (mut text, mut color, field) in &mut fields {
        match field {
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
    mut roots: Query<&mut Visibility, With<HudRoot>>,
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
