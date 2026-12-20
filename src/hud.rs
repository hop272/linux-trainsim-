//! Head-up display: speed, speed limit and next limit, throttle, brake,
//! overspeed warning and a controls hint.

use bevy::prelude::*;

use crate::{
    camera::CameraRig,
    route::TrackPath,
    settings::Settings,
    signals::{Aspect, AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
};

#[derive(Component)]
pub(crate) enum HudField {
    Title,
    SpeedKmh,
    SpeedMph,
    Limit,
    Warning,
    Throttle,
    Brake,
    Signal,
    Switch,
    Aws,
    Status,
    StripSignal,
    StripLimit,
    StripStation,
    StripAws,
}

const PANEL_BG: Color = Color::srgba(0.015, 0.025, 0.045, 0.78);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.74, 0.82);
const ACCENT: Color = Color::srgb(0.95, 0.72, 0.24);
const AMBER: Color = Color::srgb(1.0, 0.62, 0.10);
const RED: Color = Color::srgb(1.0, 0.28, 0.22);

pub fn setup_hud(mut commands: Commands, track: Res<TrackPath>) {
    let title = format!("{}  |  0%", track.name.to_uppercase());

    // Glanceable strip at the top centre: signal, limit, next station, AWS.
    // Large text on a dark panel, built to read at 1080p.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(16),
                left: px(260),
                right: px(260),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                padding: UiRect::axes(px(22), px(10)),
                border_radius: BorderRadius::all(px(14)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|strip| {
            let cells: [(&str, &str, Color, HudField); 4] = [
                ("SIGNAL", "--", TEXT_DIM, HudField::StripSignal),
                ("LIMIT", "--", ACCENT, HudField::StripLimit),
                ("NEXT STATION", "--", TEXT_MAIN, HudField::StripStation),
                ("AWS", "OFF", TEXT_DIM, HudField::StripAws),
            ];
            for (caption, value, colour, field) in cells {
                strip
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        align_items: AlignItems::Center,
                        row_gap: px(2),
                        ..default()
                    })
                    .with_children(|cell| {
                        cell.spawn((
                            Text::new(caption),
                            TextFont::from_font_size(13.0),
                            TextColor(TEXT_DIM),
                        ));
                        cell.spawn((
                            Text::new(value),
                            TextFont::from_font_size(26.0),
                            TextColor(colour),
                            field,
                        ));
                    });
            }
        });

    // Driving panel, bottom left.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(22),
                bottom: px(22),
                width: px(420),
                padding: UiRect {
                    left: px(20),
                    right: px(20),
                    top: px(14),
                    bottom: px(16),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                border_radius: BorderRadius::all(px(14)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new(title),
                TextFont::from_font_size(15.0),
                TextColor(ACCENT),
                HudField::Title,
            ));

            // Big speed readout in km/h.
            panel
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Baseline,
                    column_gap: px(8),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new("0"),
                        TextFont::from_font_size(58.0),
                        TextColor(TEXT_MAIN),
                        HudField::SpeedKmh,
                    ));
                    row.spawn((
                        Text::new("km/h"),
                        TextFont::from_font_size(22.0),
                        TextColor(TEXT_DIM),
                    ));
                });

            panel.spawn((
                Text::new("0 mph"),
                TextFont::from_font_size(25.0),
                TextColor(TEXT_MAIN),
                Node {
                    margin: UiRect {
                        bottom: px(4),
                        ..default()
                    },
                    ..default()
                },
                HudField::SpeedMph,
            ));

            // Current limit and the next change ahead.
            panel.spawn((
                Text::new("LIMIT  100 km/h   |   NEXT  --"),
                TextFont::from_font_size(21.0),
                TextColor(ACCENT),
                HudField::Limit,
            ));
            panel.spawn((
                Text::new(""),
                TextFont::from_font_size(22.0),
                TextColor(AMBER),
                Node {
                    margin: UiRect {
                        bottom: px(4),
                        ..default()
                    },
                    ..default()
                },
                HudField::Warning,
            ));
            panel.spawn((
                Text::new("SIGNAL  --"),
                TextFont::from_font_size(20.0),
                TextColor(TEXT_DIM),
                HudField::Signal,
            ));
            panel.spawn((
                Text::new("SWITCH  none"),
                TextFont::from_font_size(17.0),
                TextColor(TEXT_DIM),
                HudField::Switch,
            ));
            panel.spawn((
                Text::new(""),
                TextFont::from_font_size(18.0),
                TextColor(Color::srgb(1.0, 0.85, 0.10)),
                HudField::Aws,
            ));

            panel.spawn((
                Text::new("THROTTLE  [........]  0/8"),
                TextFont::from_font_size(19.0),
                TextColor(ACCENT),
                HudField::Throttle,
            ));
            panel.spawn((
                Text::new("BRAKE     [.....]     0/5"),
                TextFont::from_font_size(19.0),
                TextColor(Color::srgb(0.96, 0.56, 0.52)),
                HudField::Brake,
            ));
            panel.spawn((
                Text::new("FWD  |  Grade +0.0%  |  Chase cam"),
                TextFont::from_font_size(15.0),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect {
                        top: px(6),
                        ..default()
                    },
                    ..default()
                },
                HudField::Status,
            ));
        });

    // Controls hint, top right.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(22),
                top: px(22),
                padding: UiRect {
                    left: px(16),
                    right: px(18),
                    top: px(12),
                    bottom: px(14),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                border_radius: BorderRadius::all(px(12)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("CONTROLS"),
                TextFont::from_font_size(14.0),
                TextColor(ACCENT),
            ));
            panel.spawn((
                Text::new(
                    "W / Up      throttle up\n\
                     S / Down    throttle down\n\
                     A / Left    brake release\n\
                     D / Right   brake apply\n\
                     R           reverser\n\
                     C           cab / chase\n\
                     1-6         views: cab, chase, side,\n\
                                 overhead, trackside, free\n\
                     right mouse look / orbit, wheel zoom\n\
                     B           snap chase behind train\n\
                     T           next trackside spot\n\
                     Free cam: I/K fly along line, J/L\n\
                     strafe, Q/E down/up, Shift fast,\n\
                     N next station, M next speed sign\n\
                     G           set next switch on / off\n\
                     F7 / F8     time of day - / +\n\
                     Y           weather: clear, rain, fog\n\
                     X           cancel AWS warning\n\
                     Esc         pause (save / resume)",
                ),
                TextFont::from_font_size(15.0),
                TextColor(TEXT_DIM),
            ));
        });
}

pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    camera_rig: Res<CameraRig>,
    settings: Res<Settings>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    mut fields: Query<(&mut Text, &mut TextColor, &HudField)>,
) {
    let grade = track
        .sample((state.s_front - state.loco_center_offset).max(0.0))
        .grade_percent;
    let progress = (state.s_front / track.length.max(1.0) * 100.0).clamp(0.0, 100.0);

    let at_front_limit = state.s_front >= track.length - 0.05;
    let at_rear_limit = state.s_front <= state.lower_bound() + 0.05;

    let status = if at_front_limit && state.throttle > 0 && state.reverser != Reverser::Reverse {
        format!(
            "END OF LINE  |  {}  |  {}",
            state.reverser.label(),
            camera_rig.mode.label()
        )
    } else if at_rear_limit && state.throttle > 0 && state.reverser != Reverser::Forward {
        format!(
            "START OF LINE  |  {}  |  {}",
            state.reverser.label(),
            camera_rig.mode.label()
        )
    } else {
        format!(
            "{}  |  Grade {:+.1}%  |  {}",
            state.reverser.label(),
            grade,
            camera_rig.mode.label()
        )
    };

    let throttle_on = state.throttle.clamp(0, MAX_THROTTLE) as usize;
    let throttle_bar = format!(
        "[{}{}]",
        "#".repeat(throttle_on),
        ".".repeat(MAX_THROTTLE as usize - throttle_on)
    );
    let brake_on = state.brake.clamp(0, MAX_BRAKE) as usize;
    let brake_bar = format!(
        "[{}{}]",
        "#".repeat(brake_on),
        ".".repeat(MAX_BRAKE as usize - brake_on)
    );

    // Speed limits: current zone and the next change in the travel direction.
    let current_limit = track.speed_limit_at(state.s_front).limit_kmh;
    let next = if state.reverser == Reverser::Reverse {
        track
            .speed_limits
            .iter()
            .rev()
            .find(|limit| limit.at_m < state.s_front - 0.5)
            .map(|limit| {
                (
                    state.s_front - limit.at_m,
                    limit.limit_kmh,
                    limit.label.clone(),
                )
            })
    } else {
        track.next_speed_limit(state.s_front).map(|limit| {
            (
                limit.at_m - state.s_front,
                limit.limit_kmh,
                limit.label.clone(),
            )
        })
    };
    let limit_text = match next {
        Some((distance, limit, _)) => format!(
            "LIMIT  {current_limit:.0} km/h   |   NEXT {limit:.0} in {:.0} m",
            distance.max(0.0)
        ),
        None => format!("LIMIT  {current_limit:.0} km/h   |   NEXT none on this line"),
    };
    let speed_kmh = state.speed_kmh();
    let excess = speed_kmh - current_limit;
    let warning_text = if excess > 0.5 {
        if excess > 5.0 {
            format!(
                "OVERSPEED  +{excess:.0} km/h  ({})",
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

    // Signal ahead, the next switch and the AWS / switch notice lines.
    let signal_text = match (signals.next_index, signals.next_aspect) {
        (Some(index), Some(aspect)) => format!(
            "SIGNAL  {}  in {:.0} m  ({} of {})",
            aspect.label().to_uppercase(),
            signals.next_distance_m.max(0.0),
            index + 1,
            track.signals.len()
        ),
        _ => "SIGNAL  none ahead on this line".to_string(),
    };
    let signal_colour = signals.next_aspect.map(Aspect::colour).unwrap_or(TEXT_DIM);
    let strip_signal = match (signals.next_index, signals.next_aspect) {
        (Some(_), Some(aspect)) => format!(
            "{}  {:.0} m",
            aspect.label().to_uppercase(),
            signals.next_distance_m.max(0.0)
        ),
        _ => "NONE".to_string(),
    };
    let station_text = match track
        .stations
        .iter()
        .find(|station| station.at_m > state.s_front + 5.0)
    {
        Some(station) => format!(
            "{}  {:.0} m",
            station.name.to_uppercase(),
            (station.at_m - state.s_front).max(0.0)
        ),
        None => "LINE END".to_string(),
    };
    let strip_aws = if aws.active {
        "SUNFLOWER - X".to_string()
    } else if settings.aws_enabled {
        "ON".to_string()
    } else {
        "OFF".to_string()
    };
    let strip_aws_colour = if aws.active {
        Color::srgb(1.0, 0.85, 0.10)
    } else if settings.aws_enabled {
        TEXT_MAIN
    } else {
        TEXT_DIM
    };
    let switch_text = match &signals.next_switch {
        Some((name, distance, branch)) => format!(
            "SWITCH  {name} in {:.0} m  [{}]  (G to change)",
            distance.max(0.0),
            if *branch { "BRANCH" } else { "NORMAL" }
        ),
        None => "SWITCH  none on this line".to_string(),
    };
    let aws_text = if aws.active {
        "AWS  SUNFLOWER  - press X to cancel".to_string()
    } else if !signals.notice.is_empty() {
        signals.notice.clone()
    } else if settings.aws_enabled {
        "AWS  on  (no warning now)".to_string()
    } else {
        String::new()
    };

    for (mut text, mut color, field) in &mut fields {
        match field {
            HudField::Title => {
                text.0 = format!(
                    "{}  |  {}  |  {:.0}%  |  {}",
                    track.name.to_uppercase(),
                    state.train.number,
                    progress,
                    settings.drive_mode.label()
                );
            }
            HudField::SpeedKmh => {
                text.0 = format!("{speed_kmh:.0}");
                color.0 = if excess > 5.0 {
                    RED
                } else if excess > 0.5 {
                    AMBER
                } else {
                    TEXT_MAIN
                };
            }
            HudField::SpeedMph => text.0 = format!("{:.0} mph", state.speed_mph()),
            HudField::Limit => text.0 = limit_text.clone(),
            HudField::Warning => {
                text.0 = warning_text.clone();
                color.0 = if excess > 5.0 { RED } else { AMBER };
            }
            HudField::Throttle => {
                text.0 = format!("THROTTLE  {throttle_bar}  {throttle_on}/{MAX_THROTTLE}");
            }
            HudField::Brake => {
                text.0 = format!("BRAKE     {brake_bar}     {brake_on}/{MAX_BRAKE}");
            }
            HudField::Signal => {
                text.0 = signal_text.clone();
                color.0 = signal_colour;
            }
            HudField::Switch => {
                text.0 = switch_text.clone();
                color.0 = if signals
                    .next_switch
                    .as_ref()
                    .is_some_and(|(_, _, branch)| *branch)
                {
                    AMBER
                } else {
                    TEXT_DIM
                };
            }
            HudField::Aws => text.0 = aws_text.clone(),
            HudField::Status => text.0 = status.clone(),
            HudField::StripSignal => {
                text.0 = strip_signal.clone();
                color.0 = signal_colour;
            }
            HudField::StripLimit => {
                text.0 = format!("{current_limit:.0} km/h");
                color.0 = if excess > 5.0 {
                    RED
                } else if excess > 0.5 {
                    AMBER
                } else {
                    ACCENT
                };
            }
            HudField::StripStation => text.0 = station_text.clone(),
            HudField::StripAws => {
                text.0 = strip_aws.clone();
                color.0 = strip_aws_colour;
            }
        }
    }
}
