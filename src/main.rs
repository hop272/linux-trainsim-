//! linux-trainsim, stage 3: a small, open-ended train simulator for Linux.
//!
//! The player picks a route, a train and a drive mode in the menu, then just
//! drives. Speed limits warn and never stop the train. Nothing forces a
//! timetable.

#![allow(dead_code)]

mod audio;
mod cab;
mod cabview;
mod camera;
mod content;
mod drive;
mod environment;
mod graphics;
mod hud;
mod menu;
mod openrails;
mod openworld;
mod physics;
mod route;
mod save;
mod settings;
mod shape_parts;
mod signals;
mod sound_engine;
mod terrain_overlay;
mod texture_util;
mod train;
mod trains;
mod ui_theme;
mod upscale;
mod world;

use bevy::{
    ecs::{resource::IsResource, system::SystemParam},
    prelude::*,
    window::WindowResolution,
};

use camera::{CameraRig, camera_input};
use menu::MenuRoot;
use route::{RouteCatalog, RouteSource, TrackPath};
use settings::{AppState, Paused, SessionEntity, Settings, UiHidden, gameplay_active};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use train::{TrainState, step_physics_on_track, update_vehicle_transforms};
use trains::TrainCatalog;

#[derive(Clone, Debug)]
pub(crate) struct LoadingProgress {
    pub(crate) message: String,
    pub(crate) done: usize,
    pub(crate) total: Option<usize>,
}

impl LoadingProgress {
    pub(crate) fn stage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            done: 0,
            total: None,
        }
    }

    pub(crate) fn measured(message: impl Into<String>, done: usize, total: usize) -> Self {
        Self {
            message: message.into(),
            done: done.min(total),
            total: Some(total),
        }
    }

    fn fraction(&self) -> Option<f32> {
        self.total
            .filter(|total| *total > 0)
            .map(|total| self.done.min(total) as f32 / total as f32)
    }

    fn display_text(&self) -> String {
        match self.total {
            Some(total) if total > 0 => {
                format!("{} ({}/{})", self.message, self.done.min(total), total)
            }
            _ if self.done > 0 => format!("{} ({} complete)", self.message, self.done),
            _ => self.message.clone(),
        }
    }
}

pub(crate) fn report_loading_progress(
    progress: &Arc<Mutex<LoadingProgress>>,
    update: LoadingProgress,
) {
    if let Ok(mut current) = progress.lock() {
        *current = update;
    }
}

/// Route data built on a background thread so the window stays responsive.
struct PreloadedRoute {
    route_index: usize,
    track: TrackPath,
    scenery: Vec<openrails::SceneryItem>,
    folder: Option<PathBuf>,
    terrain: Option<openrails::TerrainTiles>,
    world_index: world::RouteWorldIndex,
    sigcfg: Option<openrails::SigConfig>,
}

#[derive(Resource, Default)]
struct PreloadedRouteSlot(Option<PreloadedRoute>);

/// Channel and progress shared with the background loading thread.
#[derive(Resource)]
struct LoadingTask {
    receiver: Mutex<Option<Receiver<Result<PreloadedRoute, String>>>>,
    progress: Arc<Mutex<LoadingProgress>>,
}

impl Default for LoadingTask {
    fn default() -> Self {
        Self {
            receiver: Mutex::new(None),
            progress: Arc::new(Mutex::new(LoadingProgress::stage("Waiting..."))),
        }
    }
}

#[derive(Component)]
pub(crate) struct LoadingRoot;
#[derive(Component)]
pub(crate) struct LoadingText;
#[derive(Component)]
pub(crate) struct LoadingFill;
#[derive(Component)]
pub(crate) struct LoadingSpinner;

/// True when the selected train has no cab vehicle, so the cab view is not
/// available and the session starts in the chase camera.
#[derive(Resource, Default)]
struct CabMissing(bool);

/// Session start resources kept in one parameter to stay inside Bevy's
/// system parameter limit.
#[derive(SystemParam)]
struct SessionWorldRefs<'w> {
    scenery: ResMut<'w, openrails::SceneryItems>,
    folder: ResMut<'w, world::RouteFolder>,
    terrain_tiles: ResMut<'w, world::RouteTerrain>,
    world_index: ResMut<'w, world::RouteWorldIndex>,
    sigcfg: ResMut<'w, world::RouteSigConfig>,
}

#[derive(SystemParam)]
struct StartNoticeRefs<'w> {
    cab_missing: ResMut<'w, CabMissing>,
    message: ResMut<'w, hud::MessageLine>,
}

/// Update the loading screen text and progress bar.
pub(crate) fn set_loading_ui(
    progress: &LoadingProgress,
    labels: &mut Query<&mut Text, With<LoadingText>>,
    fills: &mut Query<&mut Node, With<LoadingFill>>,
) {
    let display = progress.display_text();
    for mut label in labels {
        label.0 = display.clone();
    }
    for mut node in fills {
        node.width = Val::Percent(progress.fraction().unwrap_or(0.0) * 100.0);
    }
}

fn animate_loading_spinner(
    time: Res<Time>,
    mut elapsed: Local<f32>,
    mut labels: Query<&mut Text, With<LoadingSpinner>>,
) {
    *elapsed += time.delta_secs();
    let frame = (*elapsed / 0.12).floor() as usize % 4;
    let glyph = ["|", "/", "-", "\\"][frame];
    for mut text in &mut labels {
        text.0 = glyph.to_string();
    }
}

fn cleanup_loading(mut commands: Commands, roots: Query<Entity, With<LoadingRoot>>) {
    for entity in &roots {
        commands.entity(entity).try_despawn();
    }
    let _ = &mut commands;
}

/// Spawn the loading screen and start loading the selected route off the UI
/// thread. The window keeps drawing and the progress line keeps updating.
fn start_loading(
    mut commands: Commands,
    settings: Res<Settings>,
    routes: Res<RouteCatalog>,
    task: Res<LoadingTask>,
    kind: Res<openworld::SessionKind>,
    ow_ui: Res<openworld::map::OpenWorldUi>,
    ow_task: Res<openworld::world::OwLoadingTask>,
    roots: Query<Entity, With<LoadingRoot>>,
) {
    if *kind == openworld::SessionKind::OpenWorld {
        openworld::world::start_openworld_loading(
            &mut commands,
            &ow_ui,
            &ow_task,
            &roots,
            settings.use_osm_openworld,
        );
        return;
    }
    let route_index = settings.selected_route;
    let route_name = routes
        .routes
        .get(route_index)
        .map(|route| route.name.clone())
        .unwrap_or_else(|| "Route".to_string());
    let branches = settings.branch_switches.clone();
    let routes_clone = routes.clone();
    let progress = task.progress.clone();
    if let Ok(mut p) = progress.lock() {
        *p = LoadingProgress::stage("Reading route track...");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    if let Ok(mut slot) = task.receiver.lock() {
        *slot = Some(rx);
    }
    std::thread::spawn(move || {
        let result = (|| -> Result<PreloadedRoute, String> {
            let track = routes_clone.load_track_with(route_index, &branches)?;
            let folder =
                routes_clone
                    .routes
                    .get(route_index)
                    .and_then(|route| match &route.source {
                        RouteSource::OpenRails(path) => Some(path.clone()),
                        _ => None,
                    });
            let mut scenery = Vec::new();
            let mut world_index = world::RouteWorldIndex::default();
            let mut sigcfg = None;
            if let Ok(mut p) = progress.lock() {
                *p = LoadingProgress::stage("Indexing route terrain...");
            }
            let terrain = folder
                .as_ref()
                .and_then(|path| openrails::load_terrain_tiles(path, &track));
            if let Some(path) = folder.as_ref() {
                let indexed = track.world_anchor.is_some()
                    && terrain
                        .as_ref()
                        .is_some_and(|tiles| !tiles.tile_files.is_empty());
                if indexed {
                    // Real route: only read the tile file names, road shape
                    // table and sigcfg now. Tiles are streamed on demand.
                    if let Ok(mut p) = progress.lock() {
                        *p = LoadingProgress::stage("Indexing route world tiles and signals...");
                    }
                    let files: std::collections::HashMap<_, _> =
                        openrails::world_tile_files(path).into_iter().collect();
                    world_index.files = files;
                    world_index.road_shapes = openrails::load_road_shapes(path);
                    world_index.track_shapes = openrails::load_track_shapes(path);
                    sigcfg = openrails::load_sigcfg(path);
                    info!(
                        "OpenRails route index: {} world tile(s), {} road shape(s), sigcfg {}",
                        world_index.files.len(),
                        world_index.road_shapes.len(),
                        if sigcfg.is_some() {
                            "loaded"
                        } else {
                            "missing"
                        }
                    );
                } else {
                    if let Ok(mut p) = progress.lock() {
                        *p = LoadingProgress::stage("Loading route scenery...");
                    }
                    scenery = openrails::world_scenery(path);
                    openrails::align_scenery(&track, &mut scenery);
                }
            }
            if let Ok(mut p) = progress.lock() {
                *p = LoadingProgress::stage("Route data ready.");
            }
            Ok(PreloadedRoute {
                route_index,
                track,
                scenery,
                folder,
                terrain,
                world_index,
                sigcfg,
            })
        })();
        let _ = tx.send(result);
    });

    // OpenRails loading screen: plain dark screen, route name in the centre
    // and a thin full-width grey bar at the bottom that fills white.
    commands
        .spawn((
            LoadingRoot,
            Camera2d,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
        ))
        .with_children(|root| {
            root.spawn((
                Text::new("linux-trainsim"),
                ui_theme::text_font(13.0),
                TextColor(Color::srgb(0.62, 0.62, 0.62)),
            ));
            root.spawn((
                Text::new(route_name),
                ui_theme::bold_font(26.0),
                TextColor(Color::srgb(1.0, 1.0, 1.0)),
                Node {
                    margin: UiRect::top(Val::Px(6.0)),
                    ..default()
                },
            ));
            root.spawn((
                LoadingText,
                Text::new(format!("Loading route...  ({}%)", 5)),
                ui_theme::text_font(13.0),
                TextColor(Color::srgb(0.78, 0.78, 0.78)),
                Node {
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                },
            ));
            root.spawn((
                LoadingSpinner,
                Text::new("|"),
                ui_theme::text_font(20.0),
                TextColor(Color::srgb(0.35, 0.72, 1.0)),
                Node {
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                },
            ));
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    height: Val::Px(10.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.50, 0.50, 0.50)),
            ))
            .with_children(|bar| {
                bar.spawn((
                    LoadingFill,
                    Node {
                        width: Val::Percent(5.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(1.0, 1.0, 1.0)),
                ));
            });
        });
}

/// Poll the loading thread, show progress and enter the driving session when
/// the route is ready.
fn poll_loading(
    task: Res<LoadingTask>,
    kind: Res<openworld::SessionKind>,
    mut preloaded: ResMut<PreloadedRouteSlot>,
    mut next: ResMut<NextState<AppState>>,
    mut labels: Query<&mut Text, With<LoadingText>>,
    mut fills: Query<&mut Node, With<LoadingFill>>,
) {
    if *kind == openworld::SessionKind::OpenWorld {
        return;
    }
    if let Ok(p) = task.progress.lock() {
        set_loading_ui(&p, &mut labels, &mut fills);
    }
    let received = task
        .receiver
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|rx| rx.try_recv()));
    match received {
        Some(Ok(Ok(data))) => {
            preloaded.0 = Some(data);
            if let Ok(mut slot) = task.receiver.lock() {
                *slot = None;
            }
            if let Ok(mut p) = task.progress.lock() {
                *p = LoadingProgress::stage("Preparing the world...");
            }
            next.set(AppState::Preparing);
        }
        Some(Ok(Err(error))) => {
            error!("Background route load failed: {error}");
            if let Ok(mut slot) = task.receiver.lock() {
                *slot = None;
            }
            next.set(AppState::Preparing);
        }
        Some(Err(TryRecvError::Disconnected)) => {
            warn!("Background route load stopped early");
            if let Ok(mut slot) = task.receiver.lock() {
                *slot = None;
            }
            next.set(AppState::Preparing);
        }
        _ => {}
    }
}

/// Refresh the Options screen when the OS maps download state changes.
fn poll_os_download(mut os: ResMut<openworld::os::OsDownload>, mut dirty: ResMut<menu::MenuDirty>) {
    if os.poll_changed() {
        dirty.0 = true;
    }
}

fn main() {
    content::clear_all();
    let track = TrackPath::load_default().unwrap_or_else(|error| {
        content::missing_resource(
            "Routes",
            "assets/route.ron",
            &format!(
                "cannot load default route ({error}); using the built-in straight fallback line"
            ),
        );
        TrackPath::fallback()
    });
    let mut settings = Settings::load();
    content::info("Open World", openworld::OSM_CREDIT);
    content::info("Open World", openworld::NOMINATIM_CREDIT);
    content::info("Open World", openworld::NATURAL_EARTH_CREDIT);
    content::info("Open World", openworld::DEM_CREDIT);
    content::info("Open World", openworld::TEXTURE_CREDIT);
    content::info("Open World", openworld::WEATHER_CREDIT);
    content::info("Open World", openworld::nwr::NWR_CREDIT);
    content::info(
        "Session",
        format!(
            "linux-trainsim stage 6, config {}",
            settings::Settings::config_path().display()
        ),
    );
    let mut routes = RouteCatalog::builtin();
    let mut trains = TrainCatalog::builtin();
    // The self-made OpenRails sample route, when run from the repository.
    openrails::add_openrails(&mut routes, Path::new("assets/openrails/SampleLine"));
    let openrails_folder = settings.openrails_folder.trim().to_string();
    if !openrails_folder.is_empty() {
        let path = Path::new(&openrails_folder);
        let findings = openrails::load_folder(path, &mut routes, &mut trains);
        info!("OpenRails folder {}: {}", path.display(), findings.message);
        menu::actions::ensure_route_train(&mut settings, &routes, &trains);
    }
    let state = TrainState::new(track.length, trains.trains[0].spec.clone());

    // Bevy looks for `assets/` beside the executable by default; the game is
    // run from the repository (target/debug or target/release), where the
    // assets folder is two levels up. Fall back to a local assets folder.
    let asset_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("../../assets")))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| PathBuf::from("assets"));
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: asset_dir.to_string_lossy().into_owned(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "linux-trainsim".to_string(),
                        resolution: window_resolution_from_env(),
                        ..default()
                    }),
                    ..default()
                }),
        )
        .add_plugins(MaterialPlugin::<terrain_overlay::TerrainMaterial>::default())
        .add_plugins(bevy_slippy_tiles::SlippyTilesPlugin)
        .insert_resource(openworld::tiles::slippy_settings())
        .init_asset_loader::<openworld::textures::JpegLoader>()
        .add_plugins((
            MaterialPlugin::<openworld::materials::OwGroundMaterial>::default(),
            MaterialPlugin::<openworld::materials::OwFoliageMaterial>::default(),
            MaterialPlugin::<openworld::water::OwWaterMaterial>::default(),
            MaterialPlugin::<openworld::sky::OwSkyMaterial>::default(),
        ))
        .add_systems(
            Startup,
            (
                openworld::materials::startup_ow_textures,
                openworld::materials::create_ow_materials,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                openworld::textures::finish_ow_texture_mips,
                openworld::world::sync_eye_blockers,
                openworld::materials::wind_clock,
            ),
        )
        .add_systems(
            Update,
            openworld::sky::update_ow_sky.run_if(in_state(AppState::Playing)),
        )
        .add_systems(
            Update,
            (
                openworld::conditions::ow_conditions_update,
                openworld::weather::ow_weather_update,
                openworld::weather::update_ow_weather_materials,
                openworld::weather::update_ow_weather_fx,
                openworld::weather::update_ow_weather_splashes,
                openworld::weather::update_ow_weather_smoke,
            )
                .chain()
                .before(openworld::sky::update_ow_sky)
                .run_if(gameplay_active),
        )
        .add_plugins(upscale::UpscalePlugin)
        .add_systems(Update, openrails::frame::enforce_two_sided_materials)
        .insert_resource(ClearColor(world::sky_color()))
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.72, 0.80, 0.95),
            brightness: 520.0,
            ..default()
        })
        .add_systems(Startup, ui_theme::load_fonts)
        .init_state::<AppState>()
        .init_resource::<Paused>()
        .init_resource::<UiHidden>()
        .init_resource::<hud::MessageLine>()
        .init_resource::<CabMissing>()
        .init_resource::<CameraRig>()
        .init_resource::<camera::EyeBlockers>()
        .init_resource::<menu::MenuScreen>()
        .init_resource::<menu::MenuDirty>()
        .init_resource::<menu::OpenRailsScan>()
        .init_resource::<menu::NwrImportNotice>()
        .init_resource::<menu::FolderEdit>()
        .init_resource::<menu::FolderBrowser>()
        .init_resource::<menu::ReportPage>()
        .init_resource::<content::ContentReport>()
        .init_resource::<drive::Timetable>()
        .init_resource::<drive::OverspeedState>()
        .init_resource::<openrails::SceneryItems>()
        .init_resource::<world::RouteFolder>()
        .init_resource::<world::RouteTerrain>()
        .init_resource::<world::WorldWindow>()
        .init_resource::<signals::SignalState>()
        .init_resource::<train::ReloadKeep>()
        .init_resource::<signals::AwsState>()
        .init_resource::<save::SessionClock>()
        .init_resource::<save::PendingLoad>()
        .init_resource::<save::SaveSlotState>()
        .init_resource::<hud::HudState>()
        .init_resource::<world::ShapeCache>()
        .init_resource::<world::SceneryWindow>()
        .init_resource::<world::RouteWorldIndex>()
        .init_resource::<world::RouteSigConfig>()
        .init_resource::<world::RouteTextureIndex>()
        .init_resource::<world::TerrainMaterialCache>()
        .init_resource::<world::WorldStream>()
        .init_resource::<PreloadedRouteSlot>()
        .init_resource::<LoadingTask>()
        .init_resource::<openworld::SessionKind>()
        .init_resource::<openworld::map::OpenWorldUi>()
        .init_resource::<openworld::map::PreviewPlanner>()
        .init_resource::<openworld::ui::MapBasemap>()
        .init_resource::<openworld::ui::MapBasemapLoading>()
        .init_resource::<openworld::ui::MapPainter>()
        .init_resource::<openworld::tiles::MapTiles>()
        .init_resource::<openworld::world::OwLoadingTask>()
        .init_resource::<openworld::world::OwPreparedSlot>()
        .init_resource::<openworld::world::OwData>()
        .init_resource::<openworld::memory::OwMemoryLog>()
        .init_resource::<openworld::os::OsDownload>()
        .insert_resource(openworld::fetch::NetClient::start())
        .insert_resource(openworld::weather::WeatherClient::start())
        .init_resource::<openworld::weather::OwWeather>()
        .init_resource::<openworld::conditions::OwConditions>()
        .insert_resource(openworld::auto::AutoShots::from_env())
        .add_plugins(openworld::rt::ow_rt_plugins)
        .init_resource::<save::SaveNotice>()
        .insert_resource(track)
        .insert_resource(state)
        .insert_resource(settings)
        .insert_resource(routes)
        .insert_resource(trains)
        // Menu and pause menus.
        .add_systems(OnEnter(AppState::Menu), menu::enter_menu)
        .add_systems(Update, openworld::auto::auto_start)
        .add_systems(Update, poll_os_download)
        .add_systems(
            Update,
            openworld::auto::map_shot_tick.run_if(in_state(AppState::Menu)),
        )
        .add_systems(
            Update,
            openworld::auto::auto_shoot.run_if(in_state(AppState::Playing)),
        )
        .add_systems(OnExit(AppState::Menu), menu::exit_menu)
        .add_systems(OnEnter(AppState::Restarting), return_to_playing)
        .add_systems(OnEnter(AppState::Loading), start_loading)
        .add_systems(OnExit(AppState::Preparing), cleanup_loading)
        .add_systems(Update, poll_loading.run_if(in_state(AppState::Loading)))
        .add_systems(Update, animate_loading_spinner)
        .add_systems(
            Update,
            openworld::world::poll_openworld_loading.run_if(in_state(AppState::Loading)),
        )
        .add_systems(
            Update,
            (
                update_loading_label,
                world::stream_openrails_world,
                openworld::world::stream_initial_openworld,
                finish_preparing,
            )
                .chain()
                .run_if(in_state(AppState::Preparing)),
        )
        .add_systems(
            Update,
            (
                hud::toggle_ui_hidden.run_if(in_state(AppState::Playing)),
                hud::update_hud_visibility.run_if(in_state(AppState::Playing)),
                hud::update_message_line.run_if(in_state(AppState::Playing)),
                menu::update_button_colors,
                menu::update_pause_button_colors,
                menu::toggle_pause.run_if(in_state(AppState::Playing)),
                menu::pause_keys.run_if(in_state(AppState::Playing)),
                menu::sync_pause_ui.run_if(in_state(AppState::Playing)),
                menu::menu_keyboard.run_if(in_state(AppState::Menu)),
                openworld::ui::ensure_map_resources.run_if(in_state(AppState::Menu)),
                menu::refresh_menu.run_if(in_state(AppState::Menu)),
                openworld::ui::update_map_labels.run_if(in_state(AppState::Menu)),
                openworld::ui::update_map_buttons.run_if(in_state(AppState::Menu)),
                menu::update_menu_labels.run_if(menu::labels_visible),
            )
                .chain(),
        )
        .add_systems(
            Update,
            menu::driving_keys.run_if(in_state(AppState::Playing)),
        )
        .add_systems(
            Update,
            openworld::world::log_openworld_memory.run_if(in_state(AppState::Playing)),
        )
        .add_observer(menu::on_menu_activate)
        .add_observer(openworld::ui::on_map_activate)
        .add_systems(
            Update,
            (openworld::tiles::tile_frame, openworld::ui::map_frame)
                .chain()
                .run_if(in_state(AppState::Menu)),
        )
        // Session build. The loading screen stays up while the first world
        // tiles stream in one at a time.
        .add_systems(
            OnEnter(AppState::Preparing),
            (
                prepare_session,
                (
                    (world::setup_world, upscale::setup_upscale).chain(),
                    // Resolve the time and weather choice and seed the sky
                    // and materials before the world build spawns chunks.
                    openworld::sky::setup_ow_sky,
                    openworld::weather::setup_ow_weather,
                    openworld::world::setup_openworld,
                    train::spawn_train,
                    hud::setup_hud,
                    cab::setup_cab,
                    cabview::setup_cab_view,
                    environment::setup_environment,
                )
                    .chain(),
                tag_session_entities,
                (audio::setup_audio, graphics::setup_effects),
            )
                .chain(),
        )
        .add_systems(OnExit(AppState::Playing), cleanup_session)
        .add_systems(
            Update,
            (
                (
                    camera_input,
                    handle_driving_input,
                    drive::speed_limit_assist,
                    drive_train,
                    world::stream_world_window,
                    world::stream_world_scenery,
                    world::stream_openrails_world,
                    openworld::world::stream_openworld,
                    openworld::world::sway_vegetation,
                )
                    .chain(),
                (
                    upscale::update_upscale_target,
                    signals::update_signals,
                    signals::update_signal_lamps,
                    signals::update_signal_glow,
                    cabview::update_cab_view,
                    cab::update_cab,
                    cab::update_cab_controls,
                    cab::update_cab_light,
                    audio::update_audio,
                    sound_engine::update_sms_audio,
                    update_vehicle_transforms,
                    graphics::update_effects,
                    environment::environment_input,
                )
                    .chain(),
                (
                    openrails::route_sky::refresh_route_sky_weather,
                    environment::update_environment,
                    world::update_terrain_snow,
                    environment::apply_exposure,
                    graphics::update_track_weather,
                    world::animate_water,
                    world::follow_sky,
                    openrails::route_sky::update_route_sky_visuals,
                )
                    .chain(),
                (
                    camera::update_camera,
                    world::update_wind_sway,
                    hud::hud_input,
                    save::advance_clock,
                    hud::update_hud,
                )
                    .chain(),
            )
                .chain()
                .run_if(gameplay_active),
        )
        .run();
}

/// Window size: 1280x720 by default; `OW_WINDOW=1920x1080` or `2560x1440`
/// sets another size for frame-time measurements and proof shots.
fn window_resolution_from_env() -> WindowResolution {
    let fallback = (1280u32, 720u32);
    let parsed = std::env::var("OW_WINDOW").ok().and_then(|v| {
        let text = v.trim().to_ascii_lowercase();
        let (w, h) = text.split_once('x')?;
        let w: u32 = w.trim().parse().ok()?;
        let h: u32 = h.trim().parse().ok()?;
        if (640..=7680).contains(&w) && (360..=4320).contains(&h) {
            Some((w, h))
        } else {
            None
        }
    });
    let (w, h) = parsed.unwrap_or(fallback);
    WindowResolution::new(w, h)
}

/// Load the selected route and reset the train for a new driving session.
fn prepare_session(
    mut settings: ResMut<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut track: ResMut<TrackPath>,
    mut state: ResMut<TrainState>,
    mut rig: ResMut<CameraRig>,
    mut pending: ResMut<save::PendingLoad>,
    mut clock: ResMut<save::SessionClock>,
    mut notice: ResMut<save::SaveNotice>,
    mut session_world: SessionWorldRefs,
    mut reload: ResMut<train::ReloadKeep>,
    mut preloaded: ResMut<PreloadedRouteSlot>,
    mut start_notice: StartNoticeRefs,
    mut ow_slot: ResMut<openworld::world::OwPreparedSlot>,
    mut ow_data: ResMut<openworld::world::OwData>,
    kind: Res<openworld::SessionKind>,
) {
    let scenery = &mut session_world.scenery;
    let folder = &mut session_world.folder;
    let terrain_tiles = &mut session_world.terrain_tiles;
    let world_index = &mut session_world.world_index;
    let sigcfg = &mut session_world.sigcfg;
    let cab_missing = &mut start_notice.cab_missing;
    let message = &mut start_notice.message;
    notice.0.clear();
    message.clear();
    cab_missing.0 = false;
    let resuming = pending.0.take();
    let route_index = resuming
        .as_ref()
        .and_then(|data| {
            routes
                .routes
                .iter()
                .position(|route| route.name == data.route_name)
                .or_else(|| (data.route_index < routes.routes.len()).then_some(data.route_index))
        })
        .unwrap_or(settings.selected_route);
    // Scenery objects to draw for this route (OpenRails world files only).
    content::clear("Scenery");
    content::clear("Shapes");
    content::clear("Textures");
    content::clear("Terrain");
    if *kind == openworld::SessionKind::OpenWorld {
        // Open World session: the route and the prepared corridor data come
        // from the map screen's Start Driving, not from the route catalog.
        if let Some(mut data) = ow_slot.0.take() {
            if let Some(loaded_track) = data.track.take() {
                *track = loaded_track;
            }
            folder.0 = None;
            **scenery = openrails::SceneryItems(Vec::new());
            terrain_tiles.0 = None;
            **world_index = world::RouteWorldIndex::default();
            sigcfg.0 = None;
            reload.0 = None;
            let train = &trains
                .trains
                .get(settings.selected_train)
                .unwrap_or(&trains.trains[0])
                .spec;
            info!(
                "Open World session: {} ({}) by {} - {} train(s) on route, {}",
                track.name,
                track.description,
                data.route_name,
                trains.trains.len(),
                train.name
            );
            content::info(
                "Session",
                format!("start route: {} (Open World)", track.name),
            );
            ow_data.prepared = Some(data);
            *state = TrainState::new(track.length, train.clone());
            *rig = CameraRig::default();
            rig.mode = camera::CameraMode::Cab;
            state.s_front = (30.0_f32).clamp(state.lower_bound().min(track.length), track.length);
            return;
        }
        warn!("Open World: no prepared route data at session start");
    }
    let use_preloaded = preloaded
        .0
        .as_ref()
        .is_some_and(|p| p.route_index == route_index);
    if use_preloaded {
        let data = preloaded.0.take().unwrap();
        *track = data.track;
        **scenery = openrails::SceneryItems(data.scenery);
        folder.0 = data.folder;
        terrain_tiles.0 = data.terrain;
        **world_index = data.world_index;
        sigcfg.0 = data.sigcfg;
        info!(
            "Starting on preloaded route: {} ({}) - {} switch(es), {} signal(s), switches set to branch: {:?}",
            track.name,
            track.description,
            track.switches.len(),
            track.signals.len(),
            settings.branch_switches
        );
    } else {
        match routes.load_track_with(route_index, &settings.branch_switches) {
            Ok(loaded) => {
                info!(
                    "Starting on route: {} ({}) - {} switch(es), {} signal(s), switches set to branch: {:?}",
                    loaded.name,
                    loaded.description,
                    loaded.switches.len(),
                    loaded.signals.len(),
                    settings.branch_switches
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
        let mut scenery_items = Vec::new();
        folder.0 = None;
        if let Some(route) = routes.routes.get(route_index) {
            if let RouteSource::OpenRails(route_folder) = &route.source {
                scenery_items = openrails::world_scenery(route_folder);
                openrails::align_scenery(&track, &mut scenery_items);
                folder.0 = Some(route_folder.clone());
                info!(
                    "OpenRails world: {} scenery object(s) found in {}",
                    scenery_items.len(),
                    route_folder.display()
                );
            }
        }
        **scenery = openrails::SceneryItems(scenery_items);
        terrain_tiles.0 = folder
            .0
            .as_ref()
            .and_then(|route_folder| openrails::load_terrain_tiles(route_folder, &track));
        **world_index = world::RouteWorldIndex::default();
        sigcfg.0 = None;
        if let Some(route_folder) = folder.0.as_ref() {
            let indexed = track.world_anchor.is_some()
                && terrain_tiles
                    .0
                    .as_ref()
                    .is_some_and(|tiles| !tiles.tile_files.is_empty());
            if indexed {
                world_index.files = openrails::world_tile_files(route_folder)
                    .into_iter()
                    .collect();
                world_index.road_shapes = openrails::load_road_shapes(route_folder);
                world_index.track_shapes = openrails::load_track_shapes(route_folder);
                sigcfg.0 = openrails::load_sigcfg(route_folder);
            }
        }
    }
    content::info("Session", format!("start route: {}", track.name));
    if let Some(tiles) = terrain_tiles.0.as_ref() {
        info!(
            "OpenRails terrain: indexed {} real .t tile(s) ({} loaded now), base height {:.1} m",
            tiles.tile_files.len(),
            tiles.tiles.len(),
            tiles.base_y
        );
    }
    if let Some(data) = resuming {
        let train_index = trains
            .trains
            .iter()
            .position(|train| train.name == data.train_name)
            .unwrap_or(data.train_index)
            .min(trains.trains.len().saturating_sub(1));
        *state = TrainState::new(track.length, trains.trains[train_index].spec.clone());
        *rig = CameraRig::default();
        match data.apply(&mut state, &mut rig) {
            Ok(()) => {
                data.apply_settings(&mut settings);
                clock.elapsed_s = data.in_game_time_s;
                info!("Resumed session: {}", data.summary());
                return;
            }
            Err(error) => {
                warn!("Saved session could not be applied ({error}); starting a new session");
                notice.0 = format!("Saved session refused: {error}");
            }
        }
    }
    let train = &trains
        .trains
        .get(settings.selected_train)
        .unwrap_or(&trains.trains[0])
        .spec;
    info!("Selected train: {} ({})", train.name, train.number);
    // A consist without a cab vehicle has no cab view. The notice goes on
    // the single message line when the session starts, not in a pop-up.
    cab_missing.0 = !train.vehicles.iter().any(|v| v.kind.has_cab());
    if cab_missing.0 {
        info!("Cab not found for {}", train.name);
    }
    *state = TrainState::new(track.length, train.clone());
    *rig = CameraRig::default();
    if let Some(keep) = reload.0.take() {
        // Live switch change: stay at the same place, speed and controls.
        state.s_front = keep
            .s_front
            .clamp(state.lower_bound().min(track.length), track.length);
        state.speed_mps = keep.speed_mps;
        state.throttle = keep.throttle;
        state.brake = keep.brake;
        state.reverser = keep.reverser;
        info!(
            "Live switch change applied: route rebuilt, train stays at {:.0} m",
            state.s_front
        );
        return;
    }
    match settings.drive_mode {
        drive::DriveMode::Explore => {
            drive::apply_explore_start(
                &mut state,
                &track,
                settings.explore_start,
                settings.explore_reverse,
            );
            info!(
                "Drive mode: Explore Route, {} ({})",
                drive::start_label(settings.explore_start),
                if settings.explore_reverse {
                    "reverse"
                } else {
                    "forward"
                }
            );
        }
        drive::DriveMode::Timetable => {
            // Stub: no timetable is loaded and nothing forces a schedule.
            info!("Drive mode: Timetable (stub), 0 entries: free driving, no schedule enforced");
        }
    }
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
    mut clock: ResMut<save::SessionClock>,
    mut hud: ResMut<hud::HudState>,
    mut ow_data: ResMut<openworld::world::OwData>,
) {
    for entity in &entities {
        commands.entity(entity).try_despawn();
    }
    openworld::world::cleanup_openworld(ow_data);
    commands.remove_resource::<cab::CabScene>();
    commands.remove_resource::<cabview::OpenRailsCab>();
    commands.remove_resource::<signals::SignalMaterials>();
    commands.remove_resource::<sound_engine::SmsAudio>();
    commands.remove_resource::<hud::MiniMapGeom>();
    paused.0 = false;
    clock.elapsed_s = 0.0;
    *hud = hud::HudState::default();
}

fn return_to_playing(mut next: ResMut<NextState<AppState>>) {
    next.set(AppState::Preparing);
}

/// Refresh the loading screen text and bar from the shared progress value.
fn update_loading_label(
    task: Res<LoadingTask>,
    kind: Res<openworld::SessionKind>,
    mut labels: Query<&mut Text, With<LoadingText>>,
    mut fills: Query<&mut Node, With<LoadingFill>>,
) {
    if *kind == openworld::SessionKind::OpenWorld {
        return;
    }
    if let Ok(p) = task.progress.lock() {
        set_loading_ui(&p, &mut labels, &mut fills);
    }
}

/// Keep the loading screen up while the first tiles load. Enter the driving
/// session only when those tiles are spawned and the first frame is ready.
#[allow(clippy::too_many_arguments)]
fn finish_preparing(
    stream: Res<world::WorldStream>,
    kind: Res<openworld::SessionKind>,
    task: Res<LoadingTask>,
    mut ow_data: ResMut<openworld::world::OwData>,
    cab_missing: Res<CabMissing>,
    mut message_line: ResMut<hud::MessageLine>,
    mut labels: Query<&mut Text, With<LoadingText>>,
    mut fills: Query<&mut Node, With<LoadingFill>>,
    mut ui: ResMut<openworld::map::OpenWorldUi>,
    mut screen: ResMut<menu::MenuScreen>,
    mut dirty: ResMut<menu::MenuDirty>,
    mut next: ResMut<NextState<AppState>>,
) {
    if *kind == openworld::SessionKind::OpenWorld {
        let total = ow_data.initial_total;
        let left = ow_data.initial_indices.len();
        let problem = if let Some(err) = ow_data.chunk_error.clone() {
            Some(format!(
                "Could not load the world: a map chunk failed to build ({err}). Check the log for details."
            ))
        } else if total == 0 {
            Some(
                "Could not load the world: no map chunks were ready for the start of this route. Check your internet connection and try again."
                    .to_string(),
            )
        } else if left > 0 {
            let started = *ow_data
                .loading_wait_started
                .get_or_insert_with(std::time::Instant::now);
            if started.elapsed() >= std::time::Duration::from_secs(90) {
                Some(
                    "Could not load the world: the first map chunks did not finish in time. Check your internet connection and try again."
                        .to_string(),
                )
            } else {
                None
            }
        } else {
            None
        };
        if let Some(problem) = problem {
            error!("Open World loading stopped: {problem}");
            openworld::proof_load(
                "load.stopped",
                &ow_data.route_name,
                &ow_data.route_name,
                std::time::Instant::now(),
                Err(problem.clone()),
            );
            ow_data.chunk_error = None;
            ow_data.initial_indices.clear();
            ui.fail_start(problem);
            *screen = menu::MenuScreen::OpenWorldMap;
            dirty.0 = true;
            next.set(AppState::Menu);
            return;
        }
        if total > 0 && left > 0 {
            let done = total.saturating_sub(left).min(total);
            let progress = LoadingProgress::measured("Loading world chunks", done, total);
            if let Ok(mut p) = task.progress.lock() {
                *p = progress.clone();
            }
            set_loading_ui(&progress, &mut labels, &mut fills);
            return;
        }
    }
    if stream.initial {
        let total = stream.initial_total.max(1);
        let progress = LoadingProgress::measured(
            "Loading route tiles",
            stream.initial_loaded.min(total),
            total,
        );
        if let Ok(mut p) = task.progress.lock() {
            *p = progress.clone();
        }
        set_loading_ui(&progress, &mut labels, &mut fills);
        return;
    }
    if *kind != openworld::SessionKind::OpenWorld {
        if let Ok(mut p) = task.progress.lock() {
            *p = LoadingProgress::stage("Ready");
        }
    }
    set_loading_ui(&LoadingProgress::stage("Ready"), &mut labels, &mut fills);
    if cab_missing.0 {
        message_line.show(
            "Route ready.  Cab not found for this train - using chase view.",
            9.0,
        );
    } else {
        message_line.show("Route ready", 8.0);
    }
    openworld::timing("Route ready: first frame built, entering driving session");
    info!("Route ready: first frame built, entering driving session");
    if *kind == openworld::SessionKind::OpenWorld {
        openworld::proof_load(
            "load.ready",
            &ow_data.route_name,
            &ow_data.route_name,
            std::time::Instant::now(),
            Ok(format!(
                "initial_chunks={} route={}",
                ow_data.initial_total, ow_data.route_name
            )),
        );
    }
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
fn drive_train(
    time: Res<Time>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    mut state: ResMut<TrainState>,
) {
    let dt = time.delta_secs().min(0.1);
    if dt <= 0.0 {
        return;
    }
    // Weather affects wheel/rail adhesion and curve resistance with the
    // OpenRails Curtius-Kniffler and weather-factor formula.
    let weather = match settings.weather {
        settings::Weather::Clear => physics::Weather::Clear,
        settings::Weather::Rain => physics::Weather::Rain,
        settings::Weather::Fog => physics::Weather::Fog,
        settings::Weather::Snow => physics::Weather::Snow,
    };
    state.runtime.weather = weather;
    state.runtime.wagon_friction = physics::wagon_friction_coefficient(state.speed_mps, weather);
    step_physics_on_track(&mut state, &track, dt);
}
