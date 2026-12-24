//! Open World sky, sun and camera look.
//!
//! The sun position comes from the real date, time and place (NOAA solar
//! position for Stirling, 56.12 N, 3.94 W). The same sun drives a custom sky
//! dome, the directional sun light, the ambient light, the height fog, the
//! water reflection fallback and an environment cubemap for image based
//! lighting. The camera gets filmic tone mapping, colour grading and bloom.
//!
//! Set `OW_TIME=YYYY-MM-DDTHH:MM` (local time) to change the moment.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{EnvironmentMapLight, NotShadowCaster};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, ShaderType, TextureDimension, TextureFormat, TextureViewDescriptor,
    TextureViewDimension,
};
use bevy::render::view::{ColorGrading, ColorGradingGlobal, Tonemapping};
use bevy::shader::ShaderRef;

use super::SessionKind;
use super::materials::OwMaterials;
use super::water::OwWaterMaterial;
use crate::world::{MainCamera, SkyDome, SunLight};

/// Latitude and longitude of Stirling station.
pub const STIRLING_LAT: f32 = 56.1195;
pub const STIRLING_LON: f32 = -3.9368;

pub type OwSkyMaterial = ExtendedMaterial<StandardMaterial, OwSkyExt>;

/// Sky shader parameters.
///
/// `sun_dir` holds the direction to the sun, `sun_colour` the sun tint in
/// rgb. `zenith`, `horizon` and `ground` are linear sky radiances. `cloud`
/// holds coverage (x), drift speed (y), brightness (z) and sun glow at the
/// horizon (w).
#[derive(Clone, Copy, Debug, Reflect, ShaderType)]
pub struct SkyParams {
    pub sun_dir: Vec4,
    pub sun_colour: Vec4,
    pub zenith: Vec4,
    pub horizon: Vec4,
    pub ground: Vec4,
    pub cloud: Vec4,
    /// xyz = direction to the moon, w = moon light visibility (0..1).
    pub moon_dir: Vec4,
    /// x = lightning flash brightness, y = bolt azimuth (rad), z = bolt seed,
    /// w = bolt visible (1) or cloud flash only (0).
    pub flash: Vec4,
    /// x = star visibility (0..1), y = moon disc brightness, z = phase
    /// (0 = new, 1 = full), w = unused.
    pub night: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct OwSkyExt {
    #[uniform(100)]
    pub sky: SkyParams,
}

impl MaterialExtension for OwSkyExt {
    fn fragment_shader() -> ShaderRef {
        "shaders/ow_sky.wesl".into()
    }
}

/// Sun and sky state that the Open World update system reads each frame.
#[derive(Resource, Clone, Debug)]
pub struct OwSkyState {
    /// Day of year (1 = 1 January).
    pub doy: f32,
    /// Hours since 00:00 UTC.
    pub hour_utc: f32,
    pub lat: f32,
    pub lon: f32,
    /// Local hour set by `OW_TIME`, until the live timezone offset is known.
    pub local_hour: Option<f32>,
    pub cloud_cover: f32,
    pub cloud_speed: f32,
    /// Handle of the sky dome material, so the shader gets new colours.
    pub material: Handle<OwSkyMaterial>,
}

/// Result of the solar position calculation (radians).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolarPos {
    /// Height above the horizon (negative at night).
    pub altitude: f32,
    /// Compass bearing: 0 = north, 90 deg = east.
    pub azimuth: f32,
}

/// NOAA solar position for a day of year, UTC hour and place.
pub fn solar_position(doy: f32, hour_utc: f32, lat_deg: f32, lon_deg: f32) -> SolarPos {
    let gamma = 2.0 * std::f32::consts::PI / 365.0 * (doy - 1.0 + (hour_utc - 12.0) / 24.0);
    let eqtime = 229.18
        * (0.000_075 + 0.001_868 * gamma.cos()
            - 0.032_077 * gamma.sin()
            - 0.014_615 * (2.0 * gamma).cos()
            - 0.040_849 * (2.0 * gamma).sin());
    let decl = 0.006_918 - 0.399_912 * gamma.cos() + 0.070_257 * gamma.sin()
        - 0.006_758 * (2.0 * gamma).cos()
        + 0.000_907 * (2.0 * gamma).sin()
        - 0.002_697 * (3.0 * gamma).cos()
        + 0.001_480 * (3.0 * gamma).sin();
    let lat = lat_deg.to_radians();
    let tst = hour_utc * 60.0 + eqtime + 4.0 * lon_deg;
    let ha = (tst / 4.0 - 180.0).to_radians();
    let cos_zen = (lat.sin() * decl.sin() + lat.cos() * decl.cos() * ha.cos()).clamp(-1.0, 1.0);
    let altitude = std::f32::consts::FRAC_PI_2 - cos_zen.acos();
    let az = (ha
        .sin()
        .atan2(ha.cos() * lat.sin() - decl.tan() * lat.cos())
        + std::f32::consts::PI)
        .rem_euclid(std::f32::consts::TAU);
    SolarPos {
        altitude,
        azimuth: az,
    }
}

/// Direction to the sun in world space (x east, y up, z north).
pub fn sun_direction(pos: SolarPos) -> Vec3 {
    let ca = pos.altitude.cos();
    Vec3::new(
        pos.azimuth.sin() * ca,
        pos.altitude.sin(),
        pos.azimuth.cos() * ca,
    )
}

/// Approximate position of the moon for a day of year, UTC hour and place.
/// Low-precision lunar model (good to a few degrees), enough for the moon
/// disc, moon light direction and star field. The year is taken as 2026.
pub fn moon_position(doy: f32, hour_utc: f32, lat_deg: f32, lon_deg: f32) -> SolarPos {
    use std::f32::consts::{PI, TAU};
    let rad = PI / 180.0;
    // Days since J2000.0 (1 January 2000, 12:00 UTC) for 1 January 2026.
    let d = 9497.0 + (doy - 1.0) + (hour_utc - 12.0) / 24.0;
    let l = (218.316 + 13.176396 * d).rem_euclid(360.0) * rad;
    let m = (134.963 + 13.064993 * d).rem_euclid(360.0) * rad;
    let f = (93.272 + 13.229350 * d).rem_euclid(360.0) * rad;
    let lon = l + 6.289 * rad * m.sin();
    let lat = 5.128 * rad * f.sin();
    let eps = 23.439 * rad;
    let x = lon.cos() * lat.cos();
    let y = lon.sin() * lat.cos() * eps.cos() - lat.sin() * eps.sin();
    let z = lon.sin() * lat.cos() * eps.sin() + lat.sin() * eps.cos();
    let ra = y.atan2(x);
    let dec = z.asin();
    let gmst = (280.46061837 + 360.98564736629 * d).rem_euclid(360.0) * rad;
    let ha = gmst + lon_deg * rad - ra;
    let latr = lat_deg * rad;
    let sin_alt = (latr.sin() * dec.sin() + latr.cos() * dec.cos() * ha.cos()).clamp(-1.0, 1.0);
    let altitude = sin_alt.asin();
    let az = (ha
        .sin()
        .atan2(ha.cos() * latr.sin() - dec.tan() * latr.cos())
        + PI)
        .rem_euclid(TAU);
    SolarPos {
        altitude,
        azimuth: az,
    }
}

/// Linear sky, sun and ambient colours derived from the sun height.
#[derive(Clone, Copy, Debug)]
pub struct SkyLook {
    pub sun_to: Vec3,
    pub sun_colour: Vec3,
    pub sun_illuminance: f32,
    pub zenith: Vec3,
    pub horizon: Vec3,
    pub ground: Vec3,
    pub ambient_colour: Vec3,
    pub ambient_brightness: f32,
    pub day: f32,
    /// Direction to the moon (set from the real moon position in the world).
    pub moon_to: Vec3,
    /// Moon light visibility, 0 below the horizon to 1 high in the sky.
    pub moon_visible: f32,
    /// Clear night star visibility, 0 by day to 1 on a dark clear night.
    pub stars: f32,
    /// Sunrise and sunset strength, 1 when the sun is near the horizon.
    pub twilight: f32,
}

/// Horizontal unit vector pointing toward the sun (x = east, y = north)
/// for the given sky state.
pub fn sun_azimuth(state: &OwSkyState) -> Vec2 {
    let look = sky_look(solar_position(
        state.doy,
        state.hour_utc,
        state.lat,
        state.lon,
    ));
    Vec2::new(look.sun_to.x, look.sun_to.z).normalize_or(Vec2::Y)
}

pub fn sky_look(pos: SolarPos) -> SkyLook {
    let sun_to = sun_direction(pos);
    let sin_alt = pos.altitude.sin();
    let day = ((sin_alt + 0.10) / 0.22).clamp(0.0, 1.0);
    let day = day * day * (3.0 - 2.0 * day);
    // Sun colour: deep orange at the horizon, near white when higher.
    let k = ((sin_alt - 0.02) / 0.32).clamp(0.0, 1.0);
    let low = Vec3::new(1.0, 0.52, 0.26);
    let high = Vec3::new(1.0, 0.95, 0.88);
    let sun_colour = low.lerp(high, k);
    let sun_illuminance =
        (46_000.0 * sin_alt.max(0.0).powf(0.45) * (0.35 + 0.65 * day)).max(240.0 * day + 12.0);
    let n_zen = Vec3::new(0.012, 0.018, 0.045);
    let n_hor = Vec3::new(0.030, 0.040, 0.075);
    let d_zen = Vec3::new(0.11, 0.27, 0.62);
    let d_hor = Vec3::new(0.58, 0.72, 0.92);
    let zenith = n_zen.lerp(d_zen, day);
    // Sunrise and sunset: a warm orange band at the horizon and a rose tint
    // higher up while the sun is within about 16 degrees of the horizon.
    let twilight = (1.0 - (sin_alt.abs() / 0.30)).clamp(0.0, 1.0);
    let warm = Vec3::new(1.0, 0.46, 0.20);
    let rose = Vec3::new(0.62, 0.34, 0.46);
    let mut horizon = n_hor.lerp(d_hor, day).lerp(warm, (1.0 - k) * 0.72 * day);
    horizon = horizon.lerp(warm, twilight * 0.45 * day.max(0.25));
    let zenith = zenith.lerp(rose * 0.55, twilight * 0.35 * day);
    let ground = horizon * 0.50 + Vec3::new(0.02, 0.03, 0.02) * day;
    let ambient_colour = Vec3::new(0.55, 0.68, 0.95)
        .lerp(Vec3::new(0.85, 0.62, 0.52), twilight * 0.25 * day)
        .lerp(Vec3::splat(0.35), 1.0 - day);
    // Stars appear once the sun is more than a few degrees below the horizon.
    let stars = ((0.02 - sin_alt) / 0.22).clamp(0.0, 1.0);
    // Default moon direction (opposite the sun, tilted up); the world update
    // replaces it with the real moon position for the place and time.
    let moon_to = Vec3::new(-sun_to.x, 0.55, -sun_to.z).normalize_or(Vec3::Y);
    SkyLook {
        sun_to,
        sun_colour,
        sun_illuminance,
        zenith,
        horizon,
        ground,
        ambient_colour,
        // Sky fill is about a tenth of direct sun in daylight: that keeps
        // shaded walls, roofs and the inside of station sheds readable.
        ambient_brightness: sun_illuminance * 0.09 + 60.0 * (1.0 - day) + 20.0,
        day,
        moon_to,
        moon_visible: 1.0 - day,
        stars,
        twilight,
    }
}

/// CPU copy of the sky gradient for the environment cubemap, with an optional
/// sun lobe so metallic rails, trains, masts and glass catch warm highlights.
fn sky_colour_with_sun(
    dir: Vec3,
    zenith: Vec3,
    horizon: Vec3,
    ground: Vec3,
    sun_dir: Vec3,
    sun_colour: Vec3,
) -> Vec3 {
    let up = dir.y.clamp(-1.0, 1.0);
    let t = up.clamp(0.0, 1.0).powf(0.45);
    let mut col = horizon.lerp(zenith, t);
    if up > -0.05 && sun_dir.y > 0.0 {
        let sd = dir.normalize_or_zero().dot(sun_dir.normalize_or_zero()).max(0.0);
        let glow = sd.powf(24.0) * 0.45 + sd.powf(4.0) * 0.08;
        col += sun_colour * glow * (1.0 - t * 0.4);
    }
    let g = ((-up) / 0.06).clamp(0.0, 1.0);
    col.lerp(ground, g)
}

/// Cube map (6 faces, mip chain) built from the sky gradient for Bevy's
/// `EnvironmentMapLight`. `Rgba8Unorm`, linear values scaled by `scale`.
pub fn make_sky_cubemap(zenith: Vec3, horizon: Vec3, ground: Vec3, scale: f32) -> Image {
    make_sky_cubemap_with_sun(zenith, horizon, ground, Vec3::Y, Vec3::ZERO, scale)
}

/// Cube map with a directional sun glow lobe for crisp specular reflections.
pub fn make_sky_cubemap_with_sun(
    zenith: Vec3,
    horizon: Vec3,
    ground: Vec3,
    sun_dir: Vec3,
    sun_colour: Vec3,
    scale: f32,
) -> Image {
    let size = 64u32;
    let levels = 7u32;
    let mut data = Vec::with_capacity((size * size * 4 * 6 * 2) as usize);
    let face_dir = |face: usize, u: f32, v: f32| -> Vec3 {
        match face {
            0 => Vec3::new(1.0, -v, -u),
            1 => Vec3::new(-1.0, -v, u),
            2 => Vec3::new(u, 1.0, v),
            3 => Vec3::new(u, -1.0, -v),
            4 => Vec3::new(u, -v, 1.0),
            _ => Vec3::new(-u, -v, -1.0),
        }
        .normalize()
    };
    for face in 0..6 {
        for mip in 0..levels {
            let n = (size >> mip).max(1);
            for y in 0..n {
                for x in 0..n {
                    let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                    let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                    let c = sky_colour_with_sun(
                        face_dir(face, u, v),
                        zenith,
                        horizon,
                        ground,
                        sun_dir,
                        sun_colour,
                    ) * scale;
                    data.extend_from_slice(&[
                        (c.x.clamp(0.0, 1.0) * 255.0) as u8,
                        (c.y.clamp(0.0, 1.0) * 255.0) as u8,
                        (c.z.clamp(0.0, 1.0) * 255.0) as u8,
                        255,
                    ]);
                }
            }
        }
    }
    let mut sampler = ImageSamplerDescriptor::linear();
    sampler.address_mode_u = ImageAddressMode::ClampToEdge;
    sampler.address_mode_v = ImageAddressMode::ClampToEdge;
    sampler.address_mode_w = ImageAddressMode::ClampToEdge;
    sampler.mag_filter = ImageFilterMode::Linear;
    sampler.min_filter = ImageFilterMode::Linear;
    sampler.mipmap_filter = ImageFilterMode::Linear;
    // `Image::new` checks the data length against one mip level only, so
    // hand it mip 0 first and then attach the full chain.
    let mip0 = (size * size * 4 * 6) as usize;
    let mut image = Image::new(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        TextureDimension::D2,
        data[..mip0].to_vec(),
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::Cube),
        ..default()
    });
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

/// Spawn the Open World sky dome and add the camera look (bloom, tone
/// mapping, colour grading, image based light) for the Open World session.
#[allow(clippy::too_many_arguments)]
pub fn setup_ow_sky(
    mut commands: Commands,
    kind: Res<SessionKind>,
    data: Option<Res<super::world::OwData>>,
    settings: Res<crate::settings::Settings>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut sky_mats: ResMut<Assets<OwSkyMaterial>>,
    existing: Query<Entity, With<SkyDome>>,
    mut cameras: Query<(Entity, &mut DistanceFog), With<MainCamera>>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    for e in &existing {
        commands.entity(e).despawn();
    }
    // The starting place comes from the loaded corridor, so the sky and sun
    // are right anywhere on Earth. Stirling is only the fallback.
    let origin = data
        .as_ref()
        .and_then(|d| {
            d.prepared
                .as_ref()
                .map(|p| p.alignment.origin)
                .or_else(|| d.alignment.as_ref().map(|a| a.origin))
        })
        .unwrap_or(super::LatLon::new(STIRLING_LAT as f64, STIRLING_LON as f64));
    let (lat, lon) = (origin.lat as f32, origin.lon as f32);
    // One authority resolves the time: the `OW_TIME` hook, else the settings
    // choice (live, fixed hour or running clock). This runs before the world
    // build, so the first chunks use the selected time.
    let (resolved, from_env) = super::conditions::resolve_time_with_env(
        &settings,
        0.0,
        super::weather::unix_now(),
        lon,
        0,
    );
    let (doy, hour_utc, local_hour) = (resolved.doy, resolved.hour_utc, resolved.local_hour);
    let look = sky_look(solar_position(doy, hour_utc, lat, lon));
    let params = SkyParams {
        sun_dir: look.sun_to.extend(0.0),
        sun_colour: look.sun_colour.extend(0.0),
        zenith: look.zenith.extend(0.0),
        horizon: look.horizon.extend(0.0),
        ground: look.ground.extend(0.0),
        cloud: Vec4::new(0.46, 0.012, 1.05, 0.0),
        moon_dir: look.moon_to.extend(look.moon_visible),
        flash: Vec4::ZERO,
        night: Vec4::new(look.stars, 0.0, 0.5, 0.0),
    };
    let material = sky_mats.add(ExtendedMaterial {
        base: StandardMaterial {
            unlit: true,
            ..default()
        },
        extension: OwSkyExt { sky: params },
    });
    let mesh = meshes.add(Sphere::new(2400.0).mesh().uv(48, 24));
    commands.spawn((
        SkyDome,
        Mesh3d(mesh),
        MeshMaterial3d(material.clone()),
        Transform::default(),
        NotShadowCaster,
    ));
    commands.insert_resource(OwSkyState {
        doy,
        hour_utc,
        lat,
        lon,
        local_hour,
        cloud_cover: 0.46,
        cloud_speed: 0.012,
        material,
    });
    commands.insert_resource(super::conditions::OwConditions {
        elapsed_s: 0.0,
        last_time_mode: settings.ow_time_mode,
        time: resolved,
        time_from_env: from_env,
        time_label: super::conditions::time_label(&settings, from_env, resolved),
    });
    // Image based sky light with directional sun lobe for metallic reflections.
    let cube = images.add(make_sky_cubemap_with_sun(
        look.zenith,
        look.horizon,
        look.ground,
        look.sun_to,
        look.sun_colour * look.day,
        1.0,
    ));
    for (camera, mut fog) in &mut cameras {
        fog.color = Color::linear_rgb(look.horizon.x, look.horizon.y, look.horizon.z);
        fog.falloff = FogFalloff::ExponentialSquared { density: 0.00055 };
        commands.entity(camera).insert((
            Bloom::NATURAL,
            Tonemapping::TonyMcMapface,
            ColorGrading {
                global: ColorGradingGlobal {
                    post_saturation: 1.10,
                    ..default()
                },
                ..default()
            },
            EnvironmentMapLight {
                diffuse_map: cube.clone(),
                specular_map: cube.clone(),
                intensity: 175.0,
                ..default()
            },
        ));
    }
    info!(
        "Open World sky: day {:.0}, {:.2} h UTC at {:.3}, {:.3}, sun altitude {:.1} deg, azimuth {:.1} deg",
        doy,
        hour_utc,
        lat,
        lon,
        look.sun_to.y.asin().to_degrees(),
        solar_position(doy, hour_utc, lat, lon).azimuth.to_degrees()
    );
}

/// Each frame: move and colour the sun, sky, fog, ambient light and water
/// reflection fallback from the solar position.
#[allow(clippy::too_many_arguments)]
pub fn update_ow_sky(
    state: Option<ResMut<OwSkyState>>,
    data: Option<Res<super::world::OwData>>,
    weather: Option<Res<super::weather::OwWeather>>,
    time: Res<Time>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform), With<SunLight>>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut clear: ResMut<ClearColor>,
    mut fogs: Query<&mut DistanceFog, With<MainCamera>>,
    mut sky_mats: ResMut<Assets<OwSkyMaterial>>,
    mats: Option<Res<OwMaterials>>,
    mut water_mats: ResMut<Assets<OwWaterMaterial>>,
    mut visuals: ResMut<crate::environment::EnvironmentVisuals>,
) {
    let Some(mut state) = state else {
        return;
    };
    // The sun position follows the loaded corridor, so the sky is right
    // anywhere in the world.
    if let Some(origin) = data
        .as_ref()
        .and_then(|d| d.alignment.as_ref())
        .map(|a| a.origin)
    {
        let (lat, lon) = (origin.lat as f32, origin.lon as f32);
        if (state.lat - lat).abs() > 1e-4 || (state.lon - lon).abs() > 1e-4 {
            state.lat = lat;
            state.lon = lon;
        }
    }
    let base_look = sky_look(solar_position(
        state.doy,
        state.hour_utc,
        state.lat,
        state.lon,
    ));
    // Live weather (or the manual override) changes the sun and moon light,
    // sky tint, fog distance and wetness. `WeatherState` is plain data, so a
    // test can set it directly.
    let wstate = weather.as_ref().map(|w| w.shown).unwrap_or_default();
    let mut base_look = base_look;
    // Real moon position for the place and time: moon disc, moon light and
    // the phase that sets how much of the disc is lit.
    let moon_pos = super::sky::moon_position(state.doy, state.hour_utc, state.lat, state.lon);
    let moon_to = sun_direction(moon_pos);
    let moon_hi = moon_pos.altitude.sin();
    base_look.moon_to = moon_to;
    base_look.moon_visible = ((moon_hi + 0.02) / 0.14).clamp(0.0, 1.0);
    let sun_pos = solar_position(state.doy, state.hour_utc, state.lat, state.lon);
    let moon_phase = ((1.0 - sun_direction(sun_pos).dot(moon_to)) * 0.5).clamp(0.0, 1.0);
    let mut wl = super::weather::weather_look(base_look, &wstate);
    // Moon light direction follows the moon; overcast cloud hides the disc
    // and cuts the moon light.
    wl.sky.moon_to = moon_to;
    wl.sky.moon_visible =
        (base_look.moon_visible * (1.0 - 0.92 * wstate.cloud.clamp(0.0, 1.0))).clamp(0.0, 1.0);
    let look = wl.sky;
    // Lightning: a short flash lights the sky, clouds and ground. The sky
    // shader also draws the bolt at the strike azimuth.
    let (flash_amt, bolt_az, bolt_seed, bolt_on) = weather
        .as_ref()
        .map(|w| w.thunder_visual())
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    for (mut light, mut tf) in &mut suns {
        tf.translation = Vec3::ZERO;
        *tf = Transform::from_translation(Vec3::ZERO).looking_to(-look.sun_to, Vec3::Y);
        light.color = Color::srgb(
            (look.sun_colour.x + 0.55 * flash_amt).min(1.0),
            (look.sun_colour.y + 0.62 * flash_amt).min(1.0),
            (look.sun_colour.z + 0.85 * flash_amt).min(1.0),
        );
        light.illuminance = look.sun_illuminance + flash_amt * 9_000.0;
    }
    ambient.color = Color::srgb(
        look.ambient_colour.x,
        look.ambient_colour.y,
        look.ambient_colour.z,
    );
    ambient.brightness = look.ambient_brightness + flash_amt * 190.0;
    // Camera exposure: EV 12.1 on a bright day, less at night. `apply_exposure`
    // copies this value to the camera each frame.
    visuals.ev100 = 12.1 - 1.15 * (1.0 - look.day) + wl.ev_adjust;
    visuals.night = 1.0 - look.day;
    visuals.wet = wl.wet;
    let haze = Color::linear_rgb(wl.fog_colour.x, wl.fog_colour.y, wl.fog_colour.z);
    clear.0 = haze;
    for mut fog in &mut fogs {
        fog.color = haze;
        fog.falloff = FogFalloff::ExponentialSquared {
            density: wl.fog_density,
        };
    }
    if let Some(mut m) = sky_mats.get_mut(&state.material) {
        m.extension.sky = SkyParams {
            sun_dir: look.sun_to.extend(0.0),
            sun_colour: look.sun_colour.extend(0.0),
            zenith: look.zenith.extend(0.0),
            horizon: look.horizon.extend(0.0),
            ground: look.ground.extend(0.0),
            cloud: Vec4::new(
                wl.cloud_cover,
                wl.cloud_speed,
                (0.35 + 0.75 * look.day) * wl.cloud_brightness,
                time.elapsed_secs(),
            ),
            moon_dir: look.moon_to.extend(look.moon_visible),
            flash: Vec4::new(flash_amt, bolt_az, bolt_seed, bolt_on),
            night: Vec4::new(
                wl.stars,
                look.moon_visible * (0.35 + 0.65 * moon_phase) * 1.35,
                moon_phase,
                0.0,
            ),
        };
    }
    if let Some(mats) = mats {
        if let Some(mut w) = water_mats.get_mut(&mats.water) {
            w.extension.water.sun_dir = look.sun_to.extend(0.0);
            w.extension.water.sun_colour = look.sun_colour.extend(1.0);
            w.extension.water.sky_zenith = look.zenith.extend(1.0);
            w.extension.water.sky_horizon = look.horizon.extend(0.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summer_solstice_midday_at_stirling() {
        // 21 June, 13:00 UTC (14:00 BST): the sun stands high in the south.
        let p = solar_position(172.0, 13.0, STIRLING_LAT, STIRLING_LON);
        let alt = p.altitude.to_degrees();
        let az = p.azimuth.to_degrees();
        assert!(alt > 52.0 && alt < 60.0, "altitude {alt}");
        assert!(az > 170.0 && az < 230.0, "azimuth {az}");
    }

    #[test]
    fn equinox_noon_sun_height_matches_latitude() {
        // 20 March, 12:15 UTC: sun height ~ 90 - latitude = 33.9 deg.
        let p = solar_position(79.5, 12.25, STIRLING_LAT, STIRLING_LON);
        let alt = p.altitude.to_degrees();
        assert!((alt - 33.9).abs() < 2.0, "altitude {alt}");
        assert!(p.azimuth.to_degrees() > 170.0 && p.azimuth.to_degrees() < 190.0);
    }

    #[test]
    fn winter_midnight_sun_is_below_horizon() {
        let p = solar_position(355.0, 0.0, STIRLING_LAT, STIRLING_LON);
        assert!(p.altitude.to_degrees() < -40.0);
        let look = sky_look(p);
        assert!(look.day < 0.01);
        assert!(look.sun_illuminance < 100.0);
        // Midnight sky is dark blue, not black.
        assert!(look.zenith.z > look.zenith.x);
        assert!(look.zenith.length() > 0.01);
    }

    #[test]
    fn low_sun_is_warmer_and_dimmer_than_high_sun() {
        let high = sky_look(solar_position(172.0, 13.0, STIRLING_LAT, STIRLING_LON));
        let low = sky_look(solar_position(172.0, 5.0, STIRLING_LAT, STIRLING_LON));
        assert!(high.sun_illuminance > low.sun_illuminance * 2.0);
        let hr = high.sun_colour.x / high.sun_colour.z;
        let lr = low.sun_colour.x / low.sun_colour.z;
        assert!(lr > hr, "low sun ratio {lr} vs high {hr}");
        assert!(high.day > 0.99);
    }

    #[test]
    fn night_sky_has_stars_and_a_moon_direction() {
        let night = sky_look(solar_position(355.0, 1.0, STIRLING_LAT, STIRLING_LON));
        let day = sky_look(solar_position(172.0, 13.0, STIRLING_LAT, STIRLING_LON));
        assert!(night.stars > 0.95, "stars {} at night", night.stars);
        assert!(day.stars < 0.01, "stars {} by day", day.stars);
        assert!(night.moon_to.length() > 0.99);
        let m = moon_position(355.0, 1.0, STIRLING_LAT, STIRLING_LON);
        assert!(m.altitude.to_degrees() >= -90.0 && m.altitude.to_degrees() <= 90.0);
        assert!(m.azimuth >= 0.0 && m.azimuth < std::f32::consts::TAU);
        let dir = sun_direction(m);
        assert!((dir.length() - 1.0).abs() < 0.01);
        // The moon moves against the stars from hour to hour.
        let later = moon_position(355.0, 4.0, STIRLING_LAT, STIRLING_LON);
        assert!(
            (later.azimuth - m.azimuth).abs() > 0.1 || (later.altitude - m.altitude).abs() > 0.01
        );
    }

    #[test]
    fn sunset_is_warmer_than_high_noon() {
        let noon = sky_look(solar_position(172.0, 13.0, STIRLING_LAT, STIRLING_LON));
        let dusk = sky_look(solar_position(172.0, 21.3, STIRLING_LAT, STIRLING_LON));
        assert!(
            dusk.twilight > noon.twilight + 0.5,
            "twilight {}",
            dusk.twilight
        );
        let nr = noon.horizon.x / noon.horizon.z;
        let dr = dusk.horizon.x / dusk.horizon.z;
        assert!(dr > nr * 1.3, "horizon ratio dusk {dr} vs noon {nr}");
    }

    #[test]
    fn cubemap_has_six_faces_and_a_full_mip_chain() {
        let img = make_sky_cubemap(
            Vec3::new(0.1, 0.3, 0.6),
            Vec3::new(0.6, 0.7, 0.9),
            Vec3::new(0.2, 0.2, 0.2),
            1.0,
        );
        assert_eq!(img.texture_descriptor.size.depth_or_array_layers, 6);
        assert_eq!(img.texture_descriptor.mip_level_count, 7);
        assert_eq!(
            img.data.as_ref().unwrap().len(),
            6 * (64 * 64 + 32 * 32 + 16 * 16 + 8 * 8 + 4 * 4 + 2 * 2 + 1) * 4
        );
        let v = img.texture_view_descriptor.as_ref().unwrap();
        assert_eq!(v.dimension, Some(TextureViewDimension::Cube));
    }

    #[test]
    fn sun_cubemap_brightens_sun_facing_direction() {
        let with_sun = make_sky_cubemap_with_sun(
            Vec3::new(0.1, 0.3, 0.6),
            Vec3::new(0.5, 0.6, 0.8),
            Vec3::new(0.2, 0.2, 0.2),
            Vec3::new(0.0, 0.5, 1.0).normalize(),
            Vec3::new(1.0, 0.9, 0.7),
            1.0,
        );
        let plain = make_sky_cubemap(
            Vec3::new(0.1, 0.3, 0.6),
            Vec3::new(0.5, 0.6, 0.8),
            Vec3::new(0.2, 0.2, 0.2),
            1.0,
        );
        let sum_a: u64 = with_sun.data.as_ref().unwrap().iter().map(|&b| b as u64).sum();
        let sum_b: u64 = plain.data.as_ref().unwrap().iter().map(|&b| b as u64).sum();
        assert!(sum_a > sum_b, "sun lobe should brighten the sky cubemap");
    }
}
