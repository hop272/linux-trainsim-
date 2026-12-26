//! Quiet OpenRails-style driving display.
//!
//! OpenRails draws the in-game HUD as small outlined Arial text in the corner
//! of the view, with no boxes or cards. This display does the same: a short
//! left-aligned column in the top-left corner with speed, throttle, brake,
//! direction, clock, position/direction speed limit, next signal, forces and
//! status. A quiet route mini map and compass sit bottom right. The FPS
//! counter is off by default. One message line at the bottom carries notices
//! such as "Route ready" and "Cab not found" instead of a pop-up window.

use bevy::prelude::*;

use crate::{
    camera::CameraRig,
    route::TrackPath,
    save::SessionClock,
    settings::{Settings, UiHidden},
    signals::{AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
    trains::TrainKind,
    ui_theme::{bold_font, text_font},
};

#[derive(Component)]
pub struct HudRoot;

#[derive(Component)]
pub struct MapRoot;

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
    Forces,
    Status,
    Electric,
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

/// Driving keys for the HUD options: F3 turns the FPS counter on or off,
/// Z turns the electric supply warning override on or off.
pub fn hud_input(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut hud: ResMut<HudState>) {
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
    let geom = MiniMapGeom::from_track(&track, MAP_W, MAP_H);
    let points: Vec<(f32, f32)> = (0..=160)
        .map(|i| {
            let s = track.length * i as f32 / 160.0;
            let p = track.sample(s).position;
            geom.project(p.x, p.z)
        })
        .collect();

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
            hud_row(hud, "FORCES", "trac 0 kN  brk 0 kN", HudField::Forces);
            hud_row(
                hud,
                "STATUS",
                "FWD  |  Grade +0.0%  |  Chase cam",
                HudField::Status,
            );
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
                bold_font(13.0),
                TextColor(HUD_RED),
                shadow(),
                HudField::Electric,
            ));
            hud.spawn((
                Text::new(""),
                text_font(12.0),
                TextColor(HUD_AMBER),
                shadow(),
                HudField::Notice,
            ));
        });

    // FPS counter, off by default, top right. Plain outlined text.
    commands
        .spawn((
            FpsRoot,
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                top: px(10),
                ..default()
            },
            Visibility::Hidden,
        ))
        .with_children(|box_| {
            box_.spawn((
                Text::new("FPS --"),
                text_font(11.5),
                TextColor(HUD_DIM),
                shadow(),
                HudField::Fps,
            ));
        });

    // Route mini map and compass, bottom right. Quiet outlined text and a
    // plain line from the real route geometry, with no panel or card.
    commands
        .spawn((
            MapRoot,
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                bottom: px(12),
                width: px(196),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::End,
                row_gap: px(4),
                ..default()
            },
            Visibility::Inherited,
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
                        text_font(11.0),
                        TextColor(HUD_TEXT),
                        shadow(),
                    ));
                    row.spawn((
                        Text::new("HDG 000 N"),
                        text_font(11.0),
                        TextColor(HUD_DIM),
                        shadow(),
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
                        BorderColor::all(Color::srgba(0.82, 0.82, 0.82, 0.55)),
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
                            BackgroundColor(HUD_AMBER),
                            UiTransform::from_rotation(Rot2::IDENTITY),
                        ));
                        rose.spawn((
                            Text::new("N"),
                            text_font(7.0),
                            TextColor(HUD_TEXT),
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(9),
                                top: px(0),
                                ..default()
                            },
                        ));
                    });
                });
            panel
                .spawn(Node {
                    width: px(MAP_W),
                    height: px(MAP_H),
                    position_type: PositionType::Relative,
                    overflow: Overflow::clip(),
                    ..default()
                })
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
                        let rotation = Rot2::radians(dy.atan2(dx));
                        // Thin dark underlay keeps the line readable on snow.
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(mx - len * 0.5),
                                top: px(my - 1.4),
                                width: px(len),
                                height: px(2.8),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                            UiTransform::from_rotation(rotation),
                        ));
                        canvas.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: px(mx - len * 0.5),
                                top: px(my - 0.7),
                                width: px(len),
                                height: px(1.4),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.95, 0.95, 0.95, 0.9)),
                            UiTransform::from_rotation(rotation),
                        ));
                    }
                    canvas.spawn((
                        MapTrainMarker,
                        Node {
                            position_type: PositionType::Absolute,
                            left: px(0),
                            top: px(0),
                            width: px(7),
                            height: px(7),
                            border_radius: BorderRadius::all(px(3.5)),
                            ..default()
                        },
                        BackgroundColor(HUD_AMBER),
                    ));
                });
        });
    commands.insert_resource(geom);
}

#[allow(clippy::too_many_arguments)]
/// Open World clock resources, grouped to keep the HUD system inside the
/// parameter limit.
#[derive(bevy::ecs::system::SystemParam)]
pub struct OpenWorldClock<'w> {
    kind: Option<Res<'w, crate::openworld::SessionKind>>,
    conditions: Option<Res<'w, crate::openworld::conditions::OwConditions>>,
}

pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    camera_rig: Res<CameraRig>,
    settings: Res<Settings>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    _clock: Res<SessionClock>,
    hud: Res<HudState>,
    geom: Res<MiniMapGeom>,
    hidden: Res<UiHidden>,
    paused: Res<crate::settings::Paused>,
    ow: OpenWorldClock,
    mut fields: Query<(&mut Text, &mut TextColor, &HudField)>,
    mut marker: Query<&mut Node, (With<MapTrainMarker>, Without<CompassNeedle>)>,
    mut needle: Query<&mut UiTransform, With<CompassNeedle>>,
    mut fps_root: Query<&mut Visibility, With<FpsRoot>>,
) {
    let speed_kmh = state.speed_kmh();

    // Speed limit: current limit for the position and travel direction, and
    // the next change ahead in that direction. Reads the route speed posts
    // and track speed data.
    let forward = state.reverser != Reverser::Reverse;
    let current_limit = track.speed_limit_for(state.s_front, state.consist_length, forward);
    let next = track.next_limit_for(state.s_front, state.consist_length, forward);
    let excess = speed_kmh - current_limit;

    let unit = settings.speed_unit;
    let unit_label = unit.label();
    let speed_text = format!("{:.0} {unit_label}", unit.from_kmh(speed_kmh));
    let throttle_on = state.throttle.clamp(0, MAX_THROTTLE);
    let brake_on = state.brake.clamp(0, MAX_BRAKE);
    let throttle_text = format!("{:.0} %", state.throttle_fraction() * 100.0);
    let brake_text = format!("{:.0} %", state.brake_fraction() * 100.0);
    let direction_text = match state.reverser {
        Reverser::Forward => "Forward",
        Reverser::Neutral => "Neutral",
        Reverser::Reverse => "Reverse",
    }
    .to_string();

    // OpenRails shows the in-game clock as HH:MM:SS. Open World shows the
    // time resolved by its single clock authority (live, fixed or running);
    // older routes follow the sim's own clock and the F7/F8 time controls.
    let ow_time = ow
        .kind
        .as_deref()
        .is_some_and(|k| *k == crate::openworld::SessionKind::OpenWorld)
        .then_some(ow.conditions.as_deref())
        .flatten()
        .map(|c| c.time.local_time());
    let hours = ow_time.unwrap_or(settings.time_of_day).rem_euclid(24.0);
    let secs = (hours * 3600.0).floor() as u32 % (24 * 3600);
    let time_text = format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    );

    let limit_text = match next {
        Some((distance, limit, _)) if current_limit > 0.0 => format!(
            "{:.0} {unit_label}  >  {:.0} {unit_label} in {:.0} m",
            unit.from_kmh(current_limit),
            unit.from_kmh(limit),
            distance.max(0.0)
        ),
        _ if current_limit > 0.0 => format!("{:.0} {unit_label}", unit.from_kmh(current_limit)),
        _ => "--".to_string(),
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
                "OVERSPEED  +{:.0} {unit_label} ({})",
                unit.from_kmh(excess),
                if settings.enforce_speed_limit {
                    "light brake assist"
                } else {
                    "warning only"
                }
            )
        } else {
            format!("OVERSPEED  +{:.0} {unit_label}", unit.from_kmh(excess))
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
            "trac {:.0} kN  brk {:.0} kN  grav {:.0} kN  res {:.0} kN  curve {:.0} kN  cpl {:.0} kN  cyl {:.0}/{:.0} psi  pipe {:.0} psi  {}",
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
        "no vehicle".to_string()
    };
    let sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
    let grade = sample.grade_percent;
    let at_front_limit = state.s_front >= track.length - 0.05;
    let at_rear_limit = state.s_front <= state.lower_bound() + 0.05;
    let status_text = if at_front_limit && state.throttle > 0 && state.reverser != Reverser::Reverse
    {
        format!(
            "END OF LINE  |  {}  |  {}  |  Grade {:+.1}%",
            state.reverser.label(),
            camera_rig.mode.label(),
            grade
        )
    } else if at_rear_limit && state.throttle > 0 && state.reverser != Reverser::Forward {
        format!(
            "START OF LINE  |  {}  |  {}  |  Grade {:+.1}%",
            state.reverser.label(),
            camera_rig.mode.label(),
            grade
        )
    } else {
        format!(
            "{}  |  Grade {:+.1}%  |  {}",
            state.reverser.label(),
            grade,
            camera_rig.mode.label()
        )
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

    let notice_text = if aws.active {
        "AWS: SUNFLOWER - X".to_string()
    } else {
        signals.notice.clone()
    };

    // Mini map and compass read the real track geometry and train heading.
    let loco_sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
    let heading = loco_sample.heading;
    let bearing = (-heading).to_degrees().rem_euclid(360.0);
    let compass_dirs = ["N", "NW", "W", "SW", "S", "SE", "E", "NE"];
    let compass_index = (((bearing + 22.5) / 45.0).floor() as usize) % 8;
    let compass_text = format!(
        "HDG {:03} {}",
        (bearing.round() as u32) % 360,
        compass_dirs[compass_index]
    );
    let (map_x, map_y) = geom.project(loco_sample.position.x, loco_sample.position.z);
    for mut node in &mut marker {
        node.left = px(map_x - 3.5);
        node.top = px(map_y - 3.5);
    }
    for mut xf in &mut needle {
        xf.rotation = Rot2::radians(-heading);
    }
    for mut vis in &mut fps_root {
        *vis = if hud.show_fps && !hidden.0 && !paused.0 {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }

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
    let throttle_colour = if throttle_on > 0 { HUD_TEXT } else { HUD_DIM };
    let brake_colour = if brake_on > 0 { HUD_TEXT } else { HUD_DIM };

    let fps_text = format!("FPS {:.0}", hud.fps.max(0.0));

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
            HudField::Electric => {
                text.0 = electric_text.clone();
                color.0 = if electric_warning { HUD_RED } else { HUD_AMBER };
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
            HudField::Forces => {
                text.0 = forces_text.clone();
                color.0 = if state.runtime.any_wheel_slip || state.runtime.any_brake_skid {
                    HUD_AMBER
                } else {
                    HUD_DIM
                };
            }
            HudField::Status => {
                text.0 = status_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Fps => {
                text.0 = fps_text.clone();
                color.0 = HUD_DIM;
            }
            HudField::Compass => {
                text.0 = compass_text.clone();
                color.0 = HUD_DIM;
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
    mut roots: Query<&mut Visibility, Or<(With<HudRoot>, With<MapRoot>)>>,
) {
    // OW_HIDE_HUD=1 hides the driving HUD and map for clean screenshots, the
    // same view as F12, without a key press in headless capture runs.
    let clean = std::env::var("OW_HIDE_HUD")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false);
    for mut visibility in &mut roots {
        *visibility = if hidden.0 || paused.0 || clean {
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
