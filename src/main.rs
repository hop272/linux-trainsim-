//! linux-trainsim, stage 1: a small, playable train simulator for Linux.
//!
//! The player picks a route and a train and just drives. This stage has one
//! data-driven route, one locomotive with three wagons, keyboard driving, basic
//! train physics, two cameras and a minimal HUD.

mod hud;
mod route;
mod train;
mod world;

use bevy::{app::AppExit, prelude::*, window::WindowResolution};

use route::TrackPath;
use train::{
    LOCO_CENTER_OFFSET, MAX_BRAKE, MAX_THROTTLE, TrainState, step_physics,
    update_vehicle_transforms,
};
use world::CameraMode;

fn main() {
    let track = TrackPath::load_default().unwrap_or_else(|error| {
        panic!("Could not load the route data (assets/route.ron): {error}");
    });
    let state = TrainState::new(track.length);

    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "linux-trainsim - Cedar Valley Line".to_string(),
                resolution: WindowResolution::new(1280, 720),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(world::sky_color()))
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.72, 0.80, 0.95),
            brightness: 520.0,
            ..default()
        })
        .insert_resource(track)
        .insert_resource(state)
        .init_resource::<CameraMode>()
        .add_systems(
            Startup,
            (world::setup_world, train::spawn_train, hud::setup_hud),
        )
        .add_systems(
            Update,
            (
                handle_input,
                drive_train,
                update_vehicle_transforms,
                world::update_camera,
                hud::update_hud,
            )
                .chain(),
        )
        .run();
}

/// Keyboard controls. Each throttle or brake change is one notch per key press.
fn handle_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<TrainState>,
    mut camera_mode: ResMut<CameraMode>,
    mut exit: MessageWriter<AppExit>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
        return;
    }

    if keys.just_pressed(KeyCode::KeyW) || keys.just_pressed(KeyCode::ArrowUp) {
        state.throttle = (state.throttle + 1).clamp(0, MAX_THROTTLE);
    }
    if keys.just_pressed(KeyCode::KeyS) || keys.just_pressed(KeyCode::ArrowDown) {
        state.throttle = (state.throttle - 1).clamp(0, MAX_THROTTLE);
    }
    // D / Right applies the brake, A / Left releases it.
    if keys.just_pressed(KeyCode::KeyD) || keys.just_pressed(KeyCode::ArrowRight) {
        state.brake = (state.brake + 1).clamp(0, MAX_BRAKE);
    }
    if keys.just_pressed(KeyCode::KeyA) || keys.just_pressed(KeyCode::ArrowLeft) {
        state.brake = (state.brake - 1).clamp(0, MAX_BRAKE);
    }
    if keys.just_pressed(KeyCode::KeyR) {
        state.reverser = state.reverser.next();
        // Moving the reverser under power is not allowed; return to idle.
        state.throttle = 0;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        *camera_mode = camera_mode.toggled();
    }
}

/// Run one physics step using the grade under the locomotive.
fn drive_train(time: Res<Time>, track: Res<TrackPath>, mut state: ResMut<TrainState>) {
    let dt = time.delta_secs().min(0.1);
    if dt <= 0.0 {
        return;
    }
    let grade = track
        .sample((state.s_front - LOCO_CENTER_OFFSET).max(0.0))
        .grade_percent;
    step_physics(&mut state, grade, track.length, dt);
}
