//! Open World sky, sun and camera look.
//!
//! The sun position comes from the real date, time and the loaded corridor's
//! place (NOAA solar position with atmospheric refraction). The same sun
//! drives a custom sky
//! dome, the directional sun light, the ambient light, the height fog, the
//! water reflection fallback and an environment cubemap for image based
//! lighting. The camera gets filmic tone mapping, colour grading and bloom.
//!
//! Set `OW_TIME=YYYY-MM-DDTHH:MM` (local time) to change the moment.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{
    CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap,
    EnvironmentMapLight, NotShadowCaster,
};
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
///
/// This is NOAA's General Solar Position spreadsheet (Meeus' formulas) with
/// the same atmospheric refraction approximation as the reference viewer: a
/// low sun is lifted by about half a degree, so sunrise, sunset and long
/// golden-hour shadows sit where the eye expects them.
pub fn solar_position(doy: f32, hour_utc: f32, lat_deg: f32, lon_deg: f32) -> SolarPos {
    use std::f64::consts::PI;
    let d2r = PI / 180.0;
    let r2d = 180.0 / PI;
    // Days since J2000.0 (1 January 2000, 12:00 UTC); 1 January 2026 is day
    // 9497. The year only enters the slow precession terms.
    let d = 9497.0 + f64::from(doy) - 1.0 + (f64::from(hour_utc) - 12.0) / 24.0;
    let t = d / 36525.0;
    let l0 = ((280.46646 + t * (36000.76983 + t * 0.0003032)) % 360.0 + 360.0) % 360.0;
    let m = 357.52911 + t * (35999.05029 - 0.0001537 * t);
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let mr = m * d2r;
    let c = mr.sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + (2.0 * mr).sin() * (0.019993 - 0.000101 * t)
        + (3.0 * mr).sin() * 0.000289;
    let omega = 125.04 - 1934.136 * t;
    let lambda = (l0 + c - 0.00569 - 0.00478 * (omega * d2r).sin()) * d2r;
    let eps0 = 23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let eps = (eps0 + 0.00256 * (omega * d2r).cos()) * d2r;
    let decl = (eps.sin() * lambda.sin()).asin();
    let y = (eps / 2.0).tan().powi(2);
    let l0r = l0 * d2r;
    let eot = 4.0
        * r2d
        * (y * (2.0 * l0r).sin() - 2.0 * e * mr.sin() + 4.0 * e * y * mr.sin() * (2.0 * l0r).cos()
            - 0.5 * y * y * (4.0 * l0r).sin()
            - 1.25 * e * e * (2.0 * mr).sin());
    let utc_min = (f64::from(hour_utc) * 60.0).rem_euclid(1440.0);
    let tst = (utc_min + eot + 4.0 * f64::from(lon_deg)).rem_euclid(1440.0);
    let mut ha = tst / 4.0 - 180.0;
    if ha < -180.0 {
        ha += 360.0;
    }
    let latr = f64::from(lat_deg) * d2r;
    let har = ha * d2r;
    let cz =
        ((latr.sin() * decl.sin() + latr.cos() * decl.cos() * har.cos()) as f64).clamp(-1.0, 1.0);
    let zen = cz.acos();
    let mut az = (har
        .sin()
        .atan2(har.cos() * latr.sin() - decl.tan() * latr.cos())
        * r2d
        + 180.0)
        .rem_euclid(360.0);
    if az < 0.0 {
        az += 360.0;
    }
    let geometric_el = 90.0 - zen * r2d;
    // NOAA atmospheric refraction approximation (degrees).
    let mut refraction = 0.0;
    if geometric_el <= 85.0 {
        let te = (geometric_el * d2r).tan();
        if geometric_el > 5.0 {
            refraction = 58.1 / te - 0.07 / te.powi(3) + 0.000086 / te.powi(5);
        } else if geometric_el > -0.575 {
            refraction = 1735.0
                + geometric_el
                    * (-518.2
                        + geometric_el * (103.4 + geometric_el * (-12.79 + geometric_el * 0.711)));
        } else {
            refraction = -20.774 / te;
        }
        refraction /= 3600.0;
    }
    SolarPos {
        altitude: ((geometric_el + refraction) * d2r) as f32,
        azimuth: (az * d2r) as f32,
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

fn srgb_hex(hex: u32) -> Vec3 {
    fn channel(v: u32) -> f32 {
        let s = (v & 0xff) as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    Vec3::new(channel(hex >> 16), channel(hex >> 8), channel(hex))
}

fn elevation_colour(alt_deg: f32, keys: &[(f32, u32)]) -> Vec3 {
    if alt_deg <= keys[0].0 {
        return srgb_hex(keys[0].1);
    }
    for pair in keys.windows(2) {
        if alt_deg <= pair[1].0 {
            let t = ((alt_deg - pair[0].0) / (pair[1].0 - pair[0].0)).clamp(0.0, 1.0);
            return srgb_hex(pair[0].1).lerp(srgb_hex(pair[1].1), t);
        }
    }
    srgb_hex(keys[keys.len() - 1].1)
}

fn elevation_scalar(alt_deg: f32, keys: &[(f32, f32)]) -> f32 {
    if alt_deg <= keys[0].0 {
        return keys[0].1;
    }
    for pair in keys.windows(2) {
        if alt_deg <= pair[1].0 {
            let t = ((alt_deg - pair[0].0) / (pair[1].0 - pair[0].0)).clamp(0.0, 1.0);
            return pair[0].1 + (pair[1].1 - pair[0].1) * t;
        }
    }
    keys[keys.len() - 1].1
}

/// Sky and light colours by sun elevation in degrees, following the daylight
/// keyframes of the reference viewer: a deep blue high sky, a pale blue
/// horizon by day, and a warm orange horizon with a cool violet zenith through
/// sunrise and sunset. Hex values are sRGB and converted to linear here.
const ZENITH_KEYS: &[(f32, u32)] = &[
    (-18.0, 0x0a0f1c),
    (-8.0, 0x141c33),
    (-3.0, 0x283255),
    (0.0, 0x4c4766),
    (4.0, 0x42698f),
    (12.0, 0x356ea8),
    (25.0, 0x2865ad),
];
const HORIZON_KEYS: &[(f32, u32)] = &[
    (-18.0, 0x111a2c),
    (-8.0, 0x1e2a45),
    (-3.0, 0x4f4c66),
    (0.0, 0xc98b6e),
    (4.0, 0xd4a887),
    (12.0, 0xaec9e5),
    (25.0, 0xa0c1e6),
];
const GROUND_KEYS: &[(f32, u32)] = &[
    (-18.0, 0x141210),
    (-8.0, 0x161412),
    (-3.0, 0x221d1a),
    (0.0, 0x3a3028),
    (4.0, 0x463a2e),
    (12.0, 0x544a3c),
    (25.0, 0x5a5246),
];
const AMBIENT_KEYS: &[(f32, u32)] = &[
    (-18.0, 0x3a4a66),
    (-8.0, 0x3e4c6a),
    (-3.0, 0x6a6f90),
    (0.0, 0xb6a7b0),
    (4.0, 0xd2cfd6),
    (12.0, 0xdbe8f6),
    (25.0, 0xdfeeff),
];
const SUN_KEYS: &[(f32, u32)] = &[
    (-18.0, 0x8fa3c8),
    (-8.0, 0x8fa3c8),
    (-3.0, 0xff9a60),
    (0.0, 0xff8a4a),
    (4.0, 0xffb070),
    (12.0, 0xffe2c0),
    (25.0, 0xffffff),
];
const SUN_STRENGTH_KEYS: &[(f32, f32)] = &[
    (-18.0, 0.0),
    (-8.0, 0.0),
    (-3.0, 0.0),
    (0.0, 0.35),
    (4.0, 0.90),
    (12.0, 1.40),
    (25.0, 1.60),
];
const AMBIENT_STRENGTH_KEYS: &[(f32, f32)] = &[
    (-18.0, 0.35),
    (-8.0, 0.40),
    (-3.0, 0.60),
    (0.0, 0.85),
    (4.0, 1.00),
    (12.0, 1.20),
    (25.0, 1.30),
];

pub fn sky_look(pos: SolarPos) -> SkyLook {
    let alt_deg = pos.altitude.to_degrees();
    let sun_to = sun_direction(pos);
    let smooth = |x: f32| {
        let t = x.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // 0 at night (-4 degrees and lower), 1 by late morning. Lamps and the
    // night exposure use this; the sky colours use their own elevation keys.
    let day = smooth((alt_deg + 4.0) / 14.0);
    let zenith = elevation_colour(alt_deg, ZENITH_KEYS);
    let horizon = elevation_colour(alt_deg, HORIZON_KEYS);
    let ground = elevation_colour(alt_deg, GROUND_KEYS);
    let ambient_colour = elevation_colour(alt_deg, AMBIENT_KEYS);
    let sun_colour = elevation_colour(alt_deg, SUN_KEYS);
    // Reference sun strength: 0.35 at the horizon, 0.90 at 4 degrees, 1.40
    // at 12 degrees and 1.60 high in the sky. The scale keeps the high sun
    // illuminance of 46,000 lux with the EV 12.1 camera and sky radiance.
    let sun_illuminance = 24_000.0 * elevation_scalar(alt_deg, SUN_STRENGTH_KEYS) / 1.60;
    let ambient_brightness = 1_800.0 * elevation_scalar(alt_deg, AMBIENT_STRENGTH_KEYS) / 1.30;
    // Sunrise and sunset strength, 1 when the sun is near the horizon.
    let twilight = (1.0 - alt_deg.abs() / 12.0).clamp(0.0, 1.0);
    // Stars appear once the sun is well below the horizon.
    let stars = smooth((-3.0 - alt_deg) / 9.0);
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
        // Hemisphere-style sky fill: about a tenth of the day's sun, but still
        // 1,100 lux at night so shaded walls and foliage never read as black.
        ambient_brightness,
        day,
        moon_to,
        moon_visible: 1.0 - day,
        stars,
        twilight,
    }
}

/// Shadow cascades for the Open World sun. The last cascade reaches 1,000 m
/// on Medium and 1,400 m on High, so the shadow limit sits far outside the
/// train's neighbourhood and vanishes into haze instead of cutting a sharp
/// line near the track.
pub fn ow_shadow_config(quality: crate::settings::Quality) -> CascadeShadowConfig {
    let (num_cascades, first_cascade_far_bound, maximum_distance, overlap_proportion) =
        match quality {
            crate::settings::Quality::Low => (2, 24.0, 420.0, 0.20),
            crate::settings::Quality::Medium => (4, 32.0, 1000.0, 0.28),
            crate::settings::Quality::High => (4, 36.0, 1400.0, 0.30),
        };
    CascadeShadowConfigBuilder {
        num_cascades,
        minimum_distance: 0.5,
        first_cascade_far_bound,
        maximum_distance,
        overlap_proportion,
        ..default()
    }
    .build()
}

/// CPU copy of the sky gradient for the environment cubemap.
fn sky_colour(dir: Vec3, zenith: Vec3, horizon: Vec3, ground: Vec3) -> Vec3 {
    let up = dir.y.clamp(-1.0, 1.0);
    let t = up.clamp(0.0, 1.0).powf(0.55);
    let col = horizon.lerp(zenith, t);
    let g = ((-up) / 0.04).clamp(0.0, 1.0);
    col.lerp(horizon.lerp(ground, 0.10), g)
}

/// Cube map (6 faces, mip chain) built from the sky gradient for Bevy's
/// `EnvironmentMapLight`. `Rgba8Unorm`, linear values scaled by `scale`.
pub fn make_sky_cubemap(zenith: Vec3, horizon: Vec3, ground: Vec3, scale: f32) -> Image {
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
                    let c = sky_colour(face_dir(face, u, v), zenith, horizon, ground) * scale;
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
    mut suns: Query<(Entity, &mut DirectionalLight), With<SunLight>>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    for e in &existing {
        commands.entity(e).despawn();
    }
    // The Open World sun shadows cover the train's neighbourhood with four
    // cascades and a far limit well past the visible track. Every Open World
    // surface, tree, bridge and train part casts and receives them.
    let shadow_size = match settings.quality {
        crate::settings::Quality::Low => 1024,
        crate::settings::Quality::Medium => 2048,
        crate::settings::Quality::High => 4096,
    };
    commands.insert_resource(DirectionalLightShadowMap { size: shadow_size });
    for (entity, mut light) in &mut suns {
        light.shadow_maps_enabled = settings.quality != crate::settings::Quality::Low;
        light.shadow_depth_bias = 0.03;
        light.shadow_normal_bias = 1.4;
        commands
            .entity(entity)
            .insert(ow_shadow_config(settings.quality));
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
        horizon: look.horizon.extend(look.twilight),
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
    // Image based sky light.
    let cube = images.add(make_sky_cubemap(
        look.zenith,
        look.horizon,
        look.ground,
        1.0,
    ));
    for (camera, mut fog) in &mut cameras {
        fog.color = Color::linear_rgb(look.horizon.x, look.horizon.y, look.horizon.z);
        fog.falloff = FogFalloff::ExponentialSquared {
            density: super::weather::CLEAR_HAZE_DENSITY,
        };
        commands.entity(camera).insert((
            Bloom::NATURAL,
            Tonemapping::TonyMcMapface,
            ColorGrading {
                global: ColorGradingGlobal {
                    post_saturation: 1.08,
                    ..default()
                },
                ..default()
            },
            EnvironmentMapLight {
                diffuse_map: cube.clone(),
                specular_map: cube.clone(),
                intensity: 130.0,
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
    let phase_light = {
        let t = ((moon_phase - 0.02) / 0.10).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // The moon disc only shows at night and once it has a lit face; by day
    // a new moon must never sit as a dark bite across the sun.
    wl.sky.moon_visible = (base_look.moon_visible
        * (1.0 - 0.92 * wstate.cloud.clamp(0.0, 1.0))
        * (1.0 - base_look.day.clamp(0.0, 1.0))
        * phase_light)
        .clamp(0.0, 1.0);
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
        light.color = Color::linear_rgb(
            (look.sun_colour.x + 0.55 * flash_amt).min(1.0),
            (look.sun_colour.y + 0.62 * flash_amt).min(1.0),
            (look.sun_colour.z + 0.85 * flash_amt).min(1.0),
        );
        light.illuminance = look.sun_illuminance + flash_amt * 9_000.0;
    }
    ambient.color = Color::linear_rgb(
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
            horizon: look.horizon.extend(look.twilight),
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
                look.moon_visible * (0.20 + 0.80 * moon_phase) * 1.35,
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
        let low = sky_look(solar_position(172.0, 20.8, STIRLING_LAT, STIRLING_LON));
        assert!(high.sun_illuminance > low.sun_illuminance * 2.0);
        let hr = high.sun_colour.x / high.sun_colour.z;
        let lr = low.sun_colour.x / low.sun_colour.z;
        assert!(lr > hr, "low sun ratio {lr} vs high {hr}");
        assert!(low.sun_illuminance > 4_000.0, "low sun stays bright");
        assert!(high.day > 0.99);
    }

    #[test]
    fn solar_refraction_lifts_the_sun_at_the_horizon() {
        // At 20:45 UTC on the solstice the sun's centre is at about the
        // horizon at Stirling; refraction puts the apparent disc just above.
        let p = solar_position(172.0, 20.75, STIRLING_LAT, STIRLING_LON);
        let alt = p.altitude.to_degrees();
        assert!(alt > -0.5 && alt < 2.0, "apparent altitude {alt}");
    }

    #[test]
    fn sky_colour_changes_from_noon_to_sunset() {
        let noon = sky_look(solar_position(172.0, 13.0, STIRLING_LAT, STIRLING_LON));
        let dusk = sky_look(solar_position(172.0, 20.5, STIRLING_LAT, STIRLING_LON));
        // Day sky is blue: zenith blue over red. Dusk horizon is orange:
        // red over blue.
        assert!(noon.zenith.z > noon.zenith.x * 2.0);
        assert!(noon.horizon.z > noon.horizon.x);
        assert!(dusk.horizon.x > dusk.horizon.z);
        assert!(noon.horizon.z > dusk.horizon.z * 1.5);
        assert!(dusk.ground.x > dusk.ground.z);
    }

    #[test]
    fn shadow_limits_cover_the_train_neighbourhood() {
        let medium = ow_shadow_config(crate::settings::Quality::Medium);
        let high = ow_shadow_config(crate::settings::Quality::High);
        assert!(medium.bounds.last().copied().unwrap_or(0.0) >= 900.0);
        assert!(high.bounds.last().copied().unwrap_or(0.0) >= 1200.0);
        assert!(medium.bounds.len() == 4 && high.bounds.len() == 4);
        assert!(medium.overlap_proportion >= 0.2);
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
        let dusk = sky_look(solar_position(172.0, 20.4, STIRLING_LAT, STIRLING_LON));
        assert!(
            dusk.twilight > noon.twilight + 0.4,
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
}
