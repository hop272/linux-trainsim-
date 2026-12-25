//! App state, player settings and settings saved on disk.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::drive::DriveMode;

/// Marks an entity that belongs to the running driving session. All of these
/// are removed when the player returns to the menu or restarts.
#[derive(Component)]
pub struct SessionEntity;

#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppState {
    #[default]
    Menu,
    /// Route, terrain and scenery load in the background while the window
    /// stays alive and shows progress.
    Loading,
    /// Build the world for the first frame and stream its first tiles one
    /// at a time while the loading screen stays visible.
    Preparing,
    Playing,
    /// One-frame state used to rebuild the running session (restart).
    Restarting,
}

/// Graphic detail level. Low targets laptops with integrated graphics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Low,
    Medium,
    High,
}

impl Default for Quality {
    fn default() -> Self {
        Quality::Medium
    }
}

impl Quality {
    pub fn label(self) -> &'static str {
        match self {
            Quality::Low => "Low",
            Quality::Medium => "Medium",
            Quality::High => "High",
        }
    }

    pub fn next(self, step: i32) -> Self {
        let order = [Quality::Low, Quality::Medium, Quality::High];
        let current = order.iter().position(|q| *q == self).unwrap_or(1) as i32;
        order[(current + step).rem_euclid(3) as usize]
    }

    /// Resolution reduction factor when FSR is on. Also the upscale ratio:
    /// Low renders at 1/2.0 of each axis (50%), Medium at 1/1.7 (59%),
    /// High at 1/1.5 (67%). The internal render target is `output / scale`
    /// and the upscale ratio is `output / internal = scale = 1 / fraction`.
    pub fn fsr_render_scale(self) -> f32 {
        match self {
            Quality::Low => 2.0,
            Quality::Medium => 1.7,
            Quality::High => 1.5,
        }
    }

    /// Fraction of the output resolution used for the 3D render target.
    /// This is the usual meaning of "render scale": Low 0.5, Medium 0.588,
    /// High 0.667. The upscale ratio is `1 / render_fraction`.
    pub fn render_fraction(self) -> f32 {
        1.0 / self.fsr_render_scale()
    }

    /// Ray-traced screen-space effects: 0 = contact shadows only,
    /// 1 = SSAO + contact shadows + SSR, 2 = high quality SSAO + SSR.
    pub fn ray_tracing_level(self) -> u8 {
        match self {
            Quality::Low => 0,
            Quality::Medium => 1,
            Quality::High => 2,
        }
    }
}

/// Default RCAS sharpening amount (0 = off, 1 = AMD maximum).
pub const SHARPEN_AMOUNT_DEFAULT: f32 = 0.5;
/// Allowed range for the RCAS sharpening amount.
pub const SHARPEN_AMOUNT_MIN: f32 = 0.0;
pub const SHARPEN_AMOUNT_MAX: f32 = 1.0;
/// One menu step for the RCAS sharpening amount.
pub const SHARPEN_AMOUNT_STEP: f32 = 0.05;

/// Player settings. Saved as RON under the user's config directory.
#[derive(Resource, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub quality: Quality,
    /// FSR upscaling on/off. Off renders at native window resolution.
    pub fsr: bool,
    /// RCAS sharpening on/off. On by default; works at native resolution too.
    pub sharpen: bool,
    /// RCAS sharpening amount, 0.0 (off) to 1.0 (maximum, AMD RCAS limit).
    pub sharpen_amount: f32,
    /// Master volume, 0.0 to 1.0.
    pub master_volume: f32,
    /// Mouse look multiplier, 0.2 to 4.0.
    pub mouse_sensitivity: f32,
    /// Speed unit for the HUD and cab readouts: km/h (default) or mph.
    pub speed_unit: SpeedUnit,
    pub selected_route: usize,
    pub selected_train: usize,
    /// 0 is Explore Route (no activity). 1 and up pick an activity from the
    /// selected route's activities list.
    pub selected_activity: usize,
    /// Folder that holds OpenRails / MSTS content to load.
    pub openrails_folder: String,
    /// Use OpenStreetMap features in the Open World world and terrain.
    /// The map and station search always use OSM. Default on.
    pub use_osm_openworld: bool,
    /// Explore Route or the Timetable stub.
    pub drive_mode: DriveMode,
    /// Explore Route start point as a fraction (0.0 to 1.0) of the line.
    pub explore_start: f32,
    /// Explore Route direction: false is forward, true is reverse.
    pub explore_reverse: bool,
    /// When true, a long overspeed applies light automatic braking down to
    /// the limit. When false, overspeed only shows a warning.
    pub enforce_speed_limit: bool,
    /// When true, passing a Caution or Danger signal sounds a horn and shows
    /// the AWS sunflower lamp on the HUD. Off by default.
    pub aws_enabled: bool,
    /// Names of switches set to their branch. Empty means all switches are
    /// normal.
    pub branch_switches: Vec<String>,
    /// Time of day in hours, 0.0 to 24.0. 12.0 is noon.
    pub time_of_day: f32,
    /// Weather: clear, overcast with rain, fog, or snow.
    pub weather: Weather,
    /// Open World time choice: live real time, fixed hour or running clock.
    pub ow_time_mode: OwTimeMode,
    /// Local hour held by Open World Fixed time, 0.0 to 24.0.
    pub ow_fixed_hour: f32,
    /// Local start hour of the Open World running clock, 0.0 to 24.0.
    pub ow_start_hour: f32,
    /// Running clock speed as a multiple of real time (1 = real time).
    pub ow_time_speed: f32,
    /// Open World weather choice: live real weather or a fixed preset.
    pub ow_weather_mode: OwWeatherMode,
    /// Preset name for fixed Open World weather.
    pub ow_weather_preset: String,
    /// Wind speed for a fixed weather preset, metres per second.
    pub ow_wind_ms: f32,
    /// Visibility for a fixed weather preset, metres.
    pub ow_visibility_m: f32,
}

/// Open World time choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OwTimeMode {
    /// Real time at the place.
    #[default]
    Live,
    /// A fixed local hour of day.
    Fixed,
    /// A clock that runs from a start hour at a chosen speed.
    Running,
}

/// Open World weather choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum OwWeatherMode {
    /// Real weather report from Open-Meteo.
    #[default]
    Live,
    /// A fixed weather preset with wind and visibility.
    Preset,
}

/// Clock speeds offered by the running clock, as multiples of real time.
pub const OW_CLOCK_SPEEDS: [f32; 11] = [
    1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0,
];
/// Default running clock speed: 60x (one minute per second).
pub const OW_CLOCK_SPEED_DEFAULT: f32 = 60.0;
/// Minimum and maximum running clock speed.
pub const OW_CLOCK_SPEED_MIN: f32 = 0.01;
pub const OW_CLOCK_SPEED_MAX: f32 = 7200.0;

/// Parse a 24 hour clock text like `14:30` or `02:00` into hours of day.
/// `24:00` wraps to `0.0`. Returns `None` for anything else, or minutes
/// outside 0..59.
pub fn parse_hour_of_day(text: &str) -> Option<f32> {
    let text = text.trim();
    let (h, m) = match text.split_once(':') {
        Some((h, m)) => (h, m),
        None => (text, "0"),
    };
    if h.is_empty() || h.len() > 2 || m.len() > 2 || !h.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !m.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: u32 = h.parse().ok()?;
    let minutes: u32 = if m.is_empty() { 0 } else { m.parse().ok()? };
    if minutes > 59 || hours > 24 || (hours == 24 && minutes > 0) {
        return None;
    }
    Some(((hours % 24) as f32 + minutes as f32 / 60.0).rem_euclid(24.0))
}

/// Format a running clock speed as menu text: `60x (1 min/s)`.
pub fn format_clock_speed(speed: f32) -> String {
    let s = speed.max(0.0);
    let rate = if (s / 3600.0).abs() >= 1.0 {
        format!("{:.0} h/s", s / 3600.0)
    } else if (s / 60.0).abs() >= 1.0 {
        format!("{:.0} min/s", s / 60.0)
    } else if (s - 1.0).abs() < 0.05 {
        "real time".to_string()
    } else {
        format!("{:.2} s/s", s)
    };
    if (s - 1.0).abs() < 0.05 {
        format!("{}x (real time)", s.round() as i64)
    } else {
        format!("{}x ({rate})", s.round() as i64)
    }
}

/// Format visibility in metres as menu text: `4.5 km` or `350 m`.
pub fn format_visibility(metres: f32) -> String {
    if metres >= 1000.0 {
        format!("{:.1} km", metres / 1000.0)
    } else {
        format!("{:.0} m", metres.max(0.0))
    }
}

impl Settings {
    /// Menu label of the Open World time choice.
    pub fn ow_time_choice_label(&self) -> String {
        match self.ow_time_mode {
            OwTimeMode::Live => "Live".to_string(),
            OwTimeMode::Fixed => format!("Fixed {}", format_time_of_day(self.ow_fixed_hour)),
            OwTimeMode::Running => format!(
                "Running {} @ {}",
                format_time_of_day(self.ow_start_hour),
                format_clock_speed(self.ow_time_speed)
            ),
        }
    }

    /// Menu label of the Open World weather choice.
    pub fn ow_weather_choice_label(&self) -> String {
        match self.ow_weather_mode {
            OwWeatherMode::Live => "Live".to_string(),
            OwWeatherMode::Preset => {
                crate::openworld::weather::preset_label(&self.ow_weather_preset)
            }
        }
    }

    /// Step the time mode through Live, Fixed and Running.
    pub fn cycle_ow_time_mode(&mut self, step: i32) {
        let modes = [OwTimeMode::Live, OwTimeMode::Fixed, OwTimeMode::Running];
        let cur = modes
            .iter()
            .position(|m| *m == self.ow_time_mode)
            .unwrap_or(0) as i32;
        self.ow_time_mode = modes[(cur + step).rem_euclid(modes.len() as i32) as usize];
    }

    /// Move the fixed hour by `delta` hours, wrapped to a day.
    pub fn step_ow_fixed_hour(&mut self, delta: f32) {
        self.ow_fixed_hour = (self.ow_fixed_hour + delta).rem_euclid(24.0);
    }

    /// Move the running clock start hour by `delta` hours, wrapped to a day.
    pub fn step_ow_start_hour(&mut self, delta: f32) {
        self.ow_start_hour = (self.ow_start_hour + delta).rem_euclid(24.0);
    }

    /// Step the running clock speed through the offered speeds.
    pub fn cycle_ow_time_speed(&mut self, step: i32) {
        let n = OW_CLOCK_SPEEDS.len() as i32;
        let cur = OW_CLOCK_SPEEDS
            .iter()
            .position(|s| (*s - self.ow_time_speed).abs() < 0.01)
            .unwrap_or_else(|| {
                OW_CLOCK_SPEEDS
                    .iter()
                    .position(|s| *s > self.ow_time_speed)
                    .unwrap_or(OW_CLOCK_SPEEDS.len() - 1)
            }) as i32;
        self.ow_time_speed = OW_CLOCK_SPEEDS[(cur + step).rem_euclid(n) as usize];
    }

    /// Step the weather choice through Live and every preset. Picking a
    /// preset also loads its default wind and visibility.
    pub fn cycle_ow_weather(&mut self, step: i32) {
        let presets = crate::openworld::weather::WEATHER_PRESETS;
        let cur = match self.ow_weather_mode {
            OwWeatherMode::Live => 0,
            OwWeatherMode::Preset => {
                1 + presets
                    .iter()
                    .position(|p| p.eq_ignore_ascii_case(&self.ow_weather_preset))
                    .unwrap_or(0)
            }
        } as i32;
        let n = 1 + presets.len() as i32;
        let next = (cur + step).rem_euclid(n) as usize;
        if next == 0 {
            self.ow_weather_mode = OwWeatherMode::Live;
        } else {
            let name = presets[next - 1];
            self.ow_weather_mode = OwWeatherMode::Preset;
            self.ow_weather_preset = name.to_string();
            if let Some(state) = crate::openworld::weather::WeatherState::preset(name) {
                self.ow_wind_ms = state.wind_ms;
                self.ow_visibility_m = state.visibility_m;
            }
        }
    }

    /// Move the fixed weather wind speed. Wind and visibility belong to a
    /// preset, so stepping them while Live selects the current preset.
    pub fn step_ow_wind(&mut self, delta: f32) {
        self.ow_weather_mode = OwWeatherMode::Preset;
        self.ow_wind_ms = (self.ow_wind_ms + delta).clamp(0.0, 40.0);
    }

    /// Move the fixed weather visibility by `delta` metres.
    pub fn step_ow_visibility(&mut self, delta: f32) {
        self.ow_weather_mode = OwWeatherMode::Preset;
        self.ow_visibility_m = (self.ow_visibility_m + delta).clamp(40.0, 40_000.0);
    }

    /// Return Open World time to real time.
    pub fn set_ow_time_live(&mut self) {
        self.ow_time_mode = OwTimeMode::Live;
    }

    /// Return Open World weather to the real report.
    pub fn set_ow_weather_live(&mut self) {
        self.ow_weather_mode = OwWeatherMode::Live;
    }
}

/// Kilometres per hour in one mile per hour.
pub const KMH_PER_MPH: f32 = 1.609_344;

/// Convert a speed from km/h to mph.
pub fn kmh_to_mph(kmh: f32) -> f32 {
    kmh / KMH_PER_MPH
}

/// Convert a speed from mph to km/h.
pub fn mph_to_kmh(mph: f32) -> f32 {
    mph * KMH_PER_MPH
}

/// Speed unit used by the HUD and cab speed readouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SpeedUnit {
    #[default]
    Kmh,
    Mph,
}

impl SpeedUnit {
    pub fn label(self) -> &'static str {
        match self {
            SpeedUnit::Kmh => "km/h",
            SpeedUnit::Mph => "mph",
        }
    }

    /// Convert a speed in km/h into the selected unit.
    pub fn from_kmh(self, kmh: f32) -> f32 {
        match self {
            SpeedUnit::Kmh => kmh,
            SpeedUnit::Mph => kmh_to_mph(kmh),
        }
    }

    /// Step through the offered units.
    pub fn next(self, step: i32) -> Self {
        let order = [SpeedUnit::Kmh, SpeedUnit::Mph];
        let current = order.iter().position(|u| *u == self).unwrap_or(0) as i32;
        order[(current + step).rem_euclid(order.len() as i32) as usize]
    }
}

/// Weather states for the driving environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Weather {
    Clear,
    Rain,
    Fog,
    Snow,
}

impl Default for Weather {
    fn default() -> Self {
        Weather::Clear
    }
}

impl Weather {
    pub fn label(self) -> &'static str {
        match self {
            Weather::Clear => "Clear",
            Weather::Rain => "Overcast, rain",
            Weather::Fog => "Fog",
            Weather::Snow => "Snow",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Weather::Clear => "CLEAR",
            Weather::Rain => "RAIN",
            Weather::Fog => "FOG",
            Weather::Snow => "SNOW",
        }
    }

    pub fn next(self, step: i32) -> Self {
        let order = [Weather::Clear, Weather::Rain, Weather::Fog, Weather::Snow];
        let current = order.iter().position(|w| *w == self).unwrap_or(0) as i32;
        order[(current + step).rem_euclid(4) as usize]
    }
}

/// Format a time of day in hours as `HH:MM`.
pub fn format_time_of_day(hours: f32) -> String {
    let total_minutes = (hours.rem_euclid(24.0) * 60.0).round() as u32 % (24 * 60);
    format!("{:02}:{:02}", total_minutes / 60, total_minutes % 60)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: Quality::Medium,
            fsr: true,
            sharpen: true,
            sharpen_amount: SHARPEN_AMOUNT_DEFAULT,
            master_volume: 0.8,
            mouse_sensitivity: 1.0,
            speed_unit: SpeedUnit::Kmh,
            selected_route: 0,
            selected_train: 0,
            selected_activity: 0,
            openrails_folder: String::new(),
            use_osm_openworld: true,
            drive_mode: DriveMode::Explore,
            explore_start: 0.0,
            explore_reverse: false,
            enforce_speed_limit: true,
            aws_enabled: false,
            branch_switches: Vec::new(),
            time_of_day: 10.5,
            weather: Weather::Clear,
            ow_time_mode: OwTimeMode::Live,
            ow_fixed_hour: 14.0,
            ow_start_hour: 8.0,
            ow_time_speed: OW_CLOCK_SPEED_DEFAULT,
            ow_weather_mode: OwWeatherMode::Live,
            ow_weather_preset: "clear".to_string(),
            ow_wind_ms: 2.0,
            ow_visibility_m: 24_000.0,
        }
    }
}

impl Settings {
    /// Flip the RCAS sharpening switch.
    pub fn toggle_sharpen(&mut self) {
        self.sharpen = !self.sharpen;
    }

    /// Move the RCAS sharpening amount by `delta` and clamp it to the range
    /// the shader accepts. The value is kept to two decimal places so menu
    /// steps stay exact.
    pub fn step_sharpen_amount(&mut self, delta: f32) {
        let base = if self.sharpen_amount.is_finite() {
            self.sharpen_amount
        } else {
            SHARPEN_AMOUNT_DEFAULT
        };
        let next = if (delta).is_finite() {
            base + delta
        } else {
            base
        };
        let rounded = if next.is_finite() {
            (next * 100.0).round() / 100.0
        } else {
            SHARPEN_AMOUNT_DEFAULT
        };
        self.sharpen_amount = rounded.clamp(SHARPEN_AMOUNT_MIN, SHARPEN_AMOUNT_MAX);
    }

    /// Folder that holds the settings file and the saved session.
    pub fn config_dir() -> PathBuf {
        if let Ok(dir) = std::env::var("LINUX_TRAINSIM_CONFIG_DIR") {
            return PathBuf::from(dir);
        }
        let base = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(home).join(".config")
            });
        base.join("linux-trainsim")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("settings.ron")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    /// Read settings from `path`. A missing, unreadable or invalid file gives
    /// one warning naming the path and falls back to the default settings.
    pub fn load_from(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match ron::from_str::<Settings>(&text) {
                Ok(mut settings) => {
                    settings.sanitize();
                    settings
                }
                Err(error) => {
                    crate::content::missing_resource(
                        "Settings",
                        path,
                        &format!("invalid config ({error}); using default settings"),
                    );
                    Settings::default()
                }
            },
            Err(error) => {
                crate::content::missing_resource(
                    "Settings",
                    path,
                    &format!("cannot read config ({error}); using default settings"),
                );
                Settings::default()
            }
        }
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                warn!(
                    "Could not create settings folder {}: {error}",
                    parent.display()
                );
                return;
            }
        }
        match ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()) {
            Ok(text) => {
                if let Err(error) = std::fs::write(&path, text) {
                    warn!("Could not save settings to {}: {error}", path.display());
                }
            }
            Err(error) => warn!("Could not encode settings: {error}"),
        }
    }

    pub fn sanitize(&mut self) {
        self.master_volume = if self.master_volume.is_finite() {
            self.master_volume.clamp(0.0, 1.0)
        } else {
            0.8
        };
        self.mouse_sensitivity = if self.mouse_sensitivity.is_finite() {
            self.mouse_sensitivity.clamp(0.2, 4.0)
        } else {
            1.0
        };
        self.sharpen_amount = if self.sharpen_amount.is_finite() {
            self.sharpen_amount
                .clamp(SHARPEN_AMOUNT_MIN, SHARPEN_AMOUNT_MAX)
        } else {
            SHARPEN_AMOUNT_DEFAULT
        };
        self.explore_start = if self.explore_start.is_finite() {
            self.explore_start.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.time_of_day = if self.time_of_day.is_finite() {
            self.time_of_day.rem_euclid(24.0)
        } else {
            10.5
        };
        self.ow_fixed_hour = if self.ow_fixed_hour.is_finite() {
            self.ow_fixed_hour.rem_euclid(24.0)
        } else {
            14.0
        };
        self.ow_start_hour = if self.ow_start_hour.is_finite() {
            self.ow_start_hour.rem_euclid(24.0)
        } else {
            8.0
        };
        self.ow_time_speed = if self.ow_time_speed.is_finite() {
            self.ow_time_speed
                .clamp(OW_CLOCK_SPEED_MIN, OW_CLOCK_SPEED_MAX)
        } else {
            OW_CLOCK_SPEED_DEFAULT
        };
        if crate::openworld::weather::WeatherState::preset(&self.ow_weather_preset).is_none() {
            self.ow_weather_preset = "clear".to_string();
        }
        self.ow_wind_ms = if self.ow_wind_ms.is_finite() {
            self.ow_wind_ms.clamp(0.0, 40.0)
        } else {
            2.0
        };
        self.ow_visibility_m = if self.ow_visibility_m.is_finite() {
            self.ow_visibility_m.clamp(40.0, 40_000.0)
        } else {
            24_000.0
        };
    }
}

/// True when the player is in a driving session and not in the pause menu.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paused(pub bool);

/// True when the on-screen display is hidden (F12) for clean screenshots.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiHidden(pub bool);

pub fn gameplay_active(state: Res<State<AppState>>, paused: Res<Paused>) -> bool {
    *state.get() == AppState::Playing && !paused.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_present_settings_files_warn_and_load() {
        let dir = std::env::temp_dir().join(format!("lts_settings_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("absent-settings.ron");
        let fallback = Settings::load_from(&missing);
        assert_eq!(fallback.selected_route, Settings::default().selected_route);
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&missing.display().to_string())
                    && line.contains("using default settings")
            }),
            "missing settings warning: {lines:?}"
        );
        let present = dir.join("present-settings.ron");
        std::fs::write(
            &present,
            "(quality: High, selected_route: 2, master_volume: 0.5)\n",
        )
        .unwrap();
        let loaded = Settings::load_from(&present);
        assert_eq!(loaded.selected_route, 2);
        assert!((loaded.master_volume - 0.5).abs() < 1e-6);
        let invalid = dir.join("invalid-settings.ron");
        std::fs::write(&invalid, "not ron at all").unwrap();
        let fallback = Settings::load_from(&invalid);
        assert_eq!(fallback.selected_route, Settings::default().selected_route);
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&invalid.display().to_string())
                    && line.contains("using default settings")
            }),
            "invalid settings warning: {lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quality_cycles_through_all_levels() {
        assert_eq!(Quality::Low.next(1), Quality::Medium);
        assert_eq!(Quality::Medium.next(1), Quality::High);
        assert_eq!(Quality::High.next(1), Quality::Low);
        assert_eq!(Quality::Low.next(-1), Quality::High);
    }

    #[test]
    fn fsr_scale_and_ray_tracing_levels_follow_quality() {
        assert!(Quality::Low.fsr_render_scale() > Quality::Medium.fsr_render_scale());
        assert!(Quality::Medium.fsr_render_scale() > Quality::High.fsr_render_scale());
        assert_eq!(Quality::Low.ray_tracing_level(), 0);
        assert_eq!(Quality::High.ray_tracing_level(), 2);
        let mut s = Settings::default();
        assert!(s.fsr);
        assert!(s.sharpen);
        s.fsr = false;
        let text = ron::ser::to_string_pretty(&s, ron::ser::PrettyConfig::default()).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert!(!back.fsr);
        assert!(back.sharpen);
        assert!((back.sharpen_amount - SHARPEN_AMOUNT_DEFAULT).abs() < 1e-6);
    }

    #[test]
    fn render_fraction_and_upscale_ratio_are_reciprocal() {
        for (quality, ratio) in [
            (Quality::Low, 2.0_f32),
            (Quality::Medium, 1.7),
            (Quality::High, 1.5),
        ] {
            assert!((quality.fsr_render_scale() - ratio).abs() < 1e-6);
            assert!((quality.render_fraction() * ratio - 1.0).abs() < 1e-6);
            assert!(quality.render_fraction() > 0.0 && quality.render_fraction() <= 1.0);
        }
    }

    #[test]
    fn sharpness_amount_is_clamped_to_bounds() {
        let mut s = Settings::default();
        s.sharpen_amount = -1.0;
        s.sanitize();
        assert_eq!(s.sharpen_amount, SHARPEN_AMOUNT_MIN);
        s.sharpen_amount = 9.0;
        s.sanitize();
        assert_eq!(s.sharpen_amount, SHARPEN_AMOUNT_MAX);
        s.sharpen_amount = f32::INFINITY;
        s.sanitize();
        assert_eq!(s.sharpen_amount, SHARPEN_AMOUNT_DEFAULT);
    }

    #[test]
    fn old_settings_files_without_sharpen_fields_use_defaults() {
        let old = "(quality: High, fsr: false)";
        let parsed: Settings = ron::from_str(old).unwrap();
        assert_eq!(parsed.quality, Quality::High);
        assert!(!parsed.fsr);
        assert!(parsed.sharpen);
        assert_eq!(parsed.sharpen_amount, SHARPEN_AMOUNT_DEFAULT);
    }

    #[test]
    fn settings_round_trip_through_ron() {
        let mut settings = Settings::default();
        settings.quality = Quality::High;
        settings.mouse_sensitivity = 1.7;
        settings.selected_route = 1;
        let text =
            ron::ser::to_string_pretty(&settings, ron::ser::PrettyConfig::default()).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert_eq!(back.quality, Quality::High);
        assert!((back.mouse_sensitivity - 1.7).abs() < 1e-5);
        assert_eq!(back.selected_route, 1);
    }

    #[test]
    fn parse_hour_of_day_reads_24_hour_clock_text() {
        assert_eq!(parse_hour_of_day("14:30"), Some(14.5));
        assert_eq!(parse_hour_of_day("02:00"), Some(2.0));
        assert_eq!(parse_hour_of_day("0:05"), Some(5.0 / 60.0));
        assert_eq!(parse_hour_of_day("23:59"), Some(23.0 + 59.0 / 60.0));
        // Midnight can be written as 00:00 or 24:00.
        assert_eq!(parse_hour_of_day("24:00"), Some(0.0));
        assert_eq!(parse_hour_of_day("00:00"), Some(0.0));
        // Bare hours are accepted too.
        assert_eq!(parse_hour_of_day("14"), Some(14.0));
        assert_eq!(parse_hour_of_day("7"), Some(7.0));
        // Nonsense is rejected.
        for bad in [
            "", "25:00", "24:10", "14:60", "14:5x", "-1:00", "14:30:00", "abc",
        ] {
            assert!(parse_hour_of_day(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn ow_time_and_weather_choices_cycle_and_format() {
        let mut s = Settings::default();
        // Defaults are Live in both sections.
        assert_eq!(s.ow_time_mode, OwTimeMode::Live);
        assert_eq!(s.ow_weather_mode, OwWeatherMode::Live);
        assert_eq!(s.ow_time_choice_label(), "Live");
        assert_eq!(s.ow_weather_choice_label(), "Live");

        s.cycle_ow_time_mode(1);
        assert_eq!(s.ow_time_mode, OwTimeMode::Fixed);
        s.ow_fixed_hour = 14.5;
        assert_eq!(s.ow_time_choice_label(), "Fixed 14:30");
        s.step_ow_fixed_hour(0.5);
        assert_eq!(format_time_of_day(s.ow_fixed_hour), "15:00");
        s.cycle_ow_time_mode(1);
        assert_eq!(s.ow_time_mode, OwTimeMode::Running);
        s.ow_start_hour = 8.0;
        s.ow_time_speed = 60.0;
        assert_eq!(s.ow_time_choice_label(), "Running 08:00 @ 60x (1 min/s)");
        s.cycle_ow_time_speed(1);
        assert_eq!(s.ow_time_speed, 120.0);
        s.cycle_ow_time_mode(1);
        assert_eq!(s.ow_time_mode, OwTimeMode::Live);
        s.cycle_ow_time_mode(-1);
        assert_eq!(s.ow_time_mode, OwTimeMode::Running);
        s.set_ow_time_live();
        assert_eq!(s.ow_time_mode, OwTimeMode::Live);

        // Weather cycles Live and every requested preset.
        let mut seen = Vec::new();
        for _ in 0..8 {
            s.cycle_ow_weather(1);
            assert_eq!(s.ow_weather_mode, OwWeatherMode::Preset);
            seen.push(s.ow_weather_preset.clone());
        }
        assert_eq!(
            seen,
            [
                "clear",
                "partly cloudy",
                "overcast",
                "rain",
                "heavy rain",
                "snow",
                "fog",
                "thunder"
            ]
        );
        s.cycle_ow_weather(1);
        assert_eq!(s.ow_weather_mode, OwWeatherMode::Live);
        assert_eq!(s.ow_weather_choice_label(), "Live");
        s.cycle_ow_weather(-1);
        assert_eq!(s.ow_weather_mode, OwWeatherMode::Preset);
        assert_eq!(s.ow_weather_preset, "thunder");

        // Picking a preset loads its default wind and visibility; stepping
        // wind and visibility changes them.
        s.ow_weather_mode = OwWeatherMode::Preset;
        s.ow_weather_preset = "rain".to_string();
        s.ow_wind_ms = 6.0;
        s.ow_visibility_m = 4500.0;
        s.step_ow_wind(2.0);
        assert_eq!(s.ow_wind_ms, 8.0);
        s.step_ow_visibility(-500.0);
        assert_eq!(s.ow_visibility_m, 4000.0);
        assert_eq!(format_visibility(s.ow_visibility_m), "4.0 km");
        s.set_ow_weather_live();
        assert_eq!(s.ow_weather_mode, OwWeatherMode::Live);
    }

    #[test]
    fn ow_fields_sanitize_and_round_trip_through_ron() {
        let mut s = Settings::default();
        s.ow_time_mode = OwTimeMode::Fixed;
        s.ow_fixed_hour = 14.5;
        s.ow_start_hour = 6.5;
        s.ow_time_speed = 300.0;
        s.ow_weather_mode = OwWeatherMode::Preset;
        s.ow_weather_preset = "heavy rain".to_string();
        s.ow_wind_ms = 9.0;
        s.ow_visibility_m = 1500.0;
        let text = ron::ser::to_string_pretty(&s, ron::ser::PrettyConfig::default()).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert_eq!(back.ow_time_mode, OwTimeMode::Fixed);
        assert!((back.ow_fixed_hour - 14.5).abs() < 1e-5);
        assert_eq!(back.ow_weather_mode, OwWeatherMode::Preset);
        assert_eq!(back.ow_weather_preset, "heavy rain");
        assert!((back.ow_wind_ms - 9.0).abs() < 1e-5);
        assert!((back.ow_visibility_m - 1500.0).abs() < 1e-5);

        // Out of range values are pulled back into the allowed range.
        let mut bad = Settings::default();
        bad.ow_fixed_hour = -3.0;
        bad.ow_start_hour = 27.0;
        bad.ow_time_speed = 999_999.0;
        bad.ow_weather_preset = "hailstorm".to_string();
        bad.ow_wind_ms = -5.0;
        bad.ow_visibility_m = 1.0;
        bad.sanitize();
        assert!((bad.ow_fixed_hour - 21.0).abs() < 1e-5);
        assert!((bad.ow_start_hour - 3.0).abs() < 1e-5);
        assert_eq!(bad.ow_time_speed, OW_CLOCK_SPEED_MAX);
        assert_eq!(bad.ow_weather_preset, "clear");
        assert_eq!(bad.ow_wind_ms, 0.0);
        assert_eq!(bad.ow_visibility_m, 40.0);
        bad.ow_wind_ms = f32::NAN;
        bad.ow_visibility_m = f32::INFINITY;
        bad.ow_time_speed = f32::NAN;
        bad.sanitize();
        assert_eq!(bad.ow_wind_ms, 2.0);
        assert_eq!(bad.ow_visibility_m, 24_000.0);
        assert_eq!(bad.ow_time_speed, OW_CLOCK_SPEED_DEFAULT);
    }

    #[test]
    fn speed_unit_conversion_and_toggle_default() {
        assert!((mph_to_kmh(60.0) - 96.560_64).abs() < 1e-3);
        assert!((kmh_to_mph(96.560_64) - 60.0).abs() < 1e-3);
        assert!((kmh_to_mph(mph_to_kmh(125.0)) - 125.0).abs() < 1e-4);
        let s = Settings::default();
        assert_eq!(s.speed_unit, SpeedUnit::Kmh);
        assert_eq!(s.speed_unit.label(), "km/h");
        assert!((s.speed_unit.from_kmh(201.0) - 201.0).abs() < 1e-4);
        assert_eq!(SpeedUnit::Kmh.next(1), SpeedUnit::Mph);
        assert_eq!(SpeedUnit::Mph.next(1), SpeedUnit::Kmh);
        assert_eq!(SpeedUnit::Kmh.next(-1), SpeedUnit::Mph);
        assert_eq!(SpeedUnit::Mph.label(), "mph");
        assert!((SpeedUnit::Mph.from_kmh(160.934_4) - 100.0).abs() < 1e-3);
        // The choice is saved with the other settings.
        let mut saved = Settings::default();
        saved.speed_unit = SpeedUnit::Mph;
        let text = ron::ser::to_string_pretty(&saved, ron::ser::PrettyConfig::default()).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert_eq!(back.speed_unit, SpeedUnit::Mph);
        // Old settings files without the field use the km/h default.
        let old: Settings = ron::from_str("(quality: High, fsr: false)").unwrap();
        assert_eq!(old.speed_unit, SpeedUnit::Kmh);
    }

    #[test]
    fn old_settings_files_default_ow_choices_to_live() {
        let old = "(quality: High, fsr: false, time_of_day: 9.0, weather: Rain)";
        let parsed: Settings = ron::from_str(old).unwrap();
        assert_eq!(parsed.ow_time_mode, OwTimeMode::Live);
        assert_eq!(parsed.ow_weather_mode, OwWeatherMode::Live);
        assert_eq!(parsed.ow_weather_preset, "clear");
        assert_eq!(parsed.ow_time_speed, OW_CLOCK_SPEED_DEFAULT);
    }
}
