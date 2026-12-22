use super::mesh::VehicleColors;
use super::*;

#[allow(unused_variables)]
pub(super) fn build_loco(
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
    // Heavy diesel: Co-Co bogies, full-width frame, long hood, cab at the front.
    wheels(
        p,
        meshes,
        &dark,
        &wheel,
        &steel,
        l,
        3.25,
        &[-1.05, 0.0, 1.05],
        car_index,
    );
    buffers(p, meshes, &dark, &steel, l);
    cub(p, meshes, &dark, [2.78, 0.42, l - 0.3], [0.0, 1.22, 0.0]); // underframe
    cub(p, meshes, &steel, [2.25, 0.95, 4.6], [0.0, 0.78, 0.2]); // fuel tank
    cub(p, meshes, &dark, [2.3, 0.5, 1.4], [0.0, 0.78, -3.1]); // air tanks/equipment
    cyl(p, meshes, &steel, 0.36, 1.8, [1.35, 0.72, 2.6], front_rot());
    // Body sides and hood.
    cub(p, meshes, &body, [2.9, 0.95, l - 0.15], [0.0, 1.92, 0.0]);
    cub(p, meshes, &stripe, [2.93, 0.26, l - 0.15], [0.0, 1.62, 0.0]);
    cub(
        p,
        meshes,
        &body,
        [2.5, 1.55, l * 0.56],
        [0.0, 3.13, -l * 0.17],
    );
    cub(
        p,
        meshes,
        &roof,
        [2.34, 0.16, l * 0.56],
        [0.0, 3.98, -l * 0.17],
    );
    cub(
        p,
        meshes,
        &dark,
        [2.52, 0.5, l * 0.56],
        [0.0, 2.55, -l * 0.17],
    );
    // Cooler grilles down both hood sides.
    for side in [-1.0_f32, 1.0] {
        for i in 0..9 {
            let z = -l * 0.42 + i as f32 * (l * 0.5 / 9.0) + 0.35;
            cub(p, meshes, &dark, [0.05, 0.9, 0.24], [side * 1.27, 3.05, z]);
        }
    }
    // Roof fans and exhaust stack.
    for z in [-l * 0.33, -l * 0.23, -l * 0.13] {
        cyl(p, meshes, &dark, 0.55, 0.14, [0.0, 4.08, z], Quat::IDENTITY);
        cyl(
            p,
            meshes,
            &steel,
            0.12,
            0.18,
            [0.0, 4.15, z],
            Quat::IDENTITY,
        );
    }
    cyl(
        p,
        meshes,
        &dark,
        0.2,
        0.42,
        [-0.45, 4.22, -l * 0.02],
        Quat::IDENTITY,
    );
    // Cab at the front end.
    let cab_z = l / 2.0 - 2.2;
    cub(p, meshes, &body, [2.9, 2.35, 4.0], [0.0, 3.12, cab_z]);
    cub(p, meshes, &roof, [2.82, 0.2, 3.85], [0.0, 4.38, cab_z]);
    cub(
        p,
        meshes,
        &glass,
        [2.35, 0.8, 0.08],
        [0.0, 3.86, l / 2.0 - 0.17],
    ); // windscreen
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &glass,
            [0.08, 0.72, 1.25],
            [side * 1.43, 3.86, cab_z + 0.3],
        ); // cab side window
        cub(
            p,
            meshes,
            &body,
            [0.08, 1.85, 0.8],
            [side * 1.46, 2.65, cab_z - 0.9],
        ); // cab door
        cub(
            p,
            meshes,
            &glass,
            [0.09, 0.5, 0.45],
            [side * 1.47, 3.5, cab_z - 0.9],
        );
        cub(
            p,
            meshes,
            &steel,
            [0.05, 1.5, 0.05],
            [side * 1.4, 2.8, l / 2.0 - 0.06],
        ); // handrail
        cub(
            p,
            meshes,
            &dark,
            [0.26, 0.2, 0.3],
            [side * 1.15, 2.98, l / 2.0 + 0.05],
        ); // headlight housing
        cub(
            p,
            meshes,
            &lamp,
            [0.22, 0.16, 0.05],
            [side * 1.15, 2.98, l / 2.0 + 0.21],
        );
        cub(
            p,
            meshes,
            &dark,
            [0.2, 0.16, 0.24],
            [side * 0.72, 2.2, l / 2.0 + 0.05],
        ); // marker
        cub(
            p,
            meshes,
            &tail,
            [0.14, 0.12, 0.05],
            [side * 0.72, 2.2, l / 2.0 + 0.19],
        );
    }
    cub(
        p,
        meshes,
        &lamp,
        [0.2, 0.16, 0.05],
        [0.0, 3.32, l / 2.0 + 0.03],
    ); // top headlight
    cub(
        p,
        meshes,
        &accent,
        [2.9, 1.05, 0.08],
        [0.0, 2.3, l / 2.0 + 0.01],
    ); // yellow front panel
    cub(
        p,
        meshes,
        &dark,
        [2.5, 0.5, 0.1],
        [0.0, 1.3, l / 2.0 + 0.06],
    );
    // Horns on the cab roof.
    for x in [-0.35_f32, 0.35] {
        cyl(
            p,
            meshes,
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
        meshes,
        &dark,
        [2.2, 1.3, 0.08],
        [0.0, 3.1, -l / 2.0 + 0.02],
    );
}

#[allow(unused_variables)]
pub(super) fn build_power_car(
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
    // Class 43: slab body, sloped nose, cab windows, roof fans and exhausts.
    wheels(p, meshes, &dark, &wheel, &steel, l, 2.65, &[-1.0, 1.0], car_index);
    buffers(p, meshes, &dark, &steel, l);
    cub(p, meshes, &dark, [2.7, 0.38, l - 0.2], [0.0, 1.18, 0.0]);
    cub(p, meshes, &body, [2.78, 2.05, l - 0.25], [0.0, 2.42, -0.05]);
    cub(
        p,
        meshes,
        &stripe,
        [2.81, 0.24, l - 0.25],
        [0.0, 1.62, -0.05],
    );
    cub(p, meshes, &roof, [2.6, 0.2, l - 0.5], [0.0, 3.55, -0.1]);
    // Nose.
    cub(
        p,
        meshes,
        &body,
        [2.62, 1.25, 2.3],
        [0.0, 1.95, l / 2.0 - 1.05],
    );
    cub(
        p,
        meshes,
        &accent,
        [2.72, 1.15, 0.1],
        [0.0, 1.98, l / 2.0 + 0.06],
    );
    cub(
        p,
        meshes,
        &body,
        [2.72, 0.28, 0.9],
        [0.0, 2.72, l / 2.0 + 0.02],
    );
    // Cab windscreen and side windows.
    cub(
        p,
        meshes,
        &glass,
        [2.25, 0.72, 0.09],
        [0.0, 3.12, l / 2.0 - 0.28],
    );
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &glass,
            [0.08, 0.62, 1.3],
            [side * 1.4, 3.05, l / 2.0 - 1.35],
        );
        cub(
            p,
            meshes,
            &dark,
            [0.05, 0.75, 0.3],
            [side * 1.41, 1.95, l / 2.0 + 0.12],
        ); // marker panel
        cub(
            p,
            meshes,
            &lamp,
            [0.05, 0.34, 0.24],
            [side * 1.43, 2.15, l / 2.0 + 0.12],
        );
        cub(
            p,
            meshes,
            &tail,
            [0.05, 0.16, 0.16],
            [side * 1.43, 1.85, l / 2.0 + 0.12],
        );
        // Long side grilles and luggage doors.
        for i in 0..5 {
            let z = -l * 0.3 + i as f32 * 1.9;
            cub(p, meshes, &dark, [0.05, 1.0, 1.3], [side * 1.4, 2.75, z]);
        }
        cub(
            p,
            meshes,
            &body,
            [0.06, 1.75, 0.85],
            [side * 1.4, 2.4, -l / 2.0 + 1.3],
        );
        cub(
            p,
            meshes,
            &glass,
            [0.07, 0.5, 0.5],
            [side * 1.41, 3.1, -l / 2.0 + 1.3],
        );
    }
    for z in [-l * 0.1, l * 0.12] {
        cyl(p, meshes, &dark, 0.55, 0.15, [0.0, 3.7, z], Quat::IDENTITY);
        cyl(p, meshes, &steel, 0.1, 0.18, [0.0, 3.77, z], Quat::IDENTITY);
    }
    for z in [-l * 0.28, -l * 0.24] {
        cyl(
            p,
            meshes,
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
        meshes,
        &dark,
        [1.0, 1.9, 0.08],
        [0.0, 2.3, -l / 2.0 + 0.08],
    );
    cub(
        p,
        meshes,
        &glass,
        [0.7, 0.55, 0.09],
        [0.0, 2.9, -l / 2.0 + 0.07],
    );
}
