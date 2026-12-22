//! Train physics and models.
//!
//! Each train is described in `assets/trains.ron` with real British class
//! names, numbers and performance figures. Vehicles are built from many
//! parts (underframe, bogies, wheels, body, roof, cab, glazing, lights,
//! grilles, buffers, couplers, pantograph-free exhaust and roof fans) because
//! no usable open-licensed British glTF models were found.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::collections::HashMap;
use std::path::Path;

use crate::content;
use crate::route::TrackPath;
use crate::shapes::{self, ShapeData};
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

/// Main livery colours: body paint, stripe, accent and secondary band.
fn livery_colors(livery: Livery) -> (Color, Color, Color, Color) {
    match livery {
        // GB Railfreight: bright orange upper body, deep blue lower band,
        // yellow warning panel and warm white branding.
        Livery::Gbrf => (
            Color::srgb(0.92, 0.34, 0.035),
            Color::srgb(0.035, 0.115, 0.30),
            Color::srgb(0.97, 0.78, 0.055),
            Color::srgb(0.90, 0.90, 0.87),
        ),
        // BR InterCity: graphite body, light grey window band, red stripe,
        // yellow warning nose.
        Livery::Intercity => (
            Color::srgb(0.11, 0.12, 0.135),
            Color::srgb(0.76, 0.085, 0.065),
            Color::srgb(0.96, 0.80, 0.055),
            Color::srgb(0.80, 0.81, 0.78),
        ),
        // Northern: purple body, white band, teal accents.
        Livery::Northern => (
            Color::srgb(0.28, 0.11, 0.42),
            Color::srgb(0.92, 0.93, 0.95),
            Color::srgb(0.10, 0.62, 0.62),
            Color::srgb(0.96, 0.96, 0.96),
        ),
        // Avanti West Coast Pendolino: silver-white body, black window
        // band and roof, red doors and lower stripe, orange cab swoosh.
        Livery::Pendolino => (
            Color::srgb(0.82, 0.835, 0.85),
            Color::srgb(0.74, 0.095, 0.11),
            Color::srgb(0.035, 0.04, 0.05),
            Color::srgb(0.93, 0.35, 0.07),
        ),
        // BR green with a yellow warning panel.
        Livery::BrGreen => (
            Color::srgb(0.06, 0.22, 0.12),
            Color::srgb(0.88, 0.66, 0.08),
            Color::srgb(0.05, 0.06, 0.05),
            Color::srgb(0.90, 0.77, 0.14),
        ),
        // Coal hopper: faded rust red.
        Livery::Coal => (
            Color::srgb(0.38, 0.17, 0.10),
            Color::srgb(0.20, 0.20, 0.21),
            Color::srgb(0.80, 0.72, 0.15),
            Color::srgb(0.82, 0.74, 0.20),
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

#[path = "train_build_a.rs"]
mod build_a;
#[path = "train_build_b.rs"]
mod build_b;
#[path = "train_parts.rs"]
mod parts;
#[path = "train_mesh.rs"]
mod mesh;
#[path = "train_shape.rs"]
mod shape;

pub use shape::spawn_train;

#[cfg(test)]
#[path = "train_tests.rs"]
mod tests;
