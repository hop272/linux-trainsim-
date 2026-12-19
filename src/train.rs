//! Train state, driving physics and the generated locomotive and wagons.

use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;

use crate::route::TrackPath;

// --- Consist dimensions (metres) -------------------------------------------

pub const LOCO_LENGTH_M: f32 = 12.0;
pub const WAGON_LENGTH_M: f32 = 8.8;
pub const COUPLER_GAP_M: f32 = 0.8;
pub const WAGON_COUNT: usize = 3;
pub const LOCO_CENTER_OFFSET: f32 = LOCO_LENGTH_M / 2.0;
pub const CONSIST_LENGTH_M: f32 =
    LOCO_LENGTH_M + WAGON_COUNT as f32 * WAGON_LENGTH_M + WAGON_COUNT as f32 * COUPLER_GAP_M;

/// Free track behind the train at the start, so the chase camera has ground.
pub const START_MARGIN_M: f32 = 30.0;

// --- Controls limits --------------------------------------------------------

pub const MAX_THROTTLE: i32 = 8;
pub const MAX_BRAKE: i32 = 5;

// --- Physics constants ------------------------------------------------------

const GRAVITY: f32 = 9.81;
const LOCO_MASS_KG: f32 = 92_000.0;
const WAGON_MASS_KG: f32 = 42_000.0;
/// Loco plus all wagons. About 218 tonnes.
pub const TRAIN_MASS_KG: f32 = LOCO_MASS_KG + WAGON_COUNT as f32 * WAGON_MASS_KG;
/// Maximum force at the wheel rim at low speed (320 kN).
const MAX_TRACTION_N: f32 = 320_000.0;
/// Diesel-electric power limit above the base speed.
const MAX_POWER_W: f32 = 2_500_000.0;
/// Full service brake deceleration on level track (about 0.85 m/s^2).
const MAX_SERVICE_BRAKE_MPS2: f32 = 0.85;
/// Speed-independent rolling resistance as a fraction of weight.
const ROLL_C0: f32 = 0.010;
/// Speed-dependent rolling and drivetrain losses, per (m/s).
const ROLL_C1: f32 = 0.00005;
/// Aerodynamic drag, per (m/s)^2.
const ROLL_C2: f32 = 0.00010;
/// Safety cap, well above what the train can reach on this route.
const MAX_SPEED_MPS: f32 = 130.0;

/// Which way the driver has set the reverser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reverser {
    Forward,
    Neutral,
    Reverse,
}

impl Reverser {
    pub fn sign(self) -> f32 {
        match self {
            Reverser::Forward => 1.0,
            Reverser::Neutral => 0.0,
            Reverser::Reverse => -1.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reverser::Forward => "FWD",
            Reverser::Neutral => "NEUTRAL",
            Reverser::Reverse => "REV",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Reverser::Forward => Reverser::Neutral,
            Reverser::Neutral => Reverser::Reverse,
            Reverser::Reverse => Reverser::Forward,
        }
    }
}

/// All state the player controls, plus the train's place on the route.
///
/// `s_front` is the distance from the route start to the front of the
/// locomotive. `speed_mps` is signed: positive means moving in the direction
/// of increasing `s_front`.
#[derive(Resource, Debug, Clone)]
pub struct TrainState {
    pub s_front: f32,
    pub speed_mps: f32,
    pub throttle: i32,
    pub brake: i32,
    pub reverser: Reverser,
}

impl TrainState {
    pub fn new(route_length: f32) -> Self {
        let minimum_s = CONSIST_LENGTH_M.min(route_length);
        let start_s = (CONSIST_LENGTH_M + START_MARGIN_M)
            .min(route_length)
            .max(minimum_s);
        Self {
            s_front: start_s,
            speed_mps: 0.0,
            throttle: 0,
            brake: 0,
            reverser: Reverser::Forward,
        }
    }

    pub fn throttle_fraction(&self) -> f32 {
        self.throttle.clamp(0, MAX_THROTTLE) as f32 / MAX_THROTTLE as f32
    }

    pub fn brake_fraction(&self) -> f32 {
        self.brake.clamp(0, MAX_BRAKE) as f32 / MAX_BRAKE as f32
    }

    pub fn speed_kmh(&self) -> f32 {
        self.speed_mps.abs() * 3.6
    }

    pub fn speed_mph(&self) -> f32 {
        self.speed_mps.abs() * 2.236_936
    }

    /// Lowest allowed front position: keeps the whole consist on the track.
    pub fn lower_bound(&self) -> f32 {
        CONSIST_LENGTH_M
    }
}

/// Advance the train by `dt` seconds on track with the given grade.
///
/// This is a one-dimensional train model:
/// - tractive effort is torque-limited at low speed and power-limited at high speed,
/// - gravity acts along the grade,
/// - rolling and air resistance rise with speed,
/// - the brake applies a constant deceleration while the wheels turn,
/// - at a standstill, brakes and rolling resistance hold the train until the
///   drive force (throttle plus gravity) is larger than they are.
pub fn step_physics(state: &mut TrainState, grade_percent: f32, route_length: f32, dt: f32) {
    if !dt.is_finite() || dt <= 0.0 || route_length <= 0.0 {
        return;
    }

    let old_speed = state.speed_mps;
    let speed_magnitude = old_speed.abs();
    let mass = TRAIN_MASS_KG;

    // Tractive effort from the locomotive.
    let max_force_at_speed = MAX_TRACTION_N.min(MAX_POWER_W / speed_magnitude.max(3.0));
    let tractive_force = state.reverser.sign() * state.throttle_fraction() * max_force_at_speed;

    // Gravity along the slope. Positive grade pulls the train back.
    let slope = (grade_percent / 100.0).clamp(-0.5, 0.5);
    let grade_force = -mass * GRAVITY * slope / (1.0 + slope * slope).sqrt();

    // Resistance always opposes motion. When stopped, it is the holding force.
    let rolling_force =
        mass * (ROLL_C0 + ROLL_C1 * speed_magnitude + ROLL_C2 * speed_magnitude * speed_magnitude);
    let brake_force = mass * state.brake_fraction() * MAX_SERVICE_BRAKE_MPS2;
    let resistance_force = rolling_force + brake_force;

    let drive_force = tractive_force + grade_force;
    let new_speed = if speed_magnitude > 1e-3 {
        let acceleration = if old_speed > 0.0 {
            (drive_force - resistance_force) / mass
        } else {
            (drive_force + resistance_force) / mass
        };
        let candidate = old_speed + acceleration * dt;
        if old_speed > 0.0 {
            candidate.max(0.0)
        } else {
            candidate.min(0.0)
        }
    } else if drive_force.abs() <= resistance_force {
        0.0
    } else {
        // Start from rest: static resistance must be overcome first.
        let acceleration = (drive_force.abs() - resistance_force) / mass;
        acceleration * drive_force.signum() * dt
    };
    let new_speed = new_speed.clamp(-MAX_SPEED_MPS, MAX_SPEED_MPS);

    // Move with the average speed over the step.
    let midpoint_speed = 0.5 * (old_speed + new_speed);
    let mut new_s = state.s_front + midpoint_speed * dt;
    let mut final_speed = new_speed;

    let lower_bound = state.lower_bound().min(route_length);
    if new_s <= lower_bound {
        new_s = lower_bound;
        if final_speed < 0.0 {
            final_speed = 0.0;
        }
    }
    if new_s >= route_length {
        new_s = route_length;
        if final_speed > 0.0 {
            final_speed = 0.0;
        }
    }

    state.s_front = new_s.clamp(lower_bound, route_length);
    state.speed_mps = final_speed;
}

// --- Vehicle roots ----------------------------------------------------------

/// Marks a vehicle root. `center_offset` is the distance from the front of the
/// train back to the centre of this vehicle.
#[derive(Component)]
pub struct Vehicle {
    pub center_offset: f32,
}

/// Place every vehicle on the track every frame.
pub fn update_vehicle_transforms(
    track: Res<TrackPath>,
    state: Res<TrainState>,
    mut vehicles: Query<(&Vehicle, &mut Transform)>,
) {
    for (vehicle, mut transform) in &mut vehicles {
        let sample = track.sample(state.s_front - vehicle.center_offset);
        transform.translation = sample.position;
        transform.rotation = Quat::from_rotation_y(sample.heading);
    }
}

// --- Geometry ---------------------------------------------------------------

pub fn spawn_train(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
) {
    let mats = TrainMaterials::new(&mut materials);
    let loco_meshes = LocoMeshes::new(&mut meshes);
    let wagon = WagonMeshes::new(&mut meshes);

    spawn_loco(&mut commands, &loco_meshes, &mats, &track, state.s_front);

    let wagon_colors = [
        Color::srgb(0.46, 0.13, 0.075), // oxide red
        Color::srgb(0.63, 0.40, 0.12),  // grain yellow
        Color::srgb(0.12, 0.29, 0.38),  // faded blue
    ];
    for index in 0..WAGON_COUNT {
        let body = materials.add(StandardMaterial {
            base_color: wagon_colors[index % wagon_colors.len()],
            metallic: 0.05,
            perceptual_roughness: 0.78,
            ..default()
        });
        let offset = LOCO_LENGTH_M
            + COUPLER_GAP_M
            + WAGON_LENGTH_M / 2.0
            + index as f32 * (WAGON_LENGTH_M + COUPLER_GAP_M);
        spawn_wagon(
            &mut commands,
            &wagon,
            &mats,
            body,
            offset,
            &track,
            state.s_front,
        );
    }
}

struct TrainMaterials {
    green: Handle<StandardMaterial>,
    cream: Handle<StandardMaterial>,
    yellow: Handle<StandardMaterial>,
    dark: Handle<StandardMaterial>,
    roof: Handle<StandardMaterial>,
    glass: Handle<StandardMaterial>,
    wheel: Handle<StandardMaterial>,
    lamp: Handle<StandardMaterial>,
}

impl TrainMaterials {
    fn new(materials: &mut Assets<StandardMaterial>) -> Self {
        let mat = |materials: &mut Assets<StandardMaterial>,
                   color: Color,
                   metallic: f32,
                   roughness: f32| {
            materials.add(StandardMaterial {
                base_color: color,
                metallic,
                perceptual_roughness: roughness,
                ..default()
            })
        };
        Self {
            green: mat(materials, Color::srgb(0.035, 0.20, 0.11), 0.15, 0.55),
            cream: mat(materials, Color::srgb(0.90, 0.81, 0.58), 0.0, 0.62),
            yellow: mat(materials, Color::srgb(0.95, 0.64, 0.06), 0.0, 0.55),
            dark: mat(materials, Color::srgb(0.045, 0.05, 0.055), 0.25, 0.65),
            roof: mat(materials, Color::srgb(0.16, 0.17, 0.18), 0.3, 0.55),
            glass: mat(materials, Color::srgb(0.02, 0.05, 0.08), 0.5, 0.15),
            wheel: mat(materials, Color::srgb(0.065, 0.065, 0.07), 0.7, 0.4),
            lamp: materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.92, 0.7),
                emissive: LinearRgba::new(8.0, 6.0, 2.5, 1.0),
                ..default()
            }),
        }
    }
}

struct LocoMeshes {
    frame: Handle<Mesh>,
    hood: Handle<Mesh>,
    hood_roof: Handle<Mesh>,
    cab: Handle<Mesh>,
    cab_roof: Handle<Mesh>,
    nose: Handle<Mesh>,
    nose_stripe: Handle<Mesh>,
    nose_side_stripe: Handle<Mesh>,
    pilot: Handle<Mesh>,
    front_window: Handle<Mesh>,
    side_window: Handle<Mesh>,
    headlight: Handle<Mesh>,
    hood_stripe: Handle<Mesh>,
    exhaust: Handle<Mesh>,
    fan: Handle<Mesh>,
    fuel_tank: Handle<Mesh>,
    coupler: Handle<Mesh>,
    wheel: Handle<Mesh>,
}

impl LocoMeshes {
    fn new(meshes: &mut Assets<Mesh>) -> Self {
        Self {
            frame: meshes.add(Cuboid::new(2.95, 0.45, 11.6)),
            hood: meshes.add(Cuboid::new(2.60, 2.15, 7.35)),
            hood_roof: meshes.add(Cuboid::new(2.72, 0.10, 7.40)),
            cab: meshes.add(Cuboid::new(2.86, 2.55, 2.40)),
            cab_roof: meshes.add(Cuboid::new(3.06, 0.16, 2.60)),
            nose: meshes.add(Cuboid::new(2.50, 1.25, 1.85)),
            nose_stripe: meshes.add(Cuboid::new(2.30, 0.34, 0.08)),
            nose_side_stripe: meshes.add(Cuboid::new(0.04, 0.26, 1.70)),
            pilot: meshes.add(Cuboid::new(2.95, 0.42, 0.35)),
            front_window: meshes.add(Cuboid::new(0.82, 0.72, 0.06)),
            side_window: meshes.add(Cuboid::new(0.06, 0.68, 1.15)),
            headlight: meshes.add(Cuboid::new(0.34, 0.22, 0.08)),
            hood_stripe: meshes.add(Cuboid::new(0.04, 0.18, 7.20)),
            exhaust: meshes.add(Cylinder::new(0.16, 0.50)),
            fan: meshes.add(Cylinder::new(0.42, 0.14)),
            fuel_tank: meshes.add(Cuboid::new(1.55, 0.75, 3.20)),
            coupler: meshes.add(Cuboid::new(0.28, 0.24, 0.30)),
            wheel: meshes.add(Cylinder::new(0.56, 0.24)),
        }
    }
}

struct WagonMeshes {
    frame: Handle<Mesh>,
    body: Handle<Mesh>,
    roof: Handle<Mesh>,
    rib: Handle<Mesh>,
    door: Handle<Mesh>,
    coupler: Handle<Mesh>,
    wheel: Handle<Mesh>,
}

impl WagonMeshes {
    fn new(meshes: &mut Assets<Mesh>) -> Self {
        Self {
            frame: meshes.add(Cuboid::new(2.75, 0.32, 8.70)),
            body: meshes.add(Cuboid::new(2.70, 2.45, 8.30)),
            roof: meshes.add(Cuboid::new(2.84, 0.16, 8.60)),
            rib: meshes.add(Cuboid::new(0.06, 2.25, 0.14)),
            door: meshes.add(Cuboid::new(0.06, 2.02, 2.25)),
            coupler: meshes.add(Cuboid::new(0.28, 0.24, 0.30)),
            wheel: meshes.add(Cylinder::new(0.50, 0.22)),
        }
    }
}

fn add_part(
    parent: &mut ChildSpawnerCommands,
    mesh: &Handle<Mesh>,
    material: &Handle<StandardMaterial>,
    translation: Vec3,
) {
    parent.spawn((
        Mesh3d(mesh.clone()),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(translation),
    ));
}

fn add_rotated_part(
    parent: &mut ChildSpawnerCommands,
    mesh: &Handle<Mesh>,
    material: &Handle<StandardMaterial>,
    translation: Vec3,
    rotation: Quat,
) {
    parent.spawn((
        Mesh3d(mesh.clone()),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(translation).with_rotation(rotation),
    ));
}

/// Spawn the locomotive. Local +Z is forward. The origin of the root is the
/// centre of the locomotive at rail-top height.
fn spawn_loco(
    commands: &mut Commands,
    m: &LocoMeshes,
    mats: &TrainMaterials,
    track: &TrackPath,
    s_front: f32,
) {
    let sample = track.sample(s_front - LOCO_CENTER_OFFSET);
    commands
        .spawn((
            Vehicle {
                center_offset: LOCO_CENTER_OFFSET,
            },
            Transform::from_translation(sample.position)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            Visibility::default(),
        ))
        .with_children(|p| {
            // Frame and running gear.
            add_part(p, &m.frame, &mats.dark, Vec3::new(0.0, 1.02, -0.10));
            add_part(p, &m.fuel_tank, &mats.dark, Vec3::new(0.0, 0.62, -1.20));
            add_part(p, &m.pilot, &mats.dark, Vec3::new(0.0, 0.88, 5.82));
            add_part(p, &m.coupler, &mats.dark, Vec3::new(0.0, 0.92, -5.95));
            for axle_z in [-4.35, -2.80, 2.70] {
                for side in [-1.0, 1.0] {
                    add_rotated_part(
                        p,
                        &m.wheel,
                        &mats.wheel,
                        Vec3::new(side * 1.34, 0.56, axle_z),
                        Quat::from_rotation_z(FRAC_PI_2),
                    );
                }
            }

            // Body: long hood behind the cab, cab in front, short nose.
            add_part(p, &m.hood, &mats.green, Vec3::new(0.0, 2.22, -2.15));
            add_part(p, &m.hood_roof, &mats.roof, Vec3::new(0.0, 3.34, -2.15));
            add_part(p, &m.cab, &mats.green, Vec3::new(0.0, 2.33, 2.75));
            add_part(p, &m.cab_roof, &mats.roof, Vec3::new(0.0, 3.68, 2.75));
            add_part(p, &m.nose, &mats.green, Vec3::new(0.0, 1.62, 4.90));

            // Stripes and lamps.
            for side in [-1.0, 1.0] {
                add_part(
                    p,
                    &m.nose_side_stripe,
                    &mats.yellow,
                    Vec3::new(side * 1.27, 1.60, 4.90),
                );
                add_part(
                    p,
                    &m.hood_stripe,
                    &mats.cream,
                    Vec3::new(side * 1.32, 1.42, -2.15),
                );
            }
            add_part(p, &m.nose_stripe, &mats.yellow, Vec3::new(0.0, 1.50, 5.85));
            for side in [-1.0, 1.0] {
                add_part(
                    p,
                    &m.headlight,
                    &mats.lamp,
                    Vec3::new(side * 0.72, 1.98, 5.86),
                );
            }

            // Cab windows.
            for side in [-1.0, 1.0] {
                add_part(
                    p,
                    &m.front_window,
                    &mats.glass,
                    Vec3::new(side * 0.66, 2.82, 3.97),
                );
                add_part(
                    p,
                    &m.side_window,
                    &mats.glass,
                    Vec3::new(side * 1.44, 2.85, 2.75),
                );
            }

            // Roof equipment: exhaust stack and two radiator fans.
            add_part(p, &m.exhaust, &mats.dark, Vec3::new(0.0, 3.62, -3.60));
            add_part(p, &m.fan, &mats.dark, Vec3::new(0.0, 3.45, -1.35));
            add_part(p, &m.fan, &mats.dark, Vec3::new(0.0, 3.45, -0.25));
        });
}

/// Spawn one box wagon. Local +Z is forward, root at rail-top height.
fn spawn_wagon(
    commands: &mut Commands,
    m: &WagonMeshes,
    mats: &TrainMaterials,
    body_material: Handle<StandardMaterial>,
    center_offset: f32,
    track: &TrackPath,
    s_front: f32,
) {
    let sample = track.sample(s_front - center_offset);
    commands
        .spawn((
            Vehicle { center_offset },
            Transform::from_translation(sample.position)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            Visibility::default(),
        ))
        .with_children(|p| {
            add_part(p, &m.frame, &mats.dark, Vec3::new(0.0, 1.02, 0.0));
            add_part(p, &m.body, &body_material, Vec3::new(0.0, 2.42, 0.0));
            add_part(p, &m.roof, &mats.roof, Vec3::new(0.0, 3.725, 0.0));

            // Side ribs and the sliding door in the middle of each side.
            for side in [-1.0, 1.0] {
                add_part(p, &m.door, &mats.roof, Vec3::new(side * 1.36, 2.38, 0.0));
                for rib_z in [-3.35, -1.85, 1.85, 3.35] {
                    add_part(p, &m.rib, &mats.roof, Vec3::new(side * 1.36, 2.42, rib_z));
                }
            }

            // Couplers at both ends.
            add_part(p, &m.coupler, &mats.dark, Vec3::new(0.0, 0.92, 4.45));
            add_part(p, &m.coupler, &mats.dark, Vec3::new(0.0, 0.92, -4.45));

            // Two axles, both wheels visible on each side.
            for axle_z in [-2.75, 2.75] {
                for side in [-1.0, 1.0] {
                    add_rotated_part(
                        p,
                        &m.wheel,
                        &mats.wheel,
                        Vec3::new(side * 1.28, 0.50, axle_z),
                        Quat::from_rotation_z(FRAC_PI_2),
                    );
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Long enough for a full-throttle run without reaching the buffer stop.
    const TEST_ROUTE_LENGTH: f32 = 100_000.0;

    fn test_state() -> TrainState {
        let mut state = TrainState::new(TEST_ROUTE_LENGTH);
        state.s_front = CONSIST_LENGTH_M + 500.0;
        state
    }

    fn run(state: &mut TrainState, grade_percent: f32, seconds: f32) {
        let dt = 1.0 / 120.0;
        let steps = (seconds / dt).round() as usize;
        for _ in 0..steps {
            step_physics(state, grade_percent, TEST_ROUTE_LENGTH, dt);
        }
    }

    #[test]
    fn consist_has_three_wagons_after_the_loco() {
        let first_wagon = LOCO_LENGTH_M + COUPLER_GAP_M + WAGON_LENGTH_M / 2.0;
        let last_wagon = first_wagon + 2.0 * (WAGON_LENGTH_M + COUPLER_GAP_M);
        assert!((CONSIST_LENGTH_M - 40.8).abs() < 0.001);
        assert!((last_wagon + WAGON_LENGTH_M / 2.0 - CONSIST_LENGTH_M).abs() < 0.001);
    }

    #[test]
    fn full_throttle_accelerates_then_balances_resistance() {
        let mut state = test_state();
        state.throttle = MAX_THROTTLE;
        run(&mut state, 0.0, 20.0);
        // 0 to well over 40 km/h in 20 seconds, but not yet at top speed.
        assert!(state.speed_kmh() > 40.0, "speed was {}", state.speed_kmh());
        assert!(state.speed_kmh() < 150.0, "speed was {}", state.speed_kmh());
        assert!(state.s_front > CONSIST_LENGTH_M + 500.0);

        let speed_after_20s = state.speed_mps;
        run(&mut state, 0.0, 300.0);
        // Top speed is limited by power and drag, not by a speed limit.
        assert!(
            state.speed_mps > speed_after_20s,
            "train should keep gaining speed"
        );
        assert!(
            state.speed_kmh() < 200.0,
            "speed ran away: {}",
            state.speed_kmh()
        );
    }

    #[test]
    fn climbing_slows_the_train_and_descending_speeds_it_up() {
        let mut uphill = test_state();
        let mut downhill = test_state();
        uphill.throttle = MAX_THROTTLE;
        downhill.throttle = MAX_THROTTLE;
        run(&mut uphill, 2.0, 40.0);
        run(&mut downhill, -2.0, 40.0);
        assert!(
            uphill.speed_mps < downhill.speed_mps - 1.0,
            "uphill {} m/s, downhill {} m/s",
            uphill.speed_mps,
            downhill.speed_mps
        );
    }

    #[test]
    fn service_brake_stops_the_train_and_holds_it() {
        let mut state = test_state();
        state.speed_mps = 20.0;
        state.brake = MAX_BRAKE;
        run(&mut state, 0.0, 60.0);
        assert!(
            state.speed_mps.abs() < 1e-4,
            "speed was {}",
            state.speed_mps
        );
        // Full brake holds on the 2 percent grade after stopping.
        run(&mut state, 2.0, 10.0);
        assert_eq!(state.speed_mps, 0.0);
        // The loco stays in place while it is held.
        let held_s = state.s_front;
        run(&mut state, 2.0, 10.0);
        assert!((state.s_front - held_s).abs() < 1e-4);
    }

    #[test]
    fn reverse_works_after_stopping_and_throttle_opposes_motion() {
        let mut state = test_state();
        state.speed_mps = 10.0;
        state.throttle = MAX_THROTTLE;
        state.reverser = Reverser::Reverse;
        // With the reverser against the motion, the train must first slow down.
        step_physics(&mut state, 0.0, TEST_ROUTE_LENGTH, 0.1);
        assert!(state.speed_mps < 10.0 && state.speed_mps > 0.0);

        state.speed_mps = 0.0;
        state.s_front = CONSIST_LENGTH_M + 500.0;
        run(&mut state, 0.0, 10.0);
        assert!(state.speed_mps < -1.0, "speed was {}", state.speed_mps);
        assert!(state.s_front < CONSIST_LENGTH_M + 500.0);
    }

    #[test]
    fn the_train_cannot_leave_the_track() {
        let mut state = test_state();
        state.throttle = MAX_THROTTLE;
        // Put the front just before the end and drive into the buffer stop.
        state.s_front = TEST_ROUTE_LENGTH - 5.0;
        state.speed_mps = 30.0;
        run(&mut state, 0.0, 10.0);
        assert_eq!(state.s_front, TEST_ROUTE_LENGTH);
        assert_eq!(state.speed_mps, 0.0);

        // At the start, the tail may not go behind the route start.
        state.throttle = 0;
        state.reverser = Reverser::Reverse;
        state.s_front = CONSIST_LENGTH_M + 2.0;
        state.speed_mps = 0.0;
        state.reverser = Reverser::Reverse;
        state.throttle = MAX_THROTTLE;
        run(&mut state, -2.0, 30.0);
        assert!((state.s_front - CONSIST_LENGTH_M).abs() < 1e-4);
        assert_eq!(state.speed_mps, 0.0);
    }

    #[test]
    fn reverser_cycles_through_neutral() {
        let forward = Reverser::Forward;
        let neutral = forward.next();
        let reverse = neutral.next();
        assert_eq!(neutral, Reverser::Neutral);
        assert_eq!(reverse, Reverser::Reverse);
        assert_eq!(reverse.next(), Reverser::Forward);
        assert_eq!(Reverser::Neutral.sign(), 0.0);
    }
}
