//! Head-up display: speed, speed limit and next limit, throttle, brake,
//! overspeed warning, in-game clock, FPS counter, route mini map, compass,
//! electric supply warning and a compact controls hint.
//!
//! The layout keeps the middle of the screen clear. One slim strip at the top
//! holds signal, limit, next station, time and AWS. One small panel at the
//! bottom left holds speed, throttle, brake, switch and status. The controls
//! hint is small plain text at the top right. The route mini map and compass
//! sit at the bottom right. No value is repeated between panels.

use bevy::prelude::*;

use crate::{
    camera::CameraRig,
    route::TrackPath,
    settings::{Settings, format_time_of_day},
    signals::{Aspect, AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
    trains::TrainKind,
};

#[derive(Component)]
pub(crate) enum HudField {
    Title,
    SpeedKmh,
    Warning,
    Electric,
    Throttle,
    Brake,
    Switch,
    Notice,
    Status,
    StripSignal,
    StripLimit,
    StripStation,
    StripClock,
    StripAws,
    Fps,
    Compass,
}

#[derive(Component)]
pub(crate) struct MapTrainMarker;

#[derive(Component)]
pub(crate) struct CompassNeedle;

#[derive(Component)]
pub(crate) struct FpsRoot;

/// Player HUD options. The FPS counter is off by default and turns on with
/// F3. Z overrides the electric supply warning for electric trains.
#[derive(Resource, Debug, Clone)]
pub struct HudState {
    pub show_fps: bool,
    pub fps: f32,
    pub electric_override: bool,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            show_fps: false,
            fps: 0.0,
            electric_override: false,
        }
    }
}

const PANEL_BG: Color = Color::srgba(0.015, 0.025, 0.045, 0.74);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.74, 0.82);
const ACCENT: Color = Color::srgb(0.95, 0.72, 0.24);
const AMBER: Color = Color::srgb(1.0, 0.62, 0.10);
const RED: Color = Color::srgb(1.0, 0.28, 0.22);

const MAP_W: f32 = 180.0;
const MAP_H: f32 = 112.0;

/// Mini map projection from real route X/Z into map pixels. North is +Z and
/// up on the map; +X is to the left (west), which keeps left curves left.
#[derive(Resource, Debug, Clone)]
pub struct MiniMapGeom {
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
    scale: f32,
    off_x: f32,
    off_y: f32,
}

impl MiniMapGeom {
    fn from_track(track: &TrackPath, width: f32, height: f32) -> Self {
        let count = 160usize;
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        for i in 0..=count {
            let s = track.length * i as f32 / count as f32;
            let p = track.sample(s).position;
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_z = min_z.min(p.z);
            max_z = max_z.max(p.z);
        }
        if !min_x.is_finite() || !min_z.is_finite() {
            min_x = 0.0;
            max_x = 1.0;
            min_z = 0.0;
            max_z = 1.0;
        }
        let pad = 6.0;
        let dx = (max_x - min_x).max(1.0);
        let dz = (max_z - min_z).max(1.0);
        let scale = ((width - pad * 2.0) / dx).min((height - pad * 2.0) / dz);
        let off_x = (width - dx * scale) * 0.5;
        let off_y = (height - dz * scale) * 0.5;
        Self {
            min_x,
            max_x,
            min_z,
            max_z,
            scale,
            off_x,
            off_y,
        }
    }

    fn project(&self, x: f32, z: f32) -> (f32, f32) {
        (
            self.off_x + (self.max_x - x) * self.scale,
            self.off_y + (self.max_z - z) * self.scale,
        )
    }
}

/// Driving keys for the HUD options: F3 turns the FPS counter on or off,
/// Z turns the electric supply warning override on or off.
pub fn hud_input(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut hud: ResMut<HudState>,
) {
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 {
        let instant = 1.0 / dt.clamp(0.0001, 0.25);
        if hud.fps <= 0.0 {
            hud.fps = instant;
        } else {
            hud.fps = hud.fps * 0.9 + instant * 0.1;
        }
    }
    if keys.just_pressed(KeyCode::F3) {
        hud.show_fps = !hud.show_fps;
        info!("FPS counter: {}", if hud.show_fps { "on" } else { "off" });
    }
    if keys.just_pressed(KeyCode::KeyZ) {
        hud.electric_override = !hud.electric_override;
        info!(
            "Electric supply warning override: {}",
            if hud.electric_override { "on" } else { "off" }
        );
    }
}

pub fn setup_hud(mut commands: Commands, track: Res<TrackPath>) {
    let title = format!("{}  |  0%", track.name.to_uppercase());
    let geom = MiniMapGeom::from_track(&track, MAP_W, MAP_H);

    // Slim top strip, centred. It stays above the view and leaves the middle
    // of the screen clear. Each value appears here only once.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(10),
                left: px(235),
                right: px(235),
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
            let cells: [(&str, &str, Color, HudField); 5] = [
                ("SIGNAL", "--", TEXT_DIM, HudField::StripSignal),
                ("LIMIT", "--", ACCENT, HudField::StripLimit),
                ("NEXT STATION", "--", TEXT_MAIN, HudField::StripStation),
                ("TIME", "--:--", TEXT_MAIN, HudField::StripClock),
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
                            TextFont::from_font_size(17.0),
                            TextColor(colour),
                            field,
                        ));
                    });
            }
        });

    // FPS counter, off by default, top left. Plain text, small and quiet.
    commands
        .spawn((
            FpsRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                top: px(10),
                padding: UiRect::axes(px(8), px(4)),
                border_radius: BorderRadius::all(px(6)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
            Visibility::Hidden,
        ))
        .with_children(|box_| {
            box_.spawn((
                Text::new("FPS --"),
                TextFont::from_font_size(11.0),
                TextColor(TEXT_DIM),
                HudField::Fps,
            ));
        });

    // Compact driving panel, bottom left. No limit, signal, station, clock or
    // AWS value here: those live in the top strip only.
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
                TextFont::from_font_size(10.5),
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
                Text::new(""),
                TextFont::from_font_size(12.0),
                TextColor(RED),
                HudField::Electric,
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

    // Small controls hint, top right, below the top strip. Short plain lines
    // keep it out of the way of the view. Only ASCII text is used so the
    // default font never draws missing-glyph boxes.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                top: px(66),
                width: px(174),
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
                     1-6 views | C cab/chase\n\
                     B snap | Esc pause\n\
                     F6 save | F9 resume\n\
                     F3 FPS | Z power override",
                ),
                TextFont::from_font_size(9.5),
                TextColor(TEXT_DIM),
            ));
        });

    // Mini map with route geometry and train marker, plus compass, bottom
    // right. Flat translucent panel, same quiet look as the other HUD text.
    let points: Vec<(f32, f32)> = (0..=160)
        .map(|i| {
            let s = track.length * i as f32 / 160.0;
            let p = track.sample(s).position;
            geom.project(p.x, p.z)
        })
        .collect();
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                bottom: px(12),
                width: px(196),
                padding: UiRect::axes(px(8), px(7)),
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                border_radius: BorderRadius::all(px(9)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel
                .spawn(Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new("ROUTE MAP"),
                        TextFont::from_font_size(9.5),
                        TextColor(ACCENT),
                    ));
                    row.spawn((
                        Text::new("HDG 000 N"),
                        TextFont::from_font_size(10.0),
                        TextColor(TEXT_DIM),
                        HudField::Compass,
                    ));
                    // Small compass rose: N is up, needle turns with heading.
                    row.spawn((
                        Node {
                            width: px(24),
                            height: px(24),
                            border_radius: BorderRadius::all(px(12)),
                            border: UiRect::all(px(1)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(Color::srgba(0.68, 0.74, 0.82, 0.45)),
                    ))
                    .with_children(|rose| {
                        rose.spawn((
                            CompassNeedle,
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(10),
                                top: px(3),
                                width: px(2),
                                height: px(18),
                                ..default()
                            },
                            BackgroundColor(ACCENT),
                            UiTransform::from_rotation(Rot2::IDENTITY),
                        ));
                        rose.spawn((
                            Text::new("N"),
                            TextFont::from_font_size(7.0),
                            TextColor(TEXT_DIM),
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(9),
                                top: px(0),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.015, 0.025, 0.045, 0.95)),
                        ));
                    });
                });
            panel
                .spawn(Node {
                    width: px(MAP_W),
                    height: px(MAP_H),
                    position_type: PositionType::Relative,
                    overflow: Overflow::clip(),
                    border_radius: BorderRadius::all(px(4)),
                    ..default()
                })
                .insert(BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.22)))
                .with_children(|canvas| {
                    for pair in points.windows(2) {
                        let (x0, y0) = pair[0];
                        let (x1, y1) = pair[1];
                        let dx = x1 - x0;
                        let dy = y1 - y0;
                        let len = (dx * dx + dy * dy).sqrt();
                        if len < 0.2 {
                            continue;
                        }
                        let mx = (x0 + x1) * 0.5;
                        let my = (y0 + y1) * 0.5;
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(mx - len * 0.5),
                                top: px(my - 0.7),
                                width: px(len),
                                height: px(1.4),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.72, 0.78, 0.86, 0.72)),
                            UiTransform::from_rotation(Rot2::radians(dy.atan2(dx))),
                        ));
                    }
                    canvas.spawn((
                        MapTrainMarker,
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(0),
                            top: px(0),
                            width: px(6),
                            height: px(6),
                            border_radius: BorderRadius::all(px(3)),
                            ..default()
                        },
                        BackgroundColor(ACCENT),
                    ));
                });
            panel.spawn((
                Text::new("train = amber dot"),
                TextFont::from_font_size(8.5),
                TextColor(TEXT_DIM),
            ));
        });
    commands.insert_resource(geom);
}

#[allow(clippy::too_many_arguments)]
pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    camera_rig: Res<CameraRig>,
    settings: Res<Settings>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    hud: Res<HudState>,
    geom: Res<MiniMapGeom>,
    mut fields: Query<(&mut Text, &mut TextColor, &HudField)>,
    mut marker: Query<&mut Node, (With<MapTrainMarker>, Without<CompassNeedle>)>,
    mut needle: Query<&mut UiTransform, With<CompassNeedle>>,
    mut fps_root: Query<&mut Visibility, With<FpsRoot>>,
) {
    let sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
    let grade = sample.grade_percent;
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

    // Speed limit: current limit for the position and travel direction, and
    // the next change ahead in that direction.
    let forward = state.reverser != Reverser::Reverse;
    let current_limit = track.speed_limit_for(state.s_front, state.consist_length, forward);
    let next = track.next_limit_for(state.s_front, state.consist_length, forward);
    let strip_limit = match next {
        Some((distance, limit, _)) => format!(
            "{current_limit:.0} km/h  >  {limit:.0} in {:.0} m",
            distance.max(0.0)
        ),
        None => format!("{current_limit:.0} km/h"),
    };
    let speed_kmh = state.speed_kmh();
    let excess = speed_kmh - current_limit;
    let warning_text = if excess > 0.5 {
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

    // Electric trains need a route power supply. Use the OpenRails `.trk`
    // Electrified / MaxLineVoltage data; Z overrides the warning.
    let electric_train = state.train.kind == TrainKind::Electric;
    let electric_text = if electric_train && !track.electrified {
        if hud.electric_override {
            "ELECTRIC: NO POWER - OVERRIDE (Z)".to_string()
        } else {
            "ELECTRIC: NO POWER (Z override)".to_string()
        }
    } else {
        String::new()
    };
    let electric_warning = electric_train && !track.electrified && !hud.electric_override;

    // Top strip values. Signal, limit, station, clock and AWS appear only here.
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
    let strip_clock = format_time_of_day(settings.time_of_day);
    let strip_aws = if aws.active {
        "SUNFLOWER / X".to_string()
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

    // Mini map and compass read the real track geometry and train heading.
    let loco_sample = track.sample((state.s_front - 6.0).max(0.0));
    let heading = loco_sample.heading;
    let bearing = (-heading).to_degrees().rem_euclid(360.0);
    let compass_dirs = ["N", "NW", "W", "SW", "S", "SE", "E", "NE"];
    let compass_index = (((bearing + 22.5) / 45.0).floor() as usize) % 8;
    let compass_text = format!(
        "HDG {:03} {}",
        (bearing.round() as u32) % 360,
        compass_dirs[compass_index]
    );
    let train_point = track.sample(state.s_front).position;
    let (map_x, map_y) = geom.project(train_point.x, train_point.z);
    for mut node in &mut marker {
        node.left = px(map_x - 3.0);
        node.top = px(map_y - 3.0);
    }
    for mut xf in &mut needle {
        xf.rotation = Rot2::radians(-heading);
    }
    for mut vis in &mut fps_root {
        *vis = if hud.show_fps {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }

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
                // One short line only. Signal, limit, station and clock live
                // in the top strip and are not repeated here.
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
            HudField::Electric => {
                text.0 = electric_text.clone();
                color.0 = if electric_warning { RED } else { AMBER };
            }
            HudField::Throttle => {
                text.0 = format!("THROTTLE {throttle_bar} {throttle_on}/{MAX_THROTTLE}");
            }
            HudField::Brake => {
                text.0 = format!("BRAKE    {brake_bar} {brake_on}/{MAX_BRAKE}");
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
            HudField::StripClock => text.0 = strip_clock.clone(),
            HudField::StripAws => {
                text.0 = strip_aws.clone();
                color.0 = strip_aws_colour;
            }
            HudField::Fps => {
                text.0 = format!("FPS {:.0}", hud.fps.max(0.0));
            }
            HudField::Compass => {
                text.0 = compass_text.clone();
            }
        }
    }
}
