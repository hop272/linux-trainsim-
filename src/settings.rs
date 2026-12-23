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
    pub selected_route: usize,
    pub selected_train: usize,
    /// 0 is Explore Route (no activity). 1 and up pick an activity from the
    /// selected route's activities list.
    pub selected_activity: usize,
    /// Folder that holds OpenRails / MSTS content to load.
    pub openrails_folder: String,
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
            selected_route: 0,
            selected_train: 0,
            selected_activity: 0,
            openrails_folder: String::new(),
            drive_mode: DriveMode::Explore,
            explore_start: 0.0,
            explore_reverse: false,
            enforce_speed_limit: true,
            aws_enabled: false,
            branch_switches: Vec::new(),
            time_of_day: 10.5,
            weather: Weather::Clear,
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
        let path = Self::config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match ron::from_str::<Settings>(&text) {
                Ok(mut settings) => {
                    settings.sanitize();
                    settings
                }
                Err(error) => {
                    warn!("Ignoring invalid settings file {}: {error}", path.display());
                    Settings::default()
                }
            },
            Err(_) => Settings::default(),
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
}
