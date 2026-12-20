//! Train physics and models.
//!
//! Each train is described in `assets/trains.ron` with real British class
//! names, numbers and performance figures. Vehicles are built from many
//! parts (underframe, bogies, wheels, body, roof, cab, glazing, lights,
//! grilles, buffers, couplers, pantograph-free exhaust and roof fans) because
//! no usable open-licensed British glTF models were found.

use bevy::prelude::*;

use crate::route::TrackPath;
use crate::trains::{Livery, TrainSpec, VehicleKind};

pub const MAX_THROTTLE: i32 = 8;
pub const MAX_BRAKE: i32 = 5;
const GRAVITY: f32 = 9.806_65;
const ROLL_C0: f32 = 0.0065;
const ROLL_C1: f32 = 0.00012;
const ROLL_C2: f32 = 0.000_012;
const START_MARGIN_M: f32 = 30.0;
const COUPLER_GAP_M: f32 = 0.9;
/// Nominal consist length kept for the old world module; real trains use `TrainState`.
pub const CONSIST_LENGTH_M: f32 = 93.0;
/// Nominal leading vehicle centre, kept for the audio module fallback.
pub const LOCO_CENTER_OFFSET: f32 = 10.05;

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
            Reverser::Neutral => "N",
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

/// Driving state kept across a live route rebuild (a switch change while
/// driving).
#[derive(Debug, Clone, Copy)]
pub struct KeepState {
    pub s_front: f32,
    pub speed_mps: f32,
    pub throttle: i32,
    pub brake: i32,
    pub reverser: Reverser,
}

/// Set just before a live route rebuild; read and cleared by the session
/// start so the train stays where it was.
#[derive(Resource, Default, Debug)]
pub struct ReloadKeep(pub Option<KeepState>);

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
    pub train: TrainSpec,
    pub consist_length: f32,
    pub loco_center_offset: f32,
    pub mass_kg: f32,
    pub power_w: f32,
    pub max_traction_n: f32,
    pub max_brake_n: f32,
    pub max_speed_mps: f32,
}

impl TrainState {
    pub fn new(route_length: f32, train: TrainSpec) -> Self {
        let consist_length = train.consist_length_m();
        let minimum_s = consist_length.min(route_length);
        let start_s = (consist_length + START_MARGIN_M)
            .min(route_length)
            .max(minimum_s);
        let loco_center_offset = train.loco_center_offset();
        let mass_kg = train.mass_kg.max(1000.0);
        let power_w = train.power_kw * 1000.0;
        let max_traction_n = train.max_tractive_kn * 1000.0;
        let max_brake_n = train.max_brake_kn * 1000.0;
        let max_speed_mps = train.max_speed_kmh / 3.6;
        Self {
            s_front: start_s,
            speed_mps: 0.0,
            throttle: 0,
            brake: 0,
            reverser: Reverser::Forward,
            train,
            consist_length,
            loco_center_offset,
            mass_kg,
            power_w,
            max_traction_n,
            max_brake_n,
            max_speed_mps,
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
        self.consist_length
    }
}

/// Advance the train by `dt` seconds on track with the given grade.
///
/// One-dimensional train model: tractive effort is torque-limited at low
/// speed and power-limited at high speed, gravity acts along the grade,
/// rolling and air resistance rise with speed, the brake applies a constant
/// force while the wheels turn, and at a standstill brakes and rolling
/// resistance hold the train until the drive force is larger than they are.
pub fn step_physics(state: &mut TrainState, grade_percent: f32, route_length: f32, dt: f32) {
    if !dt.is_finite() || dt <= 0.0 || route_length <= 0.0 {
        return;
    }

    let old_speed = state.speed_mps;
    let speed_magnitude = old_speed.abs();
    let mass = state.mass_kg;

    // Tractive effort from the powered vehicles.
    let max_force_at_speed = state
        .max_traction_n
        .min(state.power_w / speed_magnitude.max(3.0));
    let tractive_force = state.reverser.sign() * state.throttle_fraction() * max_force_at_speed;

    // Gravity along the slope. Positive grade pulls the train back.
    let slope = (grade_percent / 100.0).clamp(-0.5, 0.5);
    let grade_force = -mass * GRAVITY * slope / (1.0 + slope * slope).sqrt();

    // Resistance always opposes motion. When stopped, it is the holding force.
    let rolling_force =
        mass * (ROLL_C0 + ROLL_C1 * speed_magnitude + ROLL_C2 * speed_magnitude * speed_magnitude);
    let brake_force = state.brake_fraction() * state.max_brake_n;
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
    let new_speed = new_speed.clamp(-state.max_speed_mps, state.max_speed_mps);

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

// --- Geometry helpers -------------------------------------------------------

fn mat(
    materials: &mut Assets<StandardMaterial>,
    color: Color,
    metallic: f32,
    roughness: f32,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: color,
        metallic,
        perceptual_roughness: roughness,
        ..default()
    })
}

fn side_rot() -> Quat {
    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
}

fn front_rot() -> Quat {
    Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)
}

fn cub(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    size: [f32; 3],
    pos: [f32; 3],
) {
    cub_rot(p, meshes, material, size, pos, Quat::IDENTITY);
}

fn cub_rot(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    size: [f32; 3],
    pos: [f32; 3],
    rot: Quat,
) {
    p.spawn((
        Mesh3d(meshes.add(Cuboid::new(size[0], size[1], size[2]))),
        MeshMaterial3d(material.clone()),
        Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(rot),
    ));
}

fn cyl(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    height: f32,
    pos: [f32; 3],
    rot: Quat,
) {
    p.spawn((
        Mesh3d(meshes.add(Cylinder::new(radius, height))),
        MeshMaterial3d(material.clone()),
        Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(rot),
    ));
}

fn livery_colors(livery: Livery) -> (Color, Color, Color) {
    match livery {
        // GBRf: orange body, blue lower band, yellow warning panel.
        Livery::Gbrf => (
            Color::srgb(0.88, 0.34, 0.05),
            Color::srgb(0.06, 0.13, 0.34),
            Color::srgb(0.95, 0.78, 0.08),
        ),
        // BR InterCity: dark slate body, red stripe, yellow nose.
        Livery::Intercity => (
            Color::srgb(0.12, 0.15, 0.19),
            Color::srgb(0.78, 0.10, 0.08),
            Color::srgb(0.95, 0.78, 0.08),
        ),
        // Northern: purple body, white band, teal accents.
        Livery::Northern => (
            Color::srgb(0.28, 0.11, 0.42),
            Color::srgb(0.92, 0.93, 0.95),
            Color::srgb(0.10, 0.62, 0.62),
        ),
        // Pendolino: silver body, red doors and stripe, dark accents.
        Livery::Pendolino => (
            Color::srgb(0.74, 0.76, 0.79),
            Color::srgb(0.72, 0.09, 0.11),
            Color::srgb(0.10, 0.11, 0.13),
        ),
        // BR green with a yellow warning panel.
        Livery::BrGreen => (
            Color::srgb(0.06, 0.22, 0.12),
            Color::srgb(0.88, 0.66, 0.08),
            Color::srgb(0.05, 0.06, 0.05),
        ),
        // Coal hopper: faded rust red.
        Livery::Coal => (
            Color::srgb(0.38, 0.17, 0.10),
            Color::srgb(0.20, 0.20, 0.21),
            Color::srgb(0.80, 0.72, 0.15),
        ),
    }
}

fn wheels(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    dark: &Handle<StandardMaterial>,
    wheel: &Handle<StandardMaterial>,
    steel: &Handle<StandardMaterial>,
    length: f32,
    bogie_inset: f32,
    axle_offsets: &[f32],
) {
    let bogie_z = length / 2.0 - bogie_inset;
    for end in [-1.0_f32, 1.0] {
        let z0 = end * bogie_z;
        // Bogie frame and side frames.
        cub(p, meshes, dark, [2.1, 0.32, 3.0], [0.0, 0.95, z0]);
        for side in [-1.0_f32, 1.0] {
            cub(p, meshes, dark, [0.26, 0.48, 2.7], [side * 1.0, 0.86, z0]);
            for axle in axle_offsets {
                let z = z0 + axle;
                cyl(
                    p,
                    meshes,
                    wheel,
                    0.46,
                    0.14,
                    [side * 0.75, 0.46, z],
                    side_rot(),
                );
                cyl(
                    p,
                    meshes,
                    steel,
                    0.19,
                    0.17,
                    [side * 0.75, 0.46, z],
                    side_rot(),
                );
                // Brake block beside each wheel.
                cub(
                    p,
                    meshes,
                    dark,
                    [0.12, 0.42, 0.2],
                    [side * 0.92, 0.46, z + axle.signum() * 0.42],
                );
            }
        }
    }
}

fn buffers(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    dark: &Handle<StandardMaterial>,
    steel: &Handle<StandardMaterial>,
    length: f32,
) {
    for end in [-1.0_f32, 1.0] {
        for x in [-0.86_f32, 0.86] {
            cyl(
                p,
                meshes,
                steel,
                0.21,
                0.34,
                [x, 1.26, end * (length / 2.0 + 0.14)],
                front_rot(),
            );
            cub(
                p,
                meshes,
                dark,
                [0.2, 0.26, 0.26],
                [x, 1.26, end * (length / 2.0 + 0.02)],
            );
        }
        cub(
            p,
            meshes,
            dark,
            [0.28, 0.24, 0.5],
            [0.0, 1.12, end * (length / 2.0 + 0.2)],
        );
        cub(
            p,
            meshes,
            steel,
            [0.46, 0.08, 0.3],
            [0.0, 1.05, end * (length / 2.0 + 0.42)],
        );
    }
}

/// Window pillars along a continuous side window band.
fn window_band(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    body: &Handle<StandardMaterial>,
    glass: &Handle<StandardMaterial>,
    start_z: f32,
    end_z: f32,
    y: f32,
    height: f32,
) {
    let span = (end_z - start_z).abs();
    let zc = (start_z + end_z) / 2.0;
    // Glass band slightly proud of the body on both sides.
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            glass,
            [0.06, height, span],
            [side * 1.385, y, zc],
        );
    }
    let count = (span / 1.55).max(1.0) as i32;
    for i in 0..=count {
        let z = start_z + (end_z - start_z) * i as f32 / count as f32;
        for side in [-1.0_f32, 1.0] {
            cub(
                p,
                meshes,
                body,
                [0.09, height + 0.06, 0.15],
                [side * 1.39, y, z],
            );
        }
    }
}

// --- Vehicle builders -------------------------------------------------------

// --- Spawning ---------------------------------------------------------------

pub fn spawn_train(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
) {
    let spec = &state.train;
    for (index, vehicle) in spec.vehicles.iter().enumerate() {
        let center_offset = spec.vehicle_center_offset(index);
        let sample = track.sample(state.s_front - center_offset);
        let root = commands
            .spawn((
                Vehicle { center_offset },
                Transform::from_translation(sample.position)
                    .with_rotation(Quat::from_rotation_y(sample.heading)),
                Visibility::default(),
            ))
            .id();

        // The second DMU car has its cab at the rear end.
        let cab_at_front = match vehicle.kind {
            VehicleKind::DmuCar => index == 0 || spec.kind != crate::trains::TrainKind::Dmu,
            _ => true,
        };

        let (body_c, stripe_c, accent_c) = livery_colors(vehicle.livery);
        let body = mat(&mut materials, body_c, 0.25, 0.42);
        let stripe = mat(&mut materials, stripe_c, 0.15, 0.45);
        let accent = mat(&mut materials, accent_c, 0.05, 0.5);
        let roof = mat(&mut materials, Color::srgb(0.19, 0.20, 0.21), 0.35, 0.55);
        let dark = mat(&mut materials, Color::srgb(0.045, 0.05, 0.055), 0.3, 0.62);
        let steel = mat(&mut materials, Color::srgb(0.35, 0.36, 0.38), 0.75, 0.4);
        let wheel = mat(&mut materials, Color::srgb(0.075, 0.075, 0.08), 0.7, 0.42);
        let glass = mat(&mut materials, Color::srgb(0.02, 0.05, 0.085), 0.6, 0.12);
        let coal = mat(&mut materials, Color::srgb(0.035, 0.035, 0.04), 0.05, 0.95);
        let lamp = materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.95, 0.8),
            emissive: LinearRgba::new(14.0, 12.0, 7.5, 1.0),
            ..default()
        });
        let tail = materials.add(StandardMaterial {
            base_color: Color::srgb(0.9, 0.08, 0.05),
            emissive: LinearRgba::new(8.0, 0.4, 0.25, 1.0),
            ..default()
        });

        let l = vehicle.length_m;
        let dir = if cab_at_front { 1.0_f32 } else { -1.0 };

        commands.entity(root).with_children(|p| {
            // Electric units get a roof pantograph so the overhead line hint
            // is visible on the train itself.
            if vehicle.livery == Livery::Pendolino
                && matches!(vehicle.kind, VehicleKind::Loco | VehicleKind::DmuCar)
            {
                let base_y = l - 3.2;
                cub(
                    p,
                    meshes.as_mut(),
                    &dark,
                    [1.1, 0.08, 1.3],
                    [0.0, 4.10, base_y],
                );
                cub_rot(
                    p,
                    meshes.as_mut(),
                    &steel,
                    [0.06, 0.06, 1.5],
                    [0.0, 4.45, base_y],
                    Quat::from_rotation_x(0.75),
                );
                cub(
                    p,
                    meshes.as_mut(),
                    &steel,
                    [1.5, 0.05, 0.12],
                    [0.0, 4.95, base_y + 0.5],
                );
            }
            match vehicle.kind {
                VehicleKind::Loco => {
                    // Heavy diesel: Co-Co bogies, full-width frame, long hood, cab at the front.
                    wheels(
                        p,
                        meshes.as_mut(),
                        &dark,
                        &wheel,
                        &steel,
                        l,
                        3.25,
                        &[-1.05, 0.0, 1.05],
                    );
                    buffers(p, meshes.as_mut(), &dark, &steel, l);
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.78, 0.42, l - 0.3],
                        [0.0, 1.22, 0.0],
                    ); // underframe
                    cub(
                        p,
                        meshes.as_mut(),
                        &steel,
                        [2.25, 0.95, 4.6],
                        [0.0, 0.78, 0.2],
                    ); // fuel tank
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.3, 0.5, 1.4],
                        [0.0, 0.78, -3.1],
                    ); // air tanks/equipment
                    cyl(
                        p,
                        meshes.as_mut(),
                        &steel,
                        0.36,
                        1.8,
                        [1.35, 0.72, 2.6],
                        front_rot(),
                    );
                    // Body sides and hood.
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.9, 0.95, l - 0.15],
                        [0.0, 1.92, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &stripe,
                        [2.93, 0.26, l - 0.15],
                        [0.0, 1.62, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.5, 1.55, l * 0.56],
                        [0.0, 3.13, -l * 0.17],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.34, 0.16, l * 0.56],
                        [0.0, 3.98, -l * 0.17],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.52, 0.5, l * 0.56],
                        [0.0, 2.55, -l * 0.17],
                    );
                    // Cooler grilles down both hood sides.
                    for side in [-1.0_f32, 1.0] {
                        for i in 0..9 {
                            let z = -l * 0.42 + i as f32 * (l * 0.5 / 9.0) + 0.35;
                            cub(
                                p,
                                meshes.as_mut(),
                                &dark,
                                [0.05, 0.9, 0.24],
                                [side * 1.27, 3.05, z],
                            );
                        }
                    }
                    // Roof fans and exhaust stack.
                    for z in [-l * 0.33, -l * 0.23, -l * 0.13] {
                        cyl(
                            p,
                            meshes.as_mut(),
                            &dark,
                            0.55,
                            0.14,
                            [0.0, 4.08, z],
                            Quat::IDENTITY,
                        );
                        cyl(
                            p,
                            meshes.as_mut(),
                            &steel,
                            0.12,
                            0.18,
                            [0.0, 4.15, z],
                            Quat::IDENTITY,
                        );
                    }
                    cyl(
                        p,
                        meshes.as_mut(),
                        &dark,
                        0.2,
                        0.42,
                        [-0.45, 4.22, -l * 0.02],
                        Quat::IDENTITY,
                    );
                    // Cab at the front end.
                    let cab_z = l / 2.0 - 2.2;
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.9, 2.35, 4.0],
                        [0.0, 3.12, cab_z],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.82, 0.2, 3.85],
                        [0.0, 4.38, cab_z],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &glass,
                        [2.35, 0.8, 0.08],
                        [0.0, 3.86, l / 2.0 - 0.17],
                    ); // windscreen
                    for side in [-1.0_f32, 1.0] {
                        cub(
                            p,
                            meshes.as_mut(),
                            &glass,
                            [0.08, 0.72, 1.25],
                            [side * 1.43, 3.86, cab_z + 0.3],
                        ); // cab side window
                        cub(
                            p,
                            meshes.as_mut(),
                            &body,
                            [0.08, 1.85, 0.8],
                            [side * 1.46, 2.65, cab_z - 0.9],
                        ); // cab door
                        cub(
                            p,
                            meshes.as_mut(),
                            &glass,
                            [0.09, 0.5, 0.45],
                            [side * 1.47, 3.5, cab_z - 0.9],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &steel,
                            [0.05, 1.5, 0.05],
                            [side * 1.4, 2.8, l / 2.0 - 0.06],
                        ); // handrail
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [0.26, 0.2, 0.3],
                            [side * 1.15, 2.98, l / 2.0 + 0.05],
                        ); // headlight housing
                        cub(
                            p,
                            meshes.as_mut(),
                            &lamp,
                            [0.22, 0.16, 0.05],
                            [side * 1.15, 2.98, l / 2.0 + 0.21],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [0.2, 0.16, 0.24],
                            [side * 0.72, 2.2, l / 2.0 + 0.05],
                        ); // marker
                        cub(
                            p,
                            meshes.as_mut(),
                            &tail,
                            [0.14, 0.12, 0.05],
                            [side * 0.72, 2.2, l / 2.0 + 0.19],
                        );
                    }
                    cub(
                        p,
                        meshes.as_mut(),
                        &lamp,
                        [0.2, 0.16, 0.05],
                        [0.0, 3.32, l / 2.0 + 0.03],
                    ); // top headlight
                    cub(
                        p,
                        meshes.as_mut(),
                        &accent,
                        [2.9, 1.05, 0.08],
                        [0.0, 2.3, l / 2.0 + 0.01],
                    ); // yellow front panel
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.5, 0.5, 0.1],
                        [0.0, 1.3, l / 2.0 + 0.06],
                    );
                    // Horns on the cab roof.
                    for x in [-0.35_f32, 0.35] {
                        cyl(
                            p,
                            meshes.as_mut(),
                            &steel,
                            0.06,
                            0.5,
                            [x, 4.55, cab_z - 0.6],
                            front_rot(),
                        );
                    }
                    // Rear of hood: dark radiator panel.
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.2, 1.3, 0.08],
                        [0.0, 3.1, -l / 2.0 + 0.02],
                    );
                }
                VehicleKind::PowerCar => {
                    // Class 43: slab body, sloped nose, cab windows, roof fans and exhausts.
                    wheels(
                        p,
                        meshes.as_mut(),
                        &dark,
                        &wheel,
                        &steel,
                        l,
                        2.65,
                        &[-1.0, 1.0],
                    );
                    buffers(p, meshes.as_mut(), &dark, &steel, l);
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.7, 0.38, l - 0.2],
                        [0.0, 1.18, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.78, 2.05, l - 0.25],
                        [0.0, 2.42, -0.05],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &stripe,
                        [2.81, 0.24, l - 0.25],
                        [0.0, 1.62, -0.05],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.6, 0.2, l - 0.5],
                        [0.0, 3.55, -0.1],
                    );
                    // Nose.
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.62, 1.25, 2.3],
                        [0.0, 1.95, l / 2.0 - 1.05],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &accent,
                        [2.72, 1.15, 0.1],
                        [0.0, 1.98, l / 2.0 + 0.06],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.72, 0.28, 0.9],
                        [0.0, 2.72, l / 2.0 + 0.02],
                    );
                    // Cab windscreen and side windows.
                    cub(
                        p,
                        meshes.as_mut(),
                        &glass,
                        [2.25, 0.72, 0.09],
                        [0.0, 3.12, l / 2.0 - 0.28],
                    );
                    for side in [-1.0_f32, 1.0] {
                        cub(
                            p,
                            meshes.as_mut(),
                            &glass,
                            [0.08, 0.62, 1.3],
                            [side * 1.4, 3.05, l / 2.0 - 1.35],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [0.05, 0.75, 0.3],
                            [side * 1.41, 1.95, l / 2.0 + 0.12],
                        ); // marker panel
                        cub(
                            p,
                            meshes.as_mut(),
                            &lamp,
                            [0.05, 0.34, 0.24],
                            [side * 1.43, 2.15, l / 2.0 + 0.12],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &tail,
                            [0.05, 0.16, 0.16],
                            [side * 1.43, 1.85, l / 2.0 + 0.12],
                        );
                        // Long side grilles and luggage doors.
                        for i in 0..5 {
                            let z = -l * 0.3 + i as f32 * 1.9;
                            cub(
                                p,
                                meshes.as_mut(),
                                &dark,
                                [0.05, 1.0, 1.3],
                                [side * 1.4, 2.75, z],
                            );
                        }
                        cub(
                            p,
                            meshes.as_mut(),
                            &body,
                            [0.06, 1.75, 0.85],
                            [side * 1.4, 2.4, -l / 2.0 + 1.3],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &glass,
                            [0.07, 0.5, 0.5],
                            [side * 1.41, 3.1, -l / 2.0 + 1.3],
                        );
                    }
                    for z in [-l * 0.1, l * 0.12] {
                        cyl(
                            p,
                            meshes.as_mut(),
                            &dark,
                            0.55,
                            0.15,
                            [0.0, 3.7, z],
                            Quat::IDENTITY,
                        );
                        cyl(
                            p,
                            meshes.as_mut(),
                            &steel,
                            0.1,
                            0.18,
                            [0.0, 3.77, z],
                            Quat::IDENTITY,
                        );
                    }
                    for z in [-l * 0.28, -l * 0.24] {
                        cyl(
                            p,
                            meshes.as_mut(),
                            &dark,
                            0.16,
                            0.36,
                            [0.55, 3.82, z],
                            Quat::IDENTITY,
                        );
                    }
                    // Rear end door and window.
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [1.0, 1.9, 0.08],
                        [0.0, 2.3, -l / 2.0 + 0.08],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &glass,
                        [0.7, 0.55, 0.09],
                        [0.0, 2.9, -l / 2.0 + 0.07],
                    );
                }
                VehicleKind::DmuCar => {
                    // Sprinter car: each car has a cab at its outer end and a gangway at the inner end.
                    wheels(
                        p,
                        meshes.as_mut(),
                        &dark,
                        &wheel,
                        &steel,
                        l,
                        3.65,
                        &[-1.0, 1.0],
                    );
                    buffers(p, meshes.as_mut(), &dark, &steel, l);
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.72, 0.36, l - 0.2],
                        [0.0, 1.18, 0.0],
                    );
                    // Underfloor engine and equipment.
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.2, 0.72, 4.8],
                        [0.0, 0.78, -dir * 2.6],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &steel,
                        [1.9, 0.62, 2.2],
                        [0.0, 0.8, dir * 3.4],
                    );
                    // Body, roof, windows, doors, stripe.
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.78, 2.55, l - 0.1],
                        [0.0, 2.52, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.55, 0.22, l - 0.5],
                        [0.0, 3.86, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &stripe,
                        [2.81, 0.28, l - 0.1],
                        [0.0, 1.6, 0.0],
                    );
                    window_band(
                        p,
                        meshes.as_mut(),
                        &body,
                        &glass,
                        -l / 2.0 + 3.4,
                        l / 2.0 - 3.1,
                        3.02,
                        0.78,
                    );
                    for side in [-1.0_f32, 1.0] {
                        for dz in [-l / 2.0 + 2.0, l / 2.0 - 1.7] {
                            cub(
                                p,
                                meshes.as_mut(),
                                &body,
                                [0.07, 1.95, 0.85],
                                [side * 1.41, 2.3, dz],
                            );
                            cub(
                                p,
                                meshes.as_mut(),
                                &glass,
                                [0.08, 0.55, 0.42],
                                [side * 1.42, 3.0, dz],
                            );
                        }
                        // Cab side window and front end lights.
                        cub(
                            p,
                            meshes.as_mut(),
                            &glass,
                            [0.08, 0.7, 1.1],
                            [side * 1.41, 3.05, dir * (l / 2.0 - 0.9)],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [0.26, 0.2, 0.3],
                            [side * 0.9, 2.42, dir * (l / 2.0 + 0.05)],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &lamp,
                            [0.22, 0.16, 0.05],
                            [side * 0.9, 2.42, dir * (l / 2.0 + 0.21)],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &tail,
                            [0.12, 0.1, 0.05],
                            [side * 0.55, 2.05, dir * (l / 2.0 + 0.06)],
                        );
                    }
                    // Cab front: windscreen, yellow warning panel, gangway at inner end.
                    cub(
                        p,
                        meshes.as_mut(),
                        &glass,
                        [2.3, 0.82, 0.09],
                        [0.0, 3.12, dir * (l / 2.0 - 0.04)],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &accent,
                        [2.78, 0.95, 0.1],
                        [0.0, 1.95, dir * (l / 2.0 + 0.04)],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [1.3, 1.95, 0.3],
                        [0.0, 2.25, -dir * (l / 2.0 + 0.1)],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.56, 0.25, 1.0],
                        [0.0, 3.7, -dir * (l / 2.0 - 0.6)],
                    );
                    // Roof air-conditioning and exhaust.
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [1.5, 0.24, 2.6],
                        [0.0, 4.05, -dir * 2.0],
                    );
                    cyl(
                        p,
                        meshes.as_mut(),
                        &dark,
                        0.16,
                        0.3,
                        [0.5, 4.15, dir * 2.6],
                        Quat::IDENTITY,
                    );
                }
                VehicleKind::Coach => {
                    // Mk3 coach: 23 m body, doors at the ends and centre, gangways both ends.
                    wheels(
                        p,
                        meshes.as_mut(),
                        &dark,
                        &wheel,
                        &steel,
                        l,
                        3.55,
                        &[-1.0, 1.0],
                    );
                    buffers(p, meshes.as_mut(), &dark, &steel, l);
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.72, 0.36, l - 0.2],
                        [0.0, 1.18, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.0, 0.66, 3.0],
                        [0.0, 0.78, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &steel,
                        [1.7, 0.55, 2.0],
                        [0.0, 0.82, -l * 0.28],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.78, 2.55, l - 0.1],
                        [0.0, 2.52, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &roof,
                        [2.5, 0.24, l - 0.4],
                        [0.0, 3.9, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &stripe,
                        [2.81, 0.24, l - 0.1],
                        [0.0, 1.62, 0.0],
                    );
                    window_band(
                        p,
                        meshes.as_mut(),
                        &body,
                        &glass,
                        -l / 2.0 + 3.0,
                        l / 2.0 - 3.0,
                        3.05,
                        0.8,
                    );
                    for side in [-1.0_f32, 1.0] {
                        for dz in [-l / 2.0 + 1.6, 0.0, l / 2.0 - 1.6] {
                            cub(
                                p,
                                meshes.as_mut(),
                                &body,
                                [0.07, 1.95, 0.9],
                                [side * 1.41, 2.3, dz],
                            );
                            cub(
                                p,
                                meshes.as_mut(),
                                &glass,
                                [0.08, 0.55, 0.42],
                                [side * 1.42, 3.0, dz],
                            );
                        }
                    }
                    for end in [-1.0_f32, 1.0] {
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [1.3, 2.0, 0.3],
                            [0.0, 2.3, end * (l / 2.0 + 0.08)],
                        );
                        cub(
                            p,
                            meshes.as_mut(),
                            &roof,
                            [2.5, 0.26, 0.9],
                            [0.0, 3.72, end * (l / 2.0 - 0.5)],
                        );
                    }
                    for z in [-l * 0.3, -l * 0.1, l * 0.1, l * 0.3] {
                        cub(p, meshes.as_mut(), &roof, [1.1, 0.14, 1.1], [0.0, 4.05, z]);
                    }
                }
                VehicleKind::Wagon => {
                    // HOA aggregate hopper: bogies, underframe, ribbed tub and a coal load.
                    wheels(
                        p,
                        meshes.as_mut(),
                        &dark,
                        &wheel,
                        &steel,
                        l,
                        2.15,
                        &[-0.95, 0.95],
                    );
                    buffers(p, meshes.as_mut(), &dark, &steel, l);
                    cub(
                        p,
                        meshes.as_mut(),
                        &dark,
                        [2.68, 0.28, l - 0.15],
                        [0.0, 1.16, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.62, 0.55, l - 1.2],
                        [0.0, 1.55, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &body,
                        [2.66, 1.1, l - 0.75],
                        [0.0, 2.33, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &stripe,
                        [2.7, 0.18, l - 0.7],
                        [0.0, 1.78, 0.0],
                    );
                    cub(
                        p,
                        meshes.as_mut(),
                        &accent,
                        [2.72, 0.12, l - 0.4],
                        [0.0, 2.94, 0.0],
                    );
                    // Vertical strengthening ribs down both sides.
                    for side in [-1.0_f32, 1.0] {
                        for i in 0..7 {
                            let z = -l / 2.0 + 0.8 + i as f32 * (l - 1.6) / 6.0;
                            cub(
                                p,
                                meshes.as_mut(),
                                &body,
                                [0.1, 1.05, 0.14],
                                [side * 1.36, 2.33, z],
                            );
                        }
                        cub(
                            p,
                            meshes.as_mut(),
                            &dark,
                            [0.06, 0.5, 0.9],
                            [side * 1.34, 1.3, 0.0],
                        ); // brake gear
                    }
                    cub(
                        p,
                        meshes.as_mut(),
                        &coal,
                        [2.25, 0.3, l - 1.5],
                        [0.0, 2.93, 0.0],
                    );
                    for z in [-l * 0.25, l * 0.25] {
                        cub(p, meshes.as_mut(), &dark, [2.0, 0.25, 0.5], [0.0, 1.02, z]);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::TrainCatalog;

    fn state_for(index: usize) -> TrainState {
        let catalog = TrainCatalog::builtin();
        TrainState::new(4500.0, catalog.trains[index].spec.clone())
    }

    #[test]
    fn train_state_uses_real_specs() {
        let class66 = state_for(0);
        assert_eq!(class66.train.number, "66752");
        assert!((class66.mass_kg - 729_600.0).abs() < 1.0);
        assert!((class66.power_w - 2_460_000.0).abs() < 1.0);
        assert!((class66.max_traction_n - 409_000.0).abs() < 1.0);
        assert!((class66.max_speed_mps - 120.0 / 3.6).abs() < 0.01);
        assert!(class66.consist_length > 100.0);
        let dmu = state_for(2);
        assert!(dmu.consist_length > 40.0 && dmu.consist_length < 55.0);
        assert!(dmu.max_speed_mps > 39.0);
    }

    #[test]
    fn throttle_moves_train_forward() {
        let mut state = state_for(2);
        let start = state.s_front;
        state.throttle = MAX_THROTTLE;
        for _ in 0..300 {
            step_physics(&mut state, 0.0, 4500.0, 0.05);
        }
        assert!(state.s_front > start + 20.0, "moved to {}", state.s_front);
        assert!(state.speed_mps > 3.0);
        assert!(state.speed_mps <= state.max_speed_mps);
    }

    #[test]
    fn brake_stops_and_holds_train() {
        let mut state = state_for(0);
        state.s_front = 3000.0;
        state.speed_mps = 20.0;
        state.brake = MAX_BRAKE;
        for _ in 0..2000 {
            step_physics(&mut state, 0.0, 4500.0, 0.05);
        }
        assert!(state.speed_mps.abs() < 0.01);
        let held = state.s_front;
        for _ in 0..100 {
            step_physics(&mut state, 0.0, 4500.0, 0.05);
        }
        assert!((state.s_front - held).abs() < 0.001);
    }

    #[test]
    fn reverser_moves_train_backward() {
        let mut state = state_for(1);
        let start = state.s_front;
        state.reverser = Reverser::Reverse;
        state.throttle = 4;
        for _ in 0..200 {
            step_physics(&mut state, 0.0, 4500.0, 0.05);
        }
        assert!(state.s_front < start - 2.0);
        assert!(state.speed_mps < 0.0);
    }

    #[test]
    fn train_stays_on_route() {
        let mut state = state_for(2);
        state.throttle = MAX_THROTTLE;
        state.reverser = Reverser::Reverse;
        for _ in 0..20_000 {
            step_physics(&mut state, -1.0, 4500.0, 0.1);
        }
        assert!(state.s_front >= state.lower_bound() - 0.001);
        assert!(state.s_front <= 4500.0 + 0.001);

        state.reverser = Reverser::Forward;
        for _ in 0..40_000 {
            step_physics(&mut state, 0.0, 4500.0, 0.1);
        }
        assert!(state.s_front <= 4500.0 + 0.001);
        assert!(state.speed_kmh() <= state.train.max_speed_kmh + 0.01);
    }
}
