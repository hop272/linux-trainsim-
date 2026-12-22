//! Detailed builders for the GB Railfreight Class 66, the InterCity 125
//! Class 43 power car and the preserved Class 08 shunter.

use super::mesh::VehicleColors;
use super::parts::*;
use super::*;

/// GB Railfreight Class 66 (EMD JT42CWR), number 66752.
/// Co-Co HTCR bogies, double cab, short hoods, orange upper body, deep blue
/// lower band and yellow warning panels.
pub(super) fn build_class66(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.32;
    let body_end = half - 0.33;
    let bogie_z = half - 3.35;
    let wheel_r = 0.53;

    // Underframe and bogies.
    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-1.38, 0.0, 1.38],
        wheel_r,
        true,
        false,
        car_index,
        1,
        dir,
    );
    bogie(
        p,
        meshes,
        c,
        -bogie_z,
        &[-1.38, 0.0, 1.38],
        wheel_r,
        true,
        false,
        car_index,
        0,
        dir,
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [2.50, 0.34, l - 0.9],
        [0.0, 1.18, 0.0],
    );
    // Centre fuel tank with straps and filler.
    cub(p, meshes, &c.underframe, [1.72, 0.86, 4.9], [0.0, 0.80, 0.0]);
    cub(p, meshes, &c.dark, [1.80, 0.08, 0.16], [0.0, 0.82, -1.7]);
    cub(p, meshes, &c.dark, [1.80, 0.08, 0.16], [0.0, 0.82, 1.7]);
    cyl(p, meshes, &c.steel, 0.06, 0.10, [0.55, 1.25, 1.1], Quat::IDENTITY);
    // Air reservoirs, battery boxes and equipment along the frame.
    for side in [-1.0_f32, 1.0] {
        cyl(
            p,
            meshes,
            &c.steel,
            0.26,
            1.9,
            [side * 0.92, 0.74, -3.1],
            front_rot(),
        );
        cyl(
            p,
            meshes,
            &c.dark,
            0.255,
            0.10,
            [side * 0.92, 0.74, -2.25],
            front_rot(),
        );
        // Sand boxes above the bogies.
        for z in [-4.9_f32, 4.9] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.42, 0.56, 0.58],
                [side * 1.20, 0.88, z],
            );
            beam(
                p,
                meshes,
                &c.dark,
                0.025,
                Vec3::new(side * 1.10, 0.62, z),
                Vec3::new(side * 0.90, 0.30, z),
            );
        }
    }
    for z in [-5.6_f32, 5.9] {
        cub(
            p,
            meshes,
            &c.underframe,
            [1.95, 0.62, 1.25],
            [0.0, 0.85, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.99, 0.07, 0.12],
            [0.0, 1.08, z + 0.45],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.99, 0.07, 0.12],
            [0.0, 1.08, z - 0.45],
        );
    }
    // Main body: blue lower band and orange upper body, wrapped right round.
    body_loft(
        p,
        meshes,
        &c.stripe,
        &[
            (-body_end, half_w + 0.004, 1.12, 1.87, 0.02, 0.0),
            (body_end, half_w + 0.004, 1.12, 1.87, 0.02, 0.0),
        ],
    );
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-body_end, half_w, 1.85, 3.60, 0.48, 0.20),
            (body_end, half_w, 1.85, 3.60, 0.48, 0.20),
        ],
    );
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (-7.55, half_w, 3.42, 3.60, 0.47, 0.20),
            (7.55, half_w, 3.42, 3.60, 0.47, 0.20),
        ],
    );
    // White and yellow lining along the side between the blue and orange.
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.band,
            [0.025, 0.075, l - 1.0],
            [side * (half_w + 0.008), 1.905, 0.0],
        );
        cub(
            p,
            meshes,
            &c.accent,
            [0.025, 0.045, l - 1.0],
            [side * (half_w + 0.008), 1.975, 0.0],
        );
        // Stylised white GB Railfreight lettering blocks on the blue band.
        for (i, z) in [-2.7_f32, -2.25, -1.75, -1.15, -0.65, -0.15, 0.35].iter().enumerate() {
            let w = if i % 3 == 0 { 0.34 } else { 0.26 };
            cub(
                p,
                meshes,
                &c.band,
                [0.028, 0.30, w],
                [side * (half_w + 0.012), 1.46, *z],
            );
        }
        // Small orange and white emblem blocks near the cab doors.
        for z in [3.0_f32, -3.9] {
            cub(
                p,
                meshes,
                &c.white,
                [0.028, 0.22, 0.42],
                [side * (half_w + 0.012), 2.15, z],
            );
            cub(
                p,
                meshes,
                &c.accent,
                [0.030, 0.10, 0.42],
                [side * (half_w + 0.013), 2.03, z],
            );
        }
    }

    // Side grilles, doors and handrails on both sides.
    for side in [-1.0_f32, 1.0] {
        // Large dynamic-brake and radiator grilles in the long hood.
        side_grille(p, meshes, c, side, half_w, 3.02, -5.35, 2.15, 1.15, 9);
        side_grille(p, meshes, c, side, half_w, 3.00, -2.95, 1.35, 0.95, 7);
        side_grille(p, meshes, c, side, half_w, 3.00, -1.20, 1.25, 0.95, 7);
        side_grille(p, meshes, c, side, half_w, 3.00, 0.55, 1.25, 0.95, 7);
        side_grille(p, meshes, c, side, half_w, 3.00, 2.30, 1.25, 0.95, 7);
        side_grille(p, meshes, c, side, half_w, 3.00, 4.15, 1.25, 0.95, 7);
        // Narrow louvre panels and access seams.
        for z in [-6.65_f32, -3.95, -0.35, 1.55, 3.35, 5.20] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.030, 1.45, 0.045],
                [side * (half_w + 0.012), 2.70, z],
            );
        }
        for z in [-7.8_f32, 6.2, 8.35] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.035, 1.65, 0.035],
                [side * (half_w + 0.012), 2.55, z],
            );
            beam(
                p,
                meshes,
                &c.steel,
                0.020,
                Vec3::new(side * (half_w + 0.055), 2.15, z + 0.16),
                Vec3::new(side * (half_w + 0.055), 2.70, z + 0.16),
            );
            for y in [2.15_f32, 2.70] {
                beam(
                    p,
                    meshes,
                    &c.steel,
                    0.018,
                    Vec3::new(side * (half_w + 0.055), y, z + 0.16),
                    Vec3::new(side * (half_w + 0.01), y, z + 0.16),
                );
            }
        }
        // Cab doors near both ends, with windows and steps.
        for end in [-1.0_f32, 1.0] {
            let dz = end * 7.55;
            side_door(
                p,
                meshes,
                c,
                side,
                half_w,
                dz,
                1.22,
                3.46,
                &c.body,
                Some(3.06),
            );
            // Railings beside the cab door.
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.055),
                1.55,
                3.35,
                dz - 0.58,
                0.045,
            );
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.055),
                1.55,
                3.35,
                dz + 0.58,
                0.045,
            );
            // Grab rail on the cab front corner.
            handrail(
                p,
                meshes,
                c,
                side * (half_w - 0.10),
                2.55,
                3.42,
                end * (body_end + 0.08),
                0.05,
            );
            // Side cab glazing, two panes with a central divider.
            let zc = end * 9.02;
            cub(
                p,
                meshes,
                &c.dark,
                [0.042, 0.78, 1.30],
                [side * (half_w + 0.014), 3.16, zc],
            );
            for pane in [-0.31_f32, 0.31] {
                cub(
                    p,
                    meshes,
                    &c.glass,
                    [0.052, 0.66, 0.56],
                    [side * (half_w + 0.024), 3.16, zc + pane],
                );
            }
            cub(
                p,
                meshes,
                &c.dark,
                [0.060, 0.68, 0.055],
                [side * (half_w + 0.030), 3.16, zc],
            );
            // Wipers below the side windows.
            beam(
                p,
                meshes,
                &c.dark,
                0.014,
                Vec3::new(side * (half_w + 0.045), 2.79, zc - 0.15),
                Vec3::new(side * (half_w + 0.045), 2.70, zc + 0.12),
            );
        }
    }

    // Double cabs: short hood, warning panel, windscreens, lights and rails.
    for end in [-1.0_f32, 1.0] {
        let zface = end * body_end;
        // Yellow short hood and nose (the warning panel wraps the front).
        cub(
            p,
            meshes,
            &c.accent,
            [2.42, 1.16, 0.44],
            [0.0, 1.91, end * (half - 0.23)],
        );
        cub(
            p,
            meshes,
            &c.accent,
            [2.34, 1.24, 0.07],
            [0.0, 2.04, end * (half - 0.005)],
        );
        // Dark top of the short hood and non-slip walkway.
        cub(
            p,
            meshes,
            &c.dark,
            [2.28, 0.055, 0.44],
            [0.0, 2.51, end * (half - 0.23)],
        );
        for sx in [-0.78_f32, 0.78] {
            cub(
                p,
                meshes,
                &c.steel,
                [0.42, 0.025, 0.36],
                [sx, 2.546, end * (half - 0.23)],
            );
        }
        // Upper orange cab front and black windscreen surround.
        cub(
            p,
            meshes,
            &c.dark,
            [2.18, 0.82, 0.075],
            [0.0, 3.12, zface + end * 0.005],
        );
        for sx in [-0.54_f32, 0.54] {
            cub(
                p,
                meshes,
                &c.glass,
                [0.92, 0.65, 0.055],
                [sx, 3.12, zface + end * 0.045],
            );
        }
        cub(
            p,
            meshes,
            &c.body,
            [0.12, 0.78, 0.10],
            [0.0, 3.12, zface + end * 0.02],
        );
        // Sun visor above the windscreen.
        cub(
            p,
            meshes,
            &c.dark,
            [2.28, 0.055, 0.24],
            [0.0, 3.60, zface + end * 0.10],
        );
        // Wipers on the windscreen.
        for sx in [-0.54_f32, 0.54] {
            beam(
                p,
                meshes,
                &c.dark,
                0.016,
                Vec3::new(sx - 0.26, 2.83, zface + end * 0.085),
                Vec3::new(sx + 0.15, 2.70, zface + end * 0.075),
            );
        }
        // Front handrails, two tall rails and brackets each side.
        for sx in [-1.15_f32, -0.96, 0.96, 1.15] {
            beam(
                p,
                meshes,
                &c.steel,
                0.022,
                Vec3::new(sx, 1.47, end * (half - 0.02)),
                Vec3::new(sx, 3.44, end * (half - 0.02)),
            );
            for y in [1.47_f32, 2.45, 3.44] {
                beam(
                    p,
                    meshes,
                    &c.steel,
                    0.019,
                    Vec3::new(sx, y, end * (half - 0.02)),
                    Vec3::new(sx, y, end * (half - 0.11)),
                );
            }
        }
        // Upper headlight cluster on the cab front corners.
        for sx in [-0.95_f32, 0.95] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.34, 0.24, 0.12],
                [sx, 3.39, zface + end * 0.08],
            );
            for dy in [-0.055_f32, 0.055] {
                cub(
                    p,
                    meshes,
                    &c.lamp,
                    [0.15, 0.075, 0.04],
                    [sx, 3.39 + dy, zface + end * 0.145],
                );
            }
        }
        // Top centre marker light.
        cub(
            p,
            meshes,
            &c.dark,
            [0.26, 0.17, 0.12],
            [0.0, 3.40, zface + end * 0.075],
        );
        cub(
            p,
            meshes,
            &c.lamp,
            [0.16, 0.095, 0.04],
            [0.0, 3.40, zface + end * 0.14],
        );
        // Lower marker and tail lights in the yellow nose.
        for sx in [-0.92_f32, 0.92] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.30, 0.21, 0.10],
                [sx, 2.21, end * (half + 0.045)],
            );
            cub(
                p,
                meshes,
                &c.lamp,
                [0.15, 0.105, 0.04],
                [sx - 0.055, 2.21, end * (half + 0.10)],
            );
            cub(
                p,
                meshes,
                &c.tail,
                [0.085, 0.105, 0.04],
                [sx + 0.075, 2.21, end * (half + 0.10)],
            );
        }
        // Headcode / number plate on the nose.
        cub(
            p,
            meshes,
            &c.white,
            [0.62, 0.15, 0.035],
            [0.0, 2.40, end * (half + 0.045)],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [0.68, 0.20, 0.03],
            [0.0, 2.40, end * (half + 0.030)],
        );
        // Buffer beam, buffers, coupling, air hoses and snowplough.
        buffer_beam(p, meshes, c, l, end, true, true, true, true);
        // Cab roof horns and antenna base.
        for sx in [-0.36_f32, 0.36] {
            cyl(
                p,
                meshes,
                &c.steel,
                0.055,
                0.60,
                [sx, 3.98, end * (half - 1.45)],
                Quat::from_rotation_x(end * 0.22),
            );
            cub(
                p,
                meshes,
                &c.dark,
                [0.16, 0.10, 0.28],
                [sx, 3.88, end * (half - 1.45)],
            );
        }
    }

    // Roof: exhaust silencer and twin ports, cooling fans, hatches and vents.
    roof_unit(
        p,
        meshes,
        &c.underframe,
        0.0,
        3.88,
        -3.35,
        [0.72, 0.22, 1.15],
    );
    for sx in [-0.19_f32, 0.19] {
        cyl(
            p,
            meshes,
            &c.dark,
            0.135,
            0.20,
            [sx, 4.02, -3.35],
            Quat::IDENTITY,
        );
        ring(
            p,
            meshes,
            &c.dark,
            0.10,
            0.18,
            Vec3::new(sx, 4.10, -3.35),
            Quat::IDENTITY,
        );
    }
    roof_fan(p, meshes, c, 0.0, 3.84, 1.10, 0.52);
    roof_fan(p, meshes, c, 0.0, 3.84, 2.55, 0.52);
    roof_fan(p, meshes, c, 0.0, 3.84, -1.35, 0.44);
    // Roof hatches, grilles and lifting points.
    for z in [-5.6_f32, 4.15, 6.65] {
        cub(
            p,
            meshes,
            &c.steel,
            [1.28, 0.055, 1.20],
            [0.0, 3.85, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.36, 0.045, 0.06],
            [0.0, 3.87, z + 0.60],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.36, 0.045, 0.06],
            [0.0, 3.87, z - 0.60],
        );
    }
    for sx in [-0.72_f32, 0.72] {
        for z in [-6.8_f32, -4.4, 0.0, 3.4, 5.8] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.10, 0.07, 0.18],
                [sx, 3.88, z],
            );
        }
    }
    // Cab roof antenna and small vent on each end.
    for end in [-1.0_f32, 1.0] {
        cyl(
            p,
            meshes,
            &c.steel,
            0.015,
            0.72,
            [0.45, 4.28, end * (half - 1.1)],
            Quat::IDENTITY,
        );
        cub(
            p,
            meshes,
            &c.dark,
            [0.40, 0.08, 0.55],
            [-0.35, 3.88, end * (half - 1.2)],
        );
    }
}

/// Class 43 HST power car, BR InterCity livery.
/// Raked aerodynamic nose, yellow warning front, dark graphite body, light
/// grey window band, red stripe, no side buffers at the nose end, rear
/// gangway and buffers, roof fans and twin exhausts.
pub(super) fn build_power_car(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.37;
    let wheel_r = 0.50;
    let bogie_z = half - 2.55;

    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-1.22, 1.22],
        wheel_r,
        true,
        true,
        car_index,
        1,
        dir,
    );
    bogie(
        p,
        meshes,
        c,
        -bogie_z,
        &[-1.22, 1.22],
        wheel_r,
        true,
        true,
        car_index,
        0,
        dir,
    );
    // Underframe and equipment between the bogies.
    cub(
        p,
        meshes,
        &c.underframe,
        [2.56, 0.36, l - 1.3],
        [0.0, 1.14, -0.4],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [1.66, 0.78, 4.4],
        [0.0, 0.80, -0.8],
    );
    for z in [-2.4_f32, -0.8, 0.8, 2.0] {
        cub(
            p,
            meshes,
            &c.dark,
            [1.72, 0.07, 0.10],
            [0.0, 0.82, z],
        );
    }
    for side in [-1.0_f32, 1.0] {
        cyl(
            p,
            meshes,
            &c.steel,
            0.25,
            1.7,
            [side * 0.94, 0.74, 2.9],
            front_rot(),
        );
        cub(
            p,
            meshes,
            &c.underframe,
            [0.62, 0.70, 1.35],
            [side * 0.98, 0.80, -4.9],
        );
        cub(
            p,
            meshes,
            &c.underframe,
            [0.56, 0.62, 1.25],
            [side * 1.00, 0.82, 4.75],
        );
        // Equipment trunking along the underside.
        beam(
            p,
            meshes,
            &c.dark,
            0.045,
            Vec3::new(side * 1.17, 0.98, -6.0),
            Vec3::new(side * 1.17, 0.98, 5.6),
        );
    }

    // Main bodyside and the long raked nose.
    let body_rear = -(half - 0.10);
    let nose_start = 5.35;
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (body_rear, half_w, 1.10, 3.60, 0.52, 0.20),
            (nose_start, half_w, 1.10, 3.60, 0.52, 0.20),
        ],
    );
    // Yellow front from the cab side forward to the streamlined tip.
    body_loft(
        p,
        meshes,
        &c.accent,
        &[
            (nose_start, half_w + 0.006, 1.10, 3.60, 0.52, 0.20),
            (5.95, 1.362, 1.10, 3.54, 0.49, 0.19),
            (6.55, 1.335, 1.10, 3.35, 0.45, 0.17),
            (7.15, 1.285, 1.11, 3.02, 0.39, 0.14),
            (7.75, 1.215, 1.13, 2.58, 0.32, 0.10),
            (8.25, 1.125, 1.16, 2.10, 0.24, 0.06),
            (8.60, 1.015, 1.21, 1.80, 0.17, 0.03),
            (half - 0.02, 0.90, 1.27, 1.64, 0.10, 0.0),
        ],
    );
    // Dark roof over the engine room and the cab.
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (body_rear, half_w, 3.43, 3.60, 0.50, 0.20),
            (5.55, half_w, 3.43, 3.60, 0.50, 0.20),
            (6.25, 1.33, 3.43, 3.51, 0.48, 0.18),
        ],
    );
    // Light grey InterCity window band and red stripe below it.
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.band,
            [0.03, 0.32, 12.7],
            [side * (half_w + 0.012), 2.62, -1.95],
        );
        cub(
            p,
            meshes,
            &c.stripe,
            [0.034, 0.115, 13.4],
            [side * (half_w + 0.014), 2.36, -1.5],
        );
        cub(
            p,
            meshes,
            &c.white,
            [0.032, 0.045, 12.8],
            [side * (half_w + 0.012), 2.84, -1.95],
        );
        // Thin body seams and lower valance line.
        cub(
            p,
            meshes,
            &c.dark,
            [0.032, 0.055, 12.9],
            [side * (half_w + 0.014), 1.48, -1.9],
        );
    }
    // Rear body band wraps around the coach end.

    // Engine room grilles, doors and handrails on both sides.
    for side in [-1.0_f32, 1.0] {
        for z in [-6.4_f32, -4.75, -3.1, -1.45, 0.20] {
            side_grille(p, meshes, c, side, half_w, 2.78, z, 1.36, 1.02, 8);
            cub(
                p,
                meshes,
                &c.dark,
                [0.040, 1.10, 0.045],
                [side * (half_w + 0.020), 2.78, z - 0.72],
            );
        }
        // Louvres beside the cab.
        side_grille(p, meshes, c, side, half_w, 2.86, 1.75, 1.15, 0.82, 6);
        // Rear gangway door with a drop light.
        cub(
            p,
            meshes,
            &c.dark,
            [0.045, 1.92, 0.86],
            [side * (half_w + 0.015), 2.40, -7.90],
        );
        cub(
            p,
            meshes,
            &c.glass,
            [0.055, 0.55, 0.46],
            [side * (half_w + 0.025), 2.94, -7.90],
        );
        for z in [-7.35_f32, 4.1, 4.75] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.040, 1.75, 0.040],
                [side * (half_w + 0.020), 2.45, z],
            );
            beam(
                p,
                meshes,
                &c.steel,
                0.020,
                Vec3::new(side * (half_w + 0.060), 2.05, z + 0.16),
                Vec3::new(side * (half_w + 0.060), 2.62, z + 0.16),
            );
            for y in [2.05_f32, 2.62] {
                beam(
                    p,
                    meshes,
                    &c.steel,
                    0.018,
                    Vec3::new(side * (half_w + 0.060), y, z + 0.16),
                    Vec3::new(side * (half_w + 0.02), y, z + 0.16),
                );
            }
        }
        // Cab side window, split into two panes.
        let zc = 4.78;
        cub(
            p,
            meshes,
            &c.dark,
            [0.045, 0.80, 1.50],
            [side * (half_w + 0.012), 3.08, zc],
        );
        for pane in [-0.36_f32, 0.36] {
            cub(
                p,
                meshes,
                &c.glass,
                [0.055, 0.68, 0.65],
                [side * (half_w + 0.024), 3.08, zc + pane],
            );
        }
        cub(
            p,
            meshes,
            &c.dark,
            [0.062, 0.70, 0.06],
            [side * (half_w + 0.030), 3.08, zc],
        );
        // Cab door behind the cab window, with its own window and step.
        side_door(
            p,
            meshes,
            c,
            side,
            half_w,
            zc - 1.45,
            1.28,
            3.52,
            &c.body,
            Some(3.08),
        );
        handrail(
            p,
            meshes,
            c,
            side * (half_w + 0.06),
            1.58,
            3.34,
            zc - 2.05,
            0.045,
        );
        handrail(
            p,
            meshes,
            c,
            side * (half_w + 0.06),
            1.58,
            3.34,
            zc - 0.85,
            0.045,
        );
    }

    // Raked cab windscreen on the nose.
    let screen_rot = Quat::from_rotation_x(-0.62);
    cub_rot(
        p,
        meshes,
        &c.dark,
        [2.20, 0.78, 0.085],
        [0.0, 3.14, 6.82],
        screen_rot,
    );
    for sx in [-0.52_f32, 0.52] {
        cub_rot(
            p,
            meshes,
            &c.glass,
            [0.96, 0.60, 0.045],
            [sx, 3.16, 6.87],
            screen_rot,
        );
    }
    cub_rot(
        p,
        meshes,
        &c.accent,
        [0.11, 0.72, 0.10],
        [0.0, 3.17, 6.90],
        screen_rot,
    );
    // Wipers resting on the lower screen.
    for sx in [-0.55_f32, 0.55] {
        beam(
            p,
            meshes,
            &c.dark,
            0.017,
            Vec3::new(sx - 0.25, 2.79, 7.27),
            Vec3::new(sx + 0.14, 2.96, 6.99),
        );
    }
    // Nose front fairing, lamp panel, marker lamps and tail lamps.
    cub(
        p,
        meshes,
        &c.dark,
        [1.62, 0.36, 0.10],
        [0.0, 1.55, half - 0.02],
    );
    for sx in [-0.57_f32, 0.57] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.35, 0.26, 0.09],
            [sx, 1.55, half + 0.028],
        );
        cyl(
            p,
            meshes,
            &c.steel,
            0.105,
            0.06,
            [sx - 0.07, 1.55, half + 0.08],
            front_rot(),
        );
        cyl(
            p,
            meshes,
            &c.lamp,
            0.085,
            0.045,
            [sx - 0.07, 1.55, half + 0.10],
            front_rot(),
        );
        cub(
            p,
            meshes,
            &c.tail,
            [0.085, 0.085, 0.035],
            [sx + 0.09, 1.55, half + 0.09],
        );
    }
    // Nose lower valance and air dam, with a central coupler cover and hoses.
    cub(
        p,
        meshes,
        &c.dark,
        [2.05, 0.20, 0.46],
        [0.0, 1.13, half - 0.38],
    );
    cub(
        p,
        meshes,
        &c.dark,
        [1.35, 0.34, 0.16],
        [0.0, 0.92, half - 0.12],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [0.48, 0.20, 0.32],
        [0.0, 1.28, half + 0.00],
    );
    beam(
        p,
        meshes,
        &c.steel,
        0.04,
        Vec3::new(0.0, 1.18, half - 0.05),
        Vec3::new(0.0, 0.92, half + 0.08),
    );
    for sx in [-0.28_f32, 0.28] {
        beam_chain(
            p,
            meshes,
            &c.rubber,
            0.032,
            &[
                Vec3::new(sx, 1.10, half - 0.16),
                Vec3::new(sx * 1.1, 0.92, half + 0.02),
                Vec3::new(sx * 1.2, 0.66, half + 0.06),
            ],
        );
        ring(
            p,
            meshes,
            if sx < 0.0 { &c.tail } else { &c.accent },
            0.030,
            0.052,
            Vec3::new(sx * 1.1, 0.92, half + 0.02),
            Quat::from_rotation_x(0.9),
        );
    }

    // Rear end: gangway to the Mk3 coach plus buffers, coupling and hoses.
    gangway(p, meshes, c, l, -1.0);
    buffer_beam(p, meshes, c, l, -1.0, true, true, true, false);

    // Roof equipment: two big cooling fans, twin exhaust ports and hatches.
    roof_fan(p, meshes, c, 0.0, 3.82, -4.55, 0.55);
    roof_fan(p, meshes, c, 0.0, 3.82, -2.70, 0.55);
    roof_fan(p, meshes, c, 0.0, 3.82, 0.35, 0.45);
    for sx in [-0.36_f32, 0.36] {
        cub(
            p,
            meshes,
            &c.underframe,
            [0.48, 0.16, 0.72],
            [sx, 3.87, -5.85],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [0.36, 0.10, 0.58],
            [sx, 3.97, -5.85],
        );
    }
    for z in [-7.3_f32, -1.55, 1.2, 2.5] {
        cub(
            p,
            meshes,
            &c.steel,
            [1.25, 0.05, 0.86],
            [0.0, 3.82, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.32, 0.04, 0.055],
            [0.0, 3.84, z + 0.43],
        );
    }
    for end in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.24, 0.07, 0.65],
            [end * 0.42, 3.84, 4.2],
        );
        // Small roof horn near the cab.
        if end > 0.0 {
            for sx in [-0.22_f32, 0.22] {
                cyl(
                    p,
                    meshes,
                    &c.steel,
                    0.045,
                    0.42,
                    [sx, 3.95, 4.05],
                    front_rot(),
                );
            }
        }
    }
}

/// Preserved BR Class 08 shunter (08 627): compact 0-6-0 diesel with a
/// single three-axle bogie, BR green body and yellow warning panels.
pub(super) fn build_shunter(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.20;
    let wheel_r = 0.46;
    bogie(
        p,
        meshes,
        c,
        0.0,
        &[-1.75, 0.0, 1.75],
        wheel_r,
        false,
        false,
        car_index,
        0,
        dir,
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [2.20, 0.34, l - 0.7],
        [0.0, 1.10, 0.0],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [1.55, 0.62, 2.6],
        [0.0, 0.80, 0.0],
    );
    // Low bonnet and taller cab.
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-half + 0.35, half_w - 0.12, 1.10, 2.78, 0.26, 0.12),
            (half - 0.35, half_w - 0.08, 1.10, 2.78, 0.26, 0.12),
        ],
    );
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (half - 2.75, half_w, 1.95, 3.22, 0.32, 0.14),
            (half - 0.45, half_w, 1.95, 3.22, 0.32, 0.14),
        ],
    );
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (-half + 0.30, half_w - 0.10, 2.68, 2.78, 0.25, 0.12),
            (half - 0.40, half_w - 0.06, 2.68, 2.78, 0.25, 0.12),
        ],
    );
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (half - 2.80, half_w + 0.008, 3.12, 3.22, 0.31, 0.14),
            (half - 0.40, half_w + 0.008, 3.12, 3.22, 0.31, 0.14),
        ],
    );
    for end in [-1.0_f32, 1.0] {
        // Yellow warning panel on each end.
        cub(
            p,
            meshes,
            &c.band,
            [2.28, 0.88, 0.065],
            [0.0, 2.10, end * (half - 0.06)],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.86, 0.68, 0.055],
            [0.0, 2.94, end * (half - 0.05)],
        );
        for sx in [-0.46_f32, 0.46] {
            cub(
                p,
                meshes,
                &c.glass,
                [0.78, 0.55, 0.045],
                [sx, 2.94, end * (half - 0.015)],
            );
            // Marker lamps in the warning panel.
            cub(
                p,
                meshes,
                &c.dark,
                [0.24, 0.18, 0.09],
                [sx * 1.55, 2.22, end * (half + 0.005)],
            );
            cub(
                p,
                meshes,
                &c.lamp,
                [0.13, 0.10, 0.035],
                [sx * 1.55 - 0.04, 2.22, end * (half + 0.06)],
            );
            cub(
                p,
                meshes,
                &c.tail,
                [0.065, 0.10, 0.035],
                [sx * 1.55 + 0.07, 2.22, end * (half + 0.06)],
            );
        }
        for sx in [-0.92_f32, 0.92] {
            handrail(
                p,
                meshes,
                c,
                sx,
                1.42,
                3.28,
                end * (half - 0.01),
                0.05,
            );
        }
        buffer_beam(p, meshes, c, l, end, true, true, true, false);
        for sx in [-0.55_f32, 0.55] {
            for dx in [0.0_f32] {
                side_grille(
                    p,
                    meshes,
                    c,
                    sx.signum(),
                    half_w - 0.09,
                    2.30,
                    sx * 0.2 + dx,
                    0.95,
                    0.65,
                    5,
                );
            }
        }
    }
    for side in [-1.0_f32, 1.0] {
        side_door(
            p,
            meshes,
            c,
            side,
            half_w,
            half - 1.45,
            1.22,
            3.10,
            &c.body,
            Some(2.86),
        );
        for z in [-half + 1.4, half - 2.5] {
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.055),
                1.55,
                3.02,
                z,
                0.045,
            );
        }
        // Bonnet side louvres.
        for z in [-2.8_f32, -1.7, -0.6, 0.5] {
            side_grille(p, meshes, c, side, half_w - 0.10, 2.08, z, 0.75, 0.55, 5);
        }
        cub(
            p,
            meshes,
            &c.accent,
            [0.026, 0.12, l - 1.1],
            [side * (half_w - 0.08), 1.62, 0.0],
        );
    }
    cyl(
        p,
        meshes,
        &c.dark,
        0.13,
        0.36,
        [0.0, 2.95, -half + 1.5],
        Quat::IDENTITY,
    );
    roof_fan(p, meshes, c, 0.0, 2.82, -half + 2.0, 0.36);
}
