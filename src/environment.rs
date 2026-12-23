//! Time of day, weather and night lighting.
//!
//! The time of day (0 to 24 hours) moves the sun, changes its colour and
//! strength, the ambient light, the sky tint and the fog. The weather adds
//! rain (darker sky, shorter fog, falling rain streaks) or fog (pale sky,
//! very short fog distance, low mist layer). At night the sun becomes a weak
//! blue moon light, the lineside and station lamps light up, and the
//! headlights, signal lamps and cab instruments show their glow.

use bevy::{light::NotShadowCaster, prelude::*};
use std::f32::consts::PI;

use crate::{
    openrails::route_sky::{RouteEnvironment, RouteSkyLayer, RouteSkyState},
    route::TrackPath,
    settings::{Quality, SessionEntity, Settings, Weather, format_time_of_day},
    world::{MainCamera, NightLamp, SkyDome, SunLight},
};

/// Time step for the time-of-day keys and buttons, in hours.
pub const TIME_STEP_HOURS: f32 = 0.5;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Sun height for a time of day: +1 at noon, 0 at 06:00 and 18:00, below 0 at night.
pub fn sun_altitude(time_of_day: f32) -> f32 {
    let t = time_of_day.rem_euclid(24.0);
    ((t - 6.0) / 12.0 * PI).sin()
}

/// 0 at full day, 1 at full night.
pub fn night_factor(time_of_day: f32) -> f32 {
    1.0 - smooth((sun_altitude(time_of_day) + 0.16) / 0.34)
}

/// Everything the frame needs for lighting and weather, in one value.
#[derive(Debug, Clone, Copy)]
pub struct EnvironmentLook {
    pub night: f32,
    /// Colour of the sky, fog and horizon.
    pub sky: [f32; 3],
    pub sun_colour: [f32; 3],
    pub sun_illuminance: f32,
    pub sun_to: Vec3,
    pub ambient_colour: [f32; 3],
    pub ambient_brightness: f32,
    pub fog_start: f32,
    pub fog_end: f32,
    pub lamp_glow: f32,
    pub sky_tint: [f32; 3],
    /// Colour of the distance fog and horizon haze.
    pub fog_colour: [f32; 3],
    /// Camera exposure value (EV100) for this time and weather.
    pub ev100: f32,
    /// 0 when dry, 1 in rain (used for wet rails, ballast and sleepers).
    pub wet: f32,
}

/// Values shared with other systems (headlights, wet track, cab light).
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct EnvironmentVisuals {
    pub night: f32,
    pub wet: f32,
    pub ev100: f32,
}

pub fn look(settings: &Settings, quality: Quality) -> EnvironmentLook {
    look_with_route(settings, quality, None)
}

/// Look with optional colours and sky data from the route `.env` file.
pub fn look_with_route(
    settings: &Settings,
    quality: Quality,
    route: Option<&RouteEnvironment>,
) -> EnvironmentLook {
    let t = settings.time_of_day.rem_euclid(24.0);
    let alt: f32 = sun_altitude(t);
    let day = smooth((alt + 0.02) / 0.28);
    let night = 1.0 - smooth((alt + 0.16) / 0.34);
    let dl = 0.03 + 0.97 * day;

    // Route `.env` colours replace the default clear-sky palette. The day
    // sky comes from the route's own day-sky texture horizon, the dusk sky
    // from the sun's set colour, and the night sky is dark blue-black.
    let mut day_sky = [0.72, 0.80, 0.86];
    let mut dusk_sky = [0.86, 0.52, 0.34];
    let mut night_sky = [0.025, 0.035, 0.07];
    let mut route_ambient: Option<[f32; 3]> = None;
    if let Some(env) = route {
        if env.horizon.iter().sum::<f32>() > 0.08 {
            day_sky = env.horizon;
        }
        if let Some(sun) = env.sun() {
            if sun.dir_set.iter().sum::<f32>() > 0.05 {
                dusk_sky = mix(env.horizon, sun.dir_set, 0.42);
            }
            if sun.amb_set.iter().sum::<f32>() > 0.03 {
                night_sky = [
                    (sun.amb_set[0] * 0.10).max(0.018),
                    (sun.amb_set[1] * 0.11).max(0.024),
                    (sun.amb_set[2] * 0.15).max(0.045),
                ];
            }
        }
        route_ambient = Some(env.ambient_colour(alt));
    }
    let mut sky = mix(
        night_sky,
        mix(dusk_sky, day_sky, day),
        smooth((alt + 0.20) / 0.24),
    );
    let mut sun_colour = mix([1.0, 0.60, 0.36], [1.0, 0.95, 0.86], smooth(alt / 0.55));
    if let Some(env) = route {
        if env.sun().is_some() {
            sun_colour = env.sun_colour(alt);
        }
    }
    let mut light: f32 = 1.0;
    match settings.weather {
        Weather::Clear => {}
        Weather::Rain => {
            sky = mix(
                sky,
                [0.30 * dl + 0.02, 0.33 * dl + 0.025, 0.36 * dl + 0.035],
                0.78,
            );
            sun_colour = mix(sun_colour, [0.72, 0.76, 0.84], 0.6);
            light = 0.34;
        }
        Weather::Fog => {
            sky = mix(
                sky,
                [0.62 * dl + 0.02, 0.64 * dl + 0.025, 0.67 * dl + 0.035],
                0.74,
            );
            sun_colour = mix(sun_colour, [0.86, 0.88, 0.90], 0.5);
            light = 0.52;
        }
        Weather::Snow => {
            sky = mix(
                sky,
                [0.70 * dl + 0.02, 0.76 * dl + 0.03, 0.86 * dl + 0.04],
                0.72,
            );
            sun_colour = mix(sun_colour, [0.88, 0.92, 1.0], 0.6);
            light = 0.66;
        }
    }

    // Sun path: rises in the east (+X) at 06:00, peaks in the south at
    // 12:00 and sets in the west (-X) at 18:00. The elevation angle scales
    // with the time-of-day altitude, with a realistic 68 degree noon peak.
    let theta = ((t - 6.0) / 12.0) * PI;
    let sun_to = if night > 0.6 {
        // Moon: a fixed light high in the south-west.
        Vec3::new(-0.35, 0.72, 0.42).normalize()
    } else {
        let max_elevation: f32 = 68.0_f32.to_radians();
        let elevation = alt.clamp(-0.12, 1.0) * max_elevation;
        let cos_el = elevation.cos();
        Vec3::new(
            theta.cos() * cos_el,
            elevation.sin(),
            theta.sin() * cos_el * 0.92 + 0.12 * cos_el,
        )
        .normalize()
    };
    let sun_illuminance = if night > 0.6 {
        1400.0_f32 * light.max(0.5_f32)
    } else {
        34_000.0 * day * light + 900.0 * (1.0 - day)
    };
    if night > 0.6 {
        sun_colour = [0.55, 0.66, 0.95];
    }

    let day_ambient = [0.72, 0.80, 0.95];
    let night_ambient = [0.30, 0.38, 0.62];
    let ambient_colour = match route_ambient {
        Some(amb) => mix([amb[0] * 0.14, amb[1] * 0.16, amb[2] * 0.22], amb, day),
        None => mix(night_ambient, day_ambient, day),
    };
    // Scale ambient light by the route's ambient brightness (mid-grey
    // 0x80 is neutral, matching the default look).
    let route_ambient_scale = route_ambient
        .map(|amb| {
            let luma = (0.2126 * amb[0] + 0.7152 * amb[1] + 0.0722 * amb[2]).max(0.05);
            (luma / 0.5).clamp(0.35, 1.45)
        })
        .unwrap_or(1.0);
    // OpenRails scenery lighting keeps shadow sides readable: its ambient
    // term is a large share of the sun, not a 1 % fill. A low fill made
    // shaded wagon sides and foliage look black.
    let ambient_brightness =
        4_600.0 * route_ambient_scale * (0.13 + 0.87 * day) * (0.55 + 0.45 * light);

    // Camera exposure: physical sunlight needs about EV 12 (bright day) and
    // drops a little at night so the moon, lamps and headlights stay visible.
    // This keeps the sunlit ground and sky from washing out to pale grey.
    let ev100 = match settings.weather {
        Weather::Clear => 12.1 - 1.15 * night,
        Weather::Rain => 11.7 - 0.95 * night,
        Weather::Fog => 11.8 - 0.95 * night,
        Weather::Snow => 11.9 - 0.95 * night,
    };
    let wet = match settings.weather {
        Weather::Clear => 0.0,
        Weather::Rain => 1.0,
        // Fog weather follows rain in the Y key cycle: rails stay damp.
        Weather::Fog => 0.35,
        Weather::Snow => 0.0,
    };

    let (mut fog_start, mut fog_end) = match quality {
        Quality::Low => (100.0, 600.0),
        Quality::Medium => (150.0, 950.0),
        Quality::High => (180.0, 1400.0),
    };
    // The route `.env` gives a fog distance hint (`world_sky_satellite_fog`).
    // Use it for a longer, softer valley haze like OpenRails does.
    if let Some(env) = route {
        if env.fog_hint > 0.0 {
            let scale = match quality {
                Quality::Low => 0.55,
                Quality::Medium => 0.78,
                Quality::High => 1.0,
            };
            let end = (env.fog_hint * 18.0 * scale).clamp(900.0, 3600.0);
            fog_start = (end * 0.10).max(80.0);
            fog_end = end;
        }
    }
    let (start_scale, end_scale) = match settings.weather {
        Weather::Clear => (1.0, 1.0),
        Weather::Rain => (0.45, 0.55),
        Weather::Fog => (0.20, 0.28),
        // Snow keeps the distance open: near-white flakes tint the haze, but
        // far snowy ground and mountains must stay visible like OpenRails.
        Weather::Snow => (0.85, 0.95),
    };
    let fog_start = fog_start * start_scale * (1.0 - 0.25 * night);
    let fog_end = (fog_end * end_scale * (1.0 - 0.25 * night)).max(60.0);

    let sky_tint = match settings.weather {
        Weather::Clear => mix(
            [0.07, 0.09, 0.20],
            mix([1.0, 0.74, 0.58], [1.0, 1.0, 1.0], day),
            day,
        ),
        Weather::Rain => mix([0.05, 0.06, 0.10], [0.62, 0.66, 0.70], day),
        Weather::Fog => mix([0.06, 0.07, 0.10], [0.86, 0.88, 0.90], day),
        Weather::Snow => mix([0.06, 0.07, 0.11], [0.80, 0.86, 0.95], day),
    };

    let fog_colour = route
        .map(|env| {
            let base = env.fog_colour(day, night);
            match settings.weather {
                Weather::Clear => base,
                Weather::Rain => mix(base, [0.42, 0.45, 0.50], 0.55),
                Weather::Fog => mix(base, [0.76, 0.78, 0.81], 0.55),
                Weather::Snow => mix(base, [0.74, 0.79, 0.87], 0.45),
            }
        })
        .unwrap_or(match settings.weather {
            Weather::Clear => sky,
            Weather::Rain => mix(sky, [0.72, 0.75, 0.80], 0.3),
            Weather::Fog => mix(sky, [0.90, 0.92, 0.94], 0.35),
            Weather::Snow => mix(sky, [0.78, 0.83, 0.90], 0.3),
        });

    EnvironmentLook {
        night,
        sky,
        sun_colour,
        sun_illuminance,
        sun_to,
        ambient_colour,
        ambient_brightness,
        fog_start: fog_start.max(10.0),
        fog_end: fog_end.max(fog_start + 40.0),
        lamp_glow: smooth((night - 0.25) / 0.45),
        sky_tint,
        fog_colour,
        ev100,
        wet,
    }
}

/// Apply the camera exposure from the shared environment state.
pub fn apply_exposure(
    visuals: Option<Res<EnvironmentVisuals>>,
    mut exposures: Query<&mut bevy::camera::Exposure, With<MainCamera>>,
) {
    let ev100 = visuals.as_ref().map(|v| v.ev100).unwrap_or(12.0);
    for mut exposure in &mut exposures {
        if (exposure.ev100 - ev100).abs() > 0.001 {
            exposure.ev100 = ev100;
        }
    }
}

/// Rain streaks that fall around the camera, one parent holding all drops.
#[derive(Component)]
pub struct RainRoot;

#[derive(Component)]
pub struct RainDrop {
    pub speed: f32,
    /// Fixed rank 0..1: a share of the drops shows in light rain, all in heavy.
    pub ord: f32,
}

/// Low mist sheet shown in fog weather.
#[derive(Component)]
pub struct MistLayer;

/// Falling snow parent and one flake.
#[derive(Component)]
pub struct SnowRoot;

#[derive(Component)]
pub struct SnowFlake {
    pub speed: f32,
    pub drift: f32,
    /// Fixed rank 0..1 for the share of flakes shown at a given snowfall rate.
    pub ord: f32,
}

/// Build the rain and mist objects for the session. They are shown only in
/// the matching weather.
pub fn setup_environment(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    settings: Res<Settings>,
) {
    commands.insert_resource(EnvironmentVisuals::default());
    let drops = match settings.quality {
        Quality::Low => 36,
        Quality::Medium => 80,
        Quality::High => 130,
    };
    let streak = meshes.add(Cuboid::new(0.014, 0.62, 0.014));
    let drop_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.72, 0.80, 0.92, 0.42),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        fog_enabled: false,
        ..default()
    });
    let mut seed = 0x1234_5678_9ABC_DEF1_u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 40) as u32) as f32 / ((1_u32 << 24) as f32)
    };
    commands
        .spawn((
            SessionEntity,
            RainRoot,
            Transform::default(),
            Visibility::Hidden,
        ))
        .with_children(|root| {
            for _ in 0..drops {
                let x = next() * 30.0 - 15.0;
                let y = next() * 17.0;
                let z = -next() * 26.0 + 6.0;
                root.spawn((
                    RainDrop {
                        speed: 11.0 + next() * 5.0,
                        ord: next(),
                    },
                    Mesh3d(streak.clone()),
                    MeshMaterial3d(drop_mat.clone()),
                    Transform::from_xyz(x, y, z).with_rotation(Quat::from_rotation_z(0.12)),
                    Visibility::Inherited,
                    NotShadowCaster,
                ));
            }
        });

    // Mist: a thin, wide, almost clear sheet near the ground.
    let mist_mesh = meshes.add(Cuboid::new(140.0, 0.03, 140.0));
    let mist_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.82, 0.85, 0.88, 0.16),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        fog_enabled: false,
        cull_mode: None,
        ..default()
    });
    commands.spawn((
        SessionEntity,
        MistLayer,
        Mesh3d(mist_mesh),
        MeshMaterial3d(mist_mat),
        Transform::from_xyz(0.0, -1.0, 0.0),
        Visibility::Hidden,
        NotShadowCaster,
    ));

    // Snow: soft white flakes that drift slowly around the camera.
    let flake_count = match settings.quality {
        Quality::Low => 60,
        Quality::Medium => 140,
        Quality::High => 220,
    };
    let flake = meshes.add(Sphere::new(0.035).mesh().uv(6, 4));
    let flake_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.96, 0.98, 1.0, 0.82),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        fog_enabled: false,
        ..default()
    });
    let mut seed = 0x0F1A_2B3C_4D5E_6F70_u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 40) as u32) as f32 / ((1_u32 << 24) as f32)
    };
    // Diesel smoke trail for Open World: short soft grey puffs that the
    // weather system moves with the wind and gusts. Hidden in OpenRails.
    let puff_count = match settings.quality {
        Quality::Low => 8,
        Quality::Medium => 14,
        Quality::High => 20,
    };
    let puff_mesh = meshes.add(Sphere::new(0.42).mesh().uv(8, 5));
    let puff_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.24, 0.24, 0.25, 0.42),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        fog_enabled: true,
        ..default()
    });
    let mut seed = 0x7C3D_91A5u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 40) as u32) as f32 / ((1_u32 << 24) as f32)
    };
    commands
        .spawn((
            SessionEntity,
            crate::openworld::weather::SmokeRoot,
            Transform::default(),
            Visibility::Hidden,
        ))
        .with_children(|root| {
            for _ in 0..puff_count {
                root.spawn((
                    crate::openworld::weather::SmokePuff {
                        phase: next(),
                        seed: next(),
                    },
                    Mesh3d(puff_mesh.clone()),
                    MeshMaterial3d(puff_mat.clone()),
                    Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::splat(0.01)),
                    NotShadowCaster,
                ));
            }
        });
    commands
        .spawn((
            SessionEntity,
            SnowRoot,
            Transform::default(),
            Visibility::Hidden,
        ))
        .with_children(|root| {
            for _ in 0..flake_count {
                let x = next() * 38.0 - 19.0;
                let y = next() * 20.0;
                let z = -next() * 34.0 + 8.0;
                root.spawn((
                    SnowFlake {
                        speed: 1.2 + next() * 1.8,
                        drift: next() * 2.0 - 1.0,
                        ord: next(),
                    },
                    Mesh3d(flake.clone()),
                    MeshMaterial3d(flake_mat.clone()),
                    Transform::from_xyz(x, y, z),
                    Visibility::Inherited,
                    NotShadowCaster,
                ));
            }
        });
}

/// Keys in a driving session: F7 / F8 move the time back / forward by half
/// an hour, Y moves the weather on.
pub fn environment_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<Settings>,
    kind: Res<crate::openworld::SessionKind>,
) {
    let mut changed = false;
    // Open World Mode owns F7/F8, Y and the menu weather/time choice in
    // `openworld::conditions`; these keys only drive the older routes.
    if *kind == crate::openworld::SessionKind::OpenWorld {
        return;
    }
    if keys.just_pressed(KeyCode::F7) {
        settings.time_of_day = (settings.time_of_day - TIME_STEP_HOURS).rem_euclid(24.0);
        changed = true;
    }
    if keys.just_pressed(KeyCode::F8) {
        settings.time_of_day = (settings.time_of_day + TIME_STEP_HOURS).rem_euclid(24.0);
        changed = true;
    }
    if keys.just_pressed(KeyCode::KeyY) {
        settings.weather = settings.weather.next(1);
        changed = true;
    }
    if changed {
        settings.sanitize();
        settings.save();
        info!(
            "Environment: {} , {}",
            format_time_of_day(settings.time_of_day),
            settings.weather.label()
        );
    }
}

/// Sky/light resources grouped into one parameter to keep the environment
/// update system inside Bevy's parameter-count limit.
#[derive(bevy::ecs::system::SystemParam)]
pub struct SkyResources<'w> {
    clear: ResMut<'w, ClearColor>,
    ambient: ResMut<'w, GlobalAmbientLight>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    visual_state: Option<ResMut<'w, EnvironmentVisuals>>,
}

/// Apply the time of day and weather to the light, sky, fog, lamps and rain.
#[allow(clippy::too_many_arguments)]
pub fn update_environment(
    time: Res<Time>,
    kind: Res<crate::openworld::SessionKind>,
    settings: Res<Settings>,
    track: Res<TrackPath>,
    route_sky: Option<Res<RouteSkyState>>,
    lamp: Option<Res<NightLamp>>,
    sky: SkyResources,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), With<SunLight>>,
    skies: Query<&MeshMaterial3d<StandardMaterial>, (With<SkyDome>, Without<RouteSkyLayer>)>,
    mut fogs: Query<&mut DistanceFog, With<MainCamera>>,
    cameras: Query<&GlobalTransform, With<MainCamera>>,
    mut roots: Query<
        (&mut Transform, &mut Visibility),
        (
            With<RainRoot>,
            Without<MistLayer>,
            Without<SunLight>,
            Without<SnowRoot>,
            Without<SnowFlake>,
        ),
    >,
    mut drops: Query<
        (&RainDrop, &mut Transform),
        (
            Without<RainRoot>,
            Without<MistLayer>,
            Without<SunLight>,
            Without<SnowRoot>,
            Without<SnowFlake>,
        ),
    >,
    mut snow_roots: Query<
        (&mut Transform, &mut Visibility),
        (
            With<SnowRoot>,
            Without<RainRoot>,
            Without<MistLayer>,
            Without<SunLight>,
            Without<SnowFlake>,
        ),
    >,
    mut flakes: Query<
        (&SnowFlake, &mut Transform),
        (
            Without<RainRoot>,
            Without<SnowRoot>,
            Without<MistLayer>,
            Without<SunLight>,
        ),
    >,
    mut mist: Query<
        (&mut Transform, &mut Visibility),
        (
            With<MistLayer>,
            Without<RainRoot>,
            Without<RainDrop>,
            Without<SunLight>,
        ),
    >,
) {
    if *kind == crate::openworld::SessionKind::OpenWorld {
        // Open World sets its own sun, sky, fog and ambient light from the
        // real solar position (see `openworld::sky`).
        return;
    }
    let SkyResources {
        mut clear,
        mut ambient,
        mut materials,
        mut visual_state,
    } = sky;
    let look = look_with_route(
        &settings,
        settings.quality,
        route_sky.as_ref().and_then(|r| r.environment.as_ref()),
    );
    let fog_colour = Color::srgb(look.fog_colour[0], look.fog_colour[1], look.fog_colour[2]);
    clear.0 = fog_colour;
    ambient.color = Color::srgb(
        look.ambient_colour[0],
        look.ambient_colour[1],
        look.ambient_colour[2],
    );
    ambient.brightness = look.ambient_brightness;
    if let Some(state) = visual_state.as_mut() {
        state.night = look.night;
        state.wet = look.wet;
        state.ev100 = look.ev100;
    }

    // Foliage: OpenRails multiplies vegetation colour by a flat ambient
    // modifier that falls at night. Scale the plant materials' emissive term
    // so trees read as leaves in daylight and darken with the sun.
    let plant_boost = 0.03 + 0.97 * (1.0 - look.night);
    for handle in crate::world::plant_materials() {
        if let Some(mut material) = materials.get_mut(&handle) {
            material.emissive =
                LinearRgba::new(4.0 * plant_boost, 4.3 * plant_boost, 3.6 * plant_boost, 1.0);
        }
    }
    for (mut light, mut transform) in &mut suns {
        light.color = Color::srgb(look.sun_colour[0], look.sun_colour[1], look.sun_colour[2]);
        light.illuminance = look.sun_illuminance;
        light.shadow_maps_enabled = settings.quality != Quality::Low;
        *transform = Transform::from_xyz(0.0, 60.0, 0.0).looking_to(-look.sun_to, Vec3::Y);
    }
    if let Ok(handle) = skies.single() {
        if let Some(mut material) = materials.get_mut(&handle.0) {
            material.base_color = Color::srgb(look.sky_tint[0], look.sky_tint[1], look.sky_tint[2]);
        }
    }
    for mut fog in &mut fogs {
        fog.color = fog_colour;
        fog.falloff = FogFalloff::Linear {
            start: look.fog_start,
            end: look.fog_end,
        };
    }
    if let Some(lamp) = lamp.as_ref() {
        if let Some(mut material) = materials.get_mut(&lamp.head) {
            let glow = look.lamp_glow;
            material.base_color =
                Color::srgb(0.55 + 0.35 * glow, 0.52 + 0.30 * glow, 0.42 + 0.2 * glow);
            material.emissive = LinearRgba::new(9.0 * glow, 7.4 * glow, 4.2 * glow, 1.0);
        }
    }

    let camera = cameras.single().ok().map(|c| c.translation());
    let dt = time.delta_secs().min(0.1);

    // Rain follows the camera and falls while the weather is Rain.
    let raining = settings.weather == Weather::Rain;
    for (mut transform, mut visibility) in &mut roots {
        *visibility = if raining {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(camera) = camera {
            transform.translation = camera;
        }
    }
    if raining {
        for (drop, mut transform) in &mut drops {
            transform.translation.y -= drop.speed * dt;
            transform.translation.x -= 0.6 * dt;
            if transform.translation.y < -3.0 {
                transform.translation.y += 19.0;
            }
        }
    }

    // Snow follows the camera and drifts slowly down while the weather is Snow.
    let snowing = settings.weather == Weather::Snow;
    for (mut transform, mut visibility) in &mut snow_roots {
        *visibility = if snowing {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(camera) = camera {
            transform.translation = camera;
        }
    }
    if snowing {
        let t = time.elapsed_secs();
        for (flake, mut transform) in &mut flakes {
            transform.translation.y -= flake.speed * dt;
            transform.translation.x +=
                (flake.drift * 0.6 + (t * 0.7 + flake.drift * 5.0).sin() * 0.35) * dt;
            if transform.translation.y < -3.0 {
                transform.translation.y += 23.0;
            }
        }
    }

    // Mist follows the camera at a low height.
    let foggy = settings.weather == Weather::Fog;
    for (mut transform, mut visibility) in &mut mist {
        *visibility = if foggy {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let (true, Some(camera)) = (foggy, camera) {
            let ground = track
                .sample(track.nearest_s(Vec3::new(camera.x, 0.0, camera.z)))
                .position
                .y;
            transform.translation = Vec3::new(camera.x, ground + 0.9, camera.z);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_and_night_follow_the_time_of_day() {
        assert!(sun_altitude(12.0) > 0.95);
        assert!(sun_altitude(0.0) < -0.2);
        assert!(night_factor(12.0) < 0.01);
        assert!(night_factor(0.0) > 0.99);
        let noon = look(&Settings::default(), Quality::Medium);
        let mut night_settings = Settings::default();
        night_settings.time_of_day = 0.5;
        let midnight = look(&night_settings, Quality::Medium);
        assert!(noon.sun_illuminance > midnight.sun_illuminance * 10.0);
        assert!(noon.ambient_brightness > midnight.ambient_brightness * 3.0);
        assert!(midnight.lamp_glow > 0.9);
        assert!(noon.lamp_glow < 0.05);
        // Dusk is between day and night, but warm.
        let mut dusk_settings = Settings::default();
        dusk_settings.time_of_day = 17.6;
        let dusk = look(&dusk_settings, Quality::Medium);
        assert!(dusk.night > 0.05 && dusk.night < 0.98);
        assert!(dusk.sun_colour[0] > dusk.sun_colour[2]);
    }

    #[test]
    fn weather_changes_fog_distance_and_sky() {
        let mut settings = Settings::default();
        let clear = look(&settings, Quality::High);
        settings.weather = Weather::Rain;
        let rain = look(&settings, Quality::High);
        settings.weather = Weather::Fog;
        let fog = look(&settings, Quality::High);
        assert!(rain.fog_end < clear.fog_end);
        assert!(fog.fog_end < rain.fog_end);
        assert!(rain.sun_illuminance < clear.sun_illuminance);
        assert!((rain.sky[0] - clear.sky[0]).abs() > 0.05);
        assert!(fog.fog_start < clear.fog_start);
    }
}
