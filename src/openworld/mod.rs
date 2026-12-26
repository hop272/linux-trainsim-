//! Open World Mode.
//!
//! A live world built on the player's machine from OpenStreetMap railway,
//! building and land data and open elevation data. Nothing world-sized is
//! shipped: the game fetches only the selected corridor and the tiles a few
//! kilometres ahead of the train, caches them under the user's data folder
//! and frees what is behind.
//!
//! OpenRails routes and trains live in `crate::openrails` and never use this
//! module. Open World has its own code path.

pub mod auto;
pub mod basemap;
pub mod builder;
pub mod clearance;
pub mod conditions;
pub mod corridor;
pub mod corridor_stream;
pub mod dem;
pub mod fetch;
pub mod graph;
pub mod junction;
pub mod map;
pub mod map_data;
pub mod materials;
pub mod memory;
pub mod mesh;
pub mod nwr;
pub mod os;
pub mod route_build;
pub mod rt;
pub mod sky;
pub mod textures;
pub mod tiles;
pub mod track_align;
pub mod track_look;
pub mod turnout;
pub mod turnout_world;
pub mod ui;
pub mod water;
pub mod weather;
pub mod world;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

use bevy::log::warn;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Attribution shown on the map screen, in the pause Content report and in
/// `CREDITS.md`.
pub const OSM_CREDIT: &str = "Map data © OpenStreetMap contributors, ODbL 1.0";
pub const NOMINATIM_CREDIT: &str = "Station search: OpenStreetMap railway station data";
pub const NATURAL_EARTH_CREDIT: &str = "Basemap: Natural Earth (public domain)";
pub const DEM_CREDIT: &str =
    "Elevation: Copernicus DEM GLO-30 © DLR e.V. 2010-2014, Airbus DS GmbH, ESA";
pub const TEXTURE_CREDIT: &str =
    "PBR textures: VasTexture (CC0 1.0), samples from Zenodo record 12629301";
pub const WEATHER_CREDIT: &str = "Weather data by Open-Meteo.com (CC BY 4.0)";
pub const SHORT_CREDITS: &str = "Map data © OpenStreetMap contributors, ODbL 1.0  |  Basemap: Natural Earth  |  Elevation: Copernicus DEM GLO-30 © DLR e.V. 2010-2014, Airbus DS GmbH, ESA  |  Textures: VasTexture (CC0 1.0), Zenodo record 12629301  |  Weather: Open-Meteo.com (CC BY 4.0)";

/// Which world a driving session runs in. OpenRails routes keep
/// `SessionKind::Routes`; only the map screen's Start Driving sets
/// `SessionKind::OpenWorld`.
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionKind {
    #[default]
    Routes,
    OpenWorld,
}

/// Cache root for map data, DEM tiles and route chunks. Never inside the
/// repository. `LINUX_TRAINSIM_OPENWORLD_DIR` overrides it for tests.
/// Timing line for the start screen and load path, on with OW_TIMING=1.
/// Each line carries the seconds since the first timing call.
pub fn timing(msg: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("OW_TIMING").is_some()) {
        return;
    }
    let t = START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32();
    bevy::log::info!("OW timing: {t:6.2} s  {msg}");
}

/// True when the load proof switch is on (`OW_PROOF_LOAD=1`). Each load
/// stage then prints one line with its name, start, end, time and outcome.
pub fn proof_load_enabled() -> bool {
    std::env::var("OW_PROOF_LOAD")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false)
}

/// Print one load-stage line. `start` and `end` say where the load is,
/// `outcome` is Ok(detail) or Err(exact error text with URL or file).
pub fn proof_load_line(
    stage: &str,
    start: &str,
    end: &str,
    ms: f64,
    outcome: Result<String, String>,
) -> String {
    let clean = |text: &str| text.replace(['\n', '\r'], " ");
    let (ok, detail) = match outcome {
        Ok(detail) => (true, detail),
        Err(error) => (false, error),
    };
    format!(
        "OW_PROOF_LOAD stage={} start=\"{}\" end=\"{}\" ms={:.1} ok={} detail=\"{}\"",
        stage,
        clean(start),
        clean(end),
        ms,
        ok,
        clean(&detail)
    )
}

pub fn proof_load(
    stage: &str,
    start: &str,
    end: &str,
    started: std::time::Instant,
    outcome: Result<String, String>,
) {
    if !proof_load_enabled() {
        return;
    }
    eprintln!(
        "{}",
        proof_load_line(
            stage,
            start,
            end,
            started.elapsed().as_secs_f64() * 1000.0,
            outcome
        )
    );
}

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LINUX_TRAINSIM_OPENWORLD_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".local/share")
        });
    base.join("linux-trainsim").join("openworld")
}

/// File that remembers the start and end of the last route, so the map
/// opens on the area about to be driven.
fn last_area_file() -> PathBuf {
    data_dir().join("map").join("last_area.txt")
}

/// Remember the area of the route about to be driven.
pub fn save_last_area(a: LatLon, b: LatLon) {
    let path = last_area_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = format!("{:.5},{:.5},{:.5},{:.5}\n", a.lat, a.lon, b.lat, b.lon);
    let tmp = path.with_extension(format!("txt.tmp{}", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Map view that fits the area of the last route, if one was saved.
pub fn load_last_area() -> Option<map::View> {
    let text = std::fs::read_to_string(last_area_file()).ok()?;
    let v: Vec<f64> = text
        .trim()
        .split(',')
        .map(|x| x.trim().parse::<f64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if v.len() != 4 {
        return None;
    }
    Some(map::View::fit_lonlat(
        LatLon::new(v[0], v[1]),
        LatLon::new(v[2], v[3]),
    ))
}

/// Find a shipped asset file by relative path, working from the repository
/// root and from `target/debug` or `target/release`.
pub fn asset_file(rel: &str) -> Option<PathBuf> {
    let direct = PathBuf::from("assets").join(rel);
    if direct.exists() {
        return Some(direct);
    }
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("../../assets").join(rel);
    candidate.is_file().then_some(candidate)
}

/// A latitude/longitude pair in degrees (WGS84).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

impl LatLon {
    pub fn new(lat: f64, lon: f64) -> Self {
        Self { lat, lon }
    }
}

/// A chosen start or end point after snapping to the railway.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacePoint {
    /// The point the player clicked or searched for.
    pub picked: LatLon,
    /// The snapped point on the railway.
    pub snapped: LatLon,
    pub name: String,
    pub snap_m: f64,
}

/// One shortcut pin from `assets/openworld/areas.ron`. A shortcut only moves
/// the map pins; the route preview and Start Driving gate are unchanged.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AreaPin {
    pub id: String,
    pub name: String,
    pub start: (f64, f64),
    pub end: (f64, f64),
    #[serde(default)]
    pub start_name: String,
    #[serde(default)]
    pub end_name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AreaPins {
    #[serde(default)]
    pub pins: Vec<AreaPin>,
}

/// Shortcut pins. Stirling to Dunblane is the first real test corridor.
pub fn builtin_pins() -> Vec<AreaPin> {
    if let Some(path) = asset_file("openworld/areas.ron") {
        if let Ok(text) = std::fs::read_to_string(&path) {
            match ron::from_str::<AreaPins>(&text) {
                Ok(pins) => return pins.pins,
                Err(error) => warn!("Ignoring {}: {error}", path.display()),
            }
        }
    }
    default_pins()
}

fn default_pins() -> Vec<AreaPin> {
    vec![AreaPin {
        id: "stirling_dunblane".to_string(),
        name: "Stirling – Dunblane".to_string(),
        start: (56.11965, -3.93430),
        end: (56.18584, -3.96571),
        start_name: "Stirling".to_string(),
        end_name: "Dunblane".to_string(),
        description: "Real electrified line, about 10 km. Generated from OpenStreetMap."
            .to_string(),
    }]
}
