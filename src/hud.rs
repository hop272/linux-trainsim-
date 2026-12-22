//! Head-up display: speed, speed limit and next limit, throttle, brake,
//! overspeed warning and a compact controls hint.
//!
//! The layout keeps the middle of the screen clear. One slim strip at the top
//! holds signal, limit, next station and AWS. One small panel at the bottom
//! left holds speed, throttle, brake, switch and status. The controls hint is
//! a small card at the top right. No value is repeated between panels.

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
    Warning,
    Throttle,
    Brake,
    Switch,
    Notice,
    Status,
    Forces,
    StripSignal,
    StripLimit,
    StripStation,
    StripAws,
}

const PANEL_BG: Color = Color::srgba(0.015, 0.025, 0.045, 0.74);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.74, 0.82);
const ACCENT: Color = Color::srgb(0.95, 0.72, 0.24);
const AMBER: Color = Color::srgb(1.0, 0.62, 0.10);
const RED: Color = Color::srgb(1.0, 0.28, 0.22);

pub fn setup_hud(mut commands: Commands, track: Res<TrackPath>) {
    let title = format!("{}  |  0%", track.name.to_uppercase());

    // Slim top strip, centred. It stays above the view and leaves the middle
    // of the screen clear. Each value appears here only once.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(10),
                left: px(280),
                right: px(280),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                padding: UiRect::axes(px(16), px(6)),
                border_radius: BorderRadius::all(px(10)),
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
                        row_gap: px(1),
                        ..default()
                    })
                    .with_children(|cell| {
                        cell.spawn((
                            Text::new(caption),
                            TextFont::from_font_size(10.5),
                            TextColor(TEXT_DIM),
                        ));
                        cell.spawn((
                            Text::new(value),
                            TextFont::from_font_size(18.0),
                            TextColor(colour),
                            field,
                        ));
                    });
            }
        });

    // Compact driving panel, bottom left. No limit, signal, station or AWS
    // value here: those live in the top strip only.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                bottom: px(12),
                width: px(272),
                padding: UiRect {
                    left: px(10),
                    right: px(10),
                    top: px(7),
                    bottom: px(8),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(1),
                overflow: Overflow::clip(),
                border_radius: BorderRadius::all(px(9)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new(title),
                TextFont::from_font_size(11.0),
                TextColor(ACCENT),
                HudField::Title,
            ));

            // One speed readout in km/h.
            panel
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Baseline,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new("0"),
                        TextFont::from_font_size(38.0),
                        TextColor(TEXT_MAIN),
                        HudField::SpeedKmh,
                    ));
                    row.spawn((
                        Text::new("km/h"),
                        TextFont::from_font_size(14.0),
                        TextColor(TEXT_DIM),
                    ));
                });

            panel.spawn((
                Text::new(""),
                TextFont::from_font_size(13.0),
                TextColor(AMBER),
                HudField::Warning,
            ));
            panel.spawn((
                Text::new("THROTTLE  [........]  0/8"),
                TextFont::from_font_size(14.0),
                TextColor(ACCENT),
                HudField::Throttle,
            ));
            panel.spawn((
                Text::new("BRAKE     [.....]     0/5"),
                TextFont::from_font_size(14.0),
                TextColor(Color::srgb(0.96, 0.56, 0.52)),
                HudField::Brake,
            ));
            panel.spawn((
                Text::new("SWITCH  none"),
                TextFont::from_font_size(11.5),
                TextColor(TEXT_DIM),
                HudField::Switch,
            ));
            panel.spawn((
                Text::new(""),
                TextFont::from_font_size(11.5),
                TextColor(AMBER),
                HudField::Notice,
            ));
            panel.spawn((
                Text::new("FORCES  trac 0 kN  brk 0 kN  cyl 0 psi"),
                TextFont::from_font_size(10.5),
                TextColor(TEXT_DIM),
                HudField::Forces,
            ));
            panel.spawn((
                Text::new("FWD  |  Grade +0.0%  |  Chase cam"),
                TextFont::from_font_size(11.0),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect {
                        top: px(2),
                        ..default()
                    },
                    ..default()
                },
                HudField::Status,
            ));
        });

    // Small controls card, top right, below the top strip. Short plain
    // lines keep it out of the way of the view. Only ASCII text is used so
    // the default font never draws missing-glyph boxes.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                top: px(66),
                width: px(170),
                padding: UiRect {
                    left: px(8),
                    right: px(8),
                    top: px(5),
                    bottom: px(6),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                border_radius: BorderRadius::all(px(8)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("CONTROLS"),
                TextFont::from_font_size(9.5),
                TextColor(ACCENT),
            ));
            panel.spawn((
                Text::new(
                    "W/S throttle | A/D brake\n\
                     R reverser | Space horn\n\
                     H bell | O mute | -/= vol\n\
                     F4 sounds | 1-6 views\n\
                     C cab/chase | B snap | Esc pause",
                ),
                TextFont::from_font_size(9.5),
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
    let strip_limit = match next {
        Some((distance, limit, _)) => format!(
            "{current_limit:.0} km/h  ›  {limit:.0} in {:.0} m",
            distance.max(0.0)
        ),
        None => format!("{current_limit:.0} km/h"),
    };
    let speed_kmh = state.speed_kmh();
    let excess = speed_kmh - current_limit;
    let lead_car = state.runtime.cars.first();
    let slip_or_skid = if state.runtime.any_wheel_slip {
        "WHEEL SLIP"
    } else if state.runtime.any_brake_skid {
        "BRAKE SKID"
    } else {
        ""
    };
    let mut warning_text = if excess > 0.5 {
        if excess > 5.0 {
            format!(
                "OVERSPEED +{excess:.0} km/h ({})",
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
    if !slip_or_skid.is_empty() {
        if warning_text.is_empty() {
            warning_text = slip_or_skid.to_string();
        } else {
            warning_text = format!("{warning_text}  |  {slip_or_skid}");
        }
    }
    let forces_text = if let Some(car) = lead_car {
        let coupler = car.coupler_force_n / 1000.0;
        format!(
            "FORCES  trac {:.0} kN  brk {:.0} kN  grav {:.0} kN  res {:.0} kN  curve {:.0} kN  cpl {:.0} kN  cyl {:.0}/{:.0} psi  pipe {:.0} psi  {}",
            car.traction_force_n / 1000.0,
            car.brake_force_n / 1000.0,
            car.gravity_force_n / 1000.0,
            car.resistance_force_n / 1000.0,
            car.curve_force_n / 1000.0,
            coupler,
            state.runtime.air.brake_cylinder_psi(0),
            car.physics.max_cylinder_pressure_psi,
            state.runtime.air.brake_pipe_psi(0),
            state.runtime.weather.name(),
        )
    } else {
        "FORCES  no vehicle".to_string()
    };

    // Top strip values. Signal, limit, station and AWS appear only here.
    let strip_signal = match (signals.next_index, signals.next_aspect) {
        (Some(_), Some(aspect)) => format!(
            "{}  {:.0} m",
            aspect.label().to_uppercase(),
            signals.next_distance_m.max(0.0)
        ),
        _ => "NONE".to_string(),
    };
    let signal_colour = signals.next_aspect.map(Aspect::colour).unwrap_or(TEXT_DIM);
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
        "SUNFLOWER · X".to_string()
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

    // Bottom panel values. These are not shown in the top strip.
    let switch_text = match &signals.next_switch {
        Some((name, distance, branch)) => format!(
            "SWITCH {name}  {:.0} m  [{}]  (G)",
            distance.max(0.0),
            if *branch { "BRANCH" } else { "NORMAL" }
        ),
        None => "SWITCH  none".to_string(),
    };
    // The AWS warning itself is in the top strip, so only show a switch
    // notice here. It avoids repeating the same information.
    let notice_text = if aws.active {
        String::new()
    } else {
        signals.notice.clone()
    };

    for (mut text, mut color, field) in &mut fields {
        match field {
            HudField::Title => {
                // One short line only. Signal, limit and station live in the
                // top strip and are not repeated here.
                text.0 = format!(
                    "{}  |  {}  |  {:.0}%",
                    track.name.to_uppercase(),
                    state.train.number,
                    progress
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
            HudField::Warning => {
                text.0 = warning_text.clone();
                color.0 = if excess > 5.0 { RED } else { AMBER };
            }
            HudField::Throttle => {
                text.0 = format!("THROTTLE {throttle_bar} {throttle_on}/{MAX_THROTTLE}");
            }
            HudField::Brake => {
                text.0 = format!("BRAKE    {brake_bar} {brake_on}/{MAX_BRAKE}");
            }
            HudField::Forces => {
                text.0 = forces_text.clone();
                color.0 = if state.runtime.any_wheel_slip || state.runtime.any_brake_skid {
                    AMBER
                } else {
                    TEXT_DIM
                };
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
            HudField::Notice => text.0 = notice_text.clone(),
            HudField::Status => text.0 = status.clone(),
            HudField::StripSignal => {
                text.0 = strip_signal.clone();
                color.0 = signal_colour;
            }
            HudField::StripLimit => {
                text.0 = strip_limit.clone();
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
