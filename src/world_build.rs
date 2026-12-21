use super::util::*;
use super::*;

/// Material shared by every lamp head, so `environment` can turn the lamps
/// on at night. Created once per session.
pub(super) fn spawn_lamp_material(
    materials: &mut Assets<StandardMaterial>,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::srgb(0.55, 0.52, 0.42),
        perceptual_roughness: 0.5,
        ..default()
    })
}

pub(super) fn spawn_lamps(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    head: Handle<StandardMaterial>,
    from: f32,
    to: f32,
) {
    let post = materials.add(StandardMaterial {
        base_color: Color::srgb(0.24, 0.26, 0.28),
        metallic: 0.4,
        perceptual_roughness: 0.6,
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
        if s < from || s > to {
            continue;
        }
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
}

pub(super) fn spawn_terrain(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    from: f32,
    to: f32,
) {
    let rows = (((to - from).max(TERRAIN_STEP_M)) / TERRAIN_STEP_M).round() as usize + 1;
    let cols = TERRAIN_COLUMNS;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(rows * cols);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(rows * cols);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(rows * cols);
    let mut heights = vec![0.0_f32; rows * cols];
    let lateral_spacing = -1.0 + 2.0 * (TERRAIN_COLUMNS as f32 - 1.0);

    for (r, row) in (0..rows).enumerate() {
        let s = (from + row as f32 * TERRAIN_STEP_M).min(track.length);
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
            indices.extend_from_slice(&[a, b, d, b, e, d]);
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
        RouteWindow,
    ));
}

// --- Track ------------------------------------------------------------------

pub(super) fn spawn_track(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    quality: Quality,
    from: f32,
    to: f32,
) {
    let piece_len = track.step_len + 0.10;
    let ballast_mesh = meshes.add(Cuboid::new(4.3, 0.30, piece_len));
    let rail_mesh = meshes.add(Cuboid::new(0.13, 0.16, piece_len));
    let rail_head_mesh = meshes.add(Cuboid::new(0.075, 0.05, piece_len));
    let sleeper_mesh = meshes.add(Cuboid::new(2.70, 0.15, 0.26));

    let ballast = graphics::material(
        materials,
        &textures.ballast,
        Color::srgb(0.88, 0.86, 0.82),
        0.0,
        0.93,
        1.5,
    );
    let rail = graphics::material(materials, &textures.rail, Color::WHITE, 0.82, 0.34, 1.0);
    let rail_head = graphics::material(
        materials,
        &textures.rail,
        Color::srgb(0.86, 0.88, 0.92),
        0.97,
        0.16,
        1.0,
    );
    let sleeper = graphics::material(materials, &textures.sleeper, Color::WHITE, 0.0, 0.86, 1.0);
    commands.insert_resource(crate::world::TrackMaterials {
        ballast: ballast.clone(),
        rail: rail.clone(),
        rail_head: rail_head.clone(),
        sleeper: sleeper.clone(),
    });

    let segment_count = (track.length / track.step_len).round() as usize;
    let first = ((from / track.step_len).floor() as usize).min(segment_count);
    let last = ((to / track.step_len).ceil() as usize).min(segment_count);
    for index in first..last {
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
            RouteWindow,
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
                RouteWindow,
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
                RouteWindow,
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
                    RouteWindow,
                ));
            }
        }
    }

    // Buffer stop at the terminus.
    if track.length < from || track.length > to {
        return;
    }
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
            RouteWindow,
        ))
        .with_children(|p| {
            part(p, crossbar, red, [0.0, 0.56, 0.0]);
            for side in [-1.0_f32, 1.0] {
                part(p, post.clone(), white.clone(), [side * 1.20, 0.22, 0.0]);
            }
        });
}

pub(super) fn spawn_station(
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
        &textures.concrete,
        Color::srgb(0.92, 0.90, 0.86),
        0.0,
        0.82,
        3.0,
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

pub(super) fn spawn_water_tower(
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

pub(super) fn spawn_barn(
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

pub(super) fn spawn_poles(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    from: f32,
    to: f32,
) {
    let wood = plain(materials, Color::srgb(0.24, 0.17, 0.11), 0.0, 0.9);
    let wire = plain(materials, Color::srgb(0.05, 0.05, 0.06), 0.4, 0.5);
    let pole_mesh = meshes.add(Cylinder::new(0.11, 7.4));
    let arm_mesh = meshes.add(Cuboid::new(1.7, 0.1, 0.1));
    let wire_mesh = meshes.add(Cuboid::new(0.025, 0.025, 52.0));
    // Start one pole before the window so the first span has its wire.
    let start_index = if from > 20.0 {
        (((from - 20.0) / 52.0).floor() as i64 - 1).max(0)
    } else {
        0
    };
    let mut s = 20.0 + start_index as f32 * 52.0;
    let mut last: Option<Vec3> = None;
    while s < track.length - 10.0 && s <= to + 52.0 {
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
            RouteWindow,
        ));
        commands.spawn((
            Mesh3d(arm_mesh.clone()),
            MeshMaterial3d(wood.clone()),
            Transform::from_translation(top + Vec3::Y * 6.9)
                .with_rotation(Quat::from_rotation_y(sample.heading)),
            RouteWindow,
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
                        RouteWindow,
                    ));
                }
            }
        }
        last = Some(top);
        s += 52.0;
    }
}

pub(super) fn spawn_plants(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    quality: Quality,
    from: f32,
    to: f32,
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
    let span = (to - from).max(2.0);
    while planted < trees && attempts < trees * 12 {
        attempts += 1;
        let s = from + 12.0_f32.min(span * 0.25) + rng.next_f32() * (span - 24.0).max(1.0);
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
                RouteWindow,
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
        let s = from + 8.0_f32.min(span * 0.25) + rng.next_f32() * (span - 16.0).max(1.0);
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
                RouteWindow,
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
pub(super) fn spawn_speed_signs(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    from: f32,
    to: f32,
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
        if limit.at_m < from || limit.at_m > to {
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

/// Spawn the procedural track, terrain and lineside items of the window that
/// lies around `center` metres along the track.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_route_window(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
    textures: &Textures,
    quality: Quality,
    center: f32,
    real_terrain: bool,
) -> Handle<StandardMaterial> {
    let (from, to) = window_range(track.length, center);
    let head = spawn_lamp_material(materials);
    if !real_terrain {
        spawn_track(
            commands, meshes, materials, track, textures, quality, from, to,
        );
    }
    // A real route brings its own terrain, buildings, signals and vegetation
    // in OpenRails files. The procedural stand-ins would hide or clash with
    // them, so only the plain track ballast is added on such routes.
    if real_terrain {
        return head;
    }
    spawn_terrain(commands, meshes, materials, track, textures, from, to);
    if (from..=to).contains(&95.0) {
        spawn_station(commands, meshes, materials, track, textures);
    }
    if (from..=to).contains(&210.0) {
        spawn_water_tower(commands, meshes, materials, track);
    }
    if (from..=to).contains(&1750.0) {
        spawn_barn(commands, meshes, materials, track, textures);
    }
    spawn_poles(commands, meshes, materials, track, from, to);
    spawn_speed_signs(commands, meshes, materials, track, from, to);
    spawn_lamps(commands, meshes, materials, track, head.clone(), from, to);
    spawn_plants(
        commands, meshes, materials, track, textures, quality, from, to,
    );
    head
}
