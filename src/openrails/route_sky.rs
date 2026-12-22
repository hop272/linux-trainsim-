//! Route environment (`.env`) reader and OpenRails-style sky layers.
//!
//! OpenRails builds the sky from the route `ENVFILES/<season><weather>.env`
//! file. The file lists:
//! - sky layers: a day dome texture, an optional night/star layer with fade
//!   times, and cloud layers with UV scroll and tile counts;
//! - satellites: the sun and moon textures, rise/set times, directional and
//!   ambient colours, and fog hints.
//!
//! `setup_route_sky` loads those textures through the same ACE/DDS reader as
//! route shapes and spawns translucent sky spheres around the camera. The
//! game falls back to the procedural sky when the route has no `.env` file or
//! its textures cannot be read.

use bevy::{
    asset::RenderAssetUsages,
    light::NotShadowCaster,
    math::Affine2,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::path::{Path, PathBuf};

use crate::{
    openrails::shapes,
    openrails::{self, Node},
    settings::{Quality, Settings, Weather},
    world::{MainCamera, SkyDome},
};

/// Marker on every sky entity made from a route `.env` file. `environment`
/// uses it so the generic sky tint does not overwrite the route textures.
#[derive(Component)]
pub struct RouteSkyLayer;

#[derive(Component)]
pub struct RouteSkyNight;

#[derive(Component)]
pub struct RouteSkyCloud;

#[derive(Component)]
pub struct RouteSkySun;

#[derive(Component)]
pub struct RouteSkyMoon;

/// One sky layer from a route `.env` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteSkyLayerInfo {
    pub texture: String,
    pub mode: String,
    pub scroll: [f32; 2],
    pub tiles: [f32; 2],
    /// Fade-in begin/end in hours, when the layer has a fade window.
    pub fade_in: Option<[f32; 2]>,
    /// Fade-out begin/end in hours, when the layer has a fade window.
    pub fade_out: Option<[f32; 2]>,
}

impl RouteSkyLayerInfo {
    /// True when the layer is a night layer (stars, moon sky and so on).
    pub fn is_night(&self) -> bool {
        let name = self.texture.to_ascii_lowercase();
        self.fade_in.is_some()
            || self.fade_out.is_some()
            || name.contains("star")
            || name.contains("night")
            || name.contains("moon")
    }

    /// True when the layer is the opaque day sky.
    pub fn is_day(&self) -> bool {
        self.mode.eq_ignore_ascii_case("TexDiff")
            && !self.is_night()
            && !self.texture.to_ascii_lowercase().contains("cloud")
    }

    /// True when the layer is a cloud layer.
    pub fn is_cloud(&self) -> bool {
        let name = self.texture.to_ascii_lowercase();
        name.contains("cloud") || self.mode.eq_ignore_ascii_case("BlendATexDiff")
    }
}

/// One sun or moon entry from `world_sky_satellites`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteSkySatellite {
    /// OpenRails value: 1 = Sun, 0 = Moon, other values = unknown.
    pub light: i32,
    pub texture: String,
    pub rise_hours: f32,
    pub set_hours: f32,
    pub low_scale: f32,
    pub high_scale: f32,
    pub dir_rise: [f32; 3],
    pub dir_high: [f32; 3],
    pub dir_set: [f32; 3],
    pub amb_rise: [f32; 3],
    pub amb_high: [f32; 3],
    pub amb_set: [f32; 3],
    pub fog: f32,
}

/// One water surface layer from `world_water_layers` in a route `.env` file.
/// OpenRails draws one full water mesh per layer, each at the tile water
/// height plus `height`, blended with the layer texture.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteWaterLayer {
    pub height: f32,
    pub texture: String,
}

/// Parsed information from one route `.env` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteEnvironment {
    pub source: PathBuf,
    pub layers: Vec<RouteSkyLayerInfo>,
    pub satellites: Vec<RouteSkySatellite>,
    /// Water layers from `world_water`, in draw order (bottom first).
    pub water_layers: Vec<RouteWaterLayer>,
    /// Average horizon colour of the day sky texture, in sRGB 0..1.
    pub horizon: [f32; 3],
    /// Average upper colour of the day sky texture, in sRGB 0..1.
    pub zenith: [f32; 3],
    /// Fog distance hint from the sun satellite's `world_sky_satellite_fog`.
    pub fog_hint: f32,
}

impl RouteEnvironment {
    pub fn day_layer(&self) -> Option<&RouteSkyLayerInfo> {
        self.layers
            .iter()
            .find(|layer| layer.is_day())
            .or_else(|| self.layers.first())
    }

    pub fn night_layer(&self) -> Option<&RouteSkyLayerInfo> {
        self.layers.iter().find(|layer| layer.is_night())
    }

    pub fn cloud_layers(&self) -> Vec<&RouteSkyLayerInfo> {
        let day = self.day_layer().map(|l| l.texture.as_str());
        let night = self.night_layer().map(|l| l.texture.as_str());
        self.layers
            .iter()
            .enumerate()
            .filter(|(index, layer)| {
                *index > 0
                    && Some(layer.texture.as_str()) != day
                    && Some(layer.texture.as_str()) != night
                    && (layer.is_cloud() || layer.mode.to_ascii_lowercase().contains("blend"))
            })
            .map(|(_, layer)| layer)
            .collect()
    }

    pub fn sun(&self) -> Option<&RouteSkySatellite> {
        self.satellites
            .iter()
            .find(|s| s.light == 1)
            .or_else(|| {
                self.satellites
                    .iter()
                    .find(|s| s.texture.to_ascii_lowercase().contains("sun"))
            })
            .or_else(|| self.satellites.get(1))
    }

    pub fn moon(&self) -> Option<&RouteSkySatellite> {
        self.satellites
            .iter()
            .find(|s| s.light == 0 && s.texture.to_ascii_lowercase().contains("moon"))
            .or_else(|| {
                self.satellites
                    .iter()
                    .rev()
                    .find(|s| s.light == 0 && s.texture.to_ascii_lowercase().contains("moon"))
            })
            .or_else(|| self.satellites.iter().rev().find(|s| s.light == 0))
            .or_else(|| self.satellites.last())
    }

    /// Directional sun colour for a sun altitude (`-1` night .. `1` noon),
    /// following OpenRails' rise/high/set colour triplets.
    pub fn sun_colour(&self, altitude: f32) -> [f32; 3] {
        let Some(sun) = self.sun() else {
            return [1.0, 0.95, 0.86];
        };
        let colour = if altitude <= 0.0 {
            sun.dir_set
        } else if altitude < 0.45 {
            mix3(
                sun.dir_rise,
                sun.dir_high,
                (altitude / 0.45).clamp(0.0, 1.0),
            )
        } else {
            sun.dir_high
        };
        if colour.iter().sum::<f32>() < 0.03 {
            [1.0, 0.95, 0.86]
        } else {
            colour
        }
    }

    /// Ambient colour for a sun altitude.
    pub fn ambient_colour(&self, altitude: f32) -> [f32; 3] {
        let Some(sun) = self.sun() else {
            return [0.72, 0.80, 0.95];
        };
        if altitude <= 0.0 {
            sun.amb_set
        } else if altitude < 0.45 {
            mix3(
                sun.amb_rise,
                sun.amb_high,
                (altitude / 0.45).clamp(0.0, 1.0),
            )
        } else {
            sun.amb_high
        }
    }

    /// Fog colour derived from the route day sky horizon and ambient colour.
    /// The horizon is pulled toward neutral haze because OpenRails fog is a
    /// soft grey-blue, not a saturated sky blue.
    pub fn fog_colour(&self, day: f32, night: f32) -> [f32; 3] {
        let ambient = self.ambient_colour(0.6);
        let horizon = if self.horizon.iter().sum::<f32>() > 0.08 {
            self.horizon
        } else {
            [0.65, 0.68, 0.72]
        };
        let mut fog = mix3(horizon, ambient, 0.55);
        let luma = (0.2126 * fog[0] + 0.7152 * fog[1] + 0.0722 * fog[2]).clamp(0.0, 1.0);
        let grey = [luma * 0.98 + 0.16, luma * 1.0 + 0.18, luma * 1.02 + 0.21];
        fog = mix3(fog, grey, 0.72);
        let light = 0.10 + 0.90 * day;
        for c in fog.iter_mut() {
            *c = (*c * light).clamp(0.0, 1.0);
        }
        // Keep a little colour in the dark fog, like MSTS night fog.
        for (i, floor) in [0.05, 0.05, 0.06].into_iter().enumerate() {
            fog[i] = fog[i].max(floor * (0.5 + 0.5 * night));
        }
        fog
    }
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn parse_clock(value: &str) -> Option<f32> {
    let mut parts = value.trim().trim_matches('"').split(':');
    let hours: f32 = parts.next()?.trim().parse().ok()?;
    let minutes: f32 = parts.next()?.trim().parse().ok()?;
    let seconds: f32 = parts.next().unwrap_or("0").trim().parse().ok()?;
    Some(hours + minutes / 60.0 + seconds / 3600.0)
}

/// Parse an MSTS colour token such as `ffADA379` or `ffffffff` (AARRGGBB)
/// into sRGB 0..1 components.
fn parse_colour(value: &str) -> Option<[f32; 3]> {
    let t = value
        .trim()
        .trim_matches('"')
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    if !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = match t.len() {
        8 => &t[2..8],
        6 => t,
        _ => return None,
    };
    let r = u8::from_str_radix(&rgb[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&rgb[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&rgb[4..6], 16).ok()? as f32 / 255.0;
    Some([r, g, b])
}

fn node_colour(node: &Node, name: &str) -> Option<[f32; 3]> {
    node.child(name)
        .and_then(|n| n.first_arg())
        .and_then(parse_colour)
}

fn node_number(node: &Node, name: &str) -> Option<f32> {
    node.child(name)
        .and_then(|n| n.first_arg())
        .and_then(|v| v.trim_matches('"').parse::<f32>().ok())
}

fn parse_layer(node: &Node) -> RouteSkyLayerInfo {
    let texture = node
        .find("terrain_texslot")
        .and_then(|n| n.first_arg())
        .unwrap_or("")
        .to_string();
    let mode = node
        .find("world_shader")
        .and_then(|n| n.first_arg())
        .unwrap_or("")
        .to_string();
    let scroll = node
        .find("world_anim_shader_frame_uvscroll")
        .map(|n| n.numbers())
        .filter(|n| n.len() >= 2)
        .map(|n| [n[0], n[1]])
        .unwrap_or([0.0, 0.0]);
    let tiles = node
        .find("world_anim_shader_frame_uvtiles")
        .map(|n| n.numbers())
        .filter(|n| n.len() >= 2)
        .map(|n| [n[0], n[1]])
        .unwrap_or([1.0, 1.0]);
    let fade = |name: &str| -> Option<[f32; 2]> {
        let n = node.child(name)?;
        if n.args.len() >= 2 {
            Some([parse_clock(&n.args[0])?, parse_clock(&n.args[1])?])
        } else {
            None
        }
    };
    RouteSkyLayerInfo {
        texture,
        mode,
        scroll,
        tiles,
        fade_in: fade("world_sky_layer_fadein"),
        fade_out: fade("world_sky_layer_fadeout"),
    }
}

fn parse_satellite(node: &Node) -> RouteSkySatellite {
    let texture = node
        .find("terrain_texslot")
        .and_then(|n| n.first_arg())
        .unwrap_or("")
        .to_string();
    let light = node_number(node, "world_sky_satellite_light")
        .map(|v| v as i32)
        .unwrap_or(-1);
    let time = |name: &str| -> f32 { node_number(node, name).unwrap_or(0.0) };
    RouteSkySatellite {
        light,
        texture,
        rise_hours: time("world_sky_satellite_rise_time"),
        set_hours: time("world_sky_satellite_set_time"),
        low_scale: node_number(node, "world_sky_satellite_low_scale").unwrap_or(0.0),
        high_scale: node_number(node, "world_sky_satellite_high_scale").unwrap_or(0.0),
        dir_rise: node_colour(node, "world_sky_satellite_dir_rise_colour")
            .unwrap_or([1.0, 0.95, 0.86]),
        dir_high: node_colour(node, "world_sky_satellite_dir_high_colour")
            .unwrap_or([1.0, 0.97, 0.92]),
        dir_set: node_colour(node, "world_sky_satellite_dir_set_colour")
            .unwrap_or([1.0, 0.72, 0.50]),
        amb_rise: node_colour(node, "world_sky_satellite_amb_rise_colour")
            .unwrap_or([0.65, 0.68, 0.72]),
        amb_high: node_colour(node, "world_sky_satellite_amb_high_colour")
            .unwrap_or([0.72, 0.80, 0.95]),
        amb_set: node_colour(node, "world_sky_satellite_amb_set_colour")
            .unwrap_or([0.45, 0.45, 0.55]),
        fog: node_number(node, "world_sky_satellite_fog").unwrap_or(0.0),
    }
}

/// Parse the text of one `.env` file. Exposed for tests and route tools.
pub fn parse_environment_text(text: &str) -> Option<RouteEnvironment> {
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: openrails::parse_text(text),
    };
    let world = root.find("world")?;
    let sky = world.find("world_sky")?;
    // `world_sky_layer` sits inside a `world_sky_layers` count block, and
    // `world_sky_satellite` inside `world_sky_satellites`.
    let mut layer_nodes = Vec::new();
    sky.collect("world_sky_layer", &mut layer_nodes);
    let mut layers = Vec::new();
    for node in layer_nodes {
        let layer = parse_layer(node);
        if !layer.texture.is_empty() {
            layers.push(layer);
        }
    }
    let mut satellite_nodes = Vec::new();
    sky.collect("world_sky_satellite", &mut satellite_nodes);
    let mut satellites = Vec::new();
    for node in satellite_nodes {
        satellites.push(parse_satellite(node));
    }
    let fog_hint = satellites
        .iter()
        .find(|s| s.light == 1)
        .map(|s| s.fog)
        .or_else(|| satellites.iter().map(|s| s.fog).find(|v| *v > 0.0))
        .unwrap_or(0.0);
    // `world_water_layers ( <count> <layer>... )`. OpenRails reads the count
    // and ignores any extra layer block after it (some routes have a hidden
    // editor layer there).
    let mut water_layers = Vec::new();
    if let Some(water) = world.find("world_water") {
        if let Some(list) = water.find("world_water_layers") {
            let mut nodes = Vec::new();
            list.collect("world_water_layer", &mut nodes);
            let count = list
                .first_arg()
                .and_then(|a| a.parse::<usize>().ok())
                .unwrap_or(nodes.len());
            for node in nodes.into_iter().take(count) {
                let height = node
                    .find("world_water_layer_height")
                    .and_then(|n| n.numbers().first().copied())
                    .unwrap_or(0.0);
                let texture = node
                    .find("terrain_texslot")
                    .and_then(|n| n.first_arg())
                    .unwrap_or("")
                    .to_string();
                if !texture.is_empty() {
                    water_layers.push(RouteWaterLayer { height, texture });
                }
            }
        }
    }
    Some(RouteEnvironment {
        source: PathBuf::new(),
        layers,
        satellites,
        water_layers,
        horizon: [0.0; 3],
        zenith: [0.0; 3],
        fog_hint,
    })
}

/// The route `.env` picked for a weather state, with the OpenRails key that
/// was asked for and whether a fallback was needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteEnvChoice {
    pub path: PathBuf,
    /// OpenRails key, such as `SummerClear`, `SummerRain`, `WinterSnow`.
    pub requested_key: String,
    /// True when the requested key was found.
    pub exact: bool,
    /// Short reason for the log when `exact` is false.
    pub note: String,
}

/// OpenRails uses `<Season><Weather>` keys in the route `.trk` Environment
/// table (`TRKEnvironment.ENVFileName`). Our app has no season control: clear
/// and rain use Summer, snow uses Winter. OpenRails WeatherType has Clear,
/// Rain and Snow only, so our Fog state has no key and uses Clear as its
/// nearest OpenRails environment.
fn weather_env_keys(weather: Weather) -> (&'static str, &'static str, bool) {
    match weather {
        Weather::Clear => ("Summer", "Clear", true),
        Weather::Rain => ("Summer", "Rain", true),
        Weather::Snow => ("Winter", "Snow", true),
        Weather::Fog => ("Summer", "Clear", false),
    }
}

fn fallback_keys(weather: Weather) -> Vec<String> {
    let (season, weather_key, _) = weather_env_keys(weather);
    let others: Vec<&str> = ["Winter", "Spring", "Summer", "Autumn"]
        .into_iter()
        .filter(|s| *s != season)
        .collect();
    let mut keys = Vec::new();
    if weather != Weather::Fog {
        // First keep the weather look in another season.
        for other in &others {
            keys.push(format!("{other}{weather_key}"));
        }
    }
    // Then use a clear environment in the requested season, then the other
    // seasons, so a route with no rain/snow file still gets a close sky.
    keys.push(format!("{season}Clear"));
    if weather != Weather::Fog {
        keys.push(format!("{season}Rain"));
    }
    for other in &others {
        keys.push(format!("{other}Clear"));
    }
    keys
}

/// Pick the route `.env` file for a weather state, following OpenRails:
/// read the `.trk` `Environment` table and look up `<Season><Weather>` first.
/// If that file is absent or missing on disk, use the nearest environment and
/// report the fallback in `RouteEnvChoice::note`.
pub fn route_env_choice(folder: &Path, weather: Weather) -> Option<RouteEnvChoice> {
    let env_dir = find_child_dir(folder, "envfiles")?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&env_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("env"))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return None;
    }
    let table = openrails::route_environment_files(folder).unwrap_or_default();
    let find_key = |key: &str| -> Option<(PathBuf, String)> {
        if let Some((_, name)) = table.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            let path = env_dir.join(name);
            if path.is_file() {
                return Some((path, name.clone()));
            }
        }
        // Routes without a readable Environment table fall back to the
        // conventional `<Season><Weather>.env` file name.
        files
            .iter()
            .find(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(key))
            })
            .map(|p| {
                (
                    p.clone(),
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("?")
                        .to_string(),
                )
            })
    };
    let (season, weather_key, fog_note) = weather_env_keys(weather);
    let requested_key = format!("{season}{weather_key}");
    if let Some((path, _)) = find_key(&requested_key) {
        let exact = fog_note;
        let note = if exact {
            String::new()
        } else {
            format!(
                "OpenRails has no Fog weather key; using {requested_key}.env (nearest Clear environment)"
            )
        };
        return Some(RouteEnvChoice {
            path,
            requested_key,
            exact,
            note,
        });
    }
    for key in fallback_keys(weather) {
        if let Some((path, name)) = find_key(&key) {
            return Some(RouteEnvChoice {
                path,
                note: format!(
                    "no {requested_key} environment for {}; using nearest {key} ({name})",
                    weather.label()
                ),
                requested_key,
                exact: false,
            });
        }
    }
    // Last resort: any non-editor .env file. A route with only editor.env
    // still gets a sky rather than the procedural fallback.
    let path = files
        .iter()
        .find(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| !s.eq_ignore_ascii_case("editor"))
        })
        .or_else(|| files.first())?
        .clone();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("?")
        .to_string();
    Some(RouteEnvChoice {
        path,
        note: format!(
            "no {} environment for {}; using first available {name}",
            requested_key,
            weather.label()
        ),
        requested_key,
        exact: false,
    })
}

fn find_child_dir(folder: &Path, name: &str) -> Option<PathBuf> {
    let direct = folder.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            {
                return Some(path);
            }
        }
    }
    None
}

/// Average sRGB colour of horizontal bands of a sky texture. Row 0 is the
/// top of the image. The horizon band is a little below the middle and the
/// zenith band is near the top.
fn sample_sky_colours(width: u32, height: u32, pixels: &[u8]) -> Option<([f32; 3], [f32; 3])> {
    if width == 0 || height == 0 || pixels.len() < (width * height * 4) as usize {
        return None;
    }
    let band = |from: f32, to: f32| -> [f32; 3] {
        let y0 = ((height as f32 * from) as u32).min(height - 1);
        let y1 = ((height as f32 * to) as u32).clamp(y0 + 1, height);
        let mut sum = [0.0_f64; 3];
        let mut count = 0.0_f64;
        for y in y0..y1 {
            for x in 0..width {
                let at = ((y * width + x) * 4) as usize;
                for c in 0..3 {
                    sum[c] += pixels[at + c] as f64 / 255.0;
                }
                count += 1.0;
            }
        }
        if count <= 0.0 {
            [0.5, 0.5, 0.5]
        } else {
            [
                (sum[0] / count) as f32,
                (sum[1] / count) as f32,
                (sum[2] / count) as f32,
            ]
        }
    };
    Some((band(0.48, 0.68), band(0.04, 0.22)))
}

/// Load the route environment for clear weather. This is the simple entry
/// point for tools and tests; the game uses `load_route_environment_weather`.
pub fn load_route_environment(folder: &Path) -> Option<RouteEnvironment> {
    load_route_environment_weather(folder, Weather::Clear)
}

/// Load and parse the route `.env` file selected for `weather`. Logs a
/// warning when the exact OpenRails environment is missing and a nearest
/// fallback is used.
pub fn load_route_environment_weather(folder: &Path, weather: Weather) -> Option<RouteEnvironment> {
    let choice = route_env_choice(folder, weather)?;
    if !choice.exact {
        warn!(
            "Route sky: {} (requested {}); {}",
            weather.label(),
            choice.requested_key,
            choice.note
        );
    }
    let path = choice.path;
    let text = openrails::read_text(&path).ok()?;
    let mut env = parse_environment_text(&text)?;
    env.source = path;
    // Sample the day sky texture for horizon and zenith colours.
    if let Some(day) = env.day_layer() {
        if let Ok(Some((width, height, pixels))) = shapes::load_route_texture(folder, &day.texture)
        {
            if let Some((horizon, zenith)) = sample_sky_colours(width, height, &pixels) {
                env.horizon = horizon;
                env.zenith = zenith;
            }
        }
    }
    Some(env)
}

// --- Runtime sky ------------------------------------------------------------

/// Resource installed by `setup_route_sky` when a route `.env` was used.
#[derive(Resource, Default, Clone)]
pub struct RouteSkyState {
    /// Weather that was used to build this sky (for reload on `Y`).
    pub weather: Weather,
    /// Route folder that owns this sky.
    pub folder: PathBuf,
    pub environment: Option<RouteEnvironment>,
    pub base_texture: Option<Handle<Image>>,
    pub cloud_textures: Vec<Handle<Image>>,
    pub night_texture: Option<Handle<Image>>,
    pub sun_texture: Option<Handle<Image>>,
    pub moon_texture: Option<Handle<Image>>,
    pub base_material: Option<Handle<StandardMaterial>>,
    pub cloud_materials: Vec<(Handle<StandardMaterial>, [f32; 2], [f32; 2])>,
    pub night_material: Option<Handle<StandardMaterial>>,
    pub sun_material: Option<Handle<StandardMaterial>>,
    pub moon_material: Option<Handle<StandardMaterial>>,
}

fn load_env_image(
    images: &mut Assets<Image>,
    folder: &Path,
    texture_name: &str,
    repeat: bool,
) -> Option<Handle<Image>> {
    let env_textures = find_child_dir(folder, "envfiles").map(|dir| dir.join("TEXTURES"));
    let loaded = env_textures
        .as_deref()
        .and_then(|dir| shapes::load_route_texture(dir, texture_name).ok().flatten())
        .or_else(|| {
            shapes::load_route_texture(folder, texture_name)
                .ok()
                .flatten()
        });
    let (width, height, pixels) = loaded?;
    if width == 0 || height == 0 || pixels.len() < (width * height * 4) as usize {
        return None;
    }
    let mut image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    let mut sampler = bevy::image::ImageSamplerDescriptor::linear();
    if repeat {
        sampler.set_address_mode(bevy::image::ImageAddressMode::Repeat);
    } else {
        sampler.set_address_mode(bevy::image::ImageAddressMode::ClampToEdge);
    }
    image.sampler = bevy::image::ImageSampler::Descriptor(sampler);
    Some(images.add(image))
}

fn sky_layer_material(
    materials: &mut Assets<StandardMaterial>,
    texture: Option<Handle<Image>>,
    unlit: bool,
    alpha: AlphaMode,
    uv_scale: Vec2,
    uv_offset: Vec2,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: texture,
        unlit,
        alpha_mode: alpha,
        cull_mode: None,
        fog_enabled: false,
        double_sided: true,
        uv_transform: Affine2::from_scale(uv_scale) * Affine2::from_translation(uv_offset),
        ..default()
    })
}

fn sphere_mesh(meshes: &mut Assets<Mesh>, radius: f32) -> Handle<Mesh> {
    meshes.add(Sphere::new(radius).mesh().uv(48, 24))
}

/// A blue gradient sky for route sky textures that are only a flat grey
/// placeholder. The route cloud layer, sun and horizon haze still draw on it.
fn sky_gradient_image(images: &mut Assets<Image>) -> Handle<Image> {
    let (w, h) = (512_u32, 256_u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    let zenith = [0.12, 0.32, 0.74];
    let middle = [0.36, 0.60, 0.90];
    let horizon = [0.78, 0.85, 0.90];
    let haze = [0.93, 0.91, 0.86];
    let ground = [0.32, 0.37, 0.32];
    for y in 0..h {
        let v = y as f32 / (h - 1) as f32;
        let c = if v < 0.44 {
            let t = (v / 0.44).powf(0.85);
            [
                zenith[0] + (middle[0] - zenith[0]) * t,
                zenith[1] + (middle[1] - zenith[1]) * t,
                zenith[2] + (middle[2] - zenith[2]) * t,
            ]
        } else if v < 0.56 {
            let t = ((v - 0.44) / 0.12).clamp(0.0, 1.0);
            [
                middle[0] + (horizon[0] - middle[0]) * t,
                middle[1] + (horizon[1] - middle[1]) * t,
                middle[2] + (horizon[2] - middle[2]) * t,
            ]
        } else if v < 0.61 {
            let t = ((v - 0.56) / 0.05).clamp(0.0, 1.0);
            [
                horizon[0] + (haze[0] - horizon[0]) * t,
                horizon[1] + (haze[1] - horizon[1]) * t,
                horizon[2] + (haze[2] - horizon[2]) * t,
            ]
        } else {
            let t = ((v - 0.61) / 0.39).clamp(0.0, 1.0);
            [
                haze[0] + (ground[0] - haze[0]) * t,
                haze[1] + (ground[1] - haze[1]) * t,
                haze[2] + (ground[2] - haze[2]) * t,
            ]
        };
        for _ in 0..w {
            pixels.extend_from_slice(&[
                (c[0] * 255.0) as u8,
                (c[1] * 255.0) as u8,
                (c[2] * 255.0) as u8,
                255,
            ]);
        }
    }
    let image = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    images.add(image)
}

/// True when the image is almost flat grey (a placeholder sky texture).
fn is_flat_grey_sky(image: &Image) -> bool {
    let data = image.data.as_deref().unwrap_or(&[]);
    if data.len() < 16 {
        return false;
    }
    let mut min = [255u8; 3];
    let mut max = [0u8; 3];
    let mut sum = [0.0_f64; 3];
    let mut count = 0.0_f64;
    for px in data.chunks_exact(4).step_by(31) {
        for c in 0..3 {
            min[c] = min[c].min(px[c]);
            max[c] = max[c].max(px[c]);
            sum[c] += px[c] as f64;
        }
        count += 1.0;
    }
    if count == 0.0 {
        return false;
    }
    let mean: Vec<f64> = (0..3).map(|c| sum[c] / count).collect();
    let spread = (max[0] - min[0]).max(max[1] - min[1]).max(max[2] - min[2]);
    let grey_diff = (mean[0] - mean[1]).abs().max(mean[1] - mean[2]).abs();
    spread < 14 && grey_diff < 12.0 && mean[0] > 60.0 && mean[0] < 210.0
}

/// Load the route `.env` sky and spawn the sky dome, night stars, cloud layer,
/// sun and moon. Returns `true` when the route sky was built; the caller then
/// must not spawn the old procedural sky dome. Returns `false` when the route
/// has no usable `.env` or day sky texture, so the procedural sky is kept.
///
/// The spawned sky layer entities carry `crate::world::SkyDome`, so the
/// existing `world::follow_sky` system keeps them centred on the camera.
#[allow(clippy::too_many_arguments)]
pub fn setup_route_sky(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    folder: Option<&Path>,
    weather: Weather,
    quality: Quality,
) -> bool {
    let Some(state) = build_route_sky(
        commands, meshes, materials, images, folder, weather, quality,
    ) else {
        return false;
    };
    commands.insert_resource(state);
    true
}

/// Build the route `.env` sky entities and return the state that owns their
/// handles. `setup_route_sky` calls this once at world build; weather changes
/// call it again through `refresh_route_sky_weather`.
#[allow(clippy::too_many_arguments)]
fn build_route_sky(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    folder: Option<&Path>,
    weather: Weather,
    quality: Quality,
) -> Option<RouteSkyState> {
    let folder = folder?;
    let env = load_route_environment_weather(folder, weather)?;
    let day = env.day_layer().cloned()?;
    let mut base_texture = load_env_image(images, folder, &day.texture, true)?;
    // Some routes ship a plain grey sky texture and rely on colours; replace
    // it with a real blue gradient so the sky does not look washed out grey.
    if images.get(&base_texture).is_some_and(is_flat_grey_sky) {
        base_texture = sky_gradient_image(images);
    }

    let mut state = RouteSkyState {
        weather,
        folder: folder.to_path_buf(),
        environment: Some(env.clone()),
        base_texture: Some(base_texture.clone()),
        ..default()
    };

    // Sky layers sit far beyond all loaded terrain (the camera far plane is
    // 12 km). A 2300 m dome used to cut off distant mountain terrain and
    // showed a wedge of sky where the scenery should be.
    const SKY_RADIUS: f32 = 10_000.0;
    const NIGHT_RADIUS: f32 = 9_900.0;
    const CLOUD_RADIUS: f32 = 9_800.0;
    // Day sky dome: opaque, unlit, no fog, follows the camera.
    let base_mat = sky_layer_material(
        materials,
        Some(base_texture),
        true,
        AlphaMode::Opaque,
        Vec2::max(Vec2::from_array(day.tiles), Vec2::splat(1.0)),
        Vec2::ZERO,
    );
    state.base_material = Some(base_mat.clone());
    commands.spawn((
        SkyDome,
        RouteSkyLayer,
        Mesh3d(sphere_mesh(meshes, SKY_RADIUS)),
        MeshMaterial3d(base_mat),
        Transform::default(),
        Visibility::default(),
        NotShadowCaster,
    ));

    // Night/star layer: alpha-blended, fades in at night.
    if let Some(night) = env.night_layer().cloned() {
        if let Some(texture) = load_env_image(images, folder, &night.texture, true) {
            let mat = sky_layer_material(
                materials,
                Some(texture.clone()),
                true,
                AlphaMode::Blend,
                Vec2::max(Vec2::from_array(night.tiles), Vec2::splat(1.0)),
                Vec2::ZERO,
            );
            state.night_texture = Some(texture);
            state.night_material = Some(mat.clone());
            commands.spawn((
                SkyDome,
                RouteSkyLayer,
                RouteSkyNight,
                Mesh3d(sphere_mesh(meshes, NIGHT_RADIUS)),
                MeshMaterial3d(mat),
                Transform::default(),
                Visibility::Hidden,
                NotShadowCaster,
            ));
        }
    }

    // Cloud layers: alpha-blended and scrolled by time.
    for (index, layer) in env.cloud_layers().into_iter().cloned().enumerate() {
        if index >= 2 {
            break;
        }
        let Some(texture) = load_env_image(images, folder, &layer.texture, true) else {
            continue;
        };
        let tiles = Vec2::max(Vec2::from_array(layer.tiles), Vec2::splat(1.0));
        let mat = sky_layer_material(
            materials,
            Some(texture.clone()),
            true,
            AlphaMode::Blend,
            tiles,
            Vec2::ZERO,
        );
        state.cloud_textures.push(texture);
        state
            .cloud_materials
            .push((mat.clone(), layer.scroll, layer.tiles));
        // Clouds sit just inside the day dome so they are in front of it.
        let radius = CLOUD_RADIUS - index as f32 * 20.0;
        commands.spawn((
            SkyDome,
            RouteSkyLayer,
            RouteSkyCloud,
            Mesh3d(sphere_mesh(meshes, radius)),
            MeshMaterial3d(mat),
            Transform::default(),
            Visibility::default(),
            NotShadowCaster,
        ));
    }

    // Sun sprite from the sun satellite texture.
    if let Some(sun) = env.sun().cloned() {
        if let Some(texture) = load_env_image(images, folder, &sun.texture, false) {
            let mat = materials.add(StandardMaterial {
                base_color: Color::srgb(1.35, 1.24, 1.05),
                base_color_texture: Some(texture.clone()),
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                fog_enabled: false,
                ..default()
            });
            state.sun_texture = Some(texture);
            state.sun_material = Some(mat.clone());
            // Small sun disc in the sky, not a dome-sized sphere.
            let sun_size = 95.0 * (sun.high_scale / 100.0).clamp(0.6, 2.2);
            commands.spawn((
                RouteSkyLayer,
                RouteSkySun,
                Mesh3d(sphere_mesh(meshes, sun_size)),
                MeshMaterial3d(mat),
                Transform::default(),
                Visibility::Hidden,
                NotShadowCaster,
            ));
        }
    }
    if let Some(moon) = env.moon().cloned() {
        if let Some(texture) = load_env_image(images, folder, &moon.texture, false) {
            let mat = materials.add(StandardMaterial {
                base_color: Color::srgb(0.55, 0.60, 0.72),
                base_color_texture: Some(texture.clone()),
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                fog_enabled: false,
                ..default()
            });
            state.moon_texture = Some(texture);
            state.moon_material = Some(mat.clone());
            let moon_size = 65.0 * (moon.high_scale / 100.0).clamp(0.6, 2.2);
            commands.spawn((
                RouteSkyLayer,
                RouteSkyMoon,
                Mesh3d(sphere_mesh(meshes, moon_size)),
                MeshMaterial3d(mat),
                Transform::default(),
                Visibility::Hidden,
                NotShadowCaster,
            ));
        }
    }

    let _ = quality;
    info!(
        "Route sky: {} ({} layer(s), {} satellite(s), horizon {:.2}/{:.2}/{:.2}, fog hint {:.0})",
        env.source.display(),
        env.layers.len(),
        env.satellites.len(),
        env.horizon[0],
        env.horizon[1],
        env.horizon[2],
        env.fog_hint
    );
    crate::content::info(
        "Sky",
        format!(
            "route environment {}: {} sky layer(s), cloud texture(s), sun and moon; day sky texture {}",
            env.source
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("?"),
            env.layers.len(),
            day.texture
        ),
    );
    Some(state)
}

/// Reload the route `.env` sky when the weather changes (the `Y` key or a
/// menu weather choice). The new sky, sun position, fog and light all come
/// from the matching environment file in the same frame.
pub fn refresh_route_sky_weather(
    mut commands: Commands,
    settings: Res<Settings>,
    folder: Res<crate::world::RouteFolder>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    state: Option<ResMut<RouteSkyState>>,
    old_sky: Query<Entity, With<RouteSkyLayer>>,
) {
    let Some(mut state) = state else {
        return;
    };
    if state.weather == settings.weather {
        return;
    }
    let previous = state.weather;
    let Some(new_state) = build_route_sky(
        &mut commands,
        &mut meshes,
        &mut materials,
        &mut images,
        folder.0.as_deref(),
        settings.weather,
        settings.quality,
    ) else {
        warn!(
            "Route sky: could not load an environment for {}; keeping the previous sky",
            settings.weather.label()
        );
        state.weather = settings.weather;
        return;
    };
    let source = new_state
        .environment
        .as_ref()
        .and_then(|env| env.source.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("?")
        .to_string();
    for entity in &old_sky {
        commands.entity(entity).despawn();
    }
    *state = new_state;
    info!(
        "Route sky reloaded: {} -> {} from {}",
        previous.label(),
        settings.weather.label(),
        source
    );
}

/// Animate route clouds, stars, sun and moon. Call this once in Update.
#[allow(clippy::too_many_arguments)]
pub fn update_route_sky_visuals(
    time: Res<Time>,
    settings: Res<Settings>,
    route: Option<Res<RouteSkyState>>,
    cameras: Query<&GlobalTransform, With<MainCamera>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut nights: Query<&mut Visibility, With<RouteSkyNight>>,
    mut suns: Query<
        (&mut Transform, &mut Visibility),
        (
            With<RouteSkySun>,
            Without<MainCamera>,
            Without<RouteSkyMoon>,
            Without<RouteSkyNight>,
        ),
    >,
    mut moons: Query<
        (&mut Transform, &mut Visibility),
        (
            With<RouteSkyMoon>,
            Without<MainCamera>,
            Without<RouteSkySun>,
            Without<RouteSkyNight>,
        ),
    >,
) {
    let Some(route) = route else {
        return;
    };
    let Some(env) = route.environment.as_ref() else {
        return;
    };
    let look = crate::environment::look_with_route(&settings, settings.quality, Some(env));
    let day = (1.0 - look.night).clamp(0.0, 1.0);
    let elapsed = time.elapsed_secs();
    let camera = cameras.single().ok().map(|c| c.translation());
    let tint = Color::srgb(look.sky_tint[0], look.sky_tint[1], look.sky_tint[2]);

    // Opaque day dome and night stars.
    if let Some(handle) = route.base_material.as_ref() {
        if let Some(mut material) = materials.get_mut(handle) {
            material.base_color = tint;
        }
    }
    let night_alpha = ((look.night - 0.10) / 0.45).clamp(0.0, 1.0);
    if let Some(handle) = route.night_material.as_ref() {
        if let Some(mut material) = materials.get_mut(handle) {
            // Keep the stars bright; the alpha fades the whole night layer
            // over the day dome during twilight.
            material.base_color = Color::srgba(0.92, 0.95, 1.0, night_alpha);
        }
    }
    for mut visibility in &mut nights {
        *visibility = if night_alpha > 0.01 {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    // Cloud layers scroll and react to weather.
    let (overcast_alpha, cloud_shade) = match settings.weather {
        Weather::Clear => (0.68_f32, 1.0_f32),
        Weather::Rain => (0.96, 0.48),
        Weather::Fog => (0.45, 0.75),
        Weather::Snow => (0.86, 0.72),
    };
    for (handle, scroll, tiles) in &route.cloud_materials {
        if let Some(mut material) = materials.get_mut(handle) {
            let offset = Vec2::new(scroll[0] * elapsed * 0.05, scroll[1] * elapsed * 0.05);
            material.uv_transform =
                Affine2::from_scale(Vec2::from_array(*tiles).max(Vec2::splat(1.0)))
                    * Affine2::from_translation(offset);
            let night_dim = 0.16 + 0.84 * day;
            let r = (cloud_shade * night_dim * look.sky_tint[0]).clamp(0.0, 1.0);
            let g = (cloud_shade * night_dim * look.sky_tint[1]).clamp(0.0, 1.0);
            let b = (cloud_shade * night_dim * look.sky_tint[2]).clamp(0.0, 1.0);
            material.base_color =
                Color::srgba(r.max(0.04), g.max(0.04), b.max(0.05), overcast_alpha);
        }
    }

    // Sun and moon sit at a fixed distance along their direction from the
    // camera, inside the cloud and day sky shells.
    let sky_distance = 9_500.0;
    for (mut transform, mut visibility) in &mut suns {
        let direction = look.sun_to.normalize_or_zero();
        let visible = direction.y > -0.04 && look.night < 0.82;
        *visibility = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(camera) = camera {
            transform.translation = camera + direction * sky_distance;
        }
        transform.scale = Vec3::splat(1.0 + 0.18 * (1.0 - day));
    }
    for (mut transform, mut visibility) in &mut moons {
        let visible = look.night > 0.30;
        *visibility = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(camera) = camera {
            let direction = Vec3::new(-0.35, 0.72, 0.42).normalize();
            transform.translation = camera + direction * sky_distance;
        }
    }
    let _ = env;
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
world
(
    world_sky (
        world_sky_nlayers_behind_satellites ( 2 )
        world_sky_layers ( 3
            world_sky_layer (
                world_sky_layer_top ( world_sky_layer_top_nfaces ( 8 ) )
                world_anim_shader (
                    world_anim_shader_frames ( 1
                        world_anim_shader_frame (
                            world_anim_shader_frame_uvscroll ( 0 0.005 )
                        )
                    )
                    world_shader ( TexDiff
                        terrain_texslots ( 1
                            terrain_texslot ( bluesky.ace 1 0 )
                        )
                    )
                )
            )
            world_sky_layer (
                world_sky_layer_fadein ( 22:15:00 22:16:00 )
                world_sky_layer_fadeout ( 04:15:00 04:16:00 )
                world_anim_shader (
                    world_anim_shader_frames ( 1
                        world_anim_shader_frame (
                            world_anim_shader_frame_uvtiles ( 2 2 )
                        )
                    )
                    world_shader ( BlendATex
                        terrain_texslots ( 1
                            terrain_texslot ( starsky.ace 1 0 )
                        )
                    )
                )
            )
            world_sky_layer (
                world_anim_shader (
                    world_anim_shader_frames ( 1
                        world_anim_shader_frame (
                            world_anim_shader_frame_uvscroll ( 0 0.001 )
                        )
                    )
                    world_shader ( BlendATexDiff
                        terrain_texslots ( 1
                            terrain_texslot ( Clouds.ace 1 0 )
                        )
                    )
                )
            )
        )
        world_sky_satellites ( 2
            world_sky_satellite (
                world_sky_satellite_light ( 1 )
                world_sky_satellite_rise_time ( 05:01:00 )
                world_sky_satellite_set_time ( 21:30:00 )
                world_sky_satellite_dir_rise_colour ( ffADA379 )
                world_sky_satellite_dir_high_colour ( ffffffff )
                world_sky_satellite_dir_set_colour ( ffADA689 )
                world_sky_satellite_amb_rise_colour ( ff676561 )
                world_sky_satellite_amb_high_colour ( ff808080 )
                world_sky_satellite_amb_set_colour ( ff676561 )
                world_sky_satellite_fog ( 160 )
                world_anim_shader (
                    world_shader ( AddATexDiff
                        terrain_texslots ( 1
                            terrain_texslot ( sun.ace 1 0 )
                        )
                    )
                )
            )
            world_sky_satellite (
                world_sky_satellite_light ( 0 )
                world_sky_satellite_rise_time ( 21:30:00 )
                world_sky_satellite_set_time ( 05:01:00 )
                world_sky_satellite_dir_high_colour ( ff090909 )
                world_sky_satellite_fog ( 200 )
                world_anim_shader (
                    world_shader ( BlendATex
                        terrain_texslots ( 1
                            terrain_texslot ( moon.ace 1 0 )
                        )
                    )
                )
            )
        )
    )
)
"#;

    #[test]
    fn parses_layers_satellites_colours_and_fog() {
        let env = parse_environment_text(SAMPLE).expect("sample env");
        assert_eq!(env.layers.len(), 3);
        assert_eq!(env.layers[0].texture, "bluesky.ace");
        assert_eq!(env.layers[0].scroll, [0.0, 0.005]);
        assert_eq!(env.layers[1].fade_in, Some([22.25, 22.266_666]));
        assert_eq!(env.layers[1].tiles, [2.0, 2.0]);
        assert!(env.layers[1].is_night());
        assert!(env.layers[2].is_cloud());
        assert_eq!(env.day_layer().unwrap().texture, "bluesky.ace");
        assert_eq!(env.night_layer().unwrap().texture, "starsky.ace");
        assert_eq!(env.cloud_layers().len(), 1);
        assert_eq!(env.fog_hint, 160.0);
        let sun = env.sun().unwrap();
        assert_eq!(sun.texture, "sun.ace");
        assert!((sun.dir_set[0] - 0.678).abs() < 0.01);
        assert!((sun.amb_high[0] - 128.0 / 255.0).abs() < 0.01);
        let moon = env.moon().unwrap();
        assert_eq!(moon.texture, "moon.ace");
        let noon = env.sun_colour(0.8);
        assert!(noon[0] > 0.99 && noon[2] > 0.99);
        let rising = env.sun_colour(0.1);
        assert!(rising[0] > rising[2]);
        let fog = env.fog_colour(1.0, 0.0);
        assert!(fog.iter().all(|c| *c > 0.05));
    }

    #[test]
    fn colour_and_clock_parsers_handle_short_and_long_forms() {
        let c = parse_colour("ff102030").unwrap();
        assert!((c[0] - 16.0 / 255.0).abs() < 1e-5);
        assert!((c[1] - 32.0 / 255.0).abs() < 1e-5);
        assert!((c[2] - 48.0 / 255.0).abs() < 1e-5);
        assert_eq!(parse_colour("00ff"), None);
        assert!((parse_clock("06:30:00").unwrap() - 6.5).abs() < 1e-6);
        assert!((parse_clock("22:15:30").unwrap() - 22.258_333).abs() < 1e-3);
    }

    fn temp_route(name: &str, env_keys: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lts-route-sky-{}-{}-{}",
            name,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let env_dir = dir.join("ENVFILES");
        std::fs::create_dir_all(&env_dir).unwrap();
        let mut trk = String::from("Tr_RouteFile (\nEnvironment (\n");
        for (key, file) in env_keys {
            trk.push_str(&format!("{key} ( {file} )\n"));
            std::fs::write(env_dir.join(file), "").unwrap();
        }
        trk.push_str(")\n)\n");
        std::fs::write(dir.join("route.trk"), trk).unwrap();
        dir
    }

    #[test]
    fn route_env_choice_follows_trk_environment_keys() {
        let dir = temp_route(
            "keys",
            &[
                ("SummerClear", "SummerClear.env"),
                ("SummerRain", "SummerRain.env"),
                ("WinterClear", "WinterClear.env"),
                ("WinterSnow", "WinterSnow.env"),
            ],
        );
        let clear = route_env_choice(&dir, Weather::Clear).unwrap();
        assert!(clear.exact);
        assert_eq!(clear.path.file_name().unwrap(), "SummerClear.env");
        let rain = route_env_choice(&dir, Weather::Rain).unwrap();
        assert!(rain.exact);
        assert_eq!(rain.path.file_name().unwrap(), "SummerRain.env");
        let snow = route_env_choice(&dir, Weather::Snow).unwrap();
        assert!(snow.exact);
        assert_eq!(snow.path.file_name().unwrap(), "WinterSnow.env");
        let fog = route_env_choice(&dir, Weather::Fog).unwrap();
        assert!(!fog.exact);
        assert_eq!(fog.path.file_name().unwrap(), "SummerClear.env");
        assert!(fog.note.contains("Fog"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn route_env_choice_falls_back_to_nearest_and_logs_reason() {
        let dir = temp_route(
            "fallback",
            &[
                ("SummerClear", "SummerClear.env"),
                ("WinterClear", "WinterClear.env"),
            ],
        );
        let snow = route_env_choice(&dir, Weather::Snow).unwrap();
        assert!(!snow.exact);
        assert_eq!(snow.requested_key, "WinterSnow");
        assert_eq!(snow.path.file_name().unwrap(), "WinterClear.env");
        assert!(snow.note.contains("WinterSnow") && snow.note.contains("WinterClear"));
        let rain = route_env_choice(&dir, Weather::Rain).unwrap();
        assert!(!rain.exact);
        assert_eq!(rain.path.file_name().unwrap(), "SummerClear.env");
        assert!(rain.note.contains("SummerRain") && rain.note.contains("SummerClear"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
