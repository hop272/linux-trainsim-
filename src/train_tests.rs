use super::shape::*;
use super::*;
use crate::trains::TrainCatalog;

fn state_for(index: usize) -> TrainState {
    let catalog = TrainCatalog::builtin();
    TrainState::new(4500.0, catalog.trains[index].spec.clone())
}

#[test]
fn reverse_start_places_cars_behind_the_loco_in_order_for_all_trains() {
    let track = crate::route::TrackPath::load_default().unwrap();
    let catalog = TrainCatalog::builtin();
    for (index, entry) in catalog.trains.iter().enumerate() {
        let mut state = TrainState::new(track.length, entry.spec.clone());
        crate::drive::apply_explore_start(&mut state, &track, 0.0, true);
        step_physics_on_track(&mut state, &track, 0.05);
        assert!(
            (state.s_front - track.length).abs() < 0.01,
            "train {index} front {}",
            state.s_front
        );
        assert!(
            (state.runtime.cars[0].s_m - (state.s_front - state.loco_center_offset)).abs() < 0.05,
            "train {index} lead car centre {} vs front {}",
            state.runtime.cars[0].s_m,
            state.s_front
        );
        let mut prev = state.runtime.cars[0].s_m;
        for (i, car) in state.runtime.cars.iter().enumerate().skip(1) {
            assert!(
                car.s_m < prev - 1.0,
                "train {index} car {i} must sit behind car {}: {} vs {}",
                i - 1,
                car.s_m,
                prev
            );
            prev = car.s_m;
        }
        let rear = state.runtime.cars.last().unwrap().s_m
            - state
                .train
                .vehicle_coupler_face_length_m(state.runtime.cars.len() - 1)
                * 0.5;
        assert!(rear >= -0.05, "train {index} rear face off route: {rear}");
        assert!(
            state.runtime.cars.iter().all(|c| c.frame.is_some()),
            "train {index} missing frame"
        );
    }
}

#[test]
fn forward_start_places_cars_behind_the_loco_too() {
    let track = crate::route::TrackPath::load_default().unwrap();
    let catalog = TrainCatalog::builtin();
    let mut state = TrainState::new(track.length, catalog.trains[0].spec.clone());
    crate::drive::apply_explore_start(&mut state, &track, 0.0, false);
    step_physics_on_track(&mut state, &track, 0.05);
    let lead = state.runtime.cars[0].s_m;
    let second = state.runtime.cars[1].s_m;
    let spacing = state.train.vehicle_center_offset(1) - state.train.vehicle_center_offset(0);
    assert!((lead - second - spacing).abs() < 0.05);
}

#[test]
fn train_state_uses_real_specs() {
    let class66 = state_for(0);
    assert_eq!(class66.train.number, "66752");
    assert!((class66.mass_kg - 729_600.0).abs() < 1.0);
    assert!((class66.power_w - 2_460_000.0).abs() < 1.0);
    assert!((class66.max_traction_n - 409_000.0).abs() < 1.0);
    assert!((class66.max_speed_mps - 120.0 / 3.6).abs() < 0.01);
    assert!(class66.consist_length > 100.0);
    let dmu = state_for(2);
    assert!(dmu.consist_length > 40.0 && dmu.consist_length < 55.0);
    assert!(dmu.max_speed_mps > 39.0);
}

#[test]
fn throttle_moves_train_forward() {
    let mut state = state_for(2);
    let start = state.s_front;
    state.throttle = MAX_THROTTLE;
    for _ in 0..300 {
        step_physics(&mut state, 0.0, 4500.0, 0.05);
    }
    assert!(state.s_front > start + 20.0, "moved to {}", state.s_front);
    assert!(state.speed_mps > 3.0);
    assert!(state.speed_mps <= state.max_speed_mps);
}

#[test]
fn brake_stops_and_holds_train() {
    let mut state = state_for(0);
    state.s_front = 3000.0;
    state.speed_mps = 20.0;
    state.brake = MAX_BRAKE;
    for _ in 0..2000 {
        step_physics(&mut state, 0.0, 4500.0, 0.05);
    }
    assert!(state.speed_mps.abs() < 0.01);
    let held = state.s_front;
    for _ in 0..100 {
        step_physics(&mut state, 0.0, 4500.0, 0.05);
    }
    assert!((state.s_front - held).abs() < 0.001);
}

#[test]
fn reverser_moves_train_backward() {
    let mut state = state_for(1);
    let start = state.s_front;
    state.reverser = Reverser::Reverse;
    state.throttle = 4;
    for _ in 0..200 {
        step_physics(&mut state, 0.0, 4500.0, 0.05);
    }
    assert!(state.s_front < start - 2.0);
    assert!(state.speed_mps < 0.0);
}

#[test]
fn train_stays_on_route() {
    let mut state = state_for(2);
    state.throttle = MAX_THROTTLE;
    state.reverser = Reverser::Reverse;
    for _ in 0..20_000 {
        step_physics(&mut state, -1.0, 4500.0, 0.1);
    }
    assert!(state.s_front >= state.lower_bound() - 0.001);
    assert!(state.s_front <= 4500.0 + 0.001);

    state.reverser = Reverser::Forward;
    for _ in 0..40_000 {
        step_physics(&mut state, 0.0, 4500.0, 0.1);
    }
    assert!(state.s_front <= 4500.0 + 0.001);
    assert!(state.speed_kmh() <= state.train.max_speed_kmh + 0.01);
}

#[test]
fn shape_fit_centres_and_scales_only_when_needed() {
    // A 20 m long body offset from the origin is centred and put on y = 0.
    let mut positions = vec![
        [10.0, 2.0, -10.0],
        [12.0, 2.0, 10.0],
        [10.0, 5.0, -10.0],
        [12.0, 5.0, 10.0],
    ];
    let scale = fit_shape_positions(&mut positions, 20.0);
    assert_eq!(scale, 1.0);
    let min_z = positions.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
    let max_z = positions
        .iter()
        .map(|p| p[2])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!((min_z + 10.0).abs() < 1e-4 && (max_z - 10.0).abs() < 1e-4);
    let min_y = positions.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    assert!(min_y.abs() < 1e-4);
    // A tiny shape (1 cm long) is scaled up to the vehicle length.
    let mut tiny = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.01]];
    let scale = fit_shape_positions(&mut tiny, 18.0);
    assert!((scale - 1800.0).abs() < 1.0, "scale {scale}");
    let extent = (tiny[1][2] - tiny[0][2]).abs();
    assert!((extent - 18.0).abs() < 1e-3, "extent {extent}");
}

#[test]
fn vehicle_shape_mesh_keeps_the_group_triangles() {
    let shape = ShapeData {
        name: "test.s".to_string(),
        positions: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ],
        normals: Vec::new(),
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        images: vec!["body.ace".to_string()],
        tri_material: vec![Some(0), Some(0)],
        ..Default::default()
    };
    let mesh = shape_group_mesh(&shape, &shape.positions, &[], &[0, 1, 2], false);
    assert_eq!(mesh.count_vertices(), 4);
    assert_eq!(mesh.indices().map(|i| i.len()), Some(3));
}
