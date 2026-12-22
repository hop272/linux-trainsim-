//! The 3D world: sky, sun, fog, textured terrain and track, scenery and plants.
//!
//! Everything is generated in code. PBR textures (base colour and normal
//! maps) come from `graphics.rs`. The quality setting changes shadowing,
//! fog distance, tree and bush counts, and the texture size.

use bevy::ecs::system::SystemParam;
use bevy::math::Affine2;
use bevy::{
    asset::RenderAssetUsages,
    light::{CascadeShadowConfigBuilder, NotShadowCaster},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::{
    graphics::{self, Textures},
    openrails,
    openrails::shapes::{self, ShapeData},
    route::TrackPath,
    settings::{Quality, Settings},
    signals,
};

/// Route folder on disk when the running route is an OpenRails route.
#[derive(Resource, Default, Debug, Clone)]
pub struct RouteFolder(pub Option<std::path::PathBuf>);

/// Real OpenRails `.t` terrain tiles of the running route, when it has them.
#[derive(Resource, Default)]
pub struct RouteTerrain(pub Option<openrails::TerrainTiles>);

/// Marks the real terrain tile meshes of the current window.
#[derive(Component)]
pub struct RouteTerrainRoot;

/// Perspective projection that mirrors clip-space X.
///
/// OpenRails draws the MSTS world in a right-handed XNA frame by negating Z
/// on every position and rotation, and keeps shape UVs as authored. This game
/// keeps the raw MSTS frame for simulation and track geometry. A view-space
/// reflection across the camera's right axis gives the same image as the
/// OpenRails Z flip for every camera pose, with no change to world data.
#[derive(Debug, Clone)]
pub(crate) struct OpenRailsProjection {
    pub inner: PerspectiveProjection,
}

fn mirror_clip_x(mut clip: Mat4) -> Mat4 {
    // Negate row 0 of the matrix so clip-space X is mirrored.
    clip.x_axis.x = -clip.x_axis.x;
    clip.y_axis.x = -clip.y_axis.x;
    clip.z_axis.x = -clip.z_axis.x;
    clip.w_axis.x = -clip.w_axis.x;
    clip
}

impl bevy::camera::CameraProjection for OpenRailsProjection {
    fn get_clip_from_view(&self) -> Mat4 {
        mirror_clip_x(self.inner.get_clip_from_view())
    }

    fn get_clip_from_view_for_sub(&self, sub_view: &bevy::camera::SubCameraView) -> Mat4 {
        mirror_clip_x(self.inner.get_clip_from_view_for_sub(sub_view))
    }

    fn update(&mut self, width: f32, height: f32) {
        self.inner.update(width, height);
    }

    fn far(&self) -> f32 {
        self.inner.far()
    }

    fn get_frustum_corners(&self, z_near: f32, z_far: f32) -> [Vec3A; 8] {
        let mut corners = self.inner.get_frustum_corners(z_near, z_far);
        for corner in &mut corners {
            corner.x = -corner.x;
        }
        corners
    }
}

/// Haze colour shared by the clear colour, the fog and the horizon.
pub fn sky_color() -> Color {
    Color::srgb(0.72, 0.80, 0.86)
}

#[derive(Component)]
pub struct MainCamera;

#[derive(Component)]
pub struct SkyDome;

/// The sun (or moon) light, moved and coloured by `environment`.
#[derive(Component)]
pub struct SunLight;

/// A lamp head that lights up at night.
#[derive(Component)]
pub struct LampHead;

/// Shared material for all lineside and station lamp heads.
#[derive(Resource)]
pub struct NightLamp {
    pub head: Handle<StandardMaterial>,
}

/// Marks the procedural geometry of the current window along the track, so
/// `stream_world_window` can remove it and build the next window.
#[derive(Component)]
pub struct RouteWindow;

/// Centre of the window of track that currently has procedural geometry.
#[derive(Resource, Default, Debug)]
pub struct WorldWindow {
    pub center: f32,
    pub built: bool,
}

/// Procedural textures kept so a new window can reuse the same materials.
#[derive(Resource)]
pub struct WorldTextures(pub Textures);

/// Track materials of the current window, adjusted for wet weather.
#[derive(Resource, Clone)]
pub struct TrackMaterials {
    pub ballast: Handle<StandardMaterial>,
    pub rail: Handle<StandardMaterial>,
    pub rail_head: Handle<StandardMaterial>,
    pub sleeper: Handle<StandardMaterial>,
}

/// Marks water surface meshes so their ripples move each frame.
#[derive(Component)]
pub struct RouteWater;

/// Gentle wind sway for trees and bushes. The sway only tilts the root, so
/// it costs no extra draw calls.
#[derive(Component)]
pub struct WindSway {
    pub base: Quat,
    pub phase: f32,
    pub amplitude: f32,
}

/// Sway vegetation in the wind. Low quality halves the movement.
pub fn update_wind_sway(
    time: Res<Time>,
    settings: Res<Settings>,
    mut plants: Query<(&WindSway, &mut Transform)>,
) {
    let t = time.elapsed_secs();
    let quality_scale = if settings.quality == Quality::Low {
        0.45
    } else {
        1.0
    };
    for (sway, mut transform) in &mut plants {
        let amp = sway.amplitude * quality_scale;
        let gust = 0.65 + 0.35 * (t * 0.37 + sway.phase * 0.21).sin();
        let pitch = ((t * 1.35 + sway.phase).sin() * 0.013
            + (t * 2.9 + sway.phase * 1.7).sin() * 0.005)
            * amp
            * gust;
        let roll = ((t * 1.72 + sway.phase * 0.6).cos() * 0.010
            + (t * 3.3 + sway.phase * 1.3).sin() * 0.004)
            * amp
            * gust;
        transform.rotation = sway.base * Quat::from_euler(EulerRot::XYZ, pitch, 0.0, roll);
    }
}

/// Parsed `.s` shapes (one mesh and material per shape material group) kept
/// between scenery windows. `None` means the shape could not be read.
#[derive(Resource, Default)]
pub struct ShapeCache(pub HashMap<String, Option<crate::world::openrails_scenery::ShapeParts>>);

/// Index of the route `.w` world tiles (file names only), plus road shape IDs.
#[derive(Resource, Default, Debug, Clone)]
pub struct RouteWorldIndex {
    pub files: HashMap<(i32, i32), PathBuf>,
    pub road_shapes: HashMap<u32, String>,
    pub track_shapes: HashMap<u32, String>,
}

/// Parsed `sigcfg.dat` of the running route, when it has one.
#[derive(Resource, Default)]
pub struct RouteSigConfig(pub Option<crate::openrails::SigConfig>);

/// Index of route texture files by lower-case file name.
#[derive(Resource, Default)]
pub struct RouteTextureIndex(pub HashMap<String, PathBuf>);

/// Asset and terrain-cache handles used while building route scenery.
/// Grouped into one `SystemParam` so the setup/stream systems stay inside
/// Bevy's parameter-count limit.
#[derive(SystemParam)]
pub struct WorldBuildAssets<'w> {
    pub meshes: ResMut<'w, Assets<Mesh>>,
    pub materials: ResMut<'w, Assets<StandardMaterial>>,
    pub terrain_materials: ResMut<'w, Assets<crate::terrain_overlay::TerrainMaterial>>,
    pub images: ResMut<'w, Assets<Image>>,
    pub mat_cache: ResMut<'w, TerrainMaterialCache>,
    pub tex_index: ResMut<'w, RouteTextureIndex>,
}

/// Cached composited terrain materials (base + overlay) shared by tiles.
#[derive(Resource, Default)]
pub struct TerrainMaterialCache {
    pub entries: HashMap<String, TerrainMatEntry>,
    pub generation: u64,
    pub fallback: Option<Handle<crate::terrain_overlay::TerrainMaterial>>,
    /// Shared OpenRails `microtex` detail overlay for every terrain shader.
    pub overlay_image: Option<Handle<Image>>,
    /// Shared water materials: one per `world_water_layer` of the route `.env`.
    pub water_layers: Vec<(f32, Handle<StandardMaterial>)>,
    /// Shared snow microtexture from the route TERRTEX/SNOW folder.
    pub overlay_snow_image: Option<Handle<Image>>,
    /// Route TERRTEX/SNOW texture files by lower-case file name.
    pub snow_index: HashMap<String, PathBuf>,
    /// Snow base textures cached by source texture name.
    pub snow_base_images: HashMap<String, Handle<Image>>,
    pub snow_fallback_image: Option<Handle<Image>>,
    pub fallback_day_image: Option<Handle<Image>>,
    /// Every terrain material whose snow amount follows the weather live.
    pub snow_mats: Vec<Handle<crate::terrain_overlay::TerrainMaterial>>,
    pub snow_active: bool,
}

pub struct TerrainMatEntry {
    pub mat: Handle<crate::terrain_overlay::TerrainMaterial>,
    pub image: Handle<Image>,
    pub snow_image: Handle<Image>,
    pub last_used: u64,
}

/// One streamed world tile: terrain meshes, scenery, roads and signals.
#[derive(Default)]
pub struct StreamedTile {
    pub terrain: Vec<Entity>,
    pub scenery: Vec<Entity>,
    pub tracks: Vec<Entity>,
    pub roads: Vec<Entity>,
    pub signals: Vec<Entity>,
    pub mat_keys: Vec<String>,
}

/// State of the on-demand world streaming around the train.
#[derive(Resource, Default)]
pub struct WorldStream {
    pub tiles: HashMap<(i32, i32), StreamedTile>,
    pub built: bool,
    pub last_log_s: f32,
    /// True while the first window of tiles loads behind the loading screen.
    pub initial: bool,
    pub initial_total: usize,
    pub initial_loaded: usize,
    pub initial_done: bool,
}

/// Marks the scenery roots of the current scenery window.
#[derive(Component)]
pub struct SceneryRoot;

/// Centre of the scenery window that is currently built.
#[derive(Resource, Default, Debug)]
pub struct SceneryWindow {
    pub center: f32,
    pub built: bool,
}

/// Lamp posts along the line and at the station. The lamp heads share one
/// material so `environment` can turn them on at night.

#[path = "world_build.rs"]
mod build;
#[path = "openrails/world_openrails.rs"]
mod openrails_scenery;
pub(crate) use openrails_scenery::plant_materials;
#[path = "world_util.rs"]
mod util;

use build::*;
pub use openrails_scenery::track_piece_rotation;
use openrails_scenery::*;
#[allow(unused_imports)]
use util::*;

#[cfg(test)]
#[path = "world_tests.rs"]
mod tests;

// --- Start-up ---------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn setup_world(
    mut commands: Commands,
    assets: WorldBuildAssets,
    track: Res<TrackPath>,
    state: Res<crate::train::TrainState>,
    settings: Res<Settings>,
    scenery: Res<openrails::SceneryItems>,
    folder: Res<RouteFolder>,
    mut shape_cache: ResMut<ShapeCache>,
    mut scenery_window: ResMut<SceneryWindow>,
    mut terrain: ResMut<RouteTerrain>,
    mut stream: ResMut<WorldStream>,
    world_index: Res<RouteWorldIndex>,
    kind: Res<crate::openworld::SessionKind>,
) {
    let WorldBuildAssets {
        mut meshes,
        mut materials,
        mut terrain_materials,
        mut images,
        mut mat_cache,
        mut tex_index,
    } = assets;
    let quality = settings.quality;
    stream.tiles.clear();
    stream.built = false;
    stream.last_log_s = f32::NEG_INFINITY;
    stream.initial_done = false;
    stream.initial_total = 0;
    stream.initial_loaded = 0;
    openrails_scenery::clear_shared_shape_materials();
    mat_cache.entries.clear();
    mat_cache.generation = 0;
    mat_cache.fallback = None;
    mat_cache.overlay_image = None;
    mat_cache.water_layers.clear();
    mat_cache.overlay_snow_image = None;
    mat_cache.snow_base_images.clear();
    mat_cache.snow_fallback_image = None;
    mat_cache.fallback_day_image = None;
    mat_cache.snow_mats.clear();
    mat_cache.snow_active = settings.weather == crate::settings::Weather::Snow;
    mat_cache.snow_index.clear();
    if let Some(folder) = folder.0.as_deref() {
        *tex_index = RouteTextureIndex(build_texture_index(folder));
        mat_cache.snow_index = build_snow_texture_index(folder);
    } else {
        tex_index.0.clear();
    }
    let streamed = folder.0.is_some()
        && track.world_anchor.is_some()
        && (!world_index.files.is_empty()
            || terrain
                .0
                .as_ref()
                .is_some_and(|tiles| !tiles.tile_files.is_empty()));
    stream.initial = streamed;
    info!(
        "Route: {} - {} (quality {})",
        track.name,
        track.description,
        quality.label()
    );

    let textures = graphics::make_textures(&mut images, quality);

    // Sun. Shadows cover the area around the player, not the whole route.
    let (cascades, maximum_distance) = match quality {
        Quality::Low => (1, 120.0),
        Quality::Medium => (3, 260.0),
        Quality::High => (4, 360.0),
    };
    commands.spawn((
        SunLight,
        DirectionalLight {
            color: Color::srgb(1.0, 0.95, 0.86),
            illuminance: 34_000.0,
            shadow_maps_enabled: quality != Quality::Low,
            ..default()
        },
        Transform::from_xyz(0.0, 60.0, 0.0)
            .looking_to(Vec3::new(-0.38, -0.62, 0.55).normalize(), Vec3::Y),
        CascadeShadowConfigBuilder {
            num_cascades: cascades,
            minimum_distance: 0.5,
            first_cascade_far_bound: 28.0,
            maximum_distance,
            overlap_proportion: 0.22,
            ..default()
        }
        .build(),
    ));

    // Procedural track, terrain and lineside items for the window around the
    // train. Built-in short routes fit in one window; long real routes are
    // streamed by `stream_world_window`. Open World builds its own world.
    if *kind == crate::openworld::SessionKind::OpenWorld {
        commands.insert_resource(WorldWindow {
            center: state.s_front,
            built: false,
        });
        commands.insert_resource(NightLamp {
            head: build::spawn_lamp_material(&mut materials),
        });
    } else {
        let window_center = state.s_front;
        let lamp_head = if terrain.0.is_some() {
            // A real route draws its own track shapes from the .w tiles; only
            // the lamp material is shared with the procedural window.
            build::spawn_lamp_material(&mut materials)
        } else {
            let fallback_ground = terrain_ron_material(
                &mut mat_cache,
                &mut terrain_materials,
                &mut images,
                &tex_index.0,
            );
            spawn_route_window(
                &mut commands,
                &mut meshes,
                &mut materials,
                &track,
                &textures,
                quality,
                window_center,
                false,
                fallback_ground,
            )
        };
        commands.insert_resource(WorldWindow {
            center: window_center,
            built: true,
        });
        commands.insert_resource(NightLamp { head: lamp_head });
        // Real routes with indexed world/terrain tiles are loaded on demand by
        // `stream_openrails_world` (already added to Update for this session).
        if !streamed {
            spawn_openrails_scenery(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut terrain_materials,
                &mut images,
                &track,
                &scenery.0,
                quality,
                folder.0.as_deref(),
                window_center,
                &mut shape_cache.0,
                terrain.0.as_ref(),
                &tex_index,
                &mut mat_cache,
            );
            spawn_route_terrain(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &track,
                terrain.0.as_ref(),
                &textures,
                folder.0.as_deref(),
                window_center,
                quality,
            );
        } else {
            info!(
                "OpenRails streaming: indexed {} world tile(s) and {} terrain tile(s); loading ahead on demand",
                world_index.files.len(),
                terrain.0.as_ref().map(|t| t.tile_files.len()).unwrap_or(0)
            );
        }
        scenery_window.center = window_center;
        scenery_window.built = !streamed;
    }
    // Signal models: procedural posts for built-in/sample routes, route
    // `.s` signal models and sigcfg lamp heads for streamed real routes.
    let signal_materials = signals::signal_materials(&mut materials);
    commands.insert_resource(signal_materials);
    if !streamed && *kind != crate::openworld::SessionKind::OpenWorld {
        let _ = signals::spawn_signal_posts(&mut commands, &mut meshes, &mut materials, &track);
        commands.insert_resource(signals::signal_materials(&mut materials));
    }

    // Route `.env` sky (dome, stars, clouds, sun and moon) when available,
    // else the procedural gradient sky dome. Both follow the camera.
    let _route_sky = crate::openrails::route_sky::setup_route_sky(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        folder.0.as_deref(),
        settings.weather,
        quality,
    );
    if !_route_sky {
        let sky_mat = graphics::sky_material(&mut materials, textures.sky.clone());
        let sky_mesh = meshes.add(Sphere::new(2300.0).mesh().uv(32, 18));
        commands.spawn((
            SkyDome,
            Mesh3d(sky_mesh),
            MeshMaterial3d(sky_mat),
            Transform::default(),
            NotShadowCaster,
        ));
    }
    commands.insert_resource(WorldTextures(textures));

    let fog = match quality {
        Quality::Low => (120.0, 1000.0),
        Quality::Medium => (240.0, 2000.0),
        Quality::High => (350.0, 3200.0),
    };
    let camera = commands
        .spawn((
            MainCamera,
            Camera3d::default(),
            bevy::camera::Exposure::SUNLIGHT,
            Msaa::Off,
            if quality != Quality::Low {
                bevy::light::ShadowFilteringMethod::Temporal
            } else {
                bevy::light::ShadowFilteringMethod::Gaussian
            },
            Projection::custom(OpenRailsProjection {
                inner: PerspectiveProjection {
                    fov: 52.0_f32.to_radians(),
                    near: 0.1,
                    far: 12_000.0,
                    ..default()
                },
            }),
            Transform::from_xyz(0.0, 8.0, -20.0).looking_at(Vec3::new(0.0, 2.0, 0.0), Vec3::Y),
            DistanceFog {
                color: sky_color(),
                falloff: FogFalloff::Linear {
                    start: fog.0,
                    end: fog.1,
                },
                ..default()
            },
        ))
        .id();

    // Temporal anti-aliasing runs on the internal camera before FSR upscales
    // the frame. It is on for Medium and High; Low stays on plain FSR 1 so
    // weak machines keep a smooth frame rate.
    if quality != Quality::Low {
        commands
            .entity(camera)
            .insert(bevy::anti_alias::taa::TemporalAntiAliasing::default());
    }
    info!(
        "Anti-aliasing: FSR 1 EASU+RCAS with temporal AA {}",
        if quality != Quality::Low {
            "on (Medium/High)"
        } else {
            "off (Low)"
        }
    );

    // Ray-traced screen-space effects, scaled by the quality preset.
    //  - contact shadows: short ray march under wheels and wagons
    //  - SSAO: ray-marched ambient occlusion in track, ballast and car gaps
    //  - SSR: reflection ray march on wet rail heads, steel and water
    // The sun still uses cascaded shadow maps; these add the detail that
    // shadow maps miss close to the train.
    let rt_level = quality.ray_tracing_level();
    if rt_level == 0 {
        commands.entity(camera).insert(bevy::pbr::ContactShadows {
            linear_steps: 8,
            thickness: 0.2,
            length: 1.0,
        });
    } else {
        let high = rt_level >= 2;
        commands.entity(camera).insert((
            bevy::pbr::ContactShadows {
                linear_steps: if high { 24 } else { 14 },
                thickness: if high { 0.35 } else { 0.25 },
                length: if high { 2.0 } else { 1.4 },
            },
            bevy::pbr::ScreenSpaceAmbientOcclusion {
                quality_level: if high {
                    bevy::pbr::ScreenSpaceAmbientOcclusionQualityLevel::Medium
                } else {
                    bevy::pbr::ScreenSpaceAmbientOcclusionQualityLevel::Low
                },
                radius: if high { 1.8 } else { 1.4 },
                constant_object_thickness: if high { 0.6 } else { 0.5 },
            },
            bevy::pbr::ScreenSpaceReflections {
                linear_steps: if high { 14 } else { 8 },
                bisection_steps: if high { 4 } else { 3 },
                thickness: if high { 0.5 } else { 0.35 },
                ..default()
            },
        ));
    }
    info!(
        "Ray tracing effects: level {rt_level} (sun cascade shadows, contact shadows{}{})",
        if rt_level > 0 { ", SSAO" } else { "" },
        if rt_level > 0 { ", SSR" } else { "" }
    );
}

/// Rebuild the procedural world window when the train has driven far enough
/// from the centre of the built window. Short routes keep all geometry.
#[allow(clippy::too_many_arguments)]
pub fn stream_world_window(
    mut commands: Commands,
    assets: WorldBuildAssets,
    track: Res<TrackPath>,
    state: Res<crate::train::TrainState>,
    settings: Res<Settings>,
    textures: Res<WorldTextures>,
    terrain: Res<RouteTerrain>,
    mut window: ResMut<WorldWindow>,
    old: Query<Entity, With<RouteWindow>>,
    kind: Res<crate::openworld::SessionKind>,
) {
    if *kind == crate::openworld::SessionKind::OpenWorld {
        return;
    }
    let WorldBuildAssets {
        mut meshes,
        mut materials,
        mut terrain_materials,
        mut images,
        mut mat_cache,
        mut tex_index,
    } = assets;
    if !window.built || track.length <= WINDOW_BACK_M + WINDOW_AHEAD_M {
        return;
    }
    if (state.s_front - window.center).abs() < WINDOW_SHIFT_M {
        return;
    }
    for entity in &old {
        commands.entity(entity).try_despawn();
    }
    let center = state.s_front;
    if terrain.0.is_none() {
        let fallback_ground = terrain_ron_material(
            &mut mat_cache,
            &mut terrain_materials,
            &mut images,
            &tex_index.0,
        );
        spawn_route_window(
            &mut commands,
            &mut meshes,
            &mut materials,
            &track,
            &textures.0,
            settings.quality,
            center,
            false,
            fallback_ground,
        );
    }
    window.center = center;
}

/// Rebuild the OpenRails scenery window when the train has driven far enough
/// from its centre. Sample routes without a `.tdb` anchor keep every object.
#[allow(clippy::too_many_arguments)]
pub fn stream_world_scenery(
    mut commands: Commands,
    assets: WorldBuildAssets,
    track: Res<TrackPath>,
    state: Res<crate::train::TrainState>,
    settings: Res<Settings>,
    scenery: Res<openrails::SceneryItems>,
    folder: Res<RouteFolder>,
    terrain: Res<RouteTerrain>,
    textures: Res<WorldTextures>,
    mut shape_cache: ResMut<ShapeCache>,
    mut window: ResMut<SceneryWindow>,
    old: Query<Entity, With<SceneryRoot>>,
    old_terrain: Query<Entity, With<RouteTerrainRoot>>,
) {
    let WorldBuildAssets {
        mut meshes,
        mut materials,
        mut terrain_materials,
        mut images,
        mut mat_cache,
        mut tex_index,
    } = assets;
    if !window.built || track.world_anchor.is_none() {
        return;
    }
    if (state.s_front - window.center).abs() < WINDOW_SHIFT_M {
        return;
    }
    for entity in &old {
        commands.entity(entity).try_despawn();
    }
    for entity in &old_terrain {
        commands.entity(entity).try_despawn();
    }
    let center = state.s_front;
    spawn_openrails_scenery(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut terrain_materials,
        &mut images,
        &track,
        &scenery.0,
        settings.quality,
        folder.0.as_deref(),
        center,
        &mut shape_cache.0,
        terrain.0.as_ref(),
        &tex_index,
        &mut mat_cache,
    );
    spawn_route_terrain(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        &track,
        terrain.0.as_ref(),
        &textures.0,
        folder.0.as_deref(),
        center,
        settings.quality,
    );
    window.center = center;
}

/// Keep the sky dome centred on the camera.
pub fn follow_sky(
    cameras: Query<&Transform, With<MainCamera>>,
    mut skies: Query<&mut Transform, (With<SkyDome>, Without<MainCamera>)>,
) {
    let Ok(camera) = cameras.single() else {
        return;
    };
    for mut sky in &mut skies {
        sky.translation = camera.translation;
    }
}

/// Move the water ripple normal map so route water surfaces flow gently.
pub fn animate_water(
    time: Res<Time>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    water: Query<&MeshMaterial3d<StandardMaterial>, With<RouteWater>>,
) {
    let t = time.elapsed_secs();
    for handle in &water {
        if let Some(mut mat) = materials.get_mut(&handle.0) {
            let flow_a = t * 0.035;
            let flow_b = t * 0.021;
            mat.uv_transform = Affine2::from_scale_angle_translation(
                Vec2::new(0.11, 0.09),
                0.18 * (t * 0.05).sin(),
                Vec2::new(flow_a, flow_b),
            );
        }
    }
}

// --- On-demand OpenRails world streaming -----------------------------------

#[derive(SystemParam)]
pub struct StreamAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    terrain_materials: ResMut<'w, Assets<crate::terrain_overlay::TerrainMaterial>>,
    images: ResMut<'w, Assets<Image>>,
    textures: Res<'w, WorldTextures>,
    shape_cache: ResMut<'w, ShapeCache>,
    mat_cache: ResMut<'w, TerrainMaterialCache>,
    tex_index: Res<'w, RouteTextureIndex>,
    sig_cfg: Res<'w, RouteSigConfig>,
    sig_mats: Res<'w, signals::SignalMaterials>,
}

#[derive(SystemParam)]
pub struct StreamRefs<'w> {
    track: ResMut<'w, TrackPath>,
    state: Res<'w, crate::train::TrainState>,
    settings: Res<'w, Settings>,
    folder: Res<'w, RouteFolder>,
    terrain: ResMut<'w, RouteTerrain>,
    world_index: Res<'w, RouteWorldIndex>,
    stream: ResMut<'w, WorldStream>,
    route_sky: Option<Res<'w, crate::openrails::route_sky::RouteSkyState>>,
}

/// Load terrain and scenery tiles ahead of the train in the direction of
/// travel, and free them again behind it with a buffer. World `.w` files are
/// read one tile at a time; terrain `.t` heights are read one tile at a time.
/// Nothing from the whole route is held in memory or drawn up front.
#[allow(clippy::too_many_arguments)]
pub fn stream_openrails_world(
    mut commands: Commands,
    mut assets: StreamAssets,
    mut refs: StreamRefs,
) {
    let StreamRefs {
        mut track,
        state,
        settings,
        folder,
        mut terrain,
        world_index,
        mut stream,
        route_sky,
    } = refs;
    let water_layers: Vec<crate::openrails::route_sky::RouteWaterLayer> = route_sky
        .as_ref()
        .and_then(|sky| sky.environment.as_ref())
        .map(|env| env.water_layers.clone())
        .unwrap_or_default();
    let StreamAssets {
        mut meshes,
        mut materials,
        mut terrain_materials,
        mut images,
        textures,
        mut shape_cache,
        mut mat_cache,
        tex_index,
        sig_cfg,
        sig_mats,
    } = assets;

    if folder.0.is_none() || track.world_anchor.is_none() {
        return;
    }
    let has_terrain = terrain
        .0
        .as_ref()
        .is_some_and(|tiles| !tiles.tile_files.is_empty());
    if world_index.files.is_empty() && !has_terrain {
        return;
    }
    let quality = settings.quality;
    let track_len = track.length;
    let s_front = state.s_front.clamp(0.0, track_len);
    let direction = if state.speed_mps.abs() > 0.2 {
        if state.speed_mps > 0.0 { 1.0 } else { -1.0 }
    } else if state.reverser == crate::train::Reverser::Reverse {
        -1.0
    } else {
        1.0
    };
    // Buffer ahead and behind the train. Tile files are loaded when their
    // centre is within TILE_LOAD_RADIUS_M of any track point in this window.
    const TILE_LOAD_RADIUS_M: f32 = 3600.0;
    let ahead = SCENERY_AHEAD_M + 900.0;
    let behind = SCENERY_BACK_M + 300.0;
    let (s_start, s_end) = if direction > 0.0 {
        (
            (s_front - behind).clamp(0.0, track_len),
            (s_front + ahead).clamp(0.0, track_len),
        )
    } else {
        (
            (s_front + ahead).clamp(0.0, track_len),
            (s_front - behind).clamp(0.0, track_len),
        )
    };
    let span = (s_end - s_start).abs();
    let sample_count = ((span / 100.0).ceil() as usize).max(1);
    let mut real_samples: Vec<[f32; 2]> = Vec::with_capacity(sample_count + 1);
    for i in 0..=sample_count {
        let t = i as f32 / sample_count as f32;
        let s = s_start + (s_end - s_start) * t;
        let real = openrails::real_point_at_s(&track, s).unwrap_or_else(|| {
            let p = track.sample(s).position;
            terrain
                .0
                .as_ref()
                .map(|tiles| tiles.real_from_game(p.x, p.z))
                .unwrap_or([p.x, p.z])
        });
        real_samples.push(real);
    }

    // Desired tiles: every 2048 m tile whose centre is near the track window.
    let mut desired: HashSet<(i32, i32)> = HashSet::new();
    for p in &real_samples {
        let kx = ((p[0] + 1024.0) / 2048.0).floor() as i32;
        let kz = ((p[1] + 1024.0) / 2048.0).floor() as i32;
        for ox in -2..=2 {
            for oz in -2..=2 {
                let key = (kx + ox, kz + oz);
                let cx = key.0 as f32 * 2048.0;
                let cz = key.1 as f32 * 2048.0;
                if real_samples.iter().any(|q| {
                    let dx = q[0] - cx;
                    let dz = q[1] - cz;
                    dx * dx + dz * dz <= TILE_LOAD_RADIUS_M * TILE_LOAD_RADIUS_M
                }) {
                    desired.insert(key);
                }
            }
        }
    }
    // Also keep any already loaded tile while it is within a small buffer
    // beyond the window, so tiles do not flicker at the edge.
    let mut desired_list: Vec<(i32, i32)> = desired.iter().copied().collect();
    desired_list.sort();

    // Unload tiles that dropped out of the window (behind the train).
    let loaded: Vec<(i32, i32)> = stream.tiles.keys().copied().collect();
    let mut changed = false;
    let mut unloaded = 0usize;
    for key in loaded {
        if desired.contains(&key) {
            continue;
        }
        if let Some(tile) = stream.tiles.remove(&key) {
            for e in tile
                .terrain
                .into_iter()
                .chain(tile.scenery)
                .chain(tile.tracks)
                .chain(tile.roads)
                .chain(tile.signals)
            {
                commands.entity(e).try_despawn();
            }
            if let Some(tiles) = terrain.0.as_mut() {
                tiles.unload_tile(key);
            }
            unloaded += 1;
            changed = true;
        }
    }

    // Load missing tiles ahead of the train.
    let cap = match quality {
        Quality::Low => 100usize,
        Quality::Medium => 160,
        Quality::High => 220,
    };
    if stream.initial && stream.initial_total == 0 {
        stream.initial_total = desired_list.len();
    }
    if stream.initial {
        stream.initial_loaded = desired_list
            .iter()
            .filter(|key| stream.tiles.contains_key(key))
            .count();
    }
    // One tile per frame keeps the window responsive. The first window
    // loads behind the loading screen; later tiles load ahead while driving.
    const TILES_PER_FRAME: usize = 1;
    let mut spawned_terrain = 0usize;
    let mut spawned_scenery = 0usize;
    let mut spawned_tracks = 0usize;
    let mut spawned_roads = 0usize;
    let mut spawned_signals = 0usize;
    let mut site_added = false;
    let mut loaded_now = 0usize;
    for key in desired_list {
        if loaded_now >= TILES_PER_FRAME {
            break;
        }
        if stream.tiles.contains_key(&key) {
            continue;
        }
        loaded_now += 1;
        let mut tile_state = StreamedTile::default();
        // Terrain tile: read `.t` + `_y.raw` only now, when the train nears it.
        // Load the eight neighbours too: OpenRails samples the next tile's
        // edge sample for the last vertex and normal of each tile, so both
        // sides of a seam get the same height.
        if let Some(tiles) = terrain.0.as_mut() {
            if tiles.has_tile_file(key) {
                tiles.load_tile(key);
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dz == 0 {
                        continue;
                    }
                    let neighbour = (key.0 + dx, key.1 + dz);
                    if tiles.has_tile_file(neighbour) {
                        tiles.load_tile(neighbour);
                    }
                }
            }
        }
        if let Some(tiles) = terrain.0.as_ref() {
            if let Some(tile) = tiles.tiles.get(&key) {
                let fallback = if let Some(handle) = mat_cache.fallback.clone() {
                    handle
                } else {
                    let overlay = openrails_scenery::terrain_overlay_texture(
                        &mut mat_cache,
                        &mut images,
                        &tex_index.0,
                    );
                    let snow_overlay = openrails_scenery::terrain_snow_overlay_texture(
                        &mut mat_cache,
                        &mut images,
                    );
                    let snow_base = openrails_scenery::terrain_snow_fallback_texture(
                        &mut mat_cache,
                        &mut images,
                    );
                    let snow_amount = if mat_cache.snow_active { 1.0 } else { 0.0 };
                    let handle =
                        terrain_materials.add(crate::terrain_overlay::TerrainOverlay::material(
                            textures.0.grass.0.clone(),
                            Color::WHITE,
                            overlay,
                            snow_base,
                            snow_overlay,
                            32.0,
                            snow_amount,
                        ));
                    mat_cache.snow_mats.push(handle.clone());
                    mat_cache.fallback = Some(handle.clone());
                    handle
                };
                let (ents, keys, _tris) = spawn_terrain_tile(
                    &mut commands,
                    &mut meshes,
                    &mut materials,
                    &mut terrain_materials,
                    &mut images,
                    &mut mat_cache,
                    &tex_index.0,
                    tile,
                    tiles,
                    quality,
                    fallback,
                    folder.0.as_deref(),
                    &water_layers,
                    textures.0.water.1.clone(),
                );
                spawned_terrain += 1;
                tile_state.mat_keys.extend(keys);
                tile_state.terrain.extend(ents);
            }
        }
        // World tile: read the `.w` file only now.
        if let Some(path) = world_index.files.get(&key).cloned() {
            let mut data = openrails::load_world_tile(
                &path,
                &world_index.road_shapes,
                &world_index.track_shapes,
            );
            openrails::align_scenery(&track, &mut data.scenery);
            let mut statics: Vec<openrails::SceneryItem> = data
                .scenery
                .into_iter()
                .filter(|item| {
                    item.lateral.abs() <= SCENERY_LATERAL_M
                        && item.s >= -20.0
                        && item.s <= track_len + 20.0
                })
                .collect();
            if statics.len() > cap {
                statics.sort_by(|a, b| (a.s - s_front).abs().total_cmp(&(b.s - s_front).abs()));
                statics.truncate(cap);
            }
            let folder_path = folder.0.as_deref().unwrap();
            let scenery_ents = spawn_scenery_tile(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &statics,
                &track,
                Some(folder_path),
                &mut shape_cache.0,
                terrain.0.as_ref(),
                quality,
            );
            spawned_scenery += scenery_ents.len();
            tile_state.scenery = scenery_ents;
            let track_ents = spawn_track_tile(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &track,
                &data.tracks,
                &data.dyntracks,
                folder_path,
                &mut shape_cache.0,
            );
            spawned_tracks += track_ents.len();
            tile_state.tracks = track_ents;
            let road_ents = spawn_road_tile(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &track,
                &data.roads,
                folder_path,
                &mut shape_cache.0,
                terrain.0.as_ref(),
            );
            spawned_roads += road_ents.len();
            tile_state.roads = road_ents;
            // Lamp mesh shared per tile (one sphere per active head).
            let lamp_mesh = meshes.add(Sphere::new(0.18).mesh().uv(12, 8));
            let (signal_ents, sites) = spawn_signal_tile(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &track,
                &data.signals,
                sig_cfg.0.as_ref(),
                folder_path,
                &mut shape_cache.0,
                terrain.0.as_ref(),
                &lamp_mesh,
                &sig_mats.off,
            );
            spawned_signals += signal_ents.len();
            for site in sites {
                if !track
                    .signals
                    .iter()
                    .any(|old| (old.at_m - site.at_m).abs() < 3.0)
                {
                    track.signals.push(site);
                    site_added = true;
                }
            }
            tile_state.signals = signal_ents;
        }
        stream.tiles.insert(key, tile_state);
        changed = true;
    }
    if site_added {
        track.signals.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
    }
    if stream.initial {
        stream.initial_loaded = stream.tiles.len();
        if stream.initial_loaded >= stream.initial_total.max(1) {
            stream.initial = false;
            stream.initial_done = true;
            info!(
                "OpenRails initial world ready: {} tile(s), {} track pieces, {} scenery, {} signals",
                stream.tiles.len(),
                stream.tiles.values().map(|t| t.tracks.len()).sum::<usize>(),
                stream
                    .tiles
                    .values()
                    .map(|t| t.scenery.len())
                    .sum::<usize>(),
                stream
                    .tiles
                    .values()
                    .map(|t| t.signals.len())
                    .sum::<usize>(),
            );
        }
    }

    // Free terrain materials that no loaded tile uses now.
    mat_cache.generation = mat_cache.generation.wrapping_add(1);
    let used: HashSet<String> = stream
        .tiles
        .values()
        .flat_map(|tile| tile.mat_keys.iter().cloned())
        .collect();
    retain_terrain_materials(&mut mat_cache, &used, &mut terrain_materials, &mut images);

    // Report streaming state at the start and then about every 300 m.
    let should_log = !stream.built || changed || (s_front - stream.last_log_s).abs() > 300.0;
    if should_log {
        let scenery_total: usize = stream.tiles.values().map(|t| t.scenery.len()).sum();
        let track_total: usize = stream.tiles.values().map(|t| t.tracks.len()).sum();
        let road_total: usize = stream.tiles.values().map(|t| t.roads.len()).sum();
        let signal_total: usize = stream.tiles.values().map(|t| t.signals.len()).sum();
        let terrain_total = terrain.0.as_ref().map(|t| t.loaded_tiles()).unwrap_or(0);
        info!(
            "OpenRails streaming: {} tile(s) loaded (terrain {terrain_total} tile(s), track {track_total}, scenery {scenery_total}, roads {road_total}, signals {signal_total}), {spawned_terrain} new, {unloaded} freed, direction {direction:+.0}, centre {s_front:.0} m",
            stream.tiles.len()
        );
        crate::content::info(
            "Streaming",
            format!(
                "{} tile(s) in memory: {terrain_total} terrain, {track_total} track pieces, {scenery_total} scenery, {road_total} road pieces, {signal_total} signals; loaded ahead and freed behind while driving",
                stream.tiles.len()
            ),
        );
        stream.built = true;
        stream.last_log_s = s_front;
    }
}

/// Switch all terrain materials between the day and snow texture sets when
/// the weather changes (Y key or menu) without rebuilding the world.
pub fn update_terrain_snow(
    settings: Res<Settings>,
    mut cache: ResMut<TerrainMaterialCache>,
    mut materials: ResMut<Assets<crate::terrain_overlay::TerrainMaterial>>,
) {
    let want = settings.weather == crate::settings::Weather::Snow;
    if cache.snow_active == want {
        return;
    }
    info!(
        "Terrain snow: {} ({} cached terrain material(s))",
        if want { "on" } else { "off" },
        cache.snow_mats.len()
    );
    cache.snow_active = want;
    let amount = if want { 1.0 } else { 0.0 };
    cache.snow_mats.retain(|handle| materials.contains(handle));
    for handle in &cache.snow_mats {
        if let Some(mut material) = materials.get_mut(handle) {
            if (material.extension.snow_amount - amount).abs() > 0.001 {
                material.extension.snow_amount = amount;
            }
        }
    }
}
