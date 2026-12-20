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
    settings: Res<Settings>,
    scenery: Res<openrails::SceneryItems>,
    folder: Res<RouteFolder>,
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
        Quality::Low => (1, 80.0),
        Quality::Medium => (2, 140.0),
        Quality::High => (4, 200.0),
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
            first_cascade_far_bound: 18.0,
            maximum_distance,
            ..default()
        }
        .build(),
    ));

    spawn_terrain(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_track(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
        quality,
    );
    spawn_station(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_water_tower(&mut commands, &mut meshes, &mut materials, &track);
    spawn_barn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
    );
    spawn_poles(&mut commands, &mut meshes, &mut materials, &track);
    spawn_speed_signs(&mut commands, &mut meshes, &mut materials, &track);
    let lamp_head = spawn_lamps(&mut commands, &mut meshes, &mut materials, &track);
    commands.insert_resource(NightLamp { head: lamp_head });
    spawn_plants(
        &mut commands,
        &mut meshes,
        &mut materials,
        &track,
        &textures,
        quality,
    );
    spawn_openrails_scenery(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        &track,
        &scenery.0,
        quality,
        folder.0.as_deref(),
    );
    // Signal posts and heads along the line.
    let signal_materials =
        signals::spawn_signal_posts(&mut commands, &mut meshes, &mut materials, &track);
    commands.insert_resource(signal_materials);

    // Gradient sky dome with clouds and a sun glow; it follows the camera.
    let sky_mat = graphics::sky_material(&mut materials, textures.sky);
    let sky_mesh = meshes.add(Sphere::new(2300.0).mesh().uv(32, 18));
    commands.spawn((
        SkyDome,
        Mesh3d(sky_mesh),
        MeshMaterial3d(sky_mat),
        Transform::default(),
        NotShadowCaster,
    ));

    let fog = match quality {
        Quality::Low => (100.0, 600.0),
        Quality::Medium => (150.0, 950.0),
        Quality::High => (180.0, 1400.0),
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
