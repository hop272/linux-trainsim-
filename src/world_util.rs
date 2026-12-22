use super::*;

// --- Terrain ----------------------------------------------------------------

/// Length of the stretch of track that gets procedural geometry behind and
/// ahead of the train. Long real routes have hundreds of kilometres of track;
/// building sleepers, terrain rows and poles for the whole line at once would
/// create millions of entities and run out of memory. Only a window around
/// the train is built; `stream_world_window` moves it as the train drives.
pub(super) const WINDOW_BACK_M: f32 = 500.0;
pub(super) const WINDOW_AHEAD_M: f32 = 2300.0;
/// Move the window once the train is this far from the window centre, with
/// a buffer behind so nothing unloads under the train.
pub(super) const WINDOW_SHIFT_M: f32 = 350.0;

/// Start and end distance along the track of the window around `center`.
pub(super) fn window_range(length: f32, center: f32) -> (f32, f32) {
    let from = (center - WINDOW_BACK_M).clamp(0.0, length);
    let to = (center + WINDOW_AHEAD_M).clamp(0.0, length);
    if from >= to {
        (0.0, length)
    } else {
        (from, to)
    }
}

pub(super) const TERRAIN_STEP_M: f32 = 5.0;
pub(super) const TERRAIN_HALF_WIDTH_M: f32 = 260.0;
pub(super) const TERRAIN_COLUMNS: usize = 21;
pub(super) const TEXTURE_METRES: f32 = 7.0;

pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn terrain_offset(s: f32, lateral: f32) -> f32 {
    let distance = lateral.abs();
    let far = smoothstep(6.0, 28.0, distance);
    let rolling = 2.0 * (s * 0.010 + lateral * 0.016 + 0.8).sin()
        + 1.1 * (s * 0.024 - lateral * 0.021 + 2.1).sin()
        + 0.65 * (lateral * 0.033 + s * 0.004).cos();
    let ditch = -0.22 * smoothstep(4.5, 7.5, distance) * (1.0 - smoothstep(9.0, 16.0, distance));
    let rise = smoothstep(45.0, TERRAIN_HALF_WIDTH_M, distance) * (distance - 45.0).max(0.0) * 0.05;
    -0.62 + ditch + far * rolling + rise
}

pub(super) fn ground_at(track: &TrackPath, s: f32, lateral: f32) -> Vec3 {
    let sample = track.sample(s.clamp(0.0, track.length));
    let right = sample.right();
    let ground_y = sample.position.y + terrain_offset(s, lateral);
    Vec3::new(
        sample.position.x + right.x * lateral,
        ground_y,
        sample.position.z + right.z * lateral,
    ) + Vec3::ZERO
}

// --- Scenery ----------------------------------------------------------------

pub(super) fn plain(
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

pub(super) fn part(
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

pub(super) fn box_part(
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
pub(super) fn anchor(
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
            RouteWindow,
        ))
        .id()
}

/// Tiny deterministic random number generator, so the scenery is the same on
/// every run without needing a random-number crate.
pub(super) struct Lcg(u64);

impl Lcg {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(super) fn next_f32(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 40) as u32) as f32 / ((1_u32 << 24) as f32)
    }
}
