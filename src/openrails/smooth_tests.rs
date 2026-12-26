// Smooth train path tests: pose interpolation and run smoothness.

fn smooth_run_track() -> crate::route::TrackPath {
    crate::route::TrackPath::from_parts(
        "smooth-run".to_string(),
        "synthetic".to_string(),
        vec![
            ("straight".to_string(), 180.0, 0.0, 0.0),
            ("climb".to_string(), 140.0, 0.0, 1.4),
            ("left curve".to_string(), 180.0, 1.0 / 300.0, 0.0),
            ("right curve".to_string(), 140.0, -1.0 / 450.0, 0.0),
            ("descent".to_string(), 160.0, 0.0, -1.2),
            ("exit".to_string(), 300.0, 0.0, 0.0),
        ],
    )
    .unwrap()
}

fn run_pose_smoothness(
    track: &crate::route::TrackPath,
    spec: &crate::trains::TrainSpec,
    speed: f32,
    reverse: bool,
) -> (f32, f32, f32) {
    // Returns (worst mean pos_d2, worst max pos_d2, worst heading d2) in
    // metres / radians over the last 180 frames of a steady-speed run.
    let mut state = crate::train::TrainState::new(track.length, spec.clone());
    let direction = if reverse { -1.0_f32 } else { 1.0_f32 };
    state.reverser = if reverse {
        crate::train::Reverser::Reverse
    } else {
        crate::train::Reverser::Forward
    };
    let center_s = if reverse { 700.0_f32 } else { 260.0_f32 };
    state.s_front = (center_s + state.loco_center_offset).min(track.length - 1.0);
    state.runtime.set_positions(center_s);
    state.speed_mps = speed * direction;
    state.runtime.set_speeds(speed * direction);
    let dt = 1.0 / 60.0;
    let car_count = state.runtime.cars.len();
    let mut positions: Vec<Vec<bevy::prelude::Vec3>> = vec![Vec::new(); car_count];
    let mut headings: Vec<Vec<f32>> = vec![Vec::new(); car_count];
    for frame in 0..360 {
        state.runtime.set_speeds(speed * direction);
        state.speed_mps = speed * direction;
        crate::train::step_physics_on_track(&mut state, track, dt);
        if frame >= 180 {
            for (i, car) in state.runtime.cars.iter().enumerate() {
                if let Some(frame) = car.frame.as_ref() {
                    positions[i].push(frame.position);
                    headings[i].push(frame.forward.x.atan2(frame.forward.z));
                }
            }
        }
    }
    let mut worst_mean = 0.0_f32;
    let mut worst_max = 0.0_f32;
    let mut worst_heading = 0.0_f32;
    for i in 0..car_count {
        let ps = &positions[i];
        let mut d2s = Vec::new();
        for k in 2..ps.len() {
            d2s.push((ps[k] - ps[k - 1] * 2.0 + ps[k - 2]).length());
        }
        let mean = if d2s.is_empty() {
            0.0
        } else {
            d2s.iter().sum::<f32>() / d2s.len() as f32
        };
        let max = d2s.iter().copied().fold(0.0_f32, f32::max);
        worst_mean = worst_mean.max(mean);
        worst_max = worst_max.max(max);
        let mut hs = headings[i].clone();
        for k in 1..hs.len() {
            while hs[k] - hs[k - 1] > std::f32::consts::PI {
                hs[k] -= std::f32::consts::TAU;
            }
            while hs[k] - hs[k - 1] < -std::f32::consts::PI {
                hs[k] += std::f32::consts::TAU;
            }
        }
        for k in 2..hs.len() {
            let d2 = (hs[k] - 2.0 * hs[k - 1] + hs[k - 2]).abs();
            worst_heading = worst_heading.max(d2);
        }
    }
    (worst_mean, worst_max, worst_heading)
}

#[test]
fn pose_is_smooth_over_a_run_on_straight_curve_grade_and_joints() {
    let track = smooth_run_track();
    let catalog = crate::trains::TrainCatalog::builtin();
    let spec = catalog.trains[0].spec.clone();
    let dt = 1.0 / 60.0;
    for &speed in &[5.0_f32, 15.0, 28.0] {
        // On the R = 300 m curve the smooth centripetal second difference is
        // v^2 / R * dt^2; allow that plus the f32 world-grid rounding.
        let centripetal = speed * speed / 300.0 * dt * dt;
        let heading_step = speed / 300.0 * dt;
        for &reverse in &[false, true] {
            let (mean, max, heading) = run_pose_smoothness(&track, &spec, speed, reverse);
            assert!(
                mean < centripetal * 1.5 + 0.00015,
                "speed {speed} reverse {reverse}: mean pose d2 {:.4} mm (centripetal {:.4} mm)",
                mean * 1000.0,
                centripetal * 1000.0
            );
            assert!(
                max < centripetal * 2.5 + 0.001,
                "speed {speed} reverse {reverse}: max pose d2 {:.4} mm",
                max * 1000.0
            );
            assert!(
                heading < heading_step + 0.0003,
                "speed {speed} reverse {reverse}: heading d2 {heading:.6} rad"
            );
        }
    }
}

#[test]
fn camera_eye_does_not_jump_at_a_tdb_heading_step() {
    use crate::camera::{CameraRig, camera_pose};
    use crate::route::ExactPiece;
    // Two long straight pieces meeting at s = 1000 m. The second row has a
    // 0.02 rad heading step (as real `.tdb` rows can). Position is chained.
    let pieces = vec![
        ExactPiece {
            name: "a".to_string(),
            length: 1000.0,
            curvature: 0.0,
            grade_percent: 0.0,
            start_x: 0.0,
            start_y: 0.0,
            start_z: 0.0,
            heading: 0.0,
            cant_m: 0.0,
        },
        ExactPiece {
            name: "b".to_string(),
            length: 1000.0,
            curvature: 0.0,
            grade_percent: 0.0,
            start_x: 0.0,
            start_y: 0.0,
            start_z: 1000.0,
            heading: 0.02,
            cant_m: 0.0,
        },
    ];
    let ron = "(name: \"x\", description: \"\", speed_limit_kmh: 100.0, segments: [\
        (name: \"a\", length_m: 1000.0, curve: Straight, grade_percent: 0.0),\
        (name: \"b\", length_m: 1000.0, curve: Straight, grade_percent: 0.0)])";
    let mut track = crate::route::TrackPath::from_ron(ron).unwrap();
    track.bake_exact_path(&pieces, [0.0, 0.0]);
    let catalog = crate::trains::TrainCatalog::builtin();
    let spec = catalog.trains[0].spec.clone();
    let mut state = crate::train::TrainState::new(track.length, spec.clone());
    state.reverser = crate::train::Reverser::Forward;
    state.s_front = 1000.0 + state.loco_center_offset;
    state.runtime.set_positions(1000.0);
    state.speed_mps = 10.0;
    state.runtime.set_speeds(10.0);
    let rig = CameraRig::default();
    let dt = 1.0 / 60.0;
    let mut eyes = Vec::new();
    for _ in 0..180 {
        state.runtime.set_speeds(10.0);
        state.speed_mps = 10.0;
        crate::train::step_physics_on_track(&mut state, &track, dt);
        let (eye, _, _) = camera_pose(&rig, &state, &track);
        eyes.push(eye);
    }
    let max = (2..eyes.len())
        .map(|i| (eyes[i] - eyes[i - 1] * 2.0 + eyes[i - 2]).length())
        .fold(0.0_f32, f32::max);
    assert!(
        max < 0.005,
        "camera eye jump at joint: {:.2} mm",
        max * 1000.0
    );
}
