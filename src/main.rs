//! linux-trainsim, stage 2: a small, open-ended train simulator for Linux.
//!
//! The player picks a route and a train in the menu and just drives. There is
//! no timetable and no speed limit.

#![allow(dead_code)]

mod audio;
mod camera;
mod graphics;
mod hud;
mod menu;
mod openrails;
mod route;
mod settings;
mod train;
mod trains;
mod world;

use bevy::{ecs::resource::IsResource, prelude::*, window::WindowResolution};
use std::path::Path;

use camera::{CameraRig, camera_input};
use menu::MenuRoot;
use route::{RouteCatalog, TrackPath};
use settings::{AppState, Paused, SessionEntity, Settings, gameplay_active};
use train::{TrainState, step_physics, update_vehicle_transforms};
use trains::TrainCatalog;

fn main() {
    let track = TrackPath::load_default().unwrap_or_else(|error| {
        panic!("Could not load the route data (assets/route.ron): {error}");
    });
    let settings = Settings::load();
    let mut routes = RouteCatalog::builtin();
    let mut trains = TrainCatalog::builtin();
    // The self-made OpenRails sample route, when run from the repository.
    openrails::add_openrails(&mut routes, Path::new("assets/openrails/SampleLine"));
    let openrails_folder = settings.openrails_folder.trim().to_string();
    if !openrails_folder.is_empty() {
        let path = Path::new(&openrails_folder);
        let added_routes = openrails::add_openrails(&mut routes, path);
        let extra_trains = openrails::load_trains(path);
        let added_trains = extra_trains.len();
        trains.trains.extend(extra_trains);
        info!(
            "OpenRails folder {}: {added_routes} route(s), {added_trains} train(s) added",
            path.display()
        );
    }
    let state = TrainState::new(track.length, trains.trains[0].spec.clone());

    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "linux-trainsim".to_string(),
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
        .init_state::<AppState>()
        .init_resource::<Paused>()
        .init_resource::<CameraRig>()
        .init_resource::<menu::MenuScreen>()
        .init_resource::<menu::MenuDirty>()
        .init_resource::<menu::OpenRailsScan>()
        .insert_resource(track)
        .insert_resource(state)
        .insert_resource(settings)
        .insert_resource(routes)
        .insert_resource(trains)
        // Menu and pause menus.
        .add_systems(OnEnter(AppState::Menu), menu::enter_menu)
        .add_systems(OnExit(AppState::Menu), menu::exit_menu)
        .add_systems(OnEnter(AppState::Restarting), return_to_playing)
        .add_systems(
            Update,
            (
                menu::update_button_colors,
                menu::toggle_pause.run_if(in_state(AppState::Playing)),
                menu::pause_keys.run_if(in_state(AppState::Playing)),
                menu::sync_pause_ui.run_if(in_state(AppState::Playing)),
                menu::menu_keyboard.run_if(in_state(AppState::Menu)),
                menu::refresh_menu.run_if(in_state(AppState::Menu)),
                menu::update_menu_labels.run_if(in_state(AppState::Menu)),
            )
                .chain(),
        )
        .add_observer(menu::on_menu_activate)
        // Driving session.
        .add_systems(
            OnEnter(AppState::Playing),
            (
                prepare_session,
                (world::setup_world, train::spawn_train, hud::setup_hud),
                tag_session_entities,
                (audio::setup_audio, graphics::setup_effects),
            )
                .chain(),
        )
        .add_systems(OnExit(AppState::Playing), cleanup_session)
        .add_systems(
            Update,
            (
                camera_input,
                handle_driving_input,
                drive_train,
                audio::update_audio,
                update_vehicle_transforms,
                graphics::update_effects,
                world::follow_sky,
                camera::update_camera,
                hud::update_hud,
            )
                .chain()
                .run_if(gameplay_active),
        )
        .run();
}

/// Load the selected route and reset the train for a new driving session.
fn prepare_session(
    settings: Res<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut track: ResMut<TrackPath>,
    mut state: ResMut<TrainState>,
    mut rig: ResMut<CameraRig>,
) {
    match routes.load_track(settings.selected_route) {
        Ok(loaded) => {
            info!(
                "Starting on route: {} ({})",
                loaded.name, loaded.description
            );
            *track = loaded;
        }
        Err(error) => {
            error!("Could not load the selected route: {error}");
            if let Ok(default) = TrackPath::load_default() {
                *track = default;
            }
        }
    }
    let train = &trains
        .trains
        .get(settings.selected_train)
        .unwrap_or(&trains.trains[0])
        .spec;
    info!("Selected train: {} ({})", train.name, train.number);
    *state = TrainState::new(track.length, train.clone());
    *rig = CameraRig::default();
}

/// Mark every entity created for the session, so restart and leaving the
/// session remove the world, train, HUD and camera but nothing owned by Bevy.
fn tag_session_entities(
    mut commands: Commands,
    fresh: Query<
        Entity,
        (
            Or<(With<Transform>, With<Node>, With<Visibility>)>,
            Without<SessionEntity>,
            Without<Window>,
            Without<IsResource>,
            Without<MenuRoot>,
            Without<Camera2d>,
        ),
    >,
) {
    for entity in &fresh {
        commands.entity(entity).insert(SessionEntity);
    }
}

fn cleanup_session(
    mut commands: Commands,
    entities: Query<Entity, Or<(With<SessionEntity>, With<menu::PauseRoot>)>>,
    mut paused: ResMut<Paused>,
) {
    for entity in &entities {
        commands.entity(entity).try_despawn();
    }
    paused.0 = false;
}

fn return_to_playing(mut next: ResMut<NextState<AppState>>) {
    next.set(AppState::Playing);
}

/// Driving keys. Each throttle or brake change is one notch per key press.
fn handle_driving_input(keys: Res<ButtonInput<KeyCode>>, mut state: ResMut<TrainState>) {
    let max_throttle = train::MAX_THROTTLE;
    let max_brake = train::MAX_BRAKE;
    if keys.just_pressed(KeyCode::KeyW) || keys.just_pressed(KeyCode::ArrowUp) {
        state.throttle = (state.throttle + 1).clamp(0, max_throttle);
    }
    if keys.just_pressed(KeyCode::KeyS) || keys.just_pressed(KeyCode::ArrowDown) {
        state.throttle = (state.throttle - 1).clamp(0, max_throttle);
    }
    // D / Right applies the brake, A / Left releases it.
    if keys.just_pressed(KeyCode::KeyD) || keys.just_pressed(KeyCode::ArrowRight) {
        state.brake = (state.brake + 1).clamp(0, max_brake);
    }
    if keys.just_pressed(KeyCode::KeyA) || keys.just_pressed(KeyCode::ArrowLeft) {
        state.brake = (state.brake - 1).clamp(0, max_brake);
    }
    if keys.just_pressed(KeyCode::KeyR) {
        state.reverser = state.reverser.next();
        // Moving the reverser under power is not allowed; return to idle.
        state.throttle = 0;
    }
}

/// Run one physics step using the grade under the locomotive.
fn drive_train(time: Res<Time>, track: Res<TrackPath>, mut state: ResMut<TrainState>) {
    let dt = time.delta_secs().min(0.1);
    if dt <= 0.0 {
        return;
    }
    let grade = track
        .sample((state.s_front - state.loco_center_offset).max(0.0))
        .grade_percent;
    step_physics(&mut state, grade, track.length, dt);
}
