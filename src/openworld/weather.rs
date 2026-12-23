//! Open World live weather from Open-Meteo.
//!
//! Weather for the place and time the player is driving comes from the
//! Open-Meteo forecast API (free, no API key). The request uses the player's
//! latitude and longitude, current conditions plus the hourly forecast
//! (cloud cover, precipitation, rain, showers, snowfall, temperature,
//! visibility, humidity, wind speed and direction, WMO weather code).
//! All network work runs on one worker thread. The last good report lives
//! in memory and on disk (`<openworld data>/weather/last.json`), so a failed
//! or offline fetch keeps the weather the player already sees.
//!
//! The plain `WeatherState` struct is what tests and the test hooks set
//! directly. `weather_look` turns it into sky, sun/moon, fog and wet values.
//! A new state cross-fades over `WEATHER_BLEND_SECS`, and a move to a new
//! area blends the new location in the same way.
//!
//! Data credit: Weather data by Open-Meteo.com (CC BY 4.0),
//! https://open-meteo.com/

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use super::materials::{OwFoliageMaterial, OwGroundMaterial};
use super::sky::{OwSkyState, SkyLook};
use super::{LatLon, SessionKind, data_dir, fetch};

/// Open-Meteo forecast endpoint. No API key is needed.
pub const OPEN_METEO_URL: &str = "https://api.open-meteo.com/v1/forecast";
/// Attribution line shown in the UI and in the docs.
pub const WEATHER_CREDIT: &str = "Weather data by Open-Meteo.com (CC BY 4.0)";
/// Refresh period while driving, in seconds (between 10 and 15 minutes).
pub const WEATHER_REFRESH_SECS: f32 = 720.0;
/// Shortest allowed refresh period from the test hook, in seconds.
pub const WEATHER_REFRESH_MIN: f32 = 600.0;
/// Longest allowed refresh period from the test hook, in seconds.
pub const WEATHER_REFRESH_MAX: f32 = 900.0;
/// Time a change from old weather to new weather takes, in seconds.
pub const WEATHER_BLEND_SECS: f32 = 8.0;
/// How far the player must move before a new location is fetched, in metres.
pub const LOCATION_REFRESH_M: f64 = 15_000.0;

/// Weather type, chosen from the Open-Meteo WMO weather code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeatherKind {
    Clear,
    Cloud,
    Drizzle,
    Rain,
    Showers,
    Snow,
    Thunder,
    Fog,
}

impl Default for WeatherKind {
    fn default() -> Self {
        WeatherKind::Clear
    }
}

impl WeatherKind {
    /// WMO weather code to weather type.
    /// 0 clear, 1-3 cloud, 45/48 fog, 51-57 drizzle, 61-67 rain,
    /// 71-77 snow, 80-82 rain showers, 85-86 snow showers, 95-99 thunder.
    pub fn from_code(code: u8) -> Self {
        match code {
            0 | 1 => WeatherKind::Clear,
            2 | 3 => WeatherKind::Cloud,
            45 | 48 => WeatherKind::Fog,
            51 | 53 | 55 | 56 | 57 => WeatherKind::Drizzle,
            61 | 63 | 65 | 66 | 67 => WeatherKind::Rain,
            71 | 73 | 75 | 77 | 85 | 86 => WeatherKind::Snow,
            80 | 81 | 82 => WeatherKind::Showers,
            95 | 96 | 99 => WeatherKind::Thunder,
            _ => WeatherKind::Cloud,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            WeatherKind::Clear => "Clear",
            WeatherKind::Cloud => "Cloudy",
            WeatherKind::Drizzle => "Drizzle",
            WeatherKind::Rain => "Rain",
            WeatherKind::Showers => "Rain showers",
            WeatherKind::Snow => "Snow",
            WeatherKind::Thunder => "Thunder",
            WeatherKind::Fog => "Fog",
        }
    }
}

/// Plain weather state. A test or a hook can set every field directly.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeatherState {
    pub kind: WeatherKind,
    /// WMO weather code from Open-Meteo.
    pub code: u8,
    /// Cloud cover, 0 (clear) to 1 (overcast).
    pub cloud: f32,
    /// Total precipitation rate, mm per hour.
    pub precip_mm: f32,
    /// Rain and shower rate, mm per hour.
    pub rain_mm: f32,
    /// Falling snow rate, cm per hour.
    pub snow_cm: f32,
    /// Air temperature, degrees C.
    pub temperature_c: f32,
    /// Visibility, metres.
    pub visibility_m: f32,
    /// Relative humidity, 0 to 100 percent.
    pub humidity: f32,
    /// Fog amount, 0 to 1.
    pub fog: f32,
    /// Wind speed, m per second.
    pub wind_ms: f32,
    /// Wind direction the wind comes from, degrees (0 = north, 90 = east).
    pub wind_dir_deg: f32,
    /// Rain strength for streaks and wet ground, 0 to 1.
    pub rain_intensity: f32,
    /// Falling snow strength, 0 to 1.
    pub snow_intensity: f32,
    /// Settled snow on the ground, 0 to 1.
    pub snow_cover: f32,
}

impl Default for WeatherState {
    fn default() -> Self {
        Self {
            kind: WeatherKind::Clear,
            code: 0,
            cloud: 0.05,
            precip_mm: 0.0,
            rain_mm: 0.0,
            snow_cm: 0.0,
            temperature_c: 12.0,
            visibility_m: 24_000.0,
            humidity: 60.0,
            fog: 0.0,
            wind_ms: 2.0,
            wind_dir_deg: 240.0,
            rain_intensity: 0.0,
            snow_intensity: 0.0,
            snow_cover: 0.0,
        }
    }
}

impl WeatherState {
    /// Named state for tests, the Y key and `OW_WEATHER`.
    pub fn preset(name: &str) -> Option<Self> {
        let s = match name.trim().to_ascii_lowercase().as_str() {
            "clear" => Self {
                kind: WeatherKind::Clear,
                code: 0,
                cloud: 0.03,
                visibility_m: 24_000.0,
                wind_ms: 2.0,
                wind_dir_deg: 240.0,
                ..default()
            },
            "cloudy" | "overcast" | "cloud" => Self {
                kind: WeatherKind::Cloud,
                code: 3,
                cloud: 0.92,
                visibility_m: 20_000.0,
                temperature_c: 10.0,
                wind_ms: 4.0,
                wind_dir_deg: 250.0,
                ..default()
            },
            "drizzle" => Self {
                kind: WeatherKind::Drizzle,
                code: 53,
                cloud: 1.0,
                precip_mm: 0.4,
                rain_mm: 0.4,
                visibility_m: 9_000.0,
                humidity: 92.0,
                temperature_c: 8.0,
                wind_ms: 3.0,
                wind_dir_deg: 250.0,
                ..default()
            },
            "rain" => Self {
                kind: WeatherKind::Rain,
                code: 63,
                cloud: 1.0,
                precip_mm: 4.0,
                rain_mm: 4.0,
                visibility_m: 4_500.0,
                humidity: 95.0,
                temperature_c: 8.0,
                wind_ms: 6.0,
                wind_dir_deg: 255.0,
                ..default()
            },
            "showers" => Self {
                kind: WeatherKind::Showers,
                code: 81,
                cloud: 0.9,
                precip_mm: 3.0,
                rain_mm: 3.0,
                visibility_m: 6_000.0,
                humidity: 90.0,
                temperature_c: 9.0,
                wind_ms: 7.0,
                wind_dir_deg: 260.0,
                ..default()
            },
            "thunder" => Self {
                kind: WeatherKind::Thunder,
                code: 95,
                cloud: 1.0,
                precip_mm: 8.0,
                rain_mm: 8.0,
                visibility_m: 3_000.0,
                humidity: 95.0,
                temperature_c: 14.0,
                wind_ms: 12.0,
                wind_dir_deg: 230.0,
                ..default()
            },
            "fog" => Self {
                kind: WeatherKind::Fog,
                code: 45,
                cloud: 1.0,
                visibility_m: 180.0,
                humidity: 99.0,
                temperature_c: 4.0,
                wind_ms: 0.8,
                wind_dir_deg: 200.0,
                ..default()
            },
            "snow" => Self {
                kind: WeatherKind::Snow,
                code: 73,
                cloud: 1.0,
                precip_mm: 1.0,
                snow_cm: 1.2,
                visibility_m: 1_800.0,
                humidity: 94.0,
                temperature_c: -1.5,
                wind_ms: 3.5,
                wind_dir_deg: 20.0,
                snow_cover: 0.92,
                ..default()
            },
            _ => return None,
        };
        Some(s.derive())
    }

    /// Fill the strengths (`rain_intensity`, `snow_intensity`, `fog`) and a
    /// minimum settled snow cover from the raw values.
    pub fn derive(mut self) -> Self {
        let rainy = matches!(
            self.kind,
            WeatherKind::Drizzle | WeatherKind::Rain | WeatherKind::Showers | WeatherKind::Thunder
        );
        let rate = if rainy {
            self.rain_mm.max(self.precip_mm).max(0.0)
        } else {
            0.0
        };
        let mut rain = (rate / 6.0).powf(0.65).clamp(0.0, 1.0);
        rain = match self.kind {
            WeatherKind::Drizzle => rain.max(0.22),
            WeatherKind::Rain => rain.max(0.36),
            WeatherKind::Showers => rain.max(0.36),
            WeatherKind::Thunder => rain.max(0.6),
            _ => rain,
        };
        self.rain_intensity = rain.clamp(0.0, 1.0);

        let snowy = self.kind == WeatherKind::Snow;
        let snow_rate = self.snow_cm.max(0.0);
        let mut snow = (snow_rate / 1.5).powf(0.6).clamp(0.0, 1.0);
        if snowy {
            snow = snow.max(0.28);
        } else if self.temperature_c > 1.5 {
            snow = 0.0;
        }
        self.snow_intensity = snow.clamp(0.0, 1.0);

        let vis = self.visibility_m.clamp(0.0, 40_000.0);
        let mut fog = ((1_200.0 - vis) / 1_000.0).clamp(0.0, 1.0);
        if self.kind == WeatherKind::Fog {
            fog = fog.max(0.85);
        } else if vis < 1_500.0 && self.humidity >= 95.0 {
            fog = fog.max(0.75);
        }
        self.fog = fog.clamp(0.0, 1.0);

        self.snow_cover = self.snow_cover.clamp(0.0, 1.0);
        if self.kind == WeatherKind::Snow && self.temperature_c <= 0.5 {
            self.snow_cover = self
                .snow_cover
                .max((0.25 + 0.55 * self.snow_intensity).min(0.95));
        }
        self.cloud = self.cloud.clamp(0.0, 1.0);
        self.wind_ms = self.wind_ms.max(0.0);
        self.wind_dir_deg = self.wind_dir_deg.rem_euclid(360.0);
        self
    }

    /// Smooth physical blend between two states. `t` runs 0 to 1.
    pub fn blend(a: &WeatherState, b: &WeatherState, t: f32) -> WeatherState {
        let t = t.clamp(0.0, 1.0);
        let lerp = |x: f32, y: f32| x + (y - x) * t;
        let d_dir = ((b.wind_dir_deg - a.wind_dir_deg + 540.0).rem_euclid(360.0)) - 180.0;
        let wind_dir_deg = (a.wind_dir_deg + d_dir * t).rem_euclid(360.0);
        WeatherState {
            // The type switches at the half point; the look itself blends
            // from the numeric fields, so nothing snaps.
            kind: if t < 0.5 { a.kind } else { b.kind },
            code: if t < 0.5 { a.code } else { b.code },
            cloud: lerp(a.cloud, b.cloud),
            precip_mm: lerp(a.precip_mm, b.precip_mm),
            rain_mm: lerp(a.rain_mm, b.rain_mm),
            snow_cm: lerp(a.snow_cm, b.snow_cm),
            temperature_c: lerp(a.temperature_c, b.temperature_c),
            visibility_m: lerp(a.visibility_m, b.visibility_m),
            humidity: lerp(a.humidity, b.humidity),
            fog: lerp(a.fog, b.fog),
            wind_ms: lerp(a.wind_ms, b.wind_ms),
            wind_dir_deg,
            rain_intensity: lerp(a.rain_intensity, b.rain_intensity),
            snow_intensity: lerp(a.snow_intensity, b.snow_intensity),
            snow_cover: lerp(a.snow_cover, b.snow_cover),
        }
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// --- Open-Meteo request and parse -------------------------------------------

/// Open-Meteo request for one point: current conditions plus the hourly
/// forecast fields. `visibility` is hourly on Open-Meteo; `fog` is worked out
/// from visibility and humidity. Past hours (one day) give the recent
/// snowfall that settles as ground snow.
pub fn open_meteo_url(lat: f64, lon: f64) -> String {
    format!(
        "{OPEN_METEO_URL}?latitude={lat:.4}&longitude={lon:.4}\
&current=temperature_2m,relative_humidity_2m,precipitation,rain,showers,snowfall,weather_code,cloud_cover,wind_speed_10m,wind_direction_10m\
&hourly=visibility,relative_humidity_2m,cloud_cover,precipitation,rain,showers,snowfall,weather_code,temperature_2m,wind_speed_10m,wind_direction_10m\
&past_days=1&forecast_days=1&timezone=auto&wind_speed_unit=ms"
    )
}

/// One parsed Open-Meteo report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherReport {
    pub state: WeatherState,
    /// Local time offset of the place from UTC, in seconds.
    pub utc_offset_s: i32,
    /// Observation time string from Open-Meteo (local time).
    pub observation_time: String,
    pub lat: f64,
    pub lon: f64,
    pub fetched_unix_s: u64,
}

fn jf(v: &serde_json::Value, key: &str) -> Option<f32> {
    v.get(key).and_then(|x| x.as_f64()).map(|x| x as f32)
}

fn hourly_f32(root: &serde_json::Value, key: &str, idx: usize) -> Option<f32> {
    root.get("hourly")?
        .get(key)?
        .get(idx)?
        .as_f64()
        .map(|x| x as f32)
}

/// Parse an Open-Meteo JSON reply. Pure: no network, no clock.
pub fn parse_open_meteo(json: &str, lat: f64, lon: f64) -> Result<WeatherReport, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("bad Open-Meteo JSON: {e}"))?;
    if let Some(reason) = root.get("reason").and_then(|v| v.as_str()) {
        return Err(format!("Open-Meteo refused the request: {reason}"));
    }
    let current = root
        .get("current")
        .ok_or_else(|| "Open-Meteo reply has no current weather".to_string())?;
    let code = jf(current, "weather_code").unwrap_or(0.0).round() as u8;
    let kind = WeatherKind::from_code(code);
    let mut wind_ms = jf(current, "wind_speed_10m").unwrap_or(0.0);
    // The request asks for m/s; convert anyway if the units say otherwise.
    if let Some(unit) = root
        .get("current_units")
        .and_then(|u| u.get("wind_speed_10m"))
        .and_then(|v| v.as_str())
    {
        if unit.contains("km") {
            wind_ms /= 3.6;
        } else if unit.contains("mph") {
            wind_ms *= 0.44704;
        } else if unit.contains("kn") {
            wind_ms *= 0.514_444;
        }
    }
    let current_time = current
        .get("time")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let utc_offset_s = root
        .get("utc_offset_seconds")
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;
    // Hourly index for the current hour: compare the first 13 characters
    // ("YYYY-MM-DDTHH") of the local observation time.
    let times: Vec<&str> = root
        .get("hourly")
        .and_then(|h| h.get("time"))
        .and_then(|t| t.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let hour_key: String = current_time.chars().take(13).collect();
    let mut idx = times
        .iter()
        .position(|t| t.starts_with(&hour_key))
        .unwrap_or(0);
    if idx == 0 && !times.is_empty() && !times[0].starts_with(&hour_key) {
        // No exact hour match: take the last hour that is not after now.
        idx = times
            .iter()
            .rposition(|t| *t <= current_time.as_str())
            .unwrap_or(0);
    }
    // Visibility is hourly: the value at the current hour, or the nearest
    // earlier hour that has one.
    let mut visibility_m = 24_000.0f32;
    for back in 0..=2usize {
        if let Some(v) = idx
            .checked_sub(back)
            .and_then(|i| hourly_f32(&root, "visibility", i))
        {
            if v > 0.0 {
                visibility_m = v;
                break;
            }
        }
    }
    let humidity = jf(current, "relative_humidity_2m")
        .or_else(|| hourly_f32(&root, "relative_humidity_2m", idx))
        .unwrap_or(70.0);
    let snow_cm = jf(current, "snowfall")
        .or_else(|| hourly_f32(&root, "snowfall", idx))
        .unwrap_or(0.0)
        .max(0.0);
    let temperature_c = jf(current, "temperature_2m").unwrap_or(10.0);
    // Snow that fell in the last 24 hours settles on the ground while it
    // stays cold. Warm air melts it.
    let mut snow_24h = 0.0f32;
    for i in idx.saturating_sub(24)..=idx {
        snow_24h += hourly_f32(&root, "snowfall", i).unwrap_or(0.0).max(0.0);
    }
    let snow_cover = if temperature_c <= 0.5 {
        (snow_24h * 0.35).clamp(0.0, 1.0)
    } else if temperature_c <= 2.0 {
        (snow_24h * 0.15).clamp(0.0, 0.5)
    } else {
        0.0
    };
    let rain_mm =
        (jf(current, "rain").unwrap_or(0.0) + jf(current, "showers").unwrap_or(0.0)).max(0.0);
    let precip_mm = jf(current, "precipitation")
        .unwrap_or(rain_mm + snow_cm)
        .max(0.0);
    let cloud = (jf(current, "cloud_cover").unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
    let wind_dir_deg = jf(current, "wind_direction_10m")
        .unwrap_or(0.0)
        .rem_euclid(360.0);
    let state = WeatherState {
        kind,
        code,
        cloud,
        precip_mm,
        rain_mm,
        snow_cm,
        temperature_c,
        visibility_m,
        humidity,
        fog: 0.0,
        wind_ms,
        wind_dir_deg,
        rain_intensity: 0.0,
        snow_intensity: 0.0,
        snow_cover,
    }
    .derive();
    Ok(WeatherReport {
        state,
        utc_offset_s,
        observation_time: current_time,
        lat,
        lon,
        fetched_unix_s: unix_now(),
    })
}

/// Current UNIX time in seconds.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Blocking fetch of one report. Runs only on the weather worker thread.
fn fetch_open_meteo(lat: f64, lon: f64) -> Result<WeatherReport, String> {
    let url = open_meteo_url(lat, lon);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        .user_agent(fetch::USER_AGENT)
        .build();
    let body = match agent.get(&url).set("Accept", "application/json").call() {
        Ok(resp) => match resp.into_string() {
            Ok(text) => text,
            Err(e) => return Err(format!("Open-Meteo read error: {e}")),
        },
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("Open-Meteo HTTP {code}"));
        }
        Err(ureq::Error::Transport(t)) => {
            return Err(format!("Open-Meteo network error: {t}"));
        }
    };
    parse_open_meteo(&body, lat, lon)
}

// --- Disk cache --------------------------------------------------------------

/// Path of the last report on disk, under the user's Open World data folder.
pub fn weather_cache_path() -> PathBuf {
    data_dir().join("weather").join("last.json")
}

/// Read the last report from a file. A bad or missing file gives `None`.
pub fn read_report_file(path: &Path) -> Option<WeatherReport> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write a report atomically to a file. Creates the parent folder.
pub fn write_report_file(path: &Path, report: &WeatherReport) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let Ok(text) = serde_json::to_string(report) else {
        return false;
    };
    let tmp = dir.join(format!("last.json.tmp{}", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return true;
        }
        let _ = std::fs::remove_file(&tmp);
    }
    false
}

// --- Worker thread -----------------------------------------------------------

#[derive(Debug, Clone)]
struct WeatherJob {
    lat: f64,
    lon: f64,
}

/// Finished request handed back to the frame system.
#[derive(Debug, Clone)]
pub struct WeatherDone {
    pub lat: f64,
    pub lon: f64,
    pub result: Result<WeatherReport, String>,
}

/// The single weather worker thread. The frame and UI threads only send a
/// point and poll finished results, so they never wait for the network.
#[derive(Resource)]
pub struct WeatherClient {
    jobs: Sender<WeatherJob>,
    results: Mutex<Receiver<WeatherDone>>,
}

impl WeatherClient {
    pub fn start() -> Self {
        let (job_tx, job_rx) = channel::<WeatherJob>();
        let (res_tx, res_rx) = channel::<WeatherDone>();
        std::thread::Builder::new()
            .name("ow-weather".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let result = fetch_open_meteo(job.lat, job.lon);
                    let done = WeatherDone {
                        lat: job.lat,
                        lon: job.lon,
                        result,
                    };
                    if res_tx.send(done).is_err() {
                        break;
                    }
                }
            })
            .expect("openweather thread");
        Self {
            jobs: job_tx,
            results: Mutex::new(res_rx),
        }
    }

    pub fn request(&self, lat: f64, lon: f64) {
        let _ = self.jobs.send(WeatherJob { lat, lon });
    }

    /// Take every finished result without blocking.
    pub fn poll(&self) -> Vec<WeatherDone> {
        let mut out = Vec::new();
        if let Ok(rx) = self.results.lock() {
            while let Ok(r) = rx.try_recv() {
                out.push(r);
            }
        }
        out
    }
}

// --- Weather resource --------------------------------------------------------

/// Weather state of the running Open World session: last live report,
/// manual override, cross-fade and refresh timing.
#[derive(Resource, Clone, Debug)]
pub struct OwWeather {
    /// Start of the current cross-fade.
    pub from: WeatherState,
    /// Target of the current cross-fade.
    pub to: WeatherState,
    /// Current displayed state (blend of `from` and `to`).
    pub shown: WeatherState,
    /// Cross-fade progress, 0 to 1.
    pub blend: f32,
    /// Cross-fade length in seconds.
    pub blend_secs: f32,
    /// Last good live (or disk cache) state.
    pub live: Option<WeatherState>,
    /// Manual override from the Y key or `OW_WEATHER`.
    pub manual: Option<WeatherState>,
    /// Name of the manual override for logs and the UI.
    pub manual_name: Option<String>,
    /// Source line for logs ("Open-Meteo live", "cache", "injected", ...).
    pub status: String,
    /// Last fetch error, kept so the UI can explain an offline run.
    pub last_error: Option<String>,
    /// UTC offset of the fetched place in seconds.
    pub tz_offset_s: i32,
    /// Refresh period in seconds.
    pub refresh_secs: f32,
    /// Seconds since the last request.
    pub since_refresh: f32,
    /// Point of the last request.
    pub last_request: Option<LatLon>,
    /// A request is in flight on the worker thread.
    pub pending: bool,
    /// `OW_WEATHER_OFFLINE` set: no network requests.
    pub offline: bool,
    /// `OW_WEATHER` set: fixed weather, no network requests.
    pub injected: bool,
    /// Observation time string of the live report.
    pub observation_time: String,
}

impl Default for OwWeather {
    fn default() -> Self {
        Self {
            from: WeatherState::default(),
            to: WeatherState::default(),
            shown: WeatherState::default(),
            blend: 1.0,
            blend_secs: WEATHER_BLEND_SECS,
            live: None,
            manual: None,
            manual_name: None,
            status: "Live weather: waiting for first report".to_string(),
            last_error: None,
            tz_offset_s: 0,
            refresh_secs: WEATHER_REFRESH_SECS,
            since_refresh: 0.0,
            last_request: None,
            pending: false,
            offline: false,
            injected: false,
            observation_time: String::new(),
        }
    }
}

impl OwWeather {
    /// Set a new target state. The look cross-fades from what is shown now.
    pub fn set_target(&mut self, state: WeatherState) {
        if state == self.to {
            return;
        }
        self.from = self.shown;
        self.to = state;
        self.blend = 0.0;
    }

    /// Jump straight to a state with no fade (route start, injection).
    pub fn snap_to(&mut self, state: WeatherState) {
        self.from = state;
        self.to = state;
        self.shown = state;
        self.blend = 1.0;
    }

    /// Advance the cross-fade by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        if self.blend < 1.0 {
            self.blend = (self.blend + dt / self.blend_secs.max(0.01)).min(1.0);
            self.shown = WeatherState::blend(&self.from, &self.to, smooth(self.blend));
            if self.blend >= 1.0 {
                self.from = self.to;
                self.shown = self.to;
            }
        } else {
            self.shown = self.to;
        }
    }

    /// Target state from the live values or the manual override.
    fn wanted(&self) -> WeatherState {
        self.manual
            .or(self.live)
            .unwrap_or_else(WeatherState::default)
    }

    /// Apply the environment hooks (`OW_WEATHER`, `OW_WEATHER_OFFLINE`,
    /// `OW_WEATHER_REFRESH`). Called once at route start.
    pub fn apply_env_hooks(&mut self) {
        if let Ok(v) = std::env::var("OW_WEATHER_REFRESH") {
            if let Ok(s) = v.trim().parse::<f32>() {
                self.refresh_secs = s.clamp(WEATHER_REFRESH_MIN, WEATHER_REFRESH_MAX);
            }
        }
        if std::env::var("OW_WEATHER_OFFLINE")
            .map(|v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "" | "0" | "false" | "no"
                )
            })
            .unwrap_or(false)
        {
            self.offline = true;
        }
        if let Ok(name) = std::env::var("OW_WEATHER") {
            if !name.trim().is_empty() {
                match WeatherState::preset(&name) {
                    Some(state) => {
                        self.manual = Some(state);
                        self.manual_name = Some(name.trim().to_ascii_lowercase());
                        self.injected = true;
                        self.offline = true;
                        self.snap_to(state);
                        self.status = format!("Injected weather: {name}");
                        info!("Open World weather: {}", self.status);
                        crate::content::info("Weather", self.status.clone());
                    }
                    None => {
                        warn!(
                            "OW_WEATHER={name} is not a weather state (clear, cloudy, drizzle, rain, showers, thunder, fog, snow); ignored"
                        );
                    }
                }
            }
        }
    }
}

// --- Weather look ------------------------------------------------------------

/// Values derived from a weather state that the sky, fog, ground and rain
/// systems use.
#[derive(Debug, Clone, Copy)]
pub struct WeatherLook {
    pub sky: SkyLook,
    /// Exponential squared fog density for `DistanceFog`.
    pub fog_density: f32,
    /// Fog and horizon haze colour (linear).
    pub fog_colour: Vec3,
    pub cloud_cover: f32,
    pub cloud_speed: f32,
    pub cloud_brightness: f32,
    /// 0 dry, 1 wet (rain on rails, ballast and ground).
    pub wet: f32,
    /// Camera exposure offset in EV for cloud and rain.
    pub ev_adjust: f32,
    pub snow_cover: f32,
    pub rain_intensity: f32,
    pub snow_intensity: f32,
    pub wind_ms: f32,
    pub wind_dir_deg: f32,
    pub fog_amount: f32,
}

/// Turn the solar sky look and a weather state into the final look. This is
/// a pure function so tests can check every weather effect directly.
pub fn weather_look(base: SkyLook, w: &WeatherState) -> WeatherLook {
    let cloud = w.cloud.clamp(0.0, 1.0);
    let overcast = cloud.powf(1.2);
    let rain = w.rain_intensity.clamp(0.0, 1.0);
    let snow = w.snow_intensity.clamp(0.0, 1.0);
    let fog = w.fog.clamp(0.0, 1.0);
    let snow_cover = w.snow_cover.clamp(0.0, 1.0);
    let day = base.day.clamp(0.0, 1.0);
    let night = 1.0 - day;

    // Sun and moon light: overcast cloud, rain, thunder and fog cut the
    // direct light and cool its colour.
    let storm = if w.kind == WeatherKind::Thunder {
        1.0
    } else {
        0.0
    };
    let mut light = (1.0 - 0.82 * cloud.powf(1.5)).clamp(0.04, 1.0);
    light *= 1.0 - 0.30 * rain;
    light *= 1.0 - 0.25 * storm;
    light *= 1.0 - 0.55 * fog;
    light = light.max(0.025);

    // Moon: when the sun is down, use a bluish moon light from the opposite
    // side of the sky, so night cloud cover changes the light too.
    let moon_to = Vec3::new(-base.sun_to.x, 0.55, -base.sun_to.z).normalize_or(Vec3::Y);
    let sun_share = ((base.day - 0.12) / 0.33).clamp(0.0, 1.0);
    let moon_mix = smooth(1.0 - sun_share);
    let light_dir = base
        .sun_to
        .normalize_or(Vec3::Y)
        .lerp(moon_to, moon_mix)
        .normalize_or(Vec3::Y);
    let moon_colour = Vec3::new(0.55, 0.66, 0.95);
    let sun_colour_raw = base.sun_colour.lerp(moon_colour, moon_mix);
    let grey = Vec3::new(0.80, 0.85, 0.92);
    let cloud_tint = (overcast * 0.62 + rain * 0.22 + fog * 0.35).clamp(0.0, 0.9);
    let light_colour = sun_colour_raw.lerp(grey, cloud_tint);
    let sun_illuminance =
        (base.sun_illuminance * light).max(if night > 0.5 { 26.0 * light + 6.0 } else { 8.0 });

    // Sky colours: start from the clear sky and move to the overcast,
    // rain, fog or snow sky by how much cloud and weather is present.
    let day_sky_scale = 0.12 + 0.88 * day;
    let over_zen = Vec3::new(0.30, 0.34, 0.42) * day_sky_scale;
    let over_hor = Vec3::new(0.54, 0.59, 0.66) * day_sky_scale;
    let rain_zen = Vec3::new(0.16, 0.19, 0.25) * day_sky_scale;
    let rain_hor = Vec3::new(0.32, 0.36, 0.43) * day_sky_scale;
    let fog_zen = Vec3::new(0.52, 0.55, 0.59) * day_sky_scale;
    let fog_hor = Vec3::new(0.68, 0.71, 0.75) * day_sky_scale;
    let snow_zen = Vec3::new(0.46, 0.51, 0.60) * day_sky_scale;
    let snow_hor = Vec3::new(0.72, 0.77, 0.85) * day_sky_scale;

    let mut zenith = base.zenith.lerp(over_zen, overcast * 0.88);
    let mut horizon = base.horizon.lerp(over_hor, overcast * 0.82);
    let ground = base.ground.lerp(over_hor * 0.55, overcast * 0.8);

    let wet_amt = rain
        .max(if matches!(w.kind, WeatherKind::Drizzle) {
            0.25
        } else {
            0.0
        })
        .max(if fog > 0.5 { 0.3 } else { 0.0 });
    horizon = horizon.lerp(rain_hor, rain * 0.78 + storm * 0.25);
    zenith = zenith.lerp(rain_zen, rain * 0.8 + storm * 0.25);
    horizon = horizon.lerp(fog_hor, fog * 0.9);
    zenith = zenith.lerp(fog_zen, fog * 0.9);
    horizon = horizon.lerp(snow_hor, snow * 0.55);
    zenith = zenith.lerp(snow_zen, snow * 0.5);

    // Fog distance from visibility. Exponential squared fog: transmittance
    // falls to about 5 percent at the reported visibility.
    let vis = w.visibility_m.clamp(40.0, 40_000.0);
    let vis_density = 1.75 / vis;
    let mut fog_density = vis_density.max(0.00055);
    fog_density *= 1.0 + 0.25 * rain + 0.15 * snow;
    let fog_colour = horizon.lerp(ground, max(0.15, 0.35 * overcast)).lerp(
        Vec3::new(0.82, 0.85, 0.88) * day_sky_scale.max(0.05),
        fog * 0.55 + snow * 0.25,
    );

    // Cloud drift follows the wind. Cloud brightness drops in storm and fog.
    let cloud_speed = (0.004 + w.wind_ms.max(0.0) * 0.0018).clamp(0.004, 0.055);
    let cloud_brightness =
        (1.05 - 0.42 * rain - 0.22 * storm - 0.12 * fog - 0.1 * snow * (1.0 - day))
            .clamp(0.32, 1.1);
    let ev_adjust = -(0.55 * cloud.powf(1.5) + 0.35 * rain + 0.20 * fog).clamp(0.0, 1.2);
    let wet = wet_amt.clamp(0.0, 1.0);

    let sky = SkyLook {
        sun_to: light_dir,
        sun_colour: light_colour,
        sun_illuminance,
        zenith,
        horizon,
        ground,
        ambient_colour: base
            .ambient_colour
            .lerp(Vec3::new(0.62, 0.68, 0.80), overcast * 0.6 + rain * 0.2),
        ambient_brightness: (base.ambient_brightness * (0.62 + 0.38 * light)
            + 16.0 * overcast * day)
            .max(8.0),
        day: base.day,
    };

    WeatherLook {
        sky,
        fog_density,
        fog_colour,
        cloud_cover: cloud,
        cloud_speed,
        cloud_brightness,
        wet,
        ev_adjust,
        snow_cover,
        rain_intensity: rain,
        snow_intensity: snow,
        wind_ms: w.wind_ms.max(0.0),
        wind_dir_deg: w.wind_dir_deg.rem_euclid(360.0),
        fog_amount: fog,
    }
}

fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

// --- Time helpers ------------------------------------------------------------

fn leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn day_of_year(y: i64, m: u32, d: u32) -> f32 {
    const BEFORE: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let mi = m.clamp(1, 12) as usize - 1;
    let extra = if m > 2 && leap_year(y) { 1 } else { 0 };
    (BEFORE[mi] + extra + d.clamp(1, 31)) as f32
}

/// UTC day of year and hour from UNIX seconds.
pub fn utc_doy_hour(unix_s: u64) -> (f32, f32) {
    let days = (unix_s / 86_400) as i64;
    let secs = unix_s % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as i64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy0 = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy0 + 2) / 153;
    let d = doy0 - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (day_of_year(y, m, d as u32), secs as f32 / 3_600.0)
}

/// Parse `OW_TIME=YYYY-MM-DDTHH:MM` as local time of the place. Returns day
/// of year and local hour.
pub fn parse_ow_time_env() -> Option<(f32, f32)> {
    let s = std::env::var("OW_TIME").ok()?;
    let b = s.trim().as_bytes();
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s[r].parse::<f32>().ok();
    let (Some(y), Some(m), Some(d), Some(h), Some(mi)) =
        (num(0..4), num(5..7), num(8..10), num(11..13), num(14..16))
    else {
        return None;
    };
    let doy = day_of_year(y as i64, m as u32, d as u32);
    Some((doy, (h + mi / 60.0).clamp(0.0, 24.0)))
}

/// Start time for the Open World sky at a place: `(doy, hour_utc, local_hour)`.
/// With `OW_TIME` set the local hour comes from that hook; the UTC hour uses
/// a rough longitude offset until the real Open-Meteo timezone offset arrives.
/// Without `OW_TIME` the real UTC date and time are used.
pub fn initial_sky_time(lon_deg: f32) -> (f32, f32, Option<f32>) {
    if let Some((doy, local_hour)) = parse_ow_time_env() {
        let approx_offset = (lon_deg / 15.0).round();
        let hour_utc = (local_hour - approx_offset).rem_euclid(24.0);
        (doy, hour_utc, Some(local_hour))
    } else {
        let (doy, hour_utc) = utc_doy_hour(unix_now());
        (doy, hour_utc, None)
    }
}

// --- Systems -----------------------------------------------------------------

/// Route start: read the hooks, load the last report from disk, then ask the
/// worker thread for the first live report at the corridor start.
pub fn setup_ow_weather(
    kind: Res<SessionKind>,
    data: Option<Res<super::world::OwData>>,
    client: Option<Res<WeatherClient>>,
    mut weather: ResMut<OwWeather>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    *weather = OwWeather::default();
    weather.apply_env_hooks();
    let origin = data
        .as_ref()
        .and_then(|d| d.alignment.as_ref())
        .map(|a| a.origin)
        .unwrap_or(LatLon::new(
            super::sky::STIRLING_LAT as f64,
            super::sky::STIRLING_LON as f64,
        ));
    if weather.injected {
        return;
    }
    // Last report on disk keeps the weather when the fetch fails or the
    // machine has no network.
    if let Some(report) = read_report_file(&weather_cache_path()) {
        weather.live = Some(report.state);
        weather.tz_offset_s = report.utc_offset_s;
        weather.observation_time = report.observation_time.clone();
        weather.snap_to(report.state);
        weather.status = format!(
            "Open-Meteo cache ({}) at {:.2}, {:.2}",
            report.observation_time, report.lat, report.lon
        );
        info!("Open World weather: {}", weather.status);
        crate::content::info("Weather", weather.status.clone());
    }
    if weather.offline {
        if weather.live.is_none() {
            weather.status = "Weather offline: no cached report, using clear".to_string();
        }
        crate::content::info("Weather", weather.status.clone());
        return;
    }
    if let Some(client) = client {
        client.request(origin.lat, origin.lon);
        weather.last_request = Some(origin);
        weather.pending = true;
        weather.since_refresh = 0.0;
        info!(
            "Open World weather: request at {:.4}, {:.4}",
            origin.lat, origin.lon
        );
    }
}

/// Manual override cycle for the Y key: live, clear, cloudy, rain, fog, snow.
const KEY_CYCLE: [(&str, Option<&str>); 6] = [
    ("live", None),
    ("clear", Some("clear")),
    ("cloudy", Some("cloudy")),
    ("rain", Some("rain")),
    ("fog", Some("fog")),
    ("snow", Some("snow")),
];

fn map_old_weather(kind: WeatherKind) -> crate::settings::Weather {
    use crate::settings::Weather;
    match kind {
        WeatherKind::Clear | WeatherKind::Cloud => Weather::Clear,
        WeatherKind::Drizzle | WeatherKind::Rain | WeatherKind::Showers | WeatherKind::Thunder => {
            Weather::Rain
        }
        WeatherKind::Snow => Weather::Snow,
        WeatherKind::Fog => Weather::Fog,
    }
}

/// Each frame while playing: key override, poll the worker, refresh every
/// 10 to 15 minutes or after moving to a new area, advance the cross-fade,
/// and sync the physics weather enum to the displayed weather.
#[allow(clippy::too_many_arguments)]
pub fn ow_weather_update(
    kind: Res<SessionKind>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut weather: ResMut<OwWeather>,
    client: Option<Res<WeatherClient>>,
    data: Option<Res<super::world::OwData>>,
    track: Option<Res<crate::route::TrackPath>>,
    state: Option<Res<crate::train::TrainState>>,
    mut settings: ResMut<crate::settings::Settings>,
    mut sky: Option<ResMut<OwSkyState>>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    // Y key: cycle live, clear, cloudy, rain, fog, snow.
    if keys.just_pressed(KeyCode::KeyY) {
        let current = weather
            .manual_name
            .as_deref()
            .and_then(|n| {
                KEY_CYCLE
                    .iter()
                    .position(|(name, _)| *name == n || name.trim_start_matches(' ') == n)
            })
            .unwrap_or(0);
        let (name, preset) = KEY_CYCLE[(current + 1) % KEY_CYCLE.len()];
        if let Some(p) = preset {
            let s = WeatherState::preset(p).unwrap_or_default();
            weather.manual = Some(s);
            weather.manual_name = Some(name.to_string());
            weather.set_target(s);
            weather.status = format!("Manual weather: {name}");
        } else {
            weather.manual = None;
            weather.manual_name = Some("live".to_string());
            let target = weather.live.unwrap_or_default();
            weather.set_target(target);
            weather.status = if weather.live.is_some() {
                "Live weather".to_string()
            } else {
                "Live weather: waiting for first report".to_string()
            };
        }
        info!("Open World weather: Y -> {}", weather.status);
        crate::content::info("Weather", weather.status.clone());
    }

    // Finished worker results.
    if let Some(client) = client.as_ref() {
        for done in client.poll() {
            weather.pending = false;
            match done.result {
                Ok(report) => {
                    let state = report.state;
                    weather.live = Some(state);
                    if report.utc_offset_s != 0 || weather.tz_offset_s == 0 {
                        weather.tz_offset_s = report.utc_offset_s;
                    }
                    weather.observation_time = report.observation_time.clone();
                    weather.last_error = None;
                    write_report_file(&weather_cache_path(), &report);
                    if let Some(sky) = sky.as_deref_mut() {
                        if let Some(local_hour) = sky.local_hour {
                            sky.hour_utc = (local_hour - weather.tz_offset_s as f32 / 3_600.0)
                                .rem_euclid(24.0);
                        }
                    }
                    if weather.manual.is_none() {
                        weather.set_target(state);
                        weather.status = format!(
                            "Open-Meteo live: {} at {:.2}, {:.2} ({})",
                            state.kind.label(),
                            done.lat,
                            done.lon,
                            report.observation_time
                        );
                    }
                    crate::content::info("Weather", weather.status.clone());
                    info!(
                        "Open World weather: {} (cloud {:.0}%, vis {:.0} m, rain {:.2} mm/h, snow {:.2} cm/h, wind {:.1} m/s from {:.0} deg, code {})",
                        weather.status,
                        state.cloud * 100.0,
                        state.visibility_m,
                        state.rain_mm,
                        state.snow_cm,
                        state.wind_ms,
                        state.wind_dir_deg,
                        state.code
                    );
                }
                Err(error) => {
                    weather.last_error = Some(error.clone());
                    weather.status = if weather.live.is_some() {
                        format!("Open-Meteo unavailable, last weather kept: {error}")
                    } else {
                        format!("Open-Meteo unavailable, clear weather: {error}")
                    };
                    crate::content::info("Weather", weather.status.clone());
                    warn!("Open World weather: {error}");
                }
            }
        }
    }

    // Player position along the corridor, for the next refresh.
    let player = data
        .as_ref()
        .and_then(|d| d.alignment.as_ref())
        .and_then(|alignment| {
            let track = track.as_ref()?;
            let state = state.as_ref()?;
            let s = state.s_front.clamp(0.0, track.length.max(0.0));
            let p = track.sample(s).position;
            Some(super::route_build::from_local(
                alignment.origin,
                Vec2::new(p.x, p.z),
            ))
        });
    let dt = time.delta_secs().min(0.5);
    weather.since_refresh += dt;
    let moved_far = match (player, weather.last_request) {
        (Some(p), Some(q)) => super::map_data::haversine_m(p, q) > LOCATION_REFRESH_M,
        _ => false,
    };
    let due = weather.since_refresh >= weather.refresh_secs;
    if !weather.offline && !weather.pending && (due || moved_far) {
        if let (Some(client), Some(p)) = (client.as_ref(), player) {
            client.request(p.lat, p.lon);
            weather.last_request = Some(p);
            weather.pending = true;
            weather.since_refresh = 0.0;
            info!(
                "Open World weather: refresh at {:.4}, {:.4}{}",
                p.lat,
                p.lon,
                if moved_far { " (new area)" } else { "" }
            );
        }
    }

    weather.step(dt);

    // Keep the traction weather enum and the HUD in step with the sky.
    let want = map_old_weather(weather.shown.kind);
    if settings.weather != want {
        settings.weather = want;
    }
}

/// Push the displayed weather into the Open World ground and foliage
/// materials: snow cover, wetness and rain.
pub fn update_ow_weather_materials(
    kind: Res<SessionKind>,
    weather: Option<Res<OwWeather>>,
    mats: Option<Res<super::materials::OwMaterials>>,
    mut ground_mats: ResMut<Assets<OwGroundMaterial>>,
    mut foliage_mats: ResMut<Assets<OwFoliageMaterial>>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    let Some(mats) = mats else {
        return;
    };
    let w = weather.as_ref().map(|w| w.shown).unwrap_or_default();
    let params = Vec4::new(w.snow_cover, w.rain_intensity, w.fog, w.snow_intensity);
    if let Some(mut m) = ground_mats.get_mut(&mats.ground) {
        m.extension.weather = params;
    }
    for handle in [
        &mats.foliage_broad,
        &mats.foliage_conifer,
        &mats.bush,
        &mats.grass,
    ] {
        if let Some(mut m) = foliage_mats.get_mut(handle) {
            m.extension.weather = params;
        }
    }
}

/// Drive the rain, snow and mist meshes from the blended weather: amount,
/// fall speed and wind drift. Rain and snow follow the camera.
#[allow(clippy::too_many_arguments)]
pub fn update_ow_weather_fx(
    kind: Res<SessionKind>,
    weather: Option<Res<OwWeather>>,
    time: Res<Time>,
    track: Option<Res<crate::route::TrackPath>>,
    cameras: Query<&GlobalTransform, With<crate::world::MainCamera>>,
    mut rain_roots: Query<
        (&mut Transform, &mut Visibility),
        (
            With<crate::environment::RainRoot>,
            Without<crate::environment::MistLayer>,
            Without<crate::environment::SnowRoot>,
            Without<crate::environment::SnowFlake>,
        ),
    >,
    mut drops: Query<
        (&crate::environment::RainDrop, &mut Transform),
        (
            Without<crate::environment::RainRoot>,
            Without<crate::environment::MistLayer>,
            Without<crate::environment::SnowRoot>,
            Without<crate::environment::SnowFlake>,
        ),
    >,
    mut snow_roots: Query<
        (&mut Transform, &mut Visibility),
        (
            With<crate::environment::SnowRoot>,
            Without<crate::environment::RainRoot>,
            Without<crate::environment::MistLayer>,
            Without<crate::environment::SnowFlake>,
        ),
    >,
    mut flakes: Query<
        (&crate::environment::SnowFlake, &mut Transform),
        (
            Without<crate::environment::RainRoot>,
            Without<crate::environment::SnowRoot>,
            Without<crate::environment::MistLayer>,
        ),
    >,
    mut mist: Query<
        (&mut Transform, &mut Visibility),
        (
            With<crate::environment::MistLayer>,
            Without<crate::environment::RainRoot>,
            Without<crate::environment::SnowRoot>,
        ),
    >,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    let w = weather.as_ref().map(|w| w.shown).unwrap_or_default();
    let camera = cameras.single().ok().map(|c| c.translation());
    let dt = time.delta_secs().min(0.1);

    // Wind blows toward the opposite of the meteorological direction.
    let toward = (w.wind_dir_deg + 180.0).to_radians();
    let wind = Vec3::new(toward.sin(), 0.0, toward.cos()) * w.wind_ms;

    let raining = w.rain_intensity > 0.03;
    for (mut tf, mut vis) in &mut rain_roots {
        *vis = if raining {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(c) = camera {
            tf.translation = c;
        }
    }
    if raining {
        let width = 2.0 + 2.0 * w.rain_intensity;
        for (drop, mut tf) in &mut drops {
            tf.scale = Vec3::new(width, 1.1 + 0.9 * w.rain_intensity, width);
            let fall = drop.speed * (0.7 + 0.6 * w.rain_intensity);
            tf.translation.y -= fall * dt;
            tf.translation.x += (wind.x * 0.22 - 0.5) * dt;
            tf.translation.z += wind.z * 0.22 * dt;
            if tf.translation.y < -3.0 {
                tf.translation.y += 19.0;
            }
        }
    }

    let snowing = w.snow_intensity > 0.03;
    for (mut tf, mut vis) in &mut snow_roots {
        *vis = if snowing {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(c) = camera {
            tf.translation = c;
        }
    }
    if snowing {
        let t = time.elapsed_secs();
        let scale = 1.0 + 1.35 * w.snow_intensity;
        for (flake, mut tf) in &mut flakes {
            tf.scale = Vec3::splat(scale);
            tf.translation.y -= flake.speed * (0.7 + 0.6 * w.snow_intensity) * dt;
            tf.translation.x +=
                (flake.drift * 0.6 + wind.x * 0.32 + (t * 0.7 + flake.drift * 5.0).sin() * 0.35)
                    * dt;
            tf.translation.z += wind.z * 0.32 * dt;
            if tf.translation.y < -3.0 {
                tf.translation.y += 23.0;
            }
        }
    }

    let mist_on = w.fog > 0.2;
    for (mut tf, mut vis) in &mut mist {
        *vis = if mist_on {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let (true, Some(c)) = (mist_on, camera) {
            let ground = track
                .as_ref()
                .map(|t| t.sample(t.nearest_s(Vec3::new(c.x, 0.0, c.z))).position.y)
                .unwrap_or(c.y - 8.0);
            tf.translation = Vec3::new(c.x, ground + 0.9, c.z);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::sky::sky_look;
    use crate::openworld::sky::solar_position;

    fn daylight() -> SkyLook {
        sky_look(solar_position(172.0, 13.0, 56.12, -3.94))
    }

    #[test]
    fn weather_codes_map_to_the_eight_types() {
        assert_eq!(WeatherKind::from_code(0), WeatherKind::Clear);
        assert_eq!(WeatherKind::from_code(3), WeatherKind::Cloud);
        assert_eq!(WeatherKind::from_code(48), WeatherKind::Fog);
        assert_eq!(WeatherKind::from_code(51), WeatherKind::Drizzle);
        assert_eq!(WeatherKind::from_code(55), WeatherKind::Drizzle);
        assert_eq!(WeatherKind::from_code(63), WeatherKind::Rain);
        assert_eq!(WeatherKind::from_code(67), WeatherKind::Rain);
        assert_eq!(WeatherKind::from_code(73), WeatherKind::Snow);
        assert_eq!(WeatherKind::from_code(86), WeatherKind::Snow);
        assert_eq!(WeatherKind::from_code(81), WeatherKind::Showers);
        assert_eq!(WeatherKind::from_code(99), WeatherKind::Thunder);
    }

    #[test]
    fn open_meteo_url_has_position_and_all_fields() {
        let url = open_meteo_url(56.1195, -3.9368);
        assert!(url.starts_with(OPEN_METEO_URL));
        assert!(url.contains("latitude=56.1195"));
        assert!(url.contains("longitude=-3.9368"));
        for field in [
            "cloud_cover",
            "precipitation",
            "rain",
            "showers",
            "snowfall",
            "temperature_2m",
            "visibility",
            "wind_speed_10m",
            "wind_direction_10m",
            "weather_code",
            "relative_humidity_2m",
        ] {
            assert!(url.contains(field), "missing {field}");
        }
    }

    #[test]
    fn parses_open_meteo_reply_with_fog_and_snow_cover() {
        let json = r#"{
            "latitude":56.12,"longitude":-3.94,"utc_offset_seconds":0,"timezone":"GMT",
            "current_units":{"wind_speed_10m":"m/s","visibility":"m"},
            "current":{"time":"2026-12-23T07:15","temperature_2m":-1.2,"relative_humidity_2m":96,
                "precipitation":1.1,"rain":0.0,"showers":0.0,"snowfall":1.05,"weather_code":73,
                "cloud_cover":100,"wind_speed_10m":4.5,"wind_direction_10m":255},
            "hourly":{"time":["2026-12-22T06:00","2026-12-22T07:00","2026-12-22T08:00",
                "2026-12-22T09:00","2026-12-23T06:00","2026-12-23T07:00"],
                "visibility":[3000,400,350,500,900,700],
                "relative_humidity_2m":[95,96,96,96,95,96],
                "cloud_cover":[100,100,100,100,100,100],
                "precipitation":[0.5,0.6,0.8,0.4,0.9,1.1],
                "rain":[0,0,0,0,0,0],"showers":[0,0,0,0,0,0],
                "snowfall":[0.4,0.5,0.7,0.3,0.9,1.05],
                "weather_code":[73,73,73,71,73,73],
                "temperature_2m":[-1,-1,-1,-1,-1,-1],
                "wind_speed_10m":[4,4,4,4,4.5,4.5],"wind_direction_10m":[250,250,250,250,255,255]}
        }"#;
        let r = parse_open_meteo(json, 56.12, -3.94).unwrap();
        let s = r.state;
        assert_eq!(r.utc_offset_s, 0);
        assert_eq!(s.kind, WeatherKind::Snow);
        assert_eq!(s.code, 73);
        assert!((s.temperature_c + 1.2).abs() < 0.01);
        assert!((s.cloud - 1.0).abs() < 0.001);
        // Visibility is hourly: the 07:00 value (700 m).
        assert!((s.visibility_m - 700.0).abs() < 1.0);
        assert!(s.fog > 0.4, "fog {}", s.fog);
        assert!(s.snow_intensity > 0.6, "snow {}", s.snow_intensity);
        assert!(s.snow_cover > 0.6, "cover {}", s.snow_cover);
        assert!(s.rain_intensity == 0.0);
        assert!((s.wind_ms - 4.5).abs() < 0.01);
        assert!((s.wind_dir_deg - 255.0).abs() < 0.01);
    }

    #[test]
    fn parses_fog_and_rain_from_codes_and_visibility() {
        let json = r#"{
            "latitude":56.12,"longitude":-3.94,"utc_offset_seconds":3600,
            "current":{"time":"2026-12-23T07:15","temperature_2m":6.0,"relative_humidity_2m":99,
                "precipitation":0.0,"rain":0.0,"showers":0.0,"snowfall":0.0,"weather_code":45,
                "cloud_cover":100,"wind_speed_10m":0.5,"wind_direction_10m":90},
            "hourly":{"time":["2026-12-23T07:00"],"visibility":[120],
                "relative_humidity_2m":[99],"cloud_cover":[100],"precipitation":[0],
                "rain":[0],"showers":[0],"snowfall":[0],"weather_code":[45],
                "temperature_2m":[6],"wind_speed_10m":[0.5],"wind_direction_10m":[90]}
        }"#;
        let r = parse_open_meteo(json, 10.0, 20.0).unwrap();
        assert_eq!(r.utc_offset_s, 3600);
        assert_eq!(r.state.kind, WeatherKind::Fog);
        assert!((r.state.fog - 1.0).abs() < 0.01);
        assert!(r.state.rain_intensity == 0.0);
        assert!(r.state.snow_cover == 0.0);

        let rain = r#"{
            "latitude":0,"longitude":0,"utc_offset_seconds":0,
            "current":{"time":"2026-06-01T12:00","temperature_2m":12,"relative_humidity_2m":90,
                "precipitation":4.0,"rain":3.5,"showers":0.5,"snowfall":0,"weather_code":63,
                "cloud_cover":95,"wind_speed_10m":6,"wind_direction_10m":200},
            "hourly":{"time":["2026-06-01T12:00"],"visibility":[5000],
                "relative_humidity_2m":[90],"cloud_cover":[95],"precipitation":[4],
                "rain":[3.5],"showers":[0.5],"snowfall":[0],"weather_code":[63],
                "temperature_2m":[12],"wind_speed_10m":[6],"wind_direction_10m":[200]}
        }"#;
        let r = parse_open_meteo(rain, 0.0, 0.0).unwrap();
        assert_eq!(r.state.kind, WeatherKind::Rain);
        assert!(r.state.rain_intensity > 0.5);
        assert!(r.state.fog < 0.2);
        assert!(parse_open_meteo("{\"reason\":\"bad\"}", 0.0, 0.0).is_err());
        assert!(parse_open_meteo("{}", 0.0, 0.0).is_err());
    }

    #[test]
    fn blend_is_smooth_and_reaches_both_ends() {
        let a = WeatherState::preset("clear").unwrap();
        let b = WeatherState::preset("snow").unwrap();
        let start = WeatherState::blend(&a, &b, 0.0);
        let end = WeatherState::blend(&a, &b, 1.0);
        assert_eq!(start, a);
        assert_eq!(end, b);
        let mid = WeatherState::blend(&a, &b, 0.5);
        assert!(mid.cloud > a.cloud && mid.cloud < b.cloud);
        assert!(mid.snow_cover > 0.2 && mid.snow_cover < 0.8);
        assert!(mid.snow_intensity > 0.1 && mid.snow_intensity < 0.9);
        // Cross-fade: a new target does not jump; it takes blend_secs.
        let mut w = OwWeather::default();
        w.blend_secs = 8.0;
        w.snap_to(a);
        w.set_target(b);
        w.step(1.0);
        assert!(w.shown.cloud < 0.3, "cloud {} after 1 s", w.shown.cloud);
        assert!(w.blend > 0.1 && w.blend < 0.2);
        for _ in 0..100 {
            w.step(0.5);
        }
        assert_eq!(w.shown, b);
        assert_eq!(w.blend, 1.0);
    }

    #[test]
    fn weather_look_dims_sun_and_grows_fog() {
        let base = daylight();
        let clear = WeatherState::preset("clear").unwrap();
        let cloudy = WeatherState::preset("cloudy").unwrap();
        let rain = WeatherState::preset("rain").unwrap();
        let fog = WeatherState::preset("fog").unwrap();
        let snow = WeatherState::preset("snow").unwrap();
        let lc = weather_look(base, &clear);
        let lo = weather_look(base, &cloudy);
        let lr = weather_look(base, &rain);
        let lf = weather_look(base, &fog);
        let ls = weather_look(base, &snow);

        // Cloud cover cuts and cools the direct light.
        assert!(lo.sky.sun_illuminance < lc.sky.sun_illuminance * 0.7);
        assert!(lr.sky.sun_illuminance < lo.sky.sun_illuminance);
        assert!(lo.cloud_cover > 0.8);
        assert!(lo.sky.zenith.x > lc.sky.zenith.x * 0.5);
        // Rain and fog are wetter and foggier than clear.
        assert!(lc.wet == 0.0);
        assert!(lr.wet > 0.5);
        assert!(lr.fog_density > lc.fog_density);
        assert!(lf.fog_density > lr.fog_density * 5.0);
        assert!(lf.sky.sun_illuminance < lc.sky.sun_illuminance * 0.5);
        // Snow brings falling flakes and settled ground snow.
        assert!(ls.snow_intensity > 0.5);
        assert!(ls.snow_cover > 0.8);
        assert!(ls.fog_density > lc.fog_density);
        // Wind drives cloud drift and sway.
        assert!(lr.cloud_speed > lc.cloud_speed);
        assert!(lr.wind_ms > lc.wind_ms);
        // Exposure drops a little under thick cloud and rain.
        assert!(lr.ev_adjust < lc.ev_adjust);
    }

    #[test]
    fn night_moon_light_follows_cloud_cover() {
        let night = sky_look(solar_position(355.0, 0.0, 56.12, -3.94));
        assert!(night.day < 0.01);
        let clear = WeatherState::preset("clear").unwrap();
        let overcast = WeatherState::preset("cloudy").unwrap();
        let lc = weather_look(night, &clear);
        let lo = weather_look(night, &overcast);
        assert!(lc.sky.sun_to.y > 0.1, "moon light comes from above");
        assert!(
            lc.sky.sun_colour.z > lc.sky.sun_colour.x,
            "moon light is blue"
        );
        assert!(lo.sky.sun_illuminance < lc.sky.sun_illuminance);
    }

    #[test]
    fn presets_fill_strengths_and_all_names_parse() {
        for (name, kind) in [
            ("clear", WeatherKind::Clear),
            ("cloudy", WeatherKind::Cloud),
            ("overcast", WeatherKind::Cloud),
            ("drizzle", WeatherKind::Drizzle),
            ("rain", WeatherKind::Rain),
            ("showers", WeatherKind::Showers),
            ("thunder", WeatherKind::Thunder),
            ("fog", WeatherKind::Fog),
            ("snow", WeatherKind::Snow),
        ] {
            let s = WeatherState::preset(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(s.kind, kind);
        }
        assert!(WeatherState::preset("hailstorm").is_none());
        let rain = WeatherState::preset("rain").unwrap();
        assert!(rain.rain_intensity > 0.3);
        let fog = WeatherState::preset("fog").unwrap();
        assert!(fog.fog > 0.8 && fog.visibility_m < 300.0);
        let snow = WeatherState::preset("snow").unwrap();
        assert!(snow.snow_intensity > 0.3 && snow.snow_cover > 0.85);
    }

    #[test]
    fn report_file_round_trip() {
        let mut report = WeatherReport {
            state: WeatherState::preset("snow").unwrap(),
            utc_offset_s: 3600,
            observation_time: "2026-12-23T07:00".to_string(),
            lat: 56.12,
            lon: -3.94,
            fetched_unix_s: 1,
        };
        report.state.code = 73;
        let path = std::env::temp_dir().join(format!(
            "linux-trainsim-weather-test-{}/last.json",
            std::process::id()
        ));
        assert!(write_report_file(&path, &report));
        let back = read_report_file(&path).unwrap();
        assert_eq!(back.state, report.state);
        assert_eq!(back.utc_offset_s, 3600);
        assert_eq!(back.lat, 56.12);
        assert!(report_file_size_is_small(&path));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert!(read_report_file(&path).is_none());
    }

    fn report_file_size_is_small(path: &Path) -> bool {
        std::fs::metadata(path)
            .map(|m| m.len() < 4096)
            .unwrap_or(false)
    }

    #[test]
    fn refresh_period_and_time_hooks() {
        assert!((600.0..=900.0).contains(&WEATHER_REFRESH_SECS));
        let (doy, hour) = utc_doy_hour(0);
        assert_eq!(doy, 1.0);
        assert_eq!(hour, 0.0);
        // 2026-06-21 12:00 UTC is day 172, hour 12.
        let unix = 1_782_043_200u64;
        let (doy, hour) = utc_doy_hour(unix);
        assert_eq!(doy, 172.0);
        assert!((hour - 12.0).abs() < 0.01);
        let (doy, hour, local) = initial_sky_time(-3.94);
        assert!(doy > 0.0 && doy < 367.0 && hour >= 0.0 && hour < 24.0);
        if parse_ow_time_env().is_none() {
            assert!(local.is_none());
        }
    }
}
