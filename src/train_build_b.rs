use super::mesh::VehicleColors;
use super::*;

#[allow(unused_variables)]
pub(super) fn build_dmu_car(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let VehicleColors {
        body,
        stripe,
        accent,
        roof,
        dark,
        steel,
        wheel,
        glass,
        coal,
        lamp,
        tail,
    } = colors.clone();
    // Sprinter car: each car has a cab at its outer end and a gangway at the inner end.
    wheels(p, meshes, &dark, &wheel, &steel, l, 3.65, &[-1.0, 1.0], car_index);
    buffers(p, meshes, &dark, &steel, l);
    cub(p, meshes, &dark, [2.72, 0.36, l - 0.2], [0.0, 1.18, 0.0]);
    // Underfloor engine and equipment.
    cub(p, meshes, &dark, [2.2, 0.72, 4.8], [0.0, 0.78, -dir * 2.6]);
    cub(p, meshes, &steel, [1.9, 0.62, 2.2], [0.0, 0.8, dir * 3.4]);
    // Body, roof, windows, doors, stripe.
    cub(p, meshes, &body, [2.78, 2.55, l - 0.1], [0.0, 2.52, 0.0]);
    cub(p, meshes, &roof, [2.55, 0.22, l - 0.5], [0.0, 3.86, 0.0]);
    cub(p, meshes, &stripe, [2.81, 0.28, l - 0.1], [0.0, 1.6, 0.0]);
    window_band(
        p,
        meshes,
        &body,
        &glass,
        -l / 2.0 + 3.4,
        l / 2.0 - 3.1,
        3.02,
        0.78,
    );
    for side in [-1.0_f32, 1.0] {
        for dz in [-l / 2.0 + 2.0, l / 2.0 - 1.7] {
            cub(p, meshes, &body, [0.07, 1.95, 0.85], [side * 1.41, 2.3, dz]);
            cub(
                p,
                meshes,
                &glass,
                [0.08, 0.55, 0.42],
                [side * 1.42, 3.0, dz],
            );
        }
        // Cab side window and front end lights.
        cub(
            p,
            meshes,
            &glass,
            [0.08, 0.7, 1.1],
            [side * 1.41, 3.05, dir * (l / 2.0 - 0.9)],
        );
        cub(
            p,
            meshes,
            &dark,
            [0.26, 0.2, 0.3],
            [side * 0.9, 2.42, dir * (l / 2.0 + 0.05)],
        );
        cub(
            p,
            meshes,
            &lamp,
            [0.22, 0.16, 0.05],
            [side * 0.9, 2.42, dir * (l / 2.0 + 0.21)],
        );
        cub(
            p,
            meshes,
            &tail,
            [0.12, 0.1, 0.05],
            [side * 0.55, 2.05, dir * (l / 2.0 + 0.06)],
        );
    }
    // Cab front: windscreen, yellow warning panel, gangway at inner end.
    cub(
        p,
        meshes,
        &glass,
        [2.3, 0.82, 0.09],
        [0.0, 3.12, dir * (l / 2.0 - 0.04)],
    );
    cub(
        p,
        meshes,
        &accent,
        [2.78, 0.95, 0.1],
        [0.0, 1.95, dir * (l / 2.0 + 0.04)],
    );
    cub(
        p,
        meshes,
        &dark,
        [1.3, 1.95, 0.3],
        [0.0, 2.25, -dir * (l / 2.0 + 0.1)],
    );
    cub(
        p,
        meshes,
        &roof,
        [2.56, 0.25, 1.0],
        [0.0, 3.7, -dir * (l / 2.0 - 0.6)],
    );
    // Roof air-conditioning and exhaust.
    cub(p, meshes, &roof, [1.5, 0.24, 2.6], [0.0, 4.05, -dir * 2.0]);
    cyl(
        p,
        meshes,
        &dark,
        0.16,
        0.3,
        [0.5, 4.15, dir * 2.6],
        Quat::IDENTITY,
    );
}

#[allow(unused_variables)]
pub(super) fn build_coach(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let VehicleColors {
        body,
        stripe,
        accent,
        roof,
        dark,
        steel,
        wheel,
        glass,
        coal,
        lamp,
        tail,
    } = colors.clone();
    // Mk3 coach: 23 m body, doors at the ends and centre, gangways both ends.
    wheels(p, meshes, &dark, &wheel, &steel, l, 3.55, &[-1.0, 1.0], car_index);
    buffers(p, meshes, &dark, &steel, l);
    cub(p, meshes, &dark, [2.72, 0.36, l - 0.2], [0.0, 1.18, 0.0]);
    cub(p, meshes, &dark, [2.0, 0.66, 3.0], [0.0, 0.78, 0.0]);
    cub(p, meshes, &steel, [1.7, 0.55, 2.0], [0.0, 0.82, -l * 0.28]);
    cub(p, meshes, &body, [2.78, 2.55, l - 0.1], [0.0, 2.52, 0.0]);
    cub(p, meshes, &roof, [2.5, 0.24, l - 0.4], [0.0, 3.9, 0.0]);
    cub(p, meshes, &stripe, [2.81, 0.24, l - 0.1], [0.0, 1.62, 0.0]);
    window_band(
        p,
        meshes,
        &body,
        &glass,
        -l / 2.0 + 3.0,
        l / 2.0 - 3.0,
        3.05,
        0.8,
    );
    for side in [-1.0_f32, 1.0] {
        for dz in [-l / 2.0 + 1.6, 0.0, l / 2.0 - 1.6] {
            cub(p, meshes, &body, [0.07, 1.95, 0.9], [side * 1.41, 2.3, dz]);
            cub(
                p,
                meshes,
                &glass,
                [0.08, 0.55, 0.42],
                [side * 1.42, 3.0, dz],
            );
        }
    }
    for end in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &dark,
            [1.3, 2.0, 0.3],
            [0.0, 2.3, end * (l / 2.0 + 0.08)],
        );
        cub(
            p,
            meshes,
            &roof,
            [2.5, 0.26, 0.9],
            [0.0, 3.72, end * (l / 2.0 - 0.5)],
        );
    }
    for z in [-l * 0.3, -l * 0.1, l * 0.1, l * 0.3] {
        cub(p, meshes, &roof, [1.1, 0.14, 1.1], [0.0, 4.05, z]);
    }
}

#[allow(unused_variables)]
pub(super) fn build_wagon(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let VehicleColors {
        body,
        stripe,
        accent,
        roof,
        dark,
        steel,
        wheel,
        glass,
        coal,
        lamp,
        tail,
    } = colors.clone();
    // HOA aggregate hopper: bogies, underframe, ribbed tub and a coal load.
    wheels(p, meshes, &dark, &wheel, &steel, l, 2.15, &[-0.95, 0.95], car_index);
    buffers(p, meshes, &dark, &steel, l);
    cub(p, meshes, &dark, [2.68, 0.28, l - 0.15], [0.0, 1.16, 0.0]);
    cub(p, meshes, &body, [2.62, 0.55, l - 1.2], [0.0, 1.55, 0.0]);
    cub(p, meshes, &body, [2.66, 1.1, l - 0.75], [0.0, 2.33, 0.0]);
    cub(p, meshes, &stripe, [2.7, 0.18, l - 0.7], [0.0, 1.78, 0.0]);
    cub(p, meshes, &accent, [2.72, 0.12, l - 0.4], [0.0, 2.94, 0.0]);
    // Vertical strengthening ribs down both sides.
    for side in [-1.0_f32, 1.0] {
        for i in 0..7 {
            let z = -l / 2.0 + 0.8 + i as f32 * (l - 1.6) / 6.0;
            cub(p, meshes, &body, [0.1, 1.05, 0.14], [side * 1.36, 2.33, z]);
        }
        cub(p, meshes, &dark, [0.06, 0.5, 0.9], [side * 1.34, 1.3, 0.0]); // brake gear
    }
    cub(p, meshes, &coal, [2.25, 0.3, l - 1.5], [0.0, 2.93, 0.0]);
    for z in [-l * 0.25, l * 0.25] {
        cub(p, meshes, &dark, [2.0, 0.25, 0.5], [0.0, 1.02, z]);
    }
}
