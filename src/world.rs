//! The 3D world: sky, sun, fog, textured terrain and track, scenery and plants.
//!
//! Everything is generated in code. PBR textures (base colour and normal
//! maps) come from `graphics.rs`. The quality setting changes shadowing,
//! fog distance, tree and bush counts, and the texture size.

use bevy::{
    asset::RenderAssetUsages,
    light::{CascadeShadowConfigBuilder, NotShadowCaster},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::collections::HashMap;
use std::path::Path;

use crate::{
    graphics::{self, Textures},
    openrails,
    route::TrackPath,
    settings::{Quality, Settings},
    shapes::{self, ShapeData},
    signals,
};

/// Route folder on disk when the running route is an OpenRails route.
#[derive(Resource, Default, Debug, Clone)]
pub struct RouteFolder(pub Option<std::path::PathBuf>);

/// Haze colour shared by the clear colour, the fog and the horizon.
pub fn sky_color() -> Color {
    Color::srgb(0.72, 0.80, 0.86)
}

#[derive(Component)]
pub struct MainCamera;

#[derive(Component)]
pub struct SkyDome;

/// The sun (or moon) light, moved and coloured by `environment`.
#[derive(Component)]
pub struct SunLight;

/// A lamp head that lights up at night.
#[derive(Component)]
pub struct LampHead;

/// Shared material for all lineside and station lamp heads.
#[derive(Resource)]
pub struct NightLamp {
    pub head: Handle<StandardMaterial>,
}

/// Lamp posts along the line and at the station. The lamp heads share one
/// material so `environment` can turn them on at night.
fn spawn_lamps(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) -> Handle<StandardMaterial> {
    let post = materials.add(StandardMaterial {
        base_color: Color::srgb(0.24, 0.26, 0.28),
        metallic: 0.4,
        perceptual_roughness: 0.6,
        ..default()
    });
    let head = materials.add(StandardMaterial {
        base_color: Color::srgb(0.55, 0.52, 0.42),
        perceptual_roughness: 0.5,
        ..default()
    });
    let post_mesh = meshes.add(Cylinder::new(0.075, 4.6));
    let arm_mesh = meshes.add(Cuboid::new(0.9, 0.07, 0.07));
    let head_mesh = meshes.add(Sphere::new(0.19).mesh().uv(10, 6));
    let mut spots: Vec<(f32, f32)> = vec![(55.0, 4.5), (95.0, 4.5), (135.0, 4.5)];
    let mut s = 230.0_f32;
    let mut side = 1.0_f32;
    while s < track.length - 30.0 {
        spots.push((s, 5.4 * side));
        side = -side;
        s += 230.0;
    }
    for (s, lateral) in spots {
        let root = anchor(commands, track, s, lateral, 0.0);
        let inward = if lateral > 0.0 { -1.0_f32 } else { 1.0 };
        commands.entity(root).with_children(|p| {
            part(p, post_mesh.clone(), post.clone(), [0.0, 2.3, 0.0]);
            p.spawn((
                Mesh3d(arm_mesh.clone()),
                MeshMaterial3d(post.clone()),
                Transform::from_xyz(inward * 0.40, 4.55, 0.0),
            ));
            p.spawn((
                Mesh3d(head_mesh.clone()),
                MeshMaterial3d(head.clone()),
                LampHead,
                Transform::from_xyz(inward * 0.78, 4.42, 0.0),
            ));
        });
    }
    head
}

// --- Terrain ----------------------------------------------------------------

const TERRAIN_STEP_M: f32 = 5.0;
const TERRAIN_HALF_WIDTH_M: f32 = 260.0;
const TERRAIN_COLUMNS: usize = 21;
const TEXTURE_METRES: f32 = 7.0;

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn terrain_offset(s: f32, lateral: f32) -> f32 {
    let distance = lateral.abs();
    let far = smoothstep(6.0, 28.0, distance);
    let rolling = 2.0 * (s * 0.010 + lateral * 0.016 + 0.8).sin()
        + 1.1 * (s * 0.024 - lateral * 0.021 + 2.1).sin()
        + 0.65 * (lateral * 0.033 + s * 0.004).cos();
    let ditch = -0.22 * smoothstep(4.5, 7.5, distance) * (1.0 - smoothstep(9.0, 16.0, distance));
    let rise = smoothstep(45.0, TERRAIN_HALF_WIDTH_M, distance) * (distance - 45.0).max(0.0) * 0.05;
    -0.62 + ditch + far * rolling + rise
}

fn ground_at(track: &TrackPath, s: f32, lateral: f32) -> Vec3 {
    let sample = track.sample(s.clamp(0.0, track.length));
    let right = sample.right();
    let ground_y = sample.position.y + terrain_offset(s, lateral);
    Vec3::new(
        sample.position.x + right.x * lateral,
        ground_y,
        sample.position.z + right.z * lateral,
    ) + Vec3::ZERO
}

fn spawn_terrain(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
) {
    let rows = (track.length / TERRAIN_STEP_M).round() as usize + 1;
    let cols = TERRAIN_COLUMNS;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(rows * cols);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(rows * cols);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(rows * cols);
    let mut heights = vec![0.0_f32; rows * cols];
    let lateral_spacing = -1.0 + 2.0 * (TERRAIN_COLUMNS as f32 - 1.0);

    for (r, row) in (0..rows).enumerate() {
        let s = row as f32 * TERRAIN_STEP_M;
        for c in 0..cols {
            // Denser columns near the track, wider spacing toward the valley sides.
            let t = -1.0 + 2.0 * c as f32 / lateral_spacing.max(1.0);
            let lateral = t.signum() * t.abs().powf(1.7) * TERRAIN_HALF_WIDTH_M;
            let sample = track.sample(s.min(track.length));
            let right = sample.right();
            let h = terrain_offset(s, lateral);
            let p = sample.position + right * lateral + Vec3::Y * h;
            positions.push([p.x, p.y, p.z]);
            heights[r * cols + c] = h;
            uvs.push([lateral / TEXTURE_METRES, s / TEXTURE_METRES]);
        }
    }
    for r in 0..rows {
        for c in 0..cols {
            let h = |rr: usize, cc: usize| heights[rr.min(rows - 1) * cols + cc.min(cols - 1)];
            let dh_dc = (h(r, c + 1) - h(r, c.saturating_sub(1))) / 2.0;
            let dh_dr = (h(r + 1, c) - h(r.saturating_sub(1), c)) / 2.0;
            let n = Vec3::new(-dh_dc * 0.4, 1.0, -dh_dr * 0.15).normalize();
            normals.push([n.x, n.y, n.z]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity((rows - 1) * (cols - 1) * 6);
    for r in 0..rows - 1 {
        for c in 0..cols - 1 {
            let a = (r * cols + c) as u32;
            let b = a + 1;
            let d = ((r + 1) * cols + c) as u32;
            let e = d + 1;
            indices.extend_from_slice(&[a, d, b, b, d, e]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));

    let ground = graphics::material(materials, &textures.grass, Color::WHITE, 0.0, 0.94, 1.0);
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(ground),
        NotShadowCaster,
    ));
}

// --- Track ------------------------------------------------------------------

fn spawn_track(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    quality: Quality,
) {
    let piece_len = track.step_len + 0.10;
    let ballast_mesh = meshes.add(Cuboid::new(4.3, 0.30, piece_len));
    let rail_mesh = meshes.add(Cuboid::new(0.13, 0.16, piece_len));
    let rail_head_mesh = meshes.add(Cuboid::new(0.075, 0.05, piece_len));
    let sleeper_mesh = meshes.add(Cuboid::new(2.70, 0.15, 0.26));

    let ballast = graphics::material(materials, &textures.ballast, Color::WHITE, 0.0, 0.96, 1.0);
    let rail = graphics::material(materials, &textures.rail, Color::WHITE, 0.75, 0.38, 1.0);
    let rail_head = graphics::material(
        materials,
        &textures.rail,
        Color::srgb(0.92, 0.92, 0.95),
        0.95,
        0.22,
        1.0,
    );
    let sleeper = graphics::material(materials, &textures.sleeper, Color::WHITE, 0.0, 0.9, 1.0);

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
            MeshMaterial3d(ballast.clone()),
            Transform {
                translation: middle + Vec3::NEG_Y * 0.44,
                rotation,
                ..default()
            },
            NotShadowCaster,
        ));

        // Two rails (web and bright running head), at standard gauge.
        for side in [-1.0_f32, 1.0] {
            commands.spawn((
                Mesh3d(rail_mesh.clone()),
                MeshMaterial3d(rail.clone()),
                Transform {
                    translation: middle + right * side * 0.7175 + Vec3::NEG_Y * 0.14,
                    rotation,
                    ..default()
                },
                NotShadowCaster,
            ));
            commands.spawn((
                Mesh3d(rail_head_mesh.clone()),
                MeshMaterial3d(rail_head.clone()),
                Transform {
                    translation: middle + right * side * 0.7175 + Vec3::NEG_Y * 0.045,
                    rotation,
                    ..default()
                },
                NotShadowCaster,
            ));
        }

        // Sleepers: every piece normally, every other piece on Low quality.
        if quality != Quality::Low || index % 2 == 0 {
            for offset in [-track.step_len * 0.25, track.step_len * 0.25] {
                commands.spawn((
                    Mesh3d(sleeper_mesh.clone()),
                    MeshMaterial3d(sleeper.clone()),
                    Transform {
                        translation: middle + direction * offset + Vec3::NEG_Y * 0.24,
                        rotation,
                        ..default()
                    },
                    NotShadowCaster,
                ));
            }
        }
    }

    // Buffer stop at the terminus.
    let end = track.sample((track.length - 0.10).max(0.0));
    let red = plain(materials, Color::srgb(0.70, 0.07, 0.05), 0.1, 0.6);
    let white = plain(materials, Color::srgb(0.88, 0.86, 0.80), 0.0, 0.7);
    let crossbar = meshes.add(Cuboid::new(3.1, 0.42, 0.26));
    let post = meshes.add(Cuboid::new(0.32, 0.78, 0.32));
    let rotation = Quat::from_rotation_y(end.heading);
    commands
        .spawn((
            Transform::from_translation(end.position).with_rotation(rotation),
            Visibility::default(),
        ))
        .with_children(|p| {
            part(p, crossbar, red, [0.0, 0.56, 0.0]);
            for side in [-1.0_f32, 1.0] {
                part(p, post.clone(), white.clone(), [side * 1.20, 0.22, 0.0]);
            }
        });
}

// --- Scenery ----------------------------------------------------------------

fn plain(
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

fn part(
    p: &mut ChildSpawnerCommands,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    pos: [f32; 3],
) {
    p.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::from_xyz(pos[0], pos[1], pos[2]),
    ));
}

fn box_part(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    size: [f32; 3],
    pos: [f32; 3],
) {
    p.spawn((
        Mesh3d(meshes.add(Cuboid::new(size[0], size[1], size[2]))),
        MeshMaterial3d(material.clone()),
        Transform::from_xyz(pos[0], pos[1], pos[2]),
    ));
}

/// Spawn a group at a point on the route, offset to the right (+lateral) or left.
fn anchor(
    commands: &mut Commands,
    track: &TrackPath,
    s: f32,
    lateral: f32,
    yaw_extra: f32,
) -> Entity {
    let sample = track.sample(s.clamp(0.0, track.length));
    let right = sample.right();
    let p = sample.position + right * lateral;
    let ground = p.y + terrain_offset(s, lateral);
    commands
        .spawn((
            Transform::from_translation(Vec3::new(p.x, ground, p.z))
                .with_rotation(Quat::from_rotation_y(sample.heading + yaw_extra)),
            Visibility::default(),
        ))
        .id()
}

fn spawn_station(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
) {
    let brick = graphics::material(
        materials,
        &textures.gravel,
        Color::srgb(0.62, 0.34, 0.24),
        0.0,
        0.88,
        2.0,
    );
    let roof = plain(materials, Color::srgb(0.16, 0.17, 0.19), 0.1, 0.7);
    let wood = plain(materials, Color::srgb(0.30, 0.21, 0.12), 0.0, 0.8);
    let stone = graphics::material(
        materials,
        &textures.gravel,
        Color::srgb(0.72, 0.70, 0.66),
        0.0,
        0.9,
        2.0,
    );
    let glass = plain(materials, Color::srgb(0.06, 0.11, 0.15), 0.5, 0.15);
    let steel = plain(materials, Color::srgb(0.32, 0.34, 0.36), 0.7, 0.4);
    let red = plain(materials, Color::srgb(0.60, 0.07, 0.05), 0.1, 0.6);
    let white = plain(materials, Color::srgb(0.92, 0.90, 0.84), 0.0, 0.7);

    // Platform, building and canopy on the right-hand side near the start.
    let root = anchor(commands, track, 95.0, 5.6, 0.0);
    commands.entity(root).with_children(|p| {
        box_part(p, meshes, &stone, [4.4, 0.42, 74.0], [0.0, 0.21, 0.0]);
        box_part(p, meshes, &white, [4.5, 0.04, 74.0], [-1.75, 0.44, 0.0]); // platform edge line
        // Station building.
        box_part(p, meshes, &brick, [5.0, 3.4, 10.0], [3.2, 2.1, 2.0]);
        box_part(p, meshes, &roof, [5.6, 0.3, 10.8], [3.2, 3.95, 2.0]);
        box_part(p, meshes, &brick, [0.6, 1.2, 2.4], [2.6, 4.5, 0.0]); // chimney
        for z in [0.0, 4.0] {
            box_part(p, meshes, &wood, [0.12, 2.1, 1.1], [0.64, 1.5, z + 2.0]);
            box_part(p, meshes, &glass, [0.08, 0.7, 1.6], [0.63, 2.4, z + 0.2]);
        }
        // Canopy over the platform.
        for z in [-24.0, -12.0, 0.0, 12.0, 24.0] {
            box_part(p, meshes, &steel, [0.16, 2.9, 0.16], [0.3, 1.86, z]);
        }
        box_part(p, meshes, &roof, [3.9, 0.16, 52.0], [0.1, 3.3, 0.0]);
        box_part(p, meshes, &white, [3.95, 0.18, 52.0], [-1.8, 3.3, 0.0]);
        // Benches and name boards.
        for z in [-20.0, -8.0, 8.0, 20.0] {
            box_part(p, meshes, &wood, [0.55, 0.1, 2.0], [2.2, 0.92, z]);
            box_part(p, meshes, &wood, [0.1, 0.55, 2.0], [2.46, 1.2, z]);
            for dz in [-0.8_f32, 0.8] {
                box_part(p, meshes, &steel, [0.5, 0.48, 0.08], [2.2, 0.68, z + dz]);
            }
        }
        for z in [-16.0, 16.0] {
            box_part(p, meshes, &red, [0.08, 0.5, 2.6], [0.35, 2.5, z]);
            box_part(p, meshes, &white, [0.09, 0.12, 2.2], [0.36, 2.5, z]);
            box_part(p, meshes, &steel, [0.1, 2.4, 0.1], [0.5, 1.6, z - 1.0]);
            box_part(p, meshes, &steel, [0.1, 2.4, 0.1], [0.5, 1.6, z + 1.0]);
        }
    });
}

fn spawn_water_tower(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let brick = plain(materials, Color::srgb(0.42, 0.24, 0.17), 0.0, 0.9);
    let steel = plain(materials, Color::srgb(0.20, 0.22, 0.24), 0.6, 0.5);
    let tank = plain(materials, Color::srgb(0.24, 0.19, 0.15), 0.2, 0.8);
    let roof = plain(materials, Color::srgb(0.15, 0.16, 0.18), 0.2, 0.7);
    let root = anchor(commands, track, 210.0, -15.0, 0.0);
    commands.entity(root).with_children(|p| {
        box_part(p, meshes, &brick, [3.6, 1.0, 3.6], [0.0, 0.5, 0.0]);
        for sx in [-1.2_f32, 1.2] {
            for sz in [-1.2_f32, 1.2] {
                box_part(p, meshes, &steel, [0.24, 5.2, 0.24], [sx, 3.6, sz]);
            }
        }
        for y in [2.0, 4.4] {
            box_part(p, meshes, &steel, [2.7, 0.14, 0.14], [0.0, y, -1.2]);
            box_part(p, meshes, &steel, [2.7, 0.14, 0.14], [0.0, y, 1.2]);
        }
        p.spawn((
            Mesh3d(meshes.add(Cylinder::new(2.1, 3.0))),
            MeshMaterial3d(tank),
            Transform::from_xyz(0.0, 7.7, 0.0),
        ));
        p.spawn((
            Mesh3d(meshes.add(Cone::new(2.35, 1.4))),
            MeshMaterial3d(roof),
            Transform::from_xyz(0.0, 9.9, 0.0),
        ));
        p.spawn((
            Mesh3d(meshes.add(Cylinder::new(0.16, 4.6))),
            MeshMaterial3d(steel.clone()),
            Transform::from_xyz(2.2, 6.2, 0.0).with_rotation(Quat::from_rotation_z(-0.5)),
        ));
    });
}

fn spawn_barn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
) {
    let brick = graphics::material(
        materials,
        &textures.gravel,
        Color::srgb(0.55, 0.28, 0.20),
        0.0,
        0.9,
        2.0,
    );
    let roof = plain(materials, Color::srgb(0.20, 0.22, 0.24), 0.25, 0.65);
    let wood = plain(materials, Color::srgb(0.22, 0.15, 0.09), 0.0, 0.85);
    let root = anchor(commands, track, 1750.0, 30.0, 0.35);
    commands.entity(root).with_children(|p| {
        box_part(p, meshes, &brick, [11.0, 4.6, 7.0], [0.0, 2.3, 0.0]);
        for side in [-1.0_f32, 1.0] {
            p.spawn((
                Mesh3d(meshes.add(Cuboid::new(6.6, 0.24, 7.6))),
                MeshMaterial3d(roof.clone()),
                Transform::from_xyz(side * 2.85, 5.5, 0.0)
                    .with_rotation(Quat::from_rotation_z(side * 0.52)),
            ));
        }
        box_part(p, meshes, &wood, [2.8, 3.4, 0.16], [0.0, 1.7, 3.55]);
        box_part(p, meshes, &wood, [0.12, 3.2, 2.6], [2.0, 1.6, 3.55]);
        box_part(p, meshes, &wood, [1.0, 1.0, 0.12], [0.0, 4.0, 3.56]);
    });
}

fn spawn_poles(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let wood = plain(materials, Color::srgb(0.24, 0.17, 0.11), 0.0, 0.9);
    let wire = plain(materials, Color::srgb(0.05, 0.05, 0.06), 0.4, 0.5);
    let pole_mesh = meshes.add(Cylinder::new(0.11, 7.4));
    let arm_mesh = meshes.add(Cuboid::new(1.7, 0.1, 0.1));
    let wire_mesh = meshes.add(Cuboid::new(0.025, 0.025, 52.0));
    let mut s = 20.0;
    let mut last: Option<Vec3> = None;
    while s < track.length - 10.0 {
        let sample = track.sample(s);
        let right = sample.right();
        let lateral = 13.5;
        let base = sample.position - right * lateral;
        let ground = base.y + terrain_offset(s, -lateral);
        let top = Vec3::new(base.x, ground, base.z);
        commands.spawn((
            Mesh3d(pole_mesh.clone()),
            MeshMaterial3d(wood.clone()),
            Transform::from_translation(top + Vec3::Y * 3.7),
        ));
        commands.spawn((
            Mesh3d(arm_mesh.clone()),
            MeshMaterial3d(wood.clone()),
            Transform::from_translation(top + Vec3::Y * 6.9)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
        ));
        if let Some(previous) = last {
            let mid = (previous + top) * 0.5 + Vec3::Y * 6.75;
            let delta = Vec3::new(top.x - previous.x, 0.0, top.z - previous.z);
            if delta.length() > 1.0 && delta.length() < 70.0 {
                let rot = Transform::from_translation(mid)
                    .looking_to(delta.normalize(), Vec3::Y)
                    .rotation;
                for off in [-0.65_f32, 0.65] {
                    let r = rot * Vec3::X * off;
                    commands.spawn((
                        Mesh3d(wire_mesh.clone()),
                        MeshMaterial3d(wire.clone()),
                        Transform::from_translation(mid + r)
                            .with_rotation(rot)
                            .with_scale(Vec3::new(1.0, 1.0, delta.length() / 52.0)),
                    ));
                }
            }
        }
        last = Some(top);
        s += 52.0;
    }
}

fn spawn_plants(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    quality: Quality,
) {
    let bark = graphics::material(
        materials,
        &textures.sleeper,
        Color::srgb(0.62, 0.52, 0.44),
        0.0,
        0.95,
        1.5,
    );
    let pine = plain(materials, Color::srgb(0.055, 0.20, 0.08), 0.0, 0.92);
    let pine_light = plain(materials, Color::srgb(0.09, 0.27, 0.10), 0.0, 0.9);
    let leaf = plain(materials, Color::srgb(0.13, 0.30, 0.085), 0.0, 0.9);
    let leaf_light = plain(materials, Color::srgb(0.22, 0.38, 0.10), 0.0, 0.88);
    let bush = plain(materials, Color::srgb(0.11, 0.24, 0.07), 0.0, 0.93);
    let bush_light = plain(materials, Color::srgb(0.24, 0.36, 0.10), 0.0, 0.92);
    let trunk_mesh = meshes.add(Cylinder::new(0.20, 2.6));
    let cone_wide = meshes.add(Cone::new(1.9, 3.4));
    let cone_mid = meshes.add(Cone::new(1.45, 3.0));
    let cone_top = meshes.add(Cone::new(0.95, 2.6));
    let leaf_mesh = meshes.add(Sphere::new(1.0).mesh().uv(12, 8));
    let bush_mesh = meshes.add(Sphere::new(0.62).mesh().uv(9, 6));

    let (trees, bushes) = match quality {
        Quality::Low => (34, 40),
        Quality::Medium => (85, 95),
        Quality::High => (155, 170),
    };
    let mut rng = Lcg::new(0x5EED_C0DE_1234_5678);
    let mut planted = 0;
    let mut attempts = 0;
    while planted < trees && attempts < trees * 12 {
        attempts += 1;
        let s = 12.0 + rng.next_f32() * (track.length - 24.0);
        let side = if rng.next_f32() < 0.5 { 1.0_f32 } else { -1.0 };
        // Mostly near the line (field edges and embankments), some farther out.
        let lateral_abs = 9.5 + rng.next_f32().powf(1.7) * 62.0;
        let lateral = side * lateral_abs;
        if side > 0.0 && (40.0..140.0).contains(&s) && lateral_abs < 26.0 {
            continue;
        }
        if side < 0.0 && (s - 210.0).abs() < 26.0 && lateral_abs < 22.0 {
            continue;
        }
        if side > 0.0 && (s - 1750.0).abs() < 30.0 && lateral_abs < 48.0 {
            continue;
        }
        let position = ground_at(track, s, lateral);
        let scale = 0.75 + rng.next_f32() * 0.75;
        let rotation = Quat::from_rotation_y(rng.next_f32() * std::f32::consts::TAU);
        let is_pine = rng.next_f32() < 0.55;
        let light = rng.next_f32() < 0.5;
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
                    MeshMaterial3d(bark.clone()),
                    Transform::from_xyz(0.0, 1.3, 0.0),
                ));
                if is_pine {
                    let mat = if light { &pine_light } else { &pine };
                    p.spawn((
                        Mesh3d(cone_wide.clone()),
                        MeshMaterial3d(mat.clone()),
                        Transform::from_xyz(0.0, 3.2, 0.0),
                    ));
                    p.spawn((
                        Mesh3d(cone_mid.clone()),
                        MeshMaterial3d(mat.clone()),
                        Transform::from_xyz(0.0, 4.9, 0.0),
                    ));
                    p.spawn((
                        Mesh3d(cone_top.clone()),
                        MeshMaterial3d(mat.clone()),
                        Transform::from_xyz(0.0, 6.4, 0.0),
                    ));
                } else {
                    let mat = if light { &leaf_light } else { &leaf };
                    // A broadleaf crown made of several overlapping clusters.
                    for (x, y, z, sc) in [
                        (0.0, 4.2, 0.0, 1.7),
                        (-1.1, 3.7, 0.5, 1.25),
                        (1.15, 3.8, -0.4, 1.3),
                        (0.3, 4.9, 0.8, 1.2),
                        (-0.4, 4.8, -0.9, 1.15),
                        (0.9, 4.7, 0.9, 1.05),
                    ] {
                        p.spawn((
                            Mesh3d(leaf_mesh.clone()),
                            MeshMaterial3d(mat.clone()),
                            Transform::from_xyz(x, y, z).with_scale(Vec3::new(
                                sc * 1.15,
                                sc,
                                sc * 1.15,
                            )),
                        ));
                    }
                }
            });
        planted += 1;
    }

    // Low bushes, brambles and scrub along the lineside.
    let mut placed = 0;
    let mut tries = 0;
    while placed < bushes && tries < bushes * 10 {
        tries += 1;
        let s = 8.0 + rng.next_f32() * (track.length - 16.0);
        let side = if rng.next_f32() < 0.5 { 1.0_f32 } else { -1.0 };
        let lateral = side * (5.4 + rng.next_f32() * 9.0);
        if side < 0.0 && (s - 210.0).abs() < 8.0 && lateral.abs() < 16.0 {
            continue;
        }
        let position = ground_at(track, s, lateral);
        let scale = 0.7 + rng.next_f32() * 1.1;
        let mat = if rng.next_f32() < 0.5 {
            &bush
        } else {
            &bush_light
        };
        commands
            .spawn((
                Transform::from_translation(position + Vec3::Y * 0.15)
                    .with_rotation(Quat::from_rotation_y(rng.next_f32() * 6.28))
                    .with_scale(Vec3::new(scale * 1.4, scale * 0.85, scale * 1.4)),
                Visibility::default(),
            ))
            .with_children(|p| {
                for (x, y, z, sc) in [
                    (0.0, 0.45, 0.0, 1.0),
                    (0.75, 0.3, 0.25, 0.78),
                    (-0.6, 0.32, -0.35, 0.82),
                    (0.1, 0.34, 0.8, 0.68),
                ] {
                    p.spawn((
                        Mesh3d(bush_mesh.clone()),
                        MeshMaterial3d(mat.clone()),
                        Transform::from_xyz(x, y, z).with_scale(Vec3::splat(sc)),
                    ));
                }
            });
        placed += 1;
    }
}

/// Lineside speed limit signs: a post with a round white disc and red rim,
/// on the right of the track at the start of every speed limit zone.
fn spawn_speed_signs(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) {
    let red = plain(materials, Color::srgb(0.78, 0.08, 0.06), 0.1, 0.5);
    let white = plain(materials, Color::srgb(0.95, 0.94, 0.90), 0.0, 0.6);
    let post_mat = plain(materials, Color::srgb(0.33, 0.35, 0.37), 0.6, 0.5);
    let post = meshes.add(Cylinder::new(0.055, 2.6));
    let rim = meshes.add(Cylinder::new(0.46, 0.06));
    let face = meshes.add(Cylinder::new(0.34, 0.06));
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    for limit in &track.speed_limits {
        if limit.at_m < 1.0 || limit.at_m > track.length - 1.0 {
            continue;
        }
        let root = anchor(commands, track, limit.at_m, 4.6, 0.0);
        commands.entity(root).with_children(|p| {
            part(p, post.clone(), post_mat.clone(), [0.0, 1.3, 0.0]);
            p.spawn((
                Mesh3d(rim.clone()),
                MeshMaterial3d(red.clone()),
                Transform::from_xyz(0.0, 2.75, -0.04).with_rotation(flat),
            ));
            p.spawn((
                Mesh3d(face.clone()),
                MeshMaterial3d(white.clone()),
                Transform::from_xyz(0.0, 2.75, -0.08).with_rotation(flat),
            ));
        });
    }
}

/// Draw the scenery objects read from OpenRails `.w` files as simple
/// procedural shapes: conifers, bushes, small buildings and crates. The cloud
/// of objects is moved so its centre sits at the middle of the loaded track,
/// because real route tiles use large world coordinates. Objects far from the
/// line are skipped. Roads and track shapes stay logged only.
fn spawn_openrails_scenery(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    items: &[openrails::SceneryItem],
    quality: Quality,
    folder: Option<&Path>,
) {
    use openrails::SceneryKind;
    if items.is_empty() {
        return;
    }
    let mut sum = Vec2::ZERO;
    for item in items {
        sum += Vec2::new(item.position[0], item.position[2]);
    }
    let centre = sum / items.len() as f32;
    let mid = track.sample(track.length * 0.5).position;
    let shift = Vec2::new(mid.x - centre.x, mid.z - centre.y);

    // Route terrain heights from `terrain.ron`, when the route has one.
    let terrain = folder.and_then(|folder| match openrails::world_terrain(folder) {
        Ok(grid) => grid,
        Err(reason) => {
            warn!("OpenRails terrain.ron ignored: {reason}");
            None
        }
    });

    let limit = match quality {
        Quality::Low => 50,
        Quality::Medium => 110,
        Quality::High => 200,
    };
    let bark = plain(materials, Color::srgb(0.30, 0.20, 0.11), 0.0, 0.9);
    let pine = plain(materials, Color::srgb(0.07, 0.22, 0.09), 0.0, 0.92);
    let leaf = plain(materials, Color::srgb(0.15, 0.32, 0.10), 0.0, 0.9);
    let bush_mat = plain(materials, Color::srgb(0.12, 0.25, 0.08), 0.0, 0.93);
    let brick = plain(materials, Color::srgb(0.58, 0.33, 0.24), 0.0, 0.88);
    let roof = plain(materials, Color::srgb(0.17, 0.18, 0.20), 0.1, 0.7);
    let glass = plain(materials, Color::srgb(0.06, 0.11, 0.15), 0.5, 0.15);
    let crate_mat = plain(materials, Color::srgb(0.42, 0.36, 0.26), 0.0, 0.85);

    let trunk_mesh = meshes.add(Cylinder::new(0.24, 3.0));
    let cone_wide = meshes.add(Cone::new(2.0, 3.6));
    let cone_top = meshes.add(Cone::new(1.3, 3.0));
    let leaf_mesh = meshes.add(Sphere::new(1.9).mesh().uv(10, 8));
    let bush_mesh = meshes.add(Sphere::new(0.9).mesh().uv(8, 6));
    let crate_mesh = meshes.add(Cuboid::new(2.0, 2.0, 2.0));

    // Shapes parsed from real `.s` files, cached by shape name. Each entry
    // holds one mesh and material per shape material. `None` means the shape
    // could not be read and the stand-in is used.
    let mut shape_cache: HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>> =
        HashMap::new();
    let mut shapes_drawn = 0usize;
    let mut stand_ins = 0usize;

    let (mut planted, mut trees, mut bushes, mut buildings, mut boxes) = (0, 0, 0, 0, 0);
    for item in items.iter().take(2000) {
        if planted >= limit {
            break;
        }
        let pos = Vec3::new(item.position[0] + shift.x, 0.0, item.position[2] + shift.y);
        let s = track.nearest_s(pos);
        let sample = track.sample(s);
        let offset = pos - sample.position;
        let lateral = offset.dot(sample.right());
        // Keep the scenery near the line, where this game draws terrain.
        if lateral.abs() > 150.0 || offset.length() > 420.0 {
            continue;
        }
        let terrain_h = terrain
            .as_ref()
            .map(|g| {
                g.height_at(
                    (pos.x - mid.x) / g.width_m + 0.5,
                    (pos.z - mid.z) / g.depth_m + 0.5,
                )
            })
            .unwrap_or(0.0);
        let ground_y = sample.position.y
            + terrain_offset(s, lateral)
            + item.position[1].clamp(-1.0, 6.0)
            + terrain_h;
        let root = commands
            .spawn((
                Transform::from_translation(Vec3::new(pos.x, ground_y, pos.z))
                    .with_rotation(Quat::from_rotation_y(item.yaw))
                    .with_scale(Vec3::splat(item.scale)),
                Visibility::default(),
            ))
            .id();
        planted += 1;
        // Prefer the real `.s` shape geometry when the shape can be read.
        let mut drew_shape = false;
        if let Some(folder) = folder {
            let key = item.shape.to_ascii_lowercase();
            let entry = shape_cache.entry(key).or_insert_with(|| {
                match shapes::load_shape(folder, &item.shape) {
                    Ok(data) => {
                        info!(
                            "OpenRails shape {}: {} points, {} triangles, {} image(s)",
                            item.shape,
                            data.positions.len(),
                            data.triangle_count(),
                            data.images.len()
                        );
                        let shape_mats =
                            shape_materials(materials, images, folder, &data, &item.shape);
                        let parts: Vec<(Handle<Mesh>, Handle<StandardMaterial>)> =
                            shapes::material_groups(&data)
                                .into_iter()
                                .map(|(material_index, indices)| {
                                    let mesh = meshes.add(shape_mesh_part(&data, &indices));
                                    let material = shape_mats
                                        .get(material_index)
                                        .cloned()
                                        .unwrap_or_else(|| shape_mats[0].clone());
                                    (mesh, material)
                                })
                                .collect();
                        info!(
                            "OpenRails shape {}: {} material group(s)",
                            item.shape,
                            parts.len()
                        );
                        Some(parts)
                    }
                    Err(reason) => {
                        warn!(
                            "OpenRails shape {}: {reason} - using the stand-in",
                            item.shape
                        );
                        None
                    }
                }
            });
            if let Some(parts) = entry.clone() {
                commands.entity(root).with_children(|p| {
                    for (mesh, material) in parts {
                        p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
                    }
                });
                shapes_drawn += 1;
                drew_shape = true;
            }
        }
        if drew_shape {
            continue;
        }
        stand_ins += 1;
        match item.kind {
            SceneryKind::Tree => {
                trees += 1;
                commands.entity(root).with_children(|p| {
                    part(p, trunk_mesh.clone(), bark.clone(), [0.0, 1.5, 0.0]);
                    part(p, cone_wide.clone(), pine.clone(), [0.0, 4.2, 0.0]);
                    part(p, cone_top.clone(), pine.clone(), [0.0, 6.6, 0.0]);
                    part(p, leaf_mesh.clone(), leaf.clone(), [0.0, 5.0, 0.0]);
                });
            }
            SceneryKind::Bush => {
                bushes += 1;
                commands.entity(root).with_children(|p| {
                    part(p, bush_mesh.clone(), bush_mat.clone(), [0.0, 0.6, 0.0]);
                });
            }
            SceneryKind::Building => {
                buildings += 1;
                commands.entity(root).with_children(|p| {
                    box_part(p, meshes, &brick, [8.0, 4.6, 6.0], [0.0, 2.3, 0.0]);
                    box_part(p, meshes, &roof, [8.8, 0.5, 6.8], [0.0, 4.85, 0.0]);
                    box_part(p, meshes, &glass, [1.2, 2.2, 0.14], [-2.0, 1.2, 3.02]);
                    box_part(p, meshes, &glass, [1.5, 1.1, 0.14], [1.8, 2.6, 3.02]);
                    box_part(p, meshes, &glass, [0.9, 2.2, 0.14], [-2.0, 1.2, 3.02]);
                    box_part(p, meshes, &glass, [1.5, 1.1, 0.14], [-2.5, 2.7, -3.02]);
                });
            }
            SceneryKind::Box => {
                boxes += 1;
                commands.entity(root).with_children(|p| {
                    part(p, crate_mesh.clone(), crate_mat.clone(), [0.0, 1.0, 0.0]);
                });
            }
        }
    }
    // Ground for the OpenRails tile that holds the kept scenery: a heightfield
    // from the route terrain data when present, else a flat plane.
    if folder.is_some() && planted > 0 {
        let mid = track.sample(track.length * 0.5).position;
        let ground = plain(materials, Color::srgb(0.24, 0.34, 0.17), 0.0, 0.95);
        let drawn_m = 1400.0_f32;
        let mut placed_heightfield = false;
        if let Some(grid) = terrain.as_ref() {
            if grid.width_m >= 200.0 && grid.depth_m >= 200.0 {
                let cells = match quality {
                    Quality::Low => 24,
                    Quality::Medium => 40,
                    Quality::High => 56,
                };
                let mesh = terrain_mesh(grid, drawn_m, drawn_m, cells);
                commands.spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(ground.clone()),
                    Transform::from_xyz(mid.x, mid.y - 1.35, mid.z),
                    NotShadowCaster,
                ));
                info!(
                    "OpenRails terrain: heightfield ground from terrain.ron ({}x{} samples, {} x {} m, drawn {:.0} m, {cells}x{cells} cells)",
                    grid.nx, grid.nz, grid.width_m, grid.depth_m, drawn_m
                );
                placed_heightfield = true;
            }
        }
        if !placed_heightfield {
            commands.spawn((
                Mesh3d(meshes.add(Cuboid::new(drawn_m, 0.05, drawn_m))),
                MeshMaterial3d(ground),
                Transform::from_xyz(mid.x, mid.y - 1.35, mid.z),
                NotShadowCaster,
            ));
            info!(
                "OpenRails terrain: flat ground plane (fallback: no usable terrain.ron heights; drawn {:.0} m)",
                drawn_m
            );
        }
    }
    info!(
        "OpenRails scenery: drew {planted} of {} objects ({shapes_drawn} from .s shapes, {stand_ins} stand-ins: {trees} trees, {bushes} bushes, {buildings} buildings, {boxes} boxes); roads stay counted only",
        items.len()
    );
}

/// Build a heightfield mesh for `drawn_w` by `drawn_d` metres centred on the
/// track middle, sampled from the route terrain grid.
fn terrain_mesh(grid: &openrails::TerrainGrid, drawn_w: f32, drawn_d: f32, cells: usize) -> Mesh {
    let n = cells + 1;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let x = -drawn_w * 0.5 + drawn_w * ix as f32 / cells as f32;
            let z = -drawn_d * 0.5 + drawn_d * iz as f32 / cells as f32;
            let h = grid.height_at(x / grid.width_m + 0.5, z / grid.depth_m + 0.5);
            positions.push([x, h, z]);
            uvs.push([x / TEXTURE_METRES, z / TEXTURE_METRES]);
        }
    }
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let at = |x: usize, z: usize| {
                let x = x.min(n - 1);
                let z = z.min(n - 1);
                positions[z * n + x][1]
            };
            let dx =
                (at(ix + 1, iz) - at(ix.saturating_sub(1), iz)) / (2.0 * drawn_w / cells as f32);
            let dz =
                (at(ix, iz + 1) - at(ix, iz.saturating_sub(1))) / (2.0 * drawn_d / cells as f32);
            let normal = Vec3::new(-dx, 1.0, -dz).normalize();
            normals.push([normal.x, normal.y, normal.z]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity(cells * cells * 6);
    for iz in 0..cells {
        for ix in 0..cells {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let d = a + n as u32;
            let e = d + 1;
            indices.extend_from_slice(&[a, d, b, b, d, e]);
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Build a Bevy mesh from parsed `.s` shape data, using only the triangles
/// in `indices` (one material group).
fn shape_mesh_part(shape: &ShapeData, indices: &[u32]) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, shape.positions.clone());
    let normals: Vec<[f32; 3]> = if shape.normals.len() == shape.positions.len() {
        shape.normals.clone()
    } else {
        // Flat normals per vertex, averaged over the triangles that use it.
        let mut sums = vec![Vec3::ZERO; shape.positions.len()];
        for tri in shape.indices.chunks_exact(3) {
            let a = Vec3::from(shape.positions[tri[0] as usize]);
            let b = Vec3::from(shape.positions[tri[1] as usize]);
            let c = Vec3::from(shape.positions[tri[2] as usize]);
            let n = (b - a).cross(c - a);
            for index in tri {
                sums[*index as usize] += n;
            }
        }
        sums.into_iter()
            .map(|n| {
                let n = n.normalize_or_zero();
                if n == Vec3::ZERO {
                    [0.0, 1.0, 0.0]
                } else {
                    [n.x, n.y, n.z]
                }
            })
            .collect()
    };
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shape.uvs.clone());
    mesh.insert_indices(Indices::U32(indices.to_vec()));
    mesh
}

/// One material per image of a shape: its route texture (PPM, DDS or ACE)
/// when one can be read, else a plain colour chosen from the image name.
/// Anything unsupported is logged with the reason.
fn shape_materials(
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    folder: &Path,
    shape: &ShapeData,
    shape_name: &str,
) -> Vec<Handle<StandardMaterial>> {
    let names: Vec<String> = if shape.images.is_empty() {
        vec![shape_name.to_string()]
    } else {
        shape.images.clone()
    };
    names
        .iter()
        .enumerate()
        .map(|(index, texture)| {
            match shapes::load_route_texture(folder, texture) {
                Ok(Some((width, height, pixels))) => {
                    let image = Image::new(
                        Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        TextureDimension::D2,
                        pixels,
                        TextureFormat::Rgba8UnormSrgb,
                        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
                    );
                    let handle = images.add(image);
                    info!(
                        "OpenRails shape {shape_name}: texture {texture} ({}x{})",
                        width, height
                    );
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.85,
                        cull_mode: None,
                        ..default()
                    })
                }
                Ok(None) => {
                    info!(
                        "OpenRails shape {shape_name}: no texture file for {texture}, using a plain colour"
                    );
                    plain_shape_material(materials, texture, index)
                }
                Err(reason) => {
                    warn!(
                        "OpenRails shape {shape_name}: texture {texture} not used ({reason}), using a plain colour"
                    );
                    plain_shape_material(materials, texture, index)
                }
            }
        })
        .collect()
}

fn plain_shape_material(
    materials: &mut Assets<StandardMaterial>,
    name: &str,
    index: usize,
) -> Handle<StandardMaterial> {
    let palette = [
        Color::srgb(0.58, 0.33, 0.24),
        Color::srgb(0.72, 0.68, 0.58),
        Color::srgb(0.45, 0.47, 0.50),
        Color::srgb(0.16, 0.34, 0.16),
    ];
    let hash: usize = name.bytes().map(|b| b as usize).sum::<usize>() + index;
    let colour = palette[hash % palette.len()];
    materials.add(StandardMaterial {
        base_color: colour,
        perceptual_roughness: 0.85,
        cull_mode: None,
        ..default()
    })
}

// --- Start-up ---------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn setup_world(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    scenery: Res<openrails::SceneryItems>,
    folder: Res<RouteFolder>,
) {
    let quality = settings.quality;
    info!(
        "Route: {} - {} (quality {})",
        track.name,
        track.description,
        quality.label()
    );

    let textures = graphics::make_textures(&mut images, quality);

    // Sun. Shadows cover the area around the player, not the whole route.
    let (cascades, maximum_distance) = match quality {
        Quality::Low => (1, 80.0),
        Quality::Medium => (2, 140.0),
        Quality::High => (4, 200.0),
    };
    commands.spawn((
        SunLight,
        DirectionalLight {
            color: Color::srgb(1.0, 0.95, 0.86),
            illuminance: 34_000.0,
            shadow_maps_enabled: quality != Quality::Low,
            ..default()
        },
        Transform::from_xyz(0.0, 60.0, 0.0)
            .looking_to(Vec3::new(-0.38, -0.62, 0.55).normalize(), Vec3::Y),
        CascadeShadowConfigBuilder {
            num_cascades: cascades,
            first_cascade_far_bound: 18.0,
            maximum_distance,
            ..default()
        }
        .build(),
    ));

    spawn_terrain(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_track(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
        quality,
    );
    spawn_station(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_water_tower(&mut commands, &mut meshes, &mut materials, &track);
    spawn_barn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_poles(&mut commands, &mut meshes, &mut materials, &track);
    spawn_speed_signs(&mut commands, &mut meshes, &mut materials, &track);
    let lamp_head = spawn_lamps(&mut commands, &mut meshes, &mut materials, &track);
    commands.insert_resource(NightLamp { head: lamp_head });
    spawn_plants(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
        quality,
    );
    spawn_openrails_scenery(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        &track,
        &scenery.0,
        quality,
        folder.0.as_deref(),
    );
    // Signal posts and heads along the line.
    let signal_materials =
        signals::spawn_signal_posts(&mut commands, &mut meshes, &mut materials, &track);
    commands.insert_resource(signal_materials);

    // Gradient sky dome with clouds and a sun glow; it follows the camera.
    let sky_mat = graphics::sky_material(&mut materials, textures.sky);
    let sky_mesh = meshes.add(Sphere::new(2300.0).mesh().uv(32, 18));
    commands.spawn((
        SkyDome,
        Mesh3d(sky_mesh),
        MeshMaterial3d(sky_mat),
        Transform::default(),
        NotShadowCaster,
    ));

    let fog = match quality {
        Quality::Low => (100.0, 600.0),
        Quality::Medium => (150.0, 950.0),
        Quality::High => (180.0, 1400.0),
    };
    commands.spawn((
        MainCamera,
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: 52.0_f32.to_radians(),
            near: 0.1,
            far: 3_500.0,
            ..default()
        }),
        Transform::from_xyz(0.0, 8.0, -20.0).looking_at(Vec3::new(0.0, 2.0, 0.0), Vec3::Y),
        DistanceFog {
            color: sky_color(),
            falloff: FogFalloff::Linear {
                start: fog.0,
                end: fog.1,
            },
            ..default()
        },
    ));
}

/// Keep the sky dome centred on the camera.
pub fn follow_sky(
    cameras: Query<&Transform, With<MainCamera>>,
    mut skies: Query<&mut Transform, (With<SkyDome>, Without<MainCamera>)>,
) {
    let Ok(camera) = cameras.single() else {
        return;
    };
    if let Ok(mut sky) = skies.single_mut() {
        sky.translation = camera.translation;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_grid_interpolates_and_mesh_uses_heights() {
        let grid = openrails::TerrainGrid {
            width_m: 100.0,
            depth_m: 100.0,
            nx: 2,
            nz: 2,
            heights_m: vec![0.0, 10.0, 20.0, 30.0],
        };
        assert!((grid.height_at(0.0, 0.0) - 0.0).abs() < 1e-4);
        assert!((grid.height_at(1.0, 1.0) - 30.0).abs() < 1e-4);
        assert!((grid.height_at(0.5, 0.5) - 15.0).abs() < 1e-4);
        let mesh = terrain_mesh(&grid, 100.0, 100.0, 4);
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3())
            .expect("positions");
        assert_eq!(positions.len(), 25);
        let max_y = positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        assert!((max_y - 30.0).abs() < 1e-3, "max height {max_y}");
    }

    #[test]
    fn terrain_shelf_is_below_rail_top_and_valley_rises() {
        let near = terrain_offset(100.0, 2.0);
        assert!(near < -0.4 && near > -0.9, "near track ground {near}");
        let far = terrain_offset(100.0, 250.0);
        assert!(
            far > near + 2.0,
            "valley side {far} should rise above shelf {near}"
        );
    }
}
