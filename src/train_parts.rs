//! Shared detailed parts for the code-built British trains.
//!
//! The bodies are lofted from a rounded cross-section instead of stacked
//! boxes. Bogies carry wheels with flanges and hubs, axle boxes, coil
//! springs, dampers, brake gear and sand pipes. End fittings cover buffer
//! beams, buffers, couplings, air hoses and gangways.

use super::mesh::VehicleColors;
use super::*;
use crate::physics::REFERENCE_HEIGHT_M as REF_HEIGHT;
use bevy::math::Affine2;

/// Make a `RollingPart` for geometry at `pos` in the vehicle builder frame.
/// `anchor_z` is the bogie or axle centre, so the offset is relative to it.
#[allow(clippy::too_many_arguments)]
fn rolling_part_at(
    car_index: usize,
    bogie: usize,
    axle: Option<usize>,
    group_rot: Quat,
    pos: [f32; 3],
    base_rot: Quat,
    anchor_z: f32,
) -> RollingPart {
    RollingPart {
        car_index,
        bogie,
        axle,
        local_offset: Vec3::new(pos[0], pos[1] - REF_HEIGHT, pos[2] - anchor_z),
        base_rot,
        root_pivot: None,
        rest_rot: Quat::IDENTITY,
        group_rot,
    }
}

fn rcub(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    size: [f32; 3],
    pos: [f32; 3],
    part: RollingPart,
) {
    p.spawn((
        Mesh3d(meshes.add(Cuboid::new(size[0], size[1], size[2]))),
        MeshMaterial3d(material.clone()),
        Transform::from_xyz(pos[0], pos[1], pos[2]),
        part,
    ));
}

#[allow(clippy::too_many_arguments)]
fn rcyl(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    height: f32,
    pos: [f32; 3],
    rot: Quat,
    part: RollingPart,
) {
    p.spawn((
        Mesh3d(meshes.add(Cylinder::new(radius, height))),
        MeshMaterial3d(material.clone()),
        Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(rot),
        part,
    ));
}

#[allow(clippy::too_many_arguments)]
fn rring(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    inner: f32,
    outer: f32,
    pos: Vec3,
    rot: Quat,
    part: RollingPart,
) {
    p.spawn((
        Mesh3d(meshes.add(Torus::new(inner, outer))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(pos).with_rotation(rot),
        part,
    ));
}

fn rbeam(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    a: Vec3,
    b: Vec3,
    part_for: impl Fn([f32; 3], Quat) -> RollingPart,
) {
    let delta = b - a;
    let len = delta.length();
    if len < 1e-4 {
        return;
    }
    let mid = (a + b) * 0.5;
    let rot = Quat::from_rotation_arc(Vec3::Y, delta / len);
    p.spawn((
        Mesh3d(meshes.add(Cylinder::new(radius, len))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(mid).with_rotation(rot),
        part_for([mid.x, mid.y, mid.z], rot),
    ));
}

/// A thin round bar between two points. Used for handrails, pipes, hoses
/// and pantograph arms.
pub(super) fn beam(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    a: Vec3,
    b: Vec3,
) {
    let delta = b - a;
    let len = delta.length();
    if len < 1e-4 {
        return;
    }
    let mid = (a + b) * 0.5;
    let rot = Quat::from_rotation_arc(Vec3::Y, delta / len);
    p.spawn((
        Mesh3d(meshes.add(Cylinder::new(radius, len))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(mid).with_rotation(rot),
    ));
}

/// A chain of round bars through the given points.
pub(super) fn beam_chain(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    points: &[Vec3],
) {
    for pair in points.windows(2) {
        beam(p, meshes, material, radius, pair[0], pair[1]);
    }
}

pub(super) fn ring(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    inner: f32,
    outer: f32,
    pos: Vec3,
    rot: Quat,
) {
    p.spawn((
        Mesh3d(meshes.add(Torus::new(inner, outer))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(pos).with_rotation(rot),
    ));
}

pub(super) fn sphere(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    radius: f32,
    pos: Vec3,
) {
    p.spawn((
        Mesh3d(meshes.add(Sphere::new(radius))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(pos),
    ));
}

/// Rounded vehicle body cross-section, clockwise as seen from the front.
/// The side is vertical up to the shoulder, then rolls into a cambered roof.
pub(super) fn body_section(w: f32, y0: f32, y1: f32, shoulder: f32, arch: f32) -> Vec<(f32, f32)> {
    let mid = y0 + (y1 - y0) * 0.45;
    let sh = shoulder.min((y1 - y0) * 0.48);
    vec![
        (-w, y0),
        (-w, mid),
        (-w, y1 - sh),
        (-w * 0.985, y1 - sh * 0.42),
        (-w * 0.88, y1 - sh * 0.10),
        (-w * 0.58, y1 + arch * 0.78),
        (-w * 0.22, y1 + arch * 1.02),
        (w * 0.22, y1 + arch * 1.02),
        (w * 0.58, y1 + arch * 0.78),
        (w * 0.88, y1 - sh * 0.10),
        (w * 0.985, y1 - sh * 0.42),
        (w, y1 - sh),
        (w, mid),
        (w, y0),
    ]
}

/// One lofted body shell. Each station is `(z, half_width, bottom_y, top_y,
/// shoulder_height, roof_arch)`. The stations must be ordered by z.
pub(super) fn body_loft(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    stations: &[(f32, f32, f32, f32, f32, f32)],
) {
    if stations.len() < 2 {
        return;
    }
    let n = body_section(1.0, 0.0, 1.0, 0.1, 0.0).len();
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(stations.len() * n + 2);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(stations.len() * n + 2);
    let start_z = stations[0].0;
    let length = (stations.last().unwrap().0 - start_z).abs().max(0.001);
    for &(z, w, y0, y1, shoulder, arch) in stations {
        let section = body_section(w, y0, y1, shoulder, arch);
        let perimeter: f32 = section
            .iter()
            .zip(section.iter().cycle().skip(1))
            .take(n)
            .map(|(&(x1, y1), &(x2, y2))| (x2 - x1).hypot(y2 - y1))
            .sum::<f32>()
            .max(0.001);
        let mut around = 0.0;
        for i in 0..n {
            uvs.push([around / perimeter, (z - start_z) / length]);
            let (x1, y1) = section[i];
            let (x2, y2) = section[(i + 1) % n];
            around += (x2 - x1).hypot(y2 - y1);
            let (x, y) = section[i];
            positions.push([x, y, z]);
        }
    }
    let mut indices: Vec<u32> = Vec::new();
    for row in 0..stations.len() - 1 {
        for i in 0..n {
            let j = (i + 1) % n;
            let a = (row * n + i) as u32;
            let b = (row * n + j) as u32;
            let c = ((row + 1) * n + i) as u32;
            let d = ((row + 1) * n + j) as u32;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    // End caps. The front cap faces +Z and the rear cap faces -Z.
    let front_base = (stations.len() - 1) * n;
    let (fz, fw, fy0, fy1, _, _) = *stations.last().unwrap();
    let f_centre = positions.len() as u32;
    positions.push([0.0, (fy0 + fy1) * 0.5, fz]);
    uvs.push([0.5, 1.0]);
    for i in 0..n {
        let j = (i + 1) % n;
        indices.extend_from_slice(&[f_centre, (front_base + j) as u32, (front_base + i) as u32]);
    }
    let (rz, rw, ry0, ry1, _, _) = stations[0];
    let r_centre = positions.len() as u32;
    positions.push([0.0, (ry0 + ry1) * 0.5, rz]);
    uvs.push([0.5, 0.0]);
    for i in 0..n {
        let j = (i + 1) % n;
        indices.extend_from_slice(&[r_centre, i as u32, j as u32]);
    }
    let _ = (fw, rw);
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh.compute_normals();
    p.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(material.clone()),
        Transform::default(),
    ));
}

/// A dark roof cap slightly proud of the body shell so it covers the
/// rounded roof arc cleanly.
pub(super) fn roof_cap(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    stations: &[(f32, f32, f32, f32, f32, f32)],
) {
    let raised: Vec<_> = stations
        .iter()
        .map(|&(z, w, _y0, y1, shoulder, arch)| {
            (
                z,
                w + 0.008,
                y1 - shoulder * 0.35,
                y1 + 0.012,
                shoulder,
                arch + 0.012,
            )
        })
        .collect();
    body_loft(p, meshes, material, &raised);
}

/// One wheel with tread, inner flange, hub and axle cap.
#[allow(clippy::too_many_arguments)]
pub(super) fn wheel(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    side: f32,
    x: f32,
    radius: f32,
    z: f32,
    part_for: impl Fn([f32; 3], Quat) -> RollingPart,
) {
    let rot = side_rot();
    // Tyre and flange.
    let pos = [side * x, radius, z];
    rcyl(
        p,
        meshes,
        &c.wheel,
        radius,
        0.13,
        pos,
        rot,
        part_for(pos, rot),
    );
    let pos = [side * (x - 0.075), radius, z];
    rcyl(
        p,
        meshes,
        &c.steel,
        radius + 0.045,
        0.035,
        pos,
        rot,
        part_for(pos, rot),
    );
    // Wheel web and hub.
    let pos = [side * (x + 0.025), radius, z];
    rcyl(
        p,
        meshes,
        &c.dark,
        radius * 0.78,
        0.10,
        pos,
        rot,
        part_for(pos, rot),
    );
    let pos = [side * (x + 0.10), radius, z];
    rcyl(
        p,
        meshes,
        &c.steel,
        radius * 0.34,
        0.18,
        pos,
        rot,
        part_for(pos, rot),
    );
    // Axle end cover.
    let pos = [side * (x + 0.19), radius, z];
    rcyl(
        p,
        meshes,
        &c.steel,
        radius * 0.14,
        0.05,
        pos,
        rot,
        part_for(pos, rot),
    );
}

/// Detailed bogie: 2 or 3 axles, side frames, axle boxes, coil springs,
/// dampers, brake gear, sand pipes and optional traction motors.
/// Every piece carries a `RollingPart` so it follows its own bogie or axle
/// frame on the track, like the OpenRails bogie part animation.
#[allow(clippy::too_many_arguments)]
pub(super) fn bogie(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    z0: f32,
    axles: &[f32],
    wheel_r: f32,
    motor: bool,
    disc_brakes: bool,
    car_index: usize,
    bogie_index: usize,
    dir: f32,
) {
    let group_rot = if dir < 0.0 {
        Quat::from_rotation_y(std::f32::consts::PI)
    } else {
        Quat::IDENTITY
    };
    let frame_part = |pos: [f32; 3], rot: Quat| {
        rolling_part_at(car_index, bogie_index, None, group_rot, pos, rot, z0)
    };
    let outer = axles.iter().map(|a| a.abs()).fold(0.0_f32, f32::max);
    let frame_len = outer * 2.0 + 1.0;
    // Main bolster and transverse members.
    let pos = [0.0, wheel_r + 0.24, z0];
    rcub(
        p,
        meshes,
        &c.underframe,
        [2.05, 0.28, 0.46],
        pos,
        frame_part(pos, Quat::IDENTITY),
    );
    let pos = [0.0, wheel_r + 0.42, z0];
    rcub(
        p,
        meshes,
        &c.dark,
        [1.35, 0.18, 0.78],
        pos,
        frame_part(pos, Quat::IDENTITY),
    );
    let pos = [0.0, wheel_r + 0.56, z0];
    rcyl(
        p,
        meshes,
        &c.steel,
        0.24,
        0.22,
        pos,
        Quat::IDENTITY,
        frame_part(pos, Quat::IDENTITY),
    );
    for side in [-1.0_f32, 1.0] {
        // Cast side frame with a slightly raised centre and tapered ends.
        let pos = [side * 0.94, wheel_r + 0.18, z0];
        rcub(
            p,
            meshes,
            &c.underframe,
            [0.20, 0.30, frame_len],
            pos,
            frame_part(pos, Quat::IDENTITY),
        );
        let pos = [side * 0.94, wheel_r + 0.35, z0];
        rcub(
            p,
            meshes,
            &c.underframe,
            [0.27, 0.16, frame_len * 0.58],
            pos,
            frame_part(pos, Quat::IDENTITY),
        );
        for (k, axle) in axles.iter().enumerate() {
            let z = z0 + axle;
            let axle_index = bogie_index * axles.len() + k;
            let axle_part = |pos: [f32; 3], rot: Quat| {
                rolling_part_at(
                    car_index,
                    bogie_index,
                    Some(axle_index),
                    group_rot,
                    pos,
                    rot,
                    z,
                )
            };
            // Axle across the bogie and wheels on both sides.
            let pos = [0.0, wheel_r, z];
            rcyl(
                p,
                meshes,
                &c.steel,
                if outer > 1.3 { 0.095 } else { 0.08 },
                1.82,
                pos,
                side_rot(),
                axle_part(pos, side_rot()),
            );
            wheel(p, meshes, c, side, 0.77, wheel_r, z, &axle_part);
            // Axle box and its cover.
            let pos = [side * 1.03, wheel_r, z];
            rcub(
                p,
                meshes,
                &c.underframe,
                [0.25, 0.34, 0.38],
                pos,
                frame_part(pos, Quat::IDENTITY),
            );
            let pos = [side * 1.16, wheel_r, z];
            rcyl(
                p,
                meshes,
                &c.dark,
                0.15,
                0.09,
                pos,
                side_rot(),
                frame_part(pos, side_rot()),
            );
            let pos = [side * 1.215, wheel_r, z];
            rcyl(
                p,
                meshes,
                &c.steel,
                0.075,
                0.035,
                pos,
                side_rot(),
                frame_part(pos, side_rot()),
            );
            // Primary coil springs, one on each side of the axle box.
            for s in [-1.0_f32, 1.0] {
                let sy = wheel_r + 0.37;
                let sz = z + s * 0.185;
                let pos = [side * 1.03, sy, sz];
                rcyl(
                    p,
                    meshes,
                    &c.steel,
                    0.055,
                    0.28,
                    pos,
                    Quat::IDENTITY,
                    frame_part(pos, Quat::IDENTITY),
                );
                for ring_i in 0..4 {
                    let y = sy - 0.105 + ring_i as f32 * 0.07;
                    let pos = Vec3::new(side * 1.03, y, sz);
                    rring(
                        p,
                        meshes,
                        &c.dark,
                        0.048,
                        0.092,
                        pos,
                        Quat::IDENTITY,
                        frame_part([pos.x, pos.y, pos.z], Quat::IDENTITY),
                    );
                }
            }
            // Vertical damper alongside the springs.
            rbeam(
                p,
                meshes,
                &c.steel,
                0.038,
                Vec3::new(side * 0.94, wheel_r + 0.05, z + 0.42),
                Vec3::new(side * 0.89, wheel_r + 0.50, z + 0.34),
                frame_part,
            );
            rbeam(
                p,
                meshes,
                &c.dark,
                0.055,
                Vec3::new(side * 0.935, wheel_r + 0.22, z + 0.39),
                Vec3::new(side * 0.91, wheel_r + 0.38, z + 0.365),
                frame_part,
            );
            // Brake gear: tread blocks or disc and caliper.
            if disc_brakes {
                let pos = [side * 0.90, wheel_r, z];
                rcyl(
                    p,
                    meshes,
                    &c.steel,
                    (wheel_r * 0.72).max(0.30),
                    0.045,
                    pos,
                    side_rot(),
                    axle_part(pos, side_rot()),
                );
                let pos = [side * 0.92, wheel_r + 0.32, z];
                rcub(
                    p,
                    meshes,
                    &c.dark,
                    [0.13, 0.34, 0.16],
                    pos,
                    axle_part(pos, Quat::IDENTITY),
                );
                let pos = [side * 0.88, wheel_r, z];
                rcub(
                    p,
                    meshes,
                    &c.dark,
                    [0.09, 0.26, 0.16],
                    pos,
                    axle_part(pos, Quat::IDENTITY),
                );
            } else {
                let pos = [side * 0.90, wheel_r, z + axle.signum() * 0.40];
                rcub(
                    p,
                    meshes,
                    &c.dark,
                    [0.10, 0.44, 0.18],
                    pos,
                    axle_part(pos, Quat::IDENTITY),
                );
                rbeam(
                    p,
                    meshes,
                    &c.steel,
                    0.026,
                    Vec3::new(side * 0.95, wheel_r + 0.30, z + axle.signum() * 0.22),
                    Vec3::new(side * 0.91, wheel_r + 0.04, z + axle.signum() * 0.40),
                    axle_part,
                );
            }
            // Sand pipe down to the rail in front of the wheel.
            rbeam(
                p,
                meshes,
                &c.dark,
                0.022,
                Vec3::new(side * 0.99, wheel_r + 0.30, z - 0.34),
                Vec3::new(side * 0.80, wheel_r - 0.12, z - 0.30),
                frame_part,
            );
            // Traction motor and gearbox on powered axles.
            if motor {
                let mx = if k % 2 == 0 { 0.34 } else { -0.34 };
                let pos = [mx, wheel_r - 0.02, z];
                rcyl(
                    p,
                    meshes,
                    &c.dark,
                    0.25,
                    0.86,
                    pos,
                    side_rot(),
                    axle_part(pos, side_rot()),
                );
                let pos = [side * 0.51, wheel_r - 0.05, z];
                rcyl(
                    p,
                    meshes,
                    &c.steel,
                    0.17,
                    0.32,
                    pos,
                    side_rot(),
                    axle_part(pos, side_rot()),
                );
            }
        }
    }
    // Brake cylinder and rigging under the bolster.
    let pos = [0.0, wheel_r + 0.06, z0];
    rcyl(
        p,
        meshes,
        &c.underframe,
        0.14,
        0.62,
        pos,
        side_rot(),
        frame_part(pos, side_rot()),
    );
    rbeam(
        p,
        meshes,
        &c.steel,
        0.025,
        Vec3::new(-0.93, wheel_r + 0.10, z0),
        Vec3::new(0.93, wheel_r + 0.45, z0),
        frame_part,
    );
}

/// Buffer beam with two buffers, centre coupling, air hoses and an optional
/// snowplough. `sign` is +1 at the +Z end and -1 at the -Z end.
#[allow(clippy::too_many_arguments)]
pub(super) fn buffer_beam(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    sign: f32,
    buffers: bool,
    coupler: bool,
    hoses: bool,
    plough: bool,
) {
    let z0 = sign * (l * 0.5 - 0.03);
    // Buffer beam plate and upper lip.
    cub(
        p,
        meshes,
        &c.underframe,
        [2.58, 0.36, 0.18],
        [0.0, 1.22, z0],
    );
    cub(p, meshes, &c.dark, [2.62, 0.055, 0.22], [0.0, 1.41, z0]);
    // Side marker brackets and lifting eyes.
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.12, 0.22, 0.24],
            [side * 1.24, 1.22, z0],
        );
        ring(
            p,
            meshes,
            &c.steel,
            0.035,
            0.075,
            Vec3::new(side * 1.23, 1.42, z0 + sign * 0.02),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        );
    }
    if buffers {
        for x in [-0.86_f32, 0.86] {
            let y = 1.21;
            // Buffer stock, collar and plunger.
            cyl(
                p,
                meshes,
                &c.dark,
                0.20,
                0.18,
                [x, y, z0 + sign * 0.14],
                front_rot(),
            );
            cyl(
                p,
                meshes,
                &c.underframe,
                0.17,
                0.34,
                [x, y, z0 + sign * 0.31],
                front_rot(),
            );
            ring(
                p,
                meshes,
                &c.steel,
                0.165,
                0.215,
                Vec3::new(x, y, z0 + sign * 0.44),
                Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            );
            cyl(
                p,
                meshes,
                &c.steel,
                0.145,
                0.24,
                [x, y, z0 + sign * 0.54],
                front_rot(),
            );
            cyl(
                p,
                meshes,
                &c.steel,
                0.235,
                0.065,
                [x, y, z0 + sign * 0.68],
                front_rot(),
            );
        }
    }
    if coupler {
        // Draw gear, hook and buckeye head.
        cub(
            p,
            meshes,
            &c.dark,
            [0.38, 0.42, 0.34],
            [0.0, 1.04, z0 + sign * 0.16],
        );
        cub(
            p,
            meshes,
            &c.underframe,
            [0.24, 0.26, 0.56],
            [0.0, 1.05, z0 + sign * 0.39],
        );
        cub(
            p,
            meshes,
            &c.steel,
            [0.34, 0.30, 0.22],
            [0.0, 1.04, z0 + sign * 0.70],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [0.12, 0.34, 0.12],
            [0.0, 1.21, z0 + sign * 0.63],
        );
        // Coupling hook and hanging screw link.
        beam(
            p,
            meshes,
            &c.steel,
            0.045,
            Vec3::new(0.0, 0.94, z0 + sign * 0.70),
            Vec3::new(0.0, 0.74, z0 + sign * 0.74),
        );
        for k in 0..2 {
            ring(
                p,
                meshes,
                &c.steel,
                0.035,
                0.075,
                Vec3::new(
                    0.0,
                    0.67 - k as f32 * 0.10,
                    z0 + sign * (0.76 + k as f32 * 0.03),
                ),
                Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            );
        }
    }
    if hoses {
        for (i, x) in [-0.34_f32, 0.34].iter().enumerate() {
            let mat = if i == 0 { &c.tail } else { &c.accent };
            let hose = if i == 0 { &c.rubber } else { &c.rubber };
            let _ = mat;
            beam_chain(
                p,
                meshes,
                hose,
                0.038,
                &[
                    Vec3::new(*x, 1.20, z0 + sign * 0.10),
                    Vec3::new(*x * 1.15, 1.02, z0 + sign * 0.28),
                    Vec3::new(*x * 1.25, 0.73, z0 + sign * 0.30),
                ],
            );
            // Coloured hose collar and gladhand at the end.
            ring(
                p,
                meshes,
                if i == 0 { &c.tail } else { &c.accent },
                0.035,
                0.060,
                Vec3::new(*x * 1.15, 1.02, z0 + sign * 0.28),
                Quat::from_rotation_x(sign * 0.9),
            );
            cub(
                p,
                meshes,
                &c.steel,
                [0.10, 0.08, 0.14],
                [*x * 1.25, 0.72, z0 + sign * 0.31],
            );
        }
        // Two dark MU jumpers between the hoses.
        for x in [-0.12_f32, 0.12] {
            beam(
                p,
                meshes,
                &c.dark,
                0.024,
                Vec3::new(x, 1.20, z0 + sign * 0.12),
                Vec3::new(x, 0.93, z0 + sign * 0.22),
            );
        }
    }
    if plough {
        // Snowplough blades that sit below the buffer beam and slope forward.
        for side in [-1.0_f32, 1.0] {
            cub_rot(
                p,
                meshes,
                &c.dark,
                [1.10, 0.075, 0.62],
                [side * 0.62, 0.80, sign * (l * 0.5 + 0.08)],
                Quat::from_rotation_x(sign * 0.58),
            );
            cub_rot(
                p,
                meshes,
                &c.steel,
                [1.12, 0.045, 0.10],
                [side * 0.62, 0.56, sign * (l * 0.5 + 0.35)],
                Quat::from_rotation_x(sign * 0.58),
            );
        }
    }
}

/// Rubber gangway bellows at a vehicle end, with a roof cowl and bottom sill.
pub(super) fn gangway(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    sign: f32,
) {
    let face = sign * (l * 0.5 + 0.03);
    cub(p, meshes, &c.rubber, [1.28, 1.86, 0.22], [0.0, 2.46, face]);
    for k in 0..4 {
        cub(
            p,
            meshes,
            &c.dark,
            [1.34, 1.92, 0.035],
            [0.0, 2.46, face + sign * (-0.075 + k as f32 * 0.05)],
        );
    }
    cub(
        p,
        meshes,
        &c.body,
        [1.46, 0.17, 0.36],
        [0.0, 3.44, face - sign * 0.02],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [1.44, 0.12, 0.34],
        [0.0, 1.46, face - sign * 0.02],
    );
}

/// Circular roof fan guard with a dark well, steel guard ring, hub and radial
/// spokes. `y` is the roof surface height.
pub(super) fn roof_fan(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
) {
    cyl(
        p,
        meshes,
        &c.dark,
        radius + 0.07,
        0.09,
        [x, y + 0.035, z],
        Quat::IDENTITY,
    );
    ring(
        p,
        meshes,
        &c.steel,
        radius - 0.025,
        radius + 0.07,
        Vec3::new(x, y + 0.095, z),
        Quat::IDENTITY,
    );
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        cub_rot(
            p,
            meshes,
            &c.dark,
            [radius * 1.82, 0.028, 0.045],
            [x, y + 0.095, z],
            Quat::from_rotation_y(a),
        );
    }
    cyl(
        p,
        meshes,
        &c.steel,
        0.10,
        0.10,
        [x, y + 0.12, z],
        Quat::IDENTITY,
    );
}

/// Side grille with a dark recessed opening, a steel rim and evenly spaced
/// slats. `x` is the outer body side half-width.
#[allow(clippy::too_many_arguments)]
pub(super) fn side_grille(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    side: f32,
    x: f32,
    y: f32,
    z: f32,
    len_z: f32,
    height_y: f32,
    slats: usize,
) {
    let px = side * (x + 0.018);
    cub(p, meshes, &c.dark, [0.045, height_y, len_z], [px, y, z]);
    for sy in [-0.5_f32, 0.5] {
        cub(
            p,
            meshes,
            &c.steel,
            [0.055, 0.035, len_z + 0.06],
            [px, y + sy * height_y, z],
        );
    }
    for sz in [-0.5_f32, 0.5] {
        cub(
            p,
            meshes,
            &c.steel,
            [0.055, height_y + 0.05, 0.035],
            [px, y, z + sz * len_z],
        );
    }
    let count = slats.max(1);
    for k in 0..count {
        let t = (k as f32 + 1.0) / (count as f32 + 1.0);
        let sy = y - height_y * 0.5 + height_y * t;
        cub(
            p,
            meshes,
            &c.steel,
            [0.065, if count > 6 { 0.024 } else { 0.034 }, len_z * 0.94],
            [px + side * 0.006, sy, z],
        );
    }
}

/// Simple cab or passenger door with a window, handle, hinges and step.
#[allow(clippy::too_many_arguments)]
pub(super) fn side_door(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    side: f32,
    half_w: f32,
    z: f32,
    y0: f32,
    y1: f32,
    door_mat: &Handle<StandardMaterial>,
    window_y: Option<f32>,
) {
    let px = side * (half_w + 0.026);
    let h = y1 - y0;
    let yc = (y0 + y1) * 0.5;
    cub(p, meshes, door_mat, [0.055, h, 0.86], [px, yc, z]);
    // Frame seams at both edges.
    for dz in [-0.44_f32, 0.44] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.065, h + 0.01, 0.025],
            [px + side * 0.005, yc, z + dz],
        );
    }
    if let Some(wy) = window_y {
        cub(
            p,
            meshes,
            &c.dark,
            [0.070, 0.61, 0.46],
            [px + side * 0.006, wy, z],
        );
        cub(
            p,
            meshes,
            &c.glass,
            [0.078, 0.52, 0.37],
            [px + side * 0.011, wy, z],
        );
        // Small sliding vent bar on the window.
        cub(
            p,
            meshes,
            &c.dark,
            [0.082, 0.52, 0.025],
            [px + side * 0.014, wy, z + 0.08],
        );
    }
    // Grab handle at the trailing edge.
    beam(
        p,
        meshes,
        &c.steel,
        0.022,
        Vec3::new(px + side * 0.035, 2.30, z - 0.32),
        Vec3::new(px + side * 0.035, 2.62, z - 0.32),
    );
    for hy in [y0 + 0.28, y1 - 0.28] {
        cub(
            p,
            meshes,
            &c.steel,
            [0.025, 0.11, 0.06],
            [px + side * 0.036, hy, z + 0.43],
        );
    }
    // Step below the door.
    cub(
        p,
        meshes,
        &c.steel,
        [0.34, 0.055, 0.92],
        [side * (half_w - 0.05), 0.62, z],
    );
    for dz in [-0.35_f32, 0.35] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.07, 0.30, 0.12],
            [side * (half_w - 0.16), 0.78, z + dz],
        );
    }
}

/// A vertical handrail along the body side or cab front.
pub(super) fn handrail(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    x: f32,
    y0: f32,
    y1: f32,
    z: f32,
    standoff: f32,
) {
    let sx = x.signum();
    beam(
        p,
        meshes,
        &c.steel,
        0.021,
        Vec3::new(x, y0, z),
        Vec3::new(x, y1, z),
    );
    for y in [y0, y1] {
        beam(
            p,
            meshes,
            &c.steel,
            0.018,
            Vec3::new(x, y, z),
            Vec3::new(x - sx * standoff, y, z),
        );
    }
}

/// Pantograph with roof insulators, a base frame, two pairs of arms and a
/// contact strip at about 4.7 m above rail level.
pub(super) fn pantograph(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    z: f32,
    roof_y: f32,
) {
    // Four ribbed roof insulators.
    for x in [-0.48_f32, 0.48] {
        for dz in [-0.38_f32, 0.38] {
            cyl(
                p,
                meshes,
                &c.steel,
                0.065,
                0.20,
                [x, roof_y + 0.08, z + dz],
                Quat::IDENTITY,
            );
            for k in 0..3 {
                ring(
                    p,
                    meshes,
                    &c.dark,
                    0.055,
                    0.10,
                    Vec3::new(x, roof_y + 0.03 + k as f32 * 0.06, z + dz),
                    Quat::IDENTITY,
                );
            }
        }
    }
    let base = roof_y + 0.20;
    cub(p, meshes, &c.dark, [1.18, 0.055, 1.0], [0.0, base, z]);
    cub(
        p,
        meshes,
        &c.steel,
        [0.90, 0.05, 0.10],
        [0.0, base + 0.06, z - 0.40],
    );
    // Lower arms run up and forward, upper arms fold back to the collector.
    for side in [-1.0_f32, 1.0] {
        let elbow = Vec3::new(side * 0.27, base + 0.72, z + 0.36);
        beam(
            p,
            meshes,
            &c.steel,
            0.035,
            Vec3::new(side * 0.43, base + 0.06, z - 0.36),
            elbow,
        );
        beam(
            p,
            meshes,
            &c.steel,
            0.045,
            Vec3::new(side * 0.43, base + 0.14, z - 0.36),
            Vec3::new(side * 0.29, base + 0.58, z + 0.24),
        );
        beam(
            p,
            meshes,
            &c.steel,
            0.028,
            elbow,
            Vec3::new(side * 0.08, base + 1.02, z - 0.18),
        );
        // Dampers beside the base.
        beam(
            p,
            meshes,
            &c.dark,
            0.045,
            Vec3::new(side * 0.33, base + 0.05, z - 0.10),
            Vec3::new(side * 0.40, base + 0.44, z + 0.16),
        );
    }
    // Cross head and carbon collector strips.
    let head_y = base + 1.04;
    for dz in [-0.20_f32, 0.12] {
        cub(
            p,
            meshes,
            &c.steel,
            [1.55, 0.055, 0.075],
            [0.0, head_y, z + dz],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.42, 0.075, 0.045],
            [0.0, head_y + 0.045, z + dz],
        );
        for side in [-1.0_f32, 1.0] {
            cub_rot(
                p,
                meshes,
                &c.steel,
                [0.30, 0.045, 0.055],
                [side * 0.85, head_y - 0.10, z + dz],
                Quat::from_rotation_z(-side * 0.55),
            );
        }
    }
    // Roof cable from the base to the car end.
    beam(
        p,
        meshes,
        &c.rubber,
        0.028,
        Vec3::new(0.35, roof_y + 0.05, z - 0.48),
        Vec3::new(0.40, roof_y + 0.04, z - 2.8),
    );
}

/// Map a roof-top decal or panel onto the body center line.
pub(super) fn roof_unit(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    x: f32,
    y: f32,
    z: f32,
    size: [f32; 3],
) {
    cub(p, meshes, material, size, [x, y, z]);
}

/// Move a child group down by its local scale when the vehicle faces the
/// other way. Kept here so builders can stay in one canonical direction.
pub(super) fn rotated_group(
    p: &mut ChildSpawnerCommands,
    rotation: Quat,
    build: impl FnOnce(&mut ChildSpawnerCommands),
) {
    p.spawn((Transform::from_rotation(rotation), Visibility::Inherited))
        .with_children(build);
}

/// Apply a small scale to a texture on a material helper if needed.
pub(super) fn tiled_uv(scale: f32) -> Affine2 {
    Affine2::from_scale(Vec2::splat(scale))
}
