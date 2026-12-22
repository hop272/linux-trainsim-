//! Detailed builders for the Avanti West Coast Class 390 Pendolino, the
//! InterCity Mk3 coach, the Northern Class 158 and the HOA coal hopper.

use super::mesh::VehicleColors;
use super::parts::*;
use super::*;

/// Avanti West Coast Class 390 Pendolino driving car and trailer.
/// `label` is used to put the Brecknell Willis pantograph on Coach C, the
/// pantograph vehicle of the real 9-car set. Driving cars get a streamlined
/// nose and a cab; trailers get gangways at both ends.
pub(super) fn build_pendolino(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    label: &str,
    kind: VehicleKind,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.365;
    let wheel_r = 0.46;
    let bogie_z = half - 3.25;
    let driving = kind == VehicleKind::Loco;
    let body_rear = -(half - 0.30);
    let body_front = if driving { 8.30 } else { half - 0.30 };

    // Two axles per bogie, disc brakes; driving cars carry traction motors.
    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-1.35, 1.35],
        wheel_r,
        driving,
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
        &[-1.35, 1.35],
        wheel_r,
        driving,
        true,
        car_index,
        0,
        dir,
    );
    // Underframe and equipment boxes between the bogies.
    cub(
        p,
        meshes,
        &c.underframe,
        [2.50, 0.34, l - 1.0],
        [0.0, 1.02, 0.0],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [1.90, 0.62, 4.8],
        [0.0, 0.78, 0.0],
    );
    for z in [-4.9_f32, 4.5] {
        cub(
            p,
            meshes,
            &c.underframe,
            [1.80, 0.56, 1.5],
            [0.0, 0.80, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.86, 0.06, 0.10],
            [0.0, 1.04, z + 0.5],
        );
    }
    for side in [-1.0_f32, 1.0] {
        cyl(
            p,
            meshes,
            &c.steel,
            0.24,
            1.9,
            [side * 0.93, 0.72, -2.9],
            front_rot(),
        );
    }

    // Smooth silver-white body, with the raked nose on driving cars.
    if driving {
        body_loft(
            p,
            meshes,
            &c.body,
            &[
                (body_rear, half_w, 1.04, 3.28, 0.56, 0.24),
                (body_front, half_w, 1.04, 3.28, 0.56, 0.24),
            ],
        );
    } else {
        body_loft(
            p,
            meshes,
            &c.body,
            &[
                (body_rear, half_w, 1.04, 3.28, 0.56, 0.24),
                (body_front, half_w, 1.04, 3.28, 0.56, 0.24),
            ],
        );
    }
    // Black roof and upper cant rail.
    roof_cap(
        p,
        meshes,
        &c.accent,
        &[
            (body_rear - 0.01, half_w, 3.02, 3.28, 0.55, 0.24),
            (body_front + 0.01, half_w, 3.02, 3.28, 0.55, 0.24),
        ],
    );
    if driving {
        // Streamlined nose; the black window band wraps forward over the
        // upper nose and the windscreen sits into it.
        body_loft(
            p,
            meshes,
            &c.body,
            &[
                (body_front, half_w + 0.006, 1.04, 3.28, 0.56, 0.24),
                (9.05, 1.352, 1.05, 3.14, 0.50, 0.21),
                (9.75, 1.302, 1.08, 2.86, 0.42, 0.17),
                (10.45, 1.202, 1.12, 2.42, 0.33, 0.12),
                (11.10, 1.022, 1.17, 1.95, 0.25, 0.08),
                (11.65, 0.802, 1.23, 1.60, 0.16, 0.04),
                (half - 0.02, 0.50, 1.29, 1.42, 0.08, 0.0),
            ],
        );
        body_loft(
            p,
            meshes,
            &c.accent,
            &[
                (body_front - 0.01, half_w + 0.014, 2.86, 3.29, 0.55, 0.245),
                (9.05, 1.360, 2.72, 3.15, 0.49, 0.215),
                (9.75, 1.310, 2.46, 2.87, 0.41, 0.175),
                (10.45, 1.210, 2.10, 2.43, 0.32, 0.125),
                (11.10, 1.030, 1.72, 1.96, 0.24, 0.085),
            ],
        );
    }

    // Continuous black window band on the bodysides.
    let band_z0 = body_rear + 0.15;
    let band_z1 = if driving { body_front - 0.15 } else { body_front - 0.15 };
    let band_len = band_z1 - band_z0;
    let band_zc = (band_z0 + band_z1) * 0.5;
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.accent,
            [0.035, 0.54, band_len],
            [side * (half_w + 0.018), 2.96, band_zc],
        );
        // Lower red stripe and thin orange cant line.
        cub(
            p,
            meshes,
            &c.stripe,
            [0.032, 0.115, band_len + 0.1],
            [side * (half_w + 0.016), 1.44, band_zc],
        );
        cub(
            p,
            meshes,
            &c.band,
            [0.030, 0.040, band_len],
            [side * (half_w + 0.014), 1.55, band_zc],
        );
        // Shallow passenger windows sitting just proud of the black band.
        let win_end = if driving { 5.0 } else { 6.1 };
        for i in 0..8 {
            let t = i as f32 / 7.0;
            let z = -win_end + t * (win_end * 2.0);
            cub(
                p,
                meshes,
                &c.dark,
                [0.045, 0.48, 1.30],
                [side * (half_w + 0.040), 2.95, z],
            );
            cub(
                p,
                meshes,
                &c.glass,
                [0.052, 0.39, 1.15],
                [side * (half_w + 0.047), 2.95, z],
            );
        }
        // Doors: one near the inner end, one behind the cab on driving cars.
        let door_z = if driving { vec![-7.95, 6.75] } else { vec![-7.95, 7.95] };
        for z in door_z {
            side_door(
                p,
                meshes,
                c,
                side,
                half_w,
                z,
                1.12,
                3.10,
                &c.stripe,
                Some(2.82),
            );
            // Thin silver door frame and orange lower flash.
            cub(
                p,
                meshes,
                &c.band,
                [0.040, 0.06, 0.88],
                [side * (half_w + 0.040), 2.30, z],
            );
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.06),
                1.60,
                2.72,
                z - 0.49,
                0.045,
            );
        }
        // Flush lower body skirts between the bogie bays.
        cub(
            p,
            meshes,
            &c.body,
            [0.055, 0.58, 11.9],
            [side * (half_w - 0.015), 0.80, 0.0],
        );
        cub(
            p,
            meshes,
            &c.accent,
            [0.060, 0.055, 11.9],
            [side * (half_w - 0.015), 0.53, 0.0],
        );
        cub(
            p,
            meshes,
            &c.stripe,
            [0.060, 0.08, 11.9],
            [side * (half_w - 0.012), 0.63, 0.0],
        );
        // Small skirt fairings ahead of and behind each bogie.
        for end in [-1.0_f32, 1.0] {
            let zc = end * (bogie_z + 2.0);
            cub(
                p,
                meshes,
                &c.body,
                [0.055, 0.48, 1.3],
                [side * (half_w - 0.015), 0.85, zc],
            );
            cub(
                p,
                meshes,
                &c.accent,
                [0.060, 0.05, 1.3],
                [side * (half_w - 0.015), 0.62, zc],
            );
        }
    }

    if driving {
        // Cab side window in the black band, and the windscreen panes.
        for side in [-1.0_f32, 1.0] {
            cub(
                p,
                meshes,
                &c.glass,
                [0.055, 0.42, 1.22],
                [side * (half_w + 0.028), 2.95, 8.72],
            );
            cub(
                p,
                meshes,
                &c.accent,
                [0.060, 0.48, 0.06],
                [side * (half_w + 0.032), 2.95, 8.72],
            );
            // Orange and red swoosh that sweeps down the leading cab side.
            cub(
                p,
                meshes,
                &c.band,
                [0.038, 0.18, 1.65],
                [side * (half_w + 0.022), 1.82, 8.95],
            );
            cub_rot(
                p,
                meshes,
                &c.band,
                [0.038, 0.18, 1.45],
                [side * 1.285, 1.66, 10.20],
                Quat::from_rotation_y(side * -0.20),
            );
            cub(
                p,
                meshes,
                &c.stripe,
                [0.040, 0.11, 1.85],
                [side * (half_w + 0.020), 1.33, 8.85],
            );
            // Front corner handrail.
            handrail(
                p,
                meshes,
                c,
                side * (half_w - 0.10),
                2.10,
                3.06,
                body_front + 0.08,
                0.05,
            );
        }
        let screen_rot = Quat::from_rotation_x(-0.38);
        // Black surround and two curved glass panes.
        cub_rot(
            p,
            meshes,
            &c.dark,
            [2.18, 0.60, 0.07],
            [0.0, 3.00, 9.34],
            screen_rot,
        );
        for sx in [-0.53_f32, 0.53] {
            cub_rot(
                p,
                meshes,
                &c.glass,
                [0.97, 0.48, 0.055],
                [sx, 3.00, 9.37],
                screen_rot,
            );
        }
        cub_rot(
            p,
            meshes,
            &c.body,
            [0.10, 0.58, 0.10],
            [0.0, 3.00, 9.39],
            screen_rot,
        );
        // Wipers on the screen.
        for sx in [-0.55_f32, 0.55] {
            beam(
                p,
                meshes,
                &c.dark,
                0.016,
                Vec3::new(sx - 0.26, 2.76, 9.52),
                Vec3::new(sx + 0.14, 2.91, 9.33),
            );
        }
        // Lower nose headlight clusters, red tail lamps and centre cover.
        for side in [-1.0_f32, 1.0] {
            let rot = Quat::from_euler(
                bevy::math::EulerRot::YXZ,
                side * 0.26,
                -0.58,
                0.0,
            );
            let centre = Vec3::new(side * 0.72, 1.67, 10.78);
            let normal = rot * Vec3::Z;
            cub_rot(
                p,
                meshes,
                &c.dark,
                [0.44, 0.26, 0.10],
                [centre.x, centre.y, centre.z],
                rot,
            );
            for (k, xoff) in [-0.14_f32, 0.0, 0.14].iter().enumerate() {
                let lamp = centre + normal * 0.065 + rot * Vec3::new(*xoff, 0.0, 0.0);
                cub_rot(
                    p,
                    meshes,
                    if k == 0 { &c.lamp } else { &c.lamp },
                    if k == 2 { [0.075, 0.085, 0.04] } else { [0.10, 0.10, 0.04] },
                    [lamp.x, lamp.y, lamp.z],
                    rot,
                );
            }
            let tail = centre + normal * 0.065 + rot * Vec3::new(0.24, 0.0, 0.0);
            cub_rot(
                p,
                meshes,
                &c.tail,
                [0.075, 0.085, 0.04],
                [tail.x, tail.y, tail.z],
                rot,
            );
        }
        // Nose centre panel for the retracted coupler and lower valance.
        cub(
            p,
            meshes,
            &c.dark,
            [0.95, 0.30, 0.14],
            [0.0, 1.40, half - 0.06],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.50, 0.16, 0.58],
            [0.0, 1.10, half - 0.30],
        );
        cub(
            p,
            meshes,
            &c.accent,
            [0.55, 0.07, 0.08],
            [0.0, 1.38, half + 0.02],
        );
        // Small roof antenna on the cab.
        cyl(
            p,
            meshes,
            &c.steel,
            0.016,
            0.62,
            [0.42, 3.86, 7.20],
            Quat::IDENTITY,
        );
    }

    // Roof equipment: air-conditioning units, vents and the pantograph.
    let roof_y = 3.53;
    for z in [-6.8_f32, -3.4, 2.0, 5.6] {
        cub(
            p,
            meshes,
            &c.roof,
            [1.75, 0.16, 2.15],
            [0.0, roof_y + 0.06, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.86, 0.05, 0.08],
            [0.0, roof_y + 0.08, z + 1.08],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.86, 0.05, 0.08],
            [0.0, roof_y + 0.08, z - 1.08],
        );
        for sx in [-0.58_f32, 0.58] {
            cub(
                p,
                meshes,
                &c.steel,
                [0.34, 0.05, 0.95],
                [sx, roof_y + 0.145, z],
            );
        }
    }
    for z in [-9.0_f32, -0.9, 3.9] {
        cub(
            p,
            meshes,
            &c.roof,
            [1.1, 0.10, 0.7],
            [0.0, roof_y + 0.03, z],
        );
    }
    if label == "Coach C" {
        // Brecknell Willis high-speed pantograph on the PTSRMB car.
        pantograph(p, meshes, c, 0.0, roof_y + 0.02);
    } else if !driving {
        // Roof cable ducts joining the cars.
        beam(
            p,
            meshes,
            &c.rubber,
            0.025,
            Vec3::new(0.42, roof_y + 0.04, -half + 0.8),
            Vec3::new(0.42, roof_y + 0.04, half - 0.8),
        );
    }

    // Gangways and close couplings. A driving car has a gangway only at
    // its inner end; trailers have one at each end. No buffers on a 390.
    if driving {
        gangway(p, meshes, c, l, -1.0);
        cub(
            p,
            meshes,
            &c.dark,
            [0.36, 0.34, 0.42],
            [0.0, 1.06, -(half + 0.10)],
        );
        cub(
            p,
            meshes,
            &c.steel,
            [0.24, 0.26, 0.44],
            [0.0, 1.06, -(half + 0.30)],
        );
    } else {
        for end in [-1.0_f32, 1.0] {
            gangway(p, meshes, c, l, end);
            cub(
                p,
                meshes,
                &c.dark,
                [0.36, 0.34, 0.42],
                [0.0, 1.06, end * (half + 0.10)],
            );
            cub(
                p,
                meshes,
                &c.steel,
                [0.24, 0.26, 0.44],
                [0.0, 1.06, end * (half + 0.30)],
            );
        }
    }
    // Small bodyside steps below the doors.
    for side in [-1.0_f32, 1.0] {
        let door_z = if driving { vec![-7.95, 6.75] } else { vec![-7.95, 7.95] };
        for z in door_z {
            cub(
                p,
                meshes,
                &c.steel,
                [0.10, 0.045, 0.78],
                [side * (half_w + 0.05), 0.72, z],
            );
            cub(
                p,
                meshes,
                &c.dark,
                [0.08, 0.10, 0.68],
                [side * (half_w - 0.03), 0.78, z],
            );
        }
    }
}

/// InterCity Mk3A/B coach: dark graphite body, light grey window band,
/// red stripe, end doors, 2+2 windows per side, roof vents and gangways.
pub(super) fn build_mk3(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.36;
    let wheel_r = 0.45;
    let bogie_z = half - 3.45;
    let body_end = half - 0.30;

    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-1.22, 1.22],
        wheel_r,
        false,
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
        false,
        true,
        car_index,
        0,
        dir,
    );
    // Underframe equipment.
    cub(
        p,
        meshes,
        &c.underframe,
        [2.50, 0.34, l - 1.1],
        [0.0, 1.12, 0.0],
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [1.95, 0.62, 2.5],
        [0.0, 0.82, 0.0],
    );
    for z in [-4.4_f32, 4.2] {
        cub(
            p,
            meshes,
            &c.underframe,
            [1.80, 0.54, 1.65],
            [0.0, 0.84, z],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.86, 0.055, 0.10],
            [0.0, 1.04, z + 0.56],
        );
    }
    for side in [-1.0_f32, 1.0] {
        cyl(
            p,
            meshes,
            &c.steel,
            0.23,
            1.6,
            [side * 0.92, 0.74, -2.7],
            front_rot(),
        );
    }

    // Body, roof and underfloor skirts.
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-body_end, half_w, 1.12, 3.55, 0.50, 0.20),
            (body_end, half_w, 1.12, 3.55, 0.50, 0.20),
        ],
    );
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (-body_end, half_w, 3.36, 3.55, 0.49, 0.20),
            (body_end, half_w, 3.36, 3.55, 0.49, 0.20),
        ],
    );

    for side in [-1.0_f32, 1.0] {
        // Continuous light grey window band and red below it.
        cub(
            p,
            meshes,
            &c.band,
            [0.035, 0.60, l - 2.2],
            [side * (half_w + 0.016), 3.03, 0.0],
        );
        cub(
            p,
            meshes,
            &c.stripe,
            [0.036, 0.115, l - 1.1],
            [side * (half_w + 0.018), 2.62, 0.0],
        );
        cub(
            p,
            meshes,
            &c.white,
            [0.032, 0.045, l - 1.2],
            [side * (half_w + 0.014), 2.74, 0.0],
        );
        // Large Mk3 windows between the doors.
        for i in 0..8 {
            let z = -7.35 + i as f32 * 2.10;
            cub(
                p,
                meshes,
                &c.dark,
                [0.045, 0.70, 1.60],
                [side * (half_w + 0.036), 3.03, z],
            );
            cub(
                p,
                meshes,
                &c.glass,
                [0.052, 0.60, 1.48],
                [side * (half_w + 0.043), 3.03, z],
            );
            // Thin body-colour pillar in each window bay.
            cub(
                p,
                meshes,
                &c.body,
                [0.058, 0.68, 0.08],
                [side * (half_w + 0.047), 3.03, z],
            );
        }
        // End doors with drop lights and steps.
        for end in [-1.0_f32, 1.0] {
            let z = end * (half - 1.85);
            side_door(
                p,
                meshes,
                c,
                side,
                half_w,
                z,
                1.25,
                3.40,
                &c.body,
                Some(3.02),
            );
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.06),
                1.60,
                3.25,
                z - 0.56,
                0.045,
            );
            handrail(
                p,
                meshes,
                c,
                side * (half_w + 0.06),
                1.60,
                3.25,
                z + 0.56,
                0.045,
            );
        }
        // Bottom skirt line.
        cub(
            p,
            meshes,
            &c.dark,
            [0.05, 0.10, l - 1.6],
            [side * (half_w - 0.005), 1.23, 0.0],
        );
    }

    // Coach ends: gangways and buffers, no exposed centre coupling.
    for end in [-1.0_f32, 1.0] {
        buffer_beam(p, meshes, c, l, end, true, false, false, false);
        gangway(p, meshes, c, l, end);
        // Jumper cable box under the gangway.
        cub(
            p,
            meshes,
            &c.dark,
            [0.36, 0.30, 0.24],
            [0.0, 1.05, end * (half + 0.11)],
        );
    }

    // Roof vents and air-conditioning banks.
    for z in [-8.2_f32, -4.9, -1.5, 1.9, 5.1, 8.2] {
        cub(
            p,
            meshes,
            &c.roof,
            [1.20, 0.13, 1.05],
            [0.0, 3.77, z],
        );
        cub(
            p,
            meshes,
            &c.steel,
            [1.28, 0.035, 0.10],
            [0.0, 3.83, z + 0.46],
        );
    }
    for sx in [-0.58_f32, 0.58] {
        for z in [-6.7_f32, -3.2, 0.2, 3.6, 6.9] {
            cub(
                p,
                meshes,
                &c.dark,
                [0.30, 0.045, 0.72],
                [sx, 3.765, z],
            );
        }
    }
    for z in [-8.7_f32, -6.2, 6.2, 8.7] {
        ring(
            p,
            meshes,
            &c.steel,
            0.045,
            0.090,
            Vec3::new(0.0, 3.76, z),
            Quat::IDENTITY,
        );
    }
}

/// Northern Class 158 two-car Sprinter. Each car has a cab at its outer end
/// and a gangway at the inner end. The second car is turned around by the
/// spawn code so both cabs face outward.
pub(super) fn build_dmu_car(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let half_w = 1.29;
    let wheel_r = 0.43;
    let bogie_z = half - 3.55;
    let body_end = half - 0.28;

    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-1.22, 1.22],
        wheel_r,
        false,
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
        false,
        true,
        car_index,
        0,
        dir,
    );
    cub(
        p,
        meshes,
        &c.underframe,
        [2.36, 0.34, l - 1.0],
        [0.0, 1.06, 0.0],
    );
    cub(p, meshes, &c.underframe, [1.8, 0.66, 4.2], [0.0, 0.78, -2.3]);
    cub(p, meshes, &c.underframe, [1.6, 0.58, 1.8], [0.0, 0.82, 3.5]);

    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-body_end, half_w, 1.08, 3.52, 0.48, 0.18),
            (5.2, half_w, 1.08, 3.52, 0.48, 0.18),
            (6.4, 1.28, 1.08, 3.42, 0.44, 0.16),
            (8.2, 1.25, 1.10, 3.10, 0.38, 0.12),
            (half - 0.12, 1.20, 1.12, 2.84, 0.32, 0.10),
        ],
    );
    roof_cap(
        p,
        meshes,
        &c.roof,
        &[
            (-body_end, half_w, 3.34, 3.52, 0.47, 0.18),
            (5.3, half_w, 3.34, 3.52, 0.47, 0.18),
            (6.5, 1.28, 3.34, 3.42, 0.43, 0.16),
        ],
    );
    for side in [-1.0_f32, 1.0] {
        cub(
            p,
            meshes,
            &c.band,
            [0.035, 0.26, l - 2.4],
            [side * (half_w + 0.012), 2.25, -0.1],
        );
        cub(
            p,
            meshes,
            &c.accent,
            [0.032, 0.10, 7.8],
            [side * (half_w + 0.012), 2.52, 0.0],
        );
        for i in 0..5 {
            let z = -5.3 + i as f32 * 1.9;
            cub(
                p,
                meshes,
                &c.glass,
                [0.055, 0.78, 1.45],
                [side * (half_w + 0.026), 3.06, z],
            );
        }
        for z in [-half + 2.1, 1.7, half - 2.0] {
            side_door(
                p,
                meshes,
                c,
                side,
                half_w,
                z,
                1.22,
                3.30,
                &c.body,
                Some(2.98),
            );
        }
        // Cab side window and front end.
        cub(
            p,
            meshes,
            &c.dark,
            [0.055, 0.74, 1.35],
            [side * (half_w + 0.020), 3.02, half - 1.25],
        );
        cub(
            p,
            meshes,
            &c.glass,
            [0.065, 0.62, 1.16],
            [side * (half_w + 0.031), 3.02, half - 1.25],
        );
        handrail(
            p,
            meshes,
            c,
            side * (half_w + 0.05),
            1.65,
            3.12,
            half - 0.55,
            0.04,
        );
    }
    // Cab front: two-pane windscreen, yellow warning panel and lamps.
    cub(
        p,
        meshes,
        &c.dark,
        [2.12, 0.80, 0.08],
        [0.0, 3.16, half - 0.19],
    );
    for sx in [-0.53_f32, 0.53] {
        cub(
            p,
            meshes,
            &c.glass,
            [0.93, 0.64, 0.055],
            [sx, 3.16, half - 0.14],
        );
    }
    cub(
        p,
        meshes,
        &c.accent,
        [0.11, 0.74, 0.10],
        [0.0, 3.16, half - 0.15],
    );
    cub(
        p,
        meshes,
        &c.band,
        [1.78, 0.85, 0.065],
        [0.0, 2.10, half - 0.14],
    );
    for sx in [-0.88_f32, 0.88] {
        cub(
            p,
            meshes,
            &c.dark,
            [0.27, 0.22, 0.10],
            [sx, 2.37, half - 0.11],
        );
        cub(
            p,
            meshes,
            &c.lamp,
            [0.18, 0.14, 0.05],
            [sx, 2.37, half - 0.04],
        );
        cub(
            p,
            meshes,
            &c.tail,
            [0.09, 0.10, 0.05],
            [sx * 0.72, 2.04, half - 0.05],
        );
    }
    cub(
        p,
        meshes,
        &c.dark,
        [1.2, 0.28, 0.12],
        [0.0, 1.20, half - 0.13],
    );
    buffer_beam(p, meshes, c, l, 1.0, true, true, true, false);
    // Inner end gangway and buffers.
    gangway(p, meshes, c, l, -1.0);
    buffer_beam(p, meshes, c, l, -1.0, true, false, false, false);
    // Roof air-conditioning, exhaust and vents.
    cub(p, meshes, &c.roof, [1.35, 0.18, 2.6], [0.0, 3.72, -1.8]);
    cub(p, meshes, &c.steel, [1.42, 0.04, 0.10], [0.0, 3.80, -0.55]);
    cyl(
        p,
        meshes,
        &c.dark,
        0.16,
        0.32,
        [0.46, 3.68, 2.6],
        Quat::IDENTITY,
    );
    ring(
        p,
        meshes,
        &c.steel,
        0.14,
        0.20,
        Vec3::new(0.46, 3.84, 2.6),
        Quat::IDENTITY,
    );
    for z in [-7.8_f32, -5.0, 4.3, 7.0] {
        cub(p, meshes, &c.roof, [1.0, 0.10, 0.8], [0.0, 3.66, z]);
    }
}

/// HOA aggregate hopper: braked bogies, ribbed tub, top rail, coal load and
/// buffers at both ends. Used behind the Class 66.
pub(super) fn build_wagon(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    c: &VehicleColors,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let half = l * 0.5;
    let wheel_r = 0.42;
    let bogie_z = half - 2.15;
    bogie(
        p,
        meshes,
        c,
        bogie_z,
        &[-0.84, 0.84],
        wheel_r,
        false,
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
        &[-0.84, 0.84],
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
        [2.50, 0.28, l - 0.9],
        [0.0, 1.12, 0.0],
    );
    // Ribbed hopper body with sloped lower discharge doors.
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-half + 0.45, 1.32, 1.42, 2.86, 0.12, 0.02),
            (half - 0.45, 1.32, 1.42, 2.86, 0.12, 0.02),
        ],
    );
    body_loft(
        p,
        meshes,
        &c.body,
        &[
            (-half + 0.65, 1.18, 1.15, 1.45, 0.05, 0.0),
            (half - 0.65, 1.18, 1.15, 1.45, 0.05, 0.0),
        ],
    );
    for side in [-1.0_f32, 1.0] {
        for i in 0..8 {
            let z = -half + 0.85 + i as f32 * (l - 1.7) / 7.0;
            cub(
                p,
                meshes,
                &c.body,
                [0.12, 1.40, 0.16],
                [side * 1.34, 2.14, z],
            );
        }
        cub(
            p,
            meshes,
            &c.stripe,
            [0.08, 0.18, l - 0.9],
            [side * 1.39, 1.78, 0.0],
        );
        cub(
            p,
            meshes,
            &c.band,
            [0.06, 0.11, l - 0.8],
            [side * 1.39, 2.90, 0.0],
        );
        // Brake gear and hopper door linkage.
        cub(
            p,
            meshes,
            &c.dark,
            [0.08, 0.42, 1.1],
            [side * 1.30, 1.30, 0.0],
        );
        for z in [-2.7_f32, 2.7] {
            cub(
                p,
                meshes,
                &c.steel,
                [0.09, 0.30, 0.45],
                [side * 1.32, 1.26, z],
            );
        }
    }
    // Coal load heaped above the tub.
    cub(
        p,
        meshes,
        &c.coal,
        [2.25, 0.26, l - 1.35],
        [0.0, 2.94, 0.0],
    );
    for z in [-3.9_f32, -1.3, 1.3, 3.9] {
        cub(
            p,
            meshes,
            &c.coal,
            [1.55, 0.22, 1.05],
            [0.0, 3.12, z],
        );
        cub(
            p,
            meshes,
            &c.coal,
            [0.95, 0.18, 0.75],
            [0.35, 3.27, z + 0.08],
        );
    }
    // Ends, buffers, coupling and hoses.
    for end in [-1.0_f32, 1.0] {
        buffer_beam(p, meshes, c, l, end, true, true, true, false);
        // End slope sheet and small platform.
        cub(
            p,
            meshes,
            &c.body,
            [2.40, 0.95, 0.22],
            [0.0, 2.20, end * (half - 0.55)],
        );
        cub(
            p,
            meshes,
            &c.dark,
            [1.25, 0.07, 0.35],
            [0.0, 3.00, end * (half - 0.19)],
        );
        for sx in [-0.52_f32, 0.52] {
            handrail(
                p,
                meshes,
                c,
                sx,
                1.55,
                3.10,
                end * (half - 0.10),
                0.05,
            );
        }
    }
    // Brake wheel at one end.
    ring(
        p,
        meshes,
        &c.steel,
        0.16,
        0.24,
        Vec3::new(-0.45, 2.55, half - 0.18),
        Quat::from_rotation_z(0.6),
    );
    beam(
        p,
        meshes,
        &c.steel,
        0.025,
        Vec3::new(-0.45, 2.55, half - 0.18),
        Vec3::new(-0.82, 2.55, half - 0.18),
    );
}
