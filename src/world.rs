//! The 3D world: sky, sun, fog, textured terrain and track, scenery and plants.
//!
//! Everything is generated in code. PBR textures (base colour and normal
//! maps) come from `graphics.rs`. The quality setting changes shadowing,
//! fog distance, tree and bush counts, and the texture size.

use bevy::{
    asset::RenderAssetUsages,
    light::{CascadeShadowConfigBuilder, NotShadowCaster},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::collections::HashMap;
use std::path::Path;

use crate::{
    graphics::{self, Textures},
    openrails,
    route::TrackPath,
    settings::{Quality, Settings},
    shapes::{self, ShapeData},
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

/// Parsed `.s` shapes (one mesh and material per shape material group) kept
/// between scenery windows. `None` means the shape could not be read.
#[derive(Resource, Default)]
pub struct ShapeCache(pub HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>);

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
#[path = "world_openrails.rs"]
mod openrails_scenery;
#[path = "world_util.rs"]
mod util;

use build::*;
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
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    track: Res<TrackPath>,
    state: Res<crate::train::TrainState>,
    settings: Res<Settings>,
    scenery: Res<openrails::SceneryItems>,
    folder: Res<RouteFolder>,
    terrain: Res<RouteTerrain>,
    mut shape_cache: ResMut<ShapeCache>,
    mut scenery_window: ResMut<SceneryWindow>,
) {
    let quality = settings.quality;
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
            first_cascade_far_bound: 35.0,
            maximum_distance,
            ..default()
        }
        .build(),
    ));

    // Procedural track, terrain and lineside items for the window around the
    // train. Built-in short routes fit in one window; long real routes are
    // streamed by `stream_world_window`.
    let window_center = state.s_front;
    let lamp_head = spawn_route_window(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
        quality,
        window_center,
        terrain.0.is_some(),
    );
    commands.insert_resource(WorldWindow {
        center: window_center,
        built: true,
    });
    commands.insert_resource(NightLamp { head: lamp_head });
    spawn_openrails_scenery(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        &track,
        &scenery.0,
        quality,
        folder.0.as_deref(),
        window_center,
        &mut shape_cache.0,
        terrain.0.as_ref(),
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
    scenery_window.center = window_center;
    scenery_window.built = true;
    // Signal posts and heads along the line.
    let signal_materials =
        signals::spawn_signal_posts(&mut commands, &mut meshes, &mut materials, &track);
    commands.insert_resource(signal_materials);

    // Gradient sky dome with clouds and a sun glow; it follows the camera.
    let sky_mat = graphics::sky_material(&mut materials, textures.sky.clone());
    commands.insert_resource(WorldTextures(textures));
    let sky_mesh = meshes.add(Sphere::new(2300.0).mesh().uv(32, 18));
    commands.spawn((
        SkyDome,
        Mesh3d(sky_mesh),
        MeshMaterial3d(sky_mat),
        Transform::default(),
        NotShadowCaster,
    ));

    let fog = match quality {
        Quality::Low => (120.0, 1000.0),
        Quality::Medium => (240.0, 2000.0),
        Quality::High => (350.0, 3200.0),
    };
    commands.spawn((
        MainCamera,
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: 52.0_f32.to_radians(),
            near: 0.1,
            far: 3_500.0,
            ..default()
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
    ));
}

/// Rebuild the procedural world window when the train has driven far enough
/// from the centre of the built window. Short routes keep all geometry.
#[allow(clippy::too_many_arguments)]
pub fn stream_world_window(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    track: Res<TrackPath>,
    state: Res<crate::train::TrainState>,
    settings: Res<Settings>,
    textures: Res<WorldTextures>,
    terrain: Res<RouteTerrain>,
    mut window: ResMut<WorldWindow>,
    old: Query<Entity, With<RouteWindow>>,
) {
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
    spawn_route_window(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures.0,
        settings.quality,
        center,
        terrain.0.is_some(),
    );
    window.center = center;
}

/// Rebuild the OpenRails scenery window when the train has driven far enough
/// from its centre. Sample routes without a `.tdb` anchor keep every object.
#[allow(clippy::too_many_arguments)]
pub fn stream_world_scenery(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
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
        &mut images,
        &track,
        &scenery.0,
        settings.quality,
        folder.0.as_deref(),
        center,
        &mut shape_cache.0,
        terrain.0.as_ref(),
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
    if let Ok(mut sky) = skies.single_mut() {
        sky.translation = camera.translation;
    }
}
