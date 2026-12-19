//! The 3D world: sky, lighting, terrain, track, scenery and cameras.
//!
//! Everything here is generated in code from simple meshes. The game needs no
//! downloaded models or textures.

use bevy::{
    asset::RenderAssetUsages,
    light::{CascadeShadowConfigBuilder, NotShadowCaster},
    mesh::Indices,
    prelude::*,
    render::render_resource::PrimitiveTopology,
};

use crate::{
    route::TrackPath,
    train::{CONSIST_LENGTH_M, TrainState},
};

pub fn sky_color() -> Color {
    Color::srgb(0.46, 0.66, 0.90)
}

/// Chase camera behind the train, or driver's-eye camera at the front.
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraMode {
    #[default]
    Chase,
    Cab,
}

impl CameraMode {
    pub fn toggled(self) -> Self {
        match self {
            CameraMode::Chase => CameraMode::Cab,
            CameraMode::Cab => CameraMode::Chase,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CameraMode::Chase => "Chase cam",
            CameraMode::Cab => "Cab view",
        }
    }
}

#[derive(Component)]
pub struct MainCamera;

// --- Height and colour of the generated ground ------------------------------

const TERRAIN_SAMPLE_STEP_M: f32 = 4.0;
const TERRAIN_HALF_WIDTH_M: f32 = 280.0;
const TERRAIN_COLUMNS: usize = 23;

/// Height of the ground relative to the rail top at the same point on the route.
///
/// Near the track the ground is a flat shelf under the ballast. Farther away it
/// rolls gently and rises towards the edge of the terrain to give a valley feel.
fn terrain_offset(s: f32, lateral: f32) -> f32 {
    let distance = lateral.abs();
    let far = smoothstep(6.0, 28.0, distance);
    let rolling = 2.0 * (s * 0.010 + lateral * 0.016 + 0.8).sin()
        + 1.1 * (s * 0.024 - lateral * 0.021 + 2.1).sin()
        + 0.65 * (lateral * 0.033 + s * 0.004).cos();
    // Shallow drainage ditch beside the ballast shoulder.
    let ditch = -0.22 * smoothstep(4.5, 7.5, distance) * (1.0 - smoothstep(9.0, 16.0, distance));
    // The valley sides climb towards the edges of the terrain mesh.
    let rise = smoothstep(45.0, TERRAIN_HALF_WIDTH_M, distance) * (distance - 45.0).max(0.0) * 0.05;
    -0.62 + ditch + far * rolling + rise
}

fn terrain_color(s: f32, lateral: f32) -> [f32; 4] {
    const GRASS_DARK: [f32; 4] = [0.070, 0.185, 0.042, 1.0];
    const GRASS_LIGHT: [f32; 4] = [0.170, 0.320, 0.070, 1.0];
    const SHOULDER: [f32; 4] = [0.230, 0.190, 0.120, 1.0];

    let shade =
        0.5 + 0.5 * (s * 0.031 + lateral * 0.047 + 1.7 * (s * 0.013 - lateral * 0.019).sin()).sin();
    let grass = mix_color(GRASS_DARK, GRASS_LIGHT, shade);
    let shoulder = 1.0 - smoothstep(5.0, 11.5, lateral.abs());
    mix_color(grass, SHOULDER, shoulder)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix_color(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

// --- Start-up ---------------------------------------------------------------

pub fn setup_world(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    camera_mode: Res<CameraMode>,
) {
    info!("Route: {} - {}", track.name, track.description);

    // Sun. The shadows cover the area around the player, not the whole route.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.96, 0.88),
            illuminance: 32_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(0.0, 60.0, 0.0)
            .looking_to(Vec3::new(-0.35, -0.72, 0.55).normalize(), Vec3::Y),
        CascadeShadowConfigBuilder {
            first_cascade_far_bound: 22.0,
            maximum_distance: 180.0,
            ..default()
        }
        .build(),
    ));

    spawn_terrain(&mut commands, &mut meshes, &mut materials, &track);
    spawn_track(&mut commands, &mut meshes, &mut materials, &track);
    spawn_station(&mut commands, &mut meshes, &mut materials, &track);
    spawn_water_tower(&mut commands, &mut meshes, &mut materials, &track);
    spawn_barn(&mut commands, &mut meshes, &mut materials, &track);
    spawn_poles(&mut commands, &mut meshes, &mut materials, &track);
    spawn_trees(&mut commands, &mut meshes, &mut materials, &track);

    let (eye, target, fov) = camera_pose(*camera_mode, &state, &track);
    commands.spawn((
        MainCamera,
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov,
            near: 0.1,
            far: 3_500.0,
            ..default()
        }),
        Transform::from_translation(eye).looking_at(target, Vec3::Y),
        DistanceFog {
            color: sky_color(),
            falloff: FogFalloff::Linear {
                start: 150.0,
                end: 950.0,
            },
            ..default()
        },
    ));
}

/// Eye position, look-at target and field of view for the selected camera.
pub fn camera_pose(mode: CameraMode, state: &TrainState, track: &TrackPath) -> (Vec3, Vec3, f32) {
    let front = state.s_front;
    match mode {
        CameraMode::Chase => {
            // Behind and above the last wagon, looking past the train at the
            // track ahead. The camera stays close enough that all four
            // vehicles are visible in one view.
            let camera_s = (front - CONSIST_LENGTH_M - 14.0).max(0.3);
            let camera_sample = track.sample(camera_s);
            let look_sample = track.sample(front + 8.0);
            (
                camera_sample.position + Vec3::Y * 9.5,
                look_sample.position + Vec3::Y * 2.0,
                52.0_f32.to_radians(),
            )
        }
        CameraMode::Cab => {
            // Driver's eye at the front of the cab, just ahead of the glass.
            let eye_sample = track.sample((front - 0.30).max(0.0));
            let aim_sample = track.sample(front + 26.0);
            (
                eye_sample.position + Vec3::Y * 2.92,
                aim_sample.position + Vec3::Y * 2.0,
                68.0_f32.to_radians(),
            )
        }
    }
}

pub fn update_camera(
    track: Res<TrackPath>,
    state: Res<TrainState>,
    mode: Res<CameraMode>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
) {
    let Ok((mut transform, mut projection)) = cameras.single_mut() else {
        return;
    };
    let (eye, target, fov) = camera_pose(*mode, &state, &track);
    *transform = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    if let Projection::Perspective(perspective) = &mut *projection {
        perspective.fov = fov;
    }
}

// --- Terrain ----------------------------------------------------------------

fn spawn_terrain(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let mut lateral_values = [0.0_f32; TERRAIN_COLUMNS];
    for (index, lateral) in lateral_values.iter_mut().enumerate() {
        // Denser columns near the track, wider apart near the horizon.
        let t = index as f32 / (TERRAIN_COLUMNS - 1) as f32 * 2.0 - 1.0;
        let magnitude = TERRAIN_HALF_WIDTH_M * t.abs().powf(1.7);
        *lateral = magnitude.copysign(t);
    }

    let row_count = (track.length / TERRAIN_SAMPLE_STEP_M).ceil() as usize + 1;
    let vertex_count = row_count * TERRAIN_COLUMNS;
    let mut positions = Vec::with_capacity(vertex_count);
    let mut colors = Vec::with_capacity(vertex_count);
    let mut indices = Vec::with_capacity((row_count - 1) * (TERRAIN_COLUMNS - 1) * 6);

    for row in 0..row_count {
        let s = (row as f32 * TERRAIN_SAMPLE_STEP_M).min(track.length);
        let sample = track.sample(s);
        let right = sample.right();
        for &lateral in &lateral_values {
            let ground_y = sample.position.y + terrain_offset(s, lateral);
            positions.push([
                sample.position.x + right.x * lateral,
                ground_y,
                sample.position.z + right.z * lateral,
            ]);
            colors.push(terrain_color(s, lateral));
        }
    }

    for row in 0..row_count - 1 {
        for column in 0..TERRAIN_COLUMNS - 1 {
            let top_left = (row * TERRAIN_COLUMNS + column) as u32;
            let top_right = top_left + 1;
            let bottom_left = top_left + TERRAIN_COLUMNS as u32;
            let bottom_right = bottom_left + 1;
            indices.extend_from_slice(&[
                top_left,
                top_right,
                bottom_left,
                top_right,
                bottom_right,
                bottom_left,
            ]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(indices));
    mesh.compute_normals();

    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::WHITE,
            metallic: 0.0,
            perceptual_roughness: 1.0,
            // Double-sided, so a mistaken winding can never hide the ground.
            cull_mode: None,
            ..default()
        })),
        NotShadowCaster,
    ));
}

// --- Track ------------------------------------------------------------------

fn spawn_track(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let piece_len = track.step_len + 0.08;
    let ballast_mesh = meshes.add(Cuboid::new(4.0, 0.28, piece_len));
    let rail_mesh = meshes.add(Cuboid::new(0.12, 0.16, piece_len));
    let sleeper_mesh = meshes.add(Cuboid::new(2.70, 0.14, 0.24));

    let ballast_material = pbr(materials, Color::srgb(0.27, 0.25, 0.22), 0.0, 0.96);
    let rail_material = pbr(materials, Color::srgb(0.42, 0.36, 0.32), 0.85, 0.34);
    let sleeper_material = pbr(materials, Color::srgb(0.23, 0.15, 0.09), 0.0, 0.9);

    let segment_count = (track.length / track.step_len).round() as usize;
    for index in 0..segment_count {
        let start = track.sample(index as f32 * track.step_len);
        let end = track.sample((index + 1) as f32 * track.step_len);
        let middle = (start.position + end.position) * 0.5;
        let direction = (end.position - start.position).normalize_or_zero();
        let rotation = Transform::from_translation(middle)
            .looking_to(direction, Vec3::Y)
            .rotation;
        let right = (start.right() + end.right()).normalize_or_zero();

        // Ballast bed.
        commands.spawn((
            Mesh3d(ballast_mesh.clone()),
            MeshMaterial3d(ballast_material.clone()),
            Transform {
                translation: middle + Vec3::NEG_Y * 0.45,
                rotation,
                ..default()
            },
            NotShadowCaster,
        ));

        // Two rails, at standard gauge (1.435 m between rail centres).
        for side in [-1.0_f32, 1.0] {
            commands.spawn((
                Mesh3d(rail_mesh.clone()),
                MeshMaterial3d(rail_material.clone()),
                Transform {
                    translation: middle + right * side * 0.7175 + Vec3::NEG_Y * 0.09,
                    rotation,
                    ..default()
                },
            ));
        }

        // Two sleepers per piece.
        for offset in [-track.step_len * 0.25, track.step_len * 0.25] {
            commands.spawn((
                Mesh3d(sleeper_mesh.clone()),
                MeshMaterial3d(sleeper_material.clone()),
                Transform {
                    translation: middle + direction * offset + Vec3::NEG_Y * 0.24,
                    rotation,
                    ..default()
                },
                NotShadowCaster,
            ));
        }
    }

    // Buffer stop at the terminus.
    let end = track.sample((track.length - 0.10).max(0.0));
    let red = pbr(materials, Color::srgb(0.70, 0.07, 0.05), 0.1, 0.6);
    let white = pbr(materials, Color::srgb(0.88, 0.86, 0.80), 0.0, 0.7);
    let crossbar = meshes.add(Cuboid::new(3.1, 0.42, 0.26));
    let post = meshes.add(Cuboid::new(0.32, 0.78, 0.32));
    let buffer_rotation = Quat::from_rotation_y(end.heading);
    commands
        .spawn((
            Transform::from_translation(end.position).with_rotation(buffer_rotation),
            Visibility::default(),
        ))
        .with_children(|p| {
            spawn_mesh(
                p,
                crossbar.clone(),
                red.clone(),
                Transform::from_xyz(0.0, 0.56, 0.0),
            );
            for side in [-1.0_f32, 1.0] {
                spawn_mesh(
                    p,
                    post.clone(),
                    white.clone(),
                    Transform::from_xyz(side * 1.20, 0.22, 0.0),
                );
            }
        });
}

// --- Scenery ----------------------------------------------------------------

fn spawn_station(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let sample = track.sample(95.0);
    let wall = pbr(materials, Color::srgb(0.86, 0.80, 0.66), 0.0, 0.86);
    let roof = pbr(materials, Color::srgb(0.34, 0.11, 0.07), 0.0, 0.82);
    let platform = pbr(materials, Color::srgb(0.52, 0.50, 0.46), 0.0, 0.95);
    let edge_line = pbr(materials, Color::srgb(0.93, 0.85, 0.35), 0.0, 0.8);
    let glass = pbr(materials, Color::srgb(0.03, 0.06, 0.09), 0.4, 0.2);
    let trim = pbr(materials, Color::srgb(0.16, 0.10, 0.06), 0.0, 0.82);

    let roof_angle = 0.55_f32;
    let roof_slab = meshes.add(Cuboid::new(2.9, 0.22, 7.8));
    let house_x = -10.2_f32; // local -X is to the right of the track

    commands
        .spawn((
            Transform::from_translation(sample.position)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            Visibility::default(),
        ))
        .with_children(|p| {
            // Low platform along the right-hand side of the track.
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(4.2, 0.50, 48.0)),
                platform,
                Transform::from_xyz(-4.3, -0.42, 0.0),
            );
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(0.22, 0.03, 48.0)),
                edge_line,
                Transform::from_xyz(-2.55, -0.155, 0.0),
            );

            // Station house.
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(4.2, 3.8, 7.0)),
                wall,
                Transform::from_xyz(house_x, 1.28, 0.0),
            );
            spawn_mesh(
                p,
                roof_slab.clone(),
                roof.clone(),
                Transform::from_xyz(house_x + 1.16, 3.88, 0.0)
                    .with_rotation(Quat::from_rotation_z(-roof_angle)),
            );
            spawn_mesh(
                p,
                roof_slab,
                roof.clone(),
                Transform::from_xyz(house_x - 1.16, 3.88, 0.0)
                    .with_rotation(Quat::from_rotation_z(roof_angle)),
            );
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(0.55, 1.0, 0.55)),
                roof,
                Transform::from_xyz(house_x - 0.9, 4.25, 2.0),
            );

            // Door and two windows on the wall that faces the track.
            let face_x = house_x + 2.14;
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(0.08, 2.1, 1.2)),
                trim.clone(),
                Transform::from_xyz(face_x, 0.43, 0.0),
            );
            for window_z in [-2.3_f32, 2.3] {
                spawn_mesh(
                    p,
                    meshes.add(Cuboid::new(0.08, 1.1, 1.35)),
                    trim.clone(),
                    Transform::from_xyz(face_x, 1.65, window_z),
                );
                spawn_mesh(
                    p,
                    meshes.add(Cuboid::new(0.09, 0.88, 1.13)),
                    glass.clone(),
                    Transform::from_xyz(face_x + 0.01, 1.65, window_z),
                );
            }
        });
}

fn spawn_water_tower(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let s = 210.0;
    let sample = track.sample(s);
    // Left of the track is local +X in a vehicle-aligned frame.
    let local_x = 11.0_f32;
    let base_y = terrain_offset(s, -local_x);

    let stone = pbr(materials, Color::srgb(0.46, 0.44, 0.40), 0.0, 0.93);
    let tank = pbr(materials, Color::srgb(0.46, 0.34, 0.22), 0.05, 0.86);
    let roof = pbr(materials, Color::srgb(0.20, 0.20, 0.21), 0.2, 0.7);
    let band = pbr(materials, Color::srgb(0.10, 0.10, 0.11), 0.4, 0.6);

    let column = meshes.add(Cylinder::new(1.55, 5.2));
    let barrel = meshes.add(Cylinder::new(2.45, 2.8));
    let cone = meshes.add(Cone::new(2.75, 1.3));
    let hoop = meshes.add(Cylinder::new(2.50, 0.12));

    commands
        .spawn((
            Transform::from_translation(sample.position)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            Visibility::default(),
        ))
        .with_children(|p| {
            spawn_mesh(
                p,
                column,
                stone,
                Transform::from_xyz(local_x, base_y + 2.55, 0.0),
            );
            spawn_mesh(
                p,
                barrel,
                tank,
                Transform::from_xyz(local_x, base_y + 6.55, 0.0),
            );
            for height in [5.55_f32, 7.55] {
                spawn_mesh(
                    p,
                    hoop.clone(),
                    band.clone(),
                    Transform::from_xyz(local_x, base_y + height, 0.0),
                );
            }
            spawn_mesh(
                p,
                cone,
                roof,
                Transform::from_xyz(local_x, base_y + 8.60, 0.0),
            );
        });
}

fn spawn_barn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let s = 1750.0;
    let lateral_right = 32.0_f32;
    let sample = track.sample(s);
    let local_x = -lateral_right; // local -X is to the right of the track
    let base_y = terrain_offset(s, lateral_right) - 0.15;

    let wall = pbr(materials, Color::srgb(0.50, 0.12, 0.08), 0.0, 0.86);
    let roof = pbr(materials, Color::srgb(0.19, 0.19, 0.20), 0.15, 0.78);
    let door = pbr(materials, Color::srgb(0.17, 0.09, 0.06), 0.0, 0.85);

    let roof_angle = 0.46_f32;
    let roof_slab = meshes.add(Cuboid::new(5.0, 0.25, 11.8));

    commands
        .spawn((
            Transform::from_translation(sample.position)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            Visibility::default(),
        ))
        .with_children(|p| {
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(8.0, 5.0, 11.0)),
                wall,
                Transform::from_xyz(local_x, base_y + 2.5, 0.0),
            );
            spawn_mesh(
                p,
                roof_slab.clone(),
                roof.clone(),
                Transform::from_xyz(local_x + 2.05, base_y + 6.05, 0.0)
                    .with_rotation(Quat::from_rotation_z(-roof_angle)),
            );
            spawn_mesh(
                p,
                roof_slab,
                roof,
                Transform::from_xyz(local_x - 2.05, base_y + 6.05, 0.0)
                    .with_rotation(Quat::from_rotation_z(roof_angle)),
            );
            spawn_mesh(
                p,
                meshes.add(Cuboid::new(0.10, 3.4, 3.6)),
                door,
                Transform::from_xyz(local_x + 4.03, base_y + 1.7, 0.0),
            );
        });
}

fn spawn_poles(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    // Simple telegraph poles along the right-hand side of the line.
    let pole_mesh = meshes.add(Cylinder::new(0.12, 6.8));
    let bar_mesh = meshes.add(Cuboid::new(1.9, 0.12, 0.12));
    let wood = pbr(materials, Color::srgb(0.24, 0.16, 0.10), 0.0, 0.9);
    let lateral = 5.6_f32;

    let mut s = 28.0_f32;
    while s < track.length - 8.0 {
        // Leave the station platform clear.
        if !(58.0..=146.0).contains(&s) {
            let sample = track.sample(s);
            let offset = sample.right() * lateral;
            let base = Vec3::new(
                sample.position.x + offset.x,
                sample.position.y + terrain_offset(s, lateral),
                sample.position.z + offset.z,
            );
            let rotation = Quat::from_rotation_y(sample.heading);
            commands.spawn((
                Mesh3d(pole_mesh.clone()),
                MeshMaterial3d(wood.clone()),
                Transform::from_translation(base + Vec3::Y * 3.4).with_rotation(rotation),
            ));
            commands.spawn((
                Mesh3d(bar_mesh.clone()),
                MeshMaterial3d(wood.clone()),
                Transform::from_translation(base + Vec3::Y * 6.1).with_rotation(rotation),
            ));
        }
        s += 84.0;
    }
}

fn spawn_trees(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let trunk_mesh = meshes.add(Cylinder::new(0.22, 2.8));
    let pine_mesh = meshes.add(Cone::new(1.85, 5.0));
    let leaf_mesh = meshes.add(Sphere::new(1.05).mesh().uv(12, 8));

    let trunk_material = pbr(materials, Color::srgb(0.26, 0.17, 0.10), 0.0, 0.92);
    let pine_material = pbr(materials, Color::srgb(0.055, 0.19, 0.075), 0.0, 0.9);
    let leaf_material = pbr(materials, Color::srgb(0.14, 0.32, 0.09), 0.0, 0.9);

    let mut rng = Lcg::new(0x5EED_C0DE_1234_5678);
    let mut planted = 0;
    while planted < 110 {
        let s = 14.0 + rng.next_f32() * (track.length - 28.0);
        // Positive lateral is the right-hand side of the track. Bias the
        // trees towards the railway so the line feels like it runs through
        // woodland rather than an empty field.
        let side = if rng.next_f32() < 0.5 { 1.0 } else { -1.0 };
        let lateral_abs = 10.5 + rng.next_f32().powf(1.6) * 50.0;
        let lateral = side * lateral_abs;

        // Keep the station, water tower and barn clear of trees.
        if side > 0.0 && (50.0..150.0).contains(&s) && lateral_abs < 24.0 {
            continue;
        }
        if side < 0.0 && (s - 210.0).abs() < 24.0 && lateral_abs < 18.0 {
            continue;
        }
        if side > 0.0 && (s - 1750.0).abs() < 30.0 && lateral_abs < 46.0 {
            continue;
        }

        let sample = track.sample(s);
        let right_offset = sample.right() * lateral;
        let ground_y = sample.position.y + terrain_offset(s, lateral);
        let position = Vec3::new(
            sample.position.x + right_offset.x,
            ground_y,
            sample.position.z + right_offset.z,
        );
        let scale = 0.80 + rng.next_f32() * 0.65;
        let rotation = Quat::from_rotation_y(rng.next_f32() * std::f32::consts::TAU);
        let is_pine = rng.next_f32() < 0.58;

        commands
            .spawn((
                Transform::from_translation(position)
                    .with_rotation(rotation)
                    .with_scale(Vec3::splat(scale)),
                Visibility::default(),
            ))
            .with_children(|p| {
                p.spawn((
                    Mesh3d(trunk_mesh.clone()),
                    MeshMaterial3d(trunk_material.clone()),
                    Transform::from_xyz(0.0, 1.4, 0.0),
                ));
                if is_pine {
                    p.spawn((
                        Mesh3d(pine_mesh.clone()),
                        MeshMaterial3d(pine_material.clone()),
                        Transform::from_xyz(0.0, 4.25, 0.0),
                    ));
                } else {
                    p.spawn((
                        Mesh3d(leaf_mesh.clone()),
                        MeshMaterial3d(leaf_material.clone()),
                        Transform::from_xyz(0.0, 4.15, 0.0).with_scale(Vec3::new(1.75, 1.95, 1.75)),
                    ));
                }
            });
        planted += 1;
    }
}

// --- Small helpers ----------------------------------------------------------

fn pbr(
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

fn spawn_mesh(
    parent: &mut ChildSpawnerCommands,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    transform: Transform,
) {
    parent.spawn((Mesh3d(mesh), MeshMaterial3d(material), transform));
}

/// Tiny deterministic random number generator, so the scenery is the same on
/// every run without needing a random-number crate.
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as u32) as f32 / ((1_u32 << 24) as f32)
    }
}
