//! Saving and resuming a driving session.
//!
//! The save file is `save.ron` in the same folder as `settings.ron`. It has
//! a format version. A save with an old version, missing fields, damaged
//! text or values out of range is refused with a short message, and the game
//! keeps running normally.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::{
    camera::{CameraMode, CameraRig},
    route::TrackPath,
    settings::{Settings, Weather, format_time_of_day},
    train::{Reverser, TrainState},
};

/// Current save format version.
pub const SAVE_VERSION: u32 = 2;

/// Everything needed to put a session back exactly as it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveData {
    pub version: u32,
    pub route_name: String,
    pub route_index: usize,
    pub train_name: String,
    pub train_index: usize,
    /// Distance of the front of the locomotive along the route, in metres.
    pub s_front: f32,
    pub speed_mps: f32,
    pub throttle: i32,
    pub brake: i32,
    pub reverser: String,
    pub camera_mode: String,
    pub chase_yaw: f32,
    pub chase_pitch: f32,
    pub chase_distance: f32,
    pub cab_yaw: f32,
    pub cab_pitch: f32,
    pub free_pos: Option<[f32; 3]>,
    pub free_yaw: f32,
    pub free_pitch: f32,
    pub drive_mode: String,
    /// Time spent driving in this session, in seconds.
    pub in_game_time_s: f64,
    /// Per-car track position, m (save version 2 physics state).
    #[serde(default)]
    pub car_s_m: Vec<f32>,
    /// Per-car signed speed, m/s.
    #[serde(default)]
    pub car_speed_mps: Vec<f32>,
    /// Coupler slack per pair, m.
    #[serde(default)]
    pub coupler_slack_m: Vec<f32>,
    /// Brake pipe pressure per car, psi.
    #[serde(default)]
    pub brake_pipe_psi: Vec<f32>,
    /// Brake cylinder pressure per car, psi.
    #[serde(default)]
    pub brake_cylinder_psi: Vec<f32>,
    /// Tilting angle per car, radians.
    #[serde(default)]
    pub tilt_rad: Vec<f32>,
    /// Automatic brake command 0..1.
    #[serde(default)]
    pub brake_command: f32,
    /// In-game clock time of day, in hours (0.0 to 24.0).
    pub time_of_day: f32,
    /// Driving weather.
    pub weather: Weather,
    /// Switches set to branch, so the route rebuild on resume matches.
    pub branch_switches: Vec<String>,
}

/// Read the version number from the start of a save text, so old saves can
/// be told apart from damaged ones before the full decode.
fn declared_version(text: &str) -> Option<u32> {
    let start = text.find("version")?;
    let after_name = &text[start + "version".len()..];
    let after_colon = after_name.trim_start().strip_prefix(':')?.trim_start();
    let digits: String = after_colon
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

fn reverser_key(reverser: Reverser) -> &'static str {
    match reverser {
        Reverser::Forward => "Forward",
        Reverser::Neutral => "Neutral",
        Reverser::Reverse => "Reverse",
    }
}

fn reverser_from_key(key: &str) -> Option<Reverser> {
    match key {
        "Forward" => Some(Reverser::Forward),
        "Neutral" => Some(Reverser::Neutral),
        "Reverse" => Some(Reverser::Reverse),
        _ => None,
    }
}

/// True when the saved camera mode is one this version knows.
fn camera_key_ok(key: &str) -> bool {
    CameraMode::from_key(key).is_some()
}

impl SaveData {
    /// Take a snapshot of the running session.
    pub fn capture(
        settings: &Settings,
        track: &TrackPath,
        state: &TrainState,
        rig: &CameraRig,
        elapsed_s: f64,
    ) -> Self {
        Self {
            version: SAVE_VERSION,
            route_name: track.name.clone(),
            route_index: settings.selected_route,
            train_name: state.train.name.clone(),
            train_index: settings.selected_train,
            s_front: state.s_front,
            speed_mps: state.speed_mps,
            throttle: state.throttle,
            brake: state.brake,
            reverser: reverser_key(state.reverser).to_string(),
            camera_mode: rig.mode.key().to_string(),
            chase_yaw: rig.chase_yaw,
            chase_pitch: rig.chase_pitch,
            chase_distance: rig.chase_distance,
            cab_yaw: rig.cab_yaw,
            cab_pitch: rig.cab_pitch,
            free_pos: rig.free_pos.map(|p| [p.x, p.y, p.z]),
            free_yaw: rig.free_yaw,
            free_pitch: rig.free_pitch,
            drive_mode: settings.drive_mode.key().to_string(),
            in_game_time_s: elapsed_s.max(0.0),
            car_s_m: state.runtime.cars.iter().map(|c| c.s_m).collect(),
            car_speed_mps: state.runtime.cars.iter().map(|c| c.speed_mps).collect(),
            coupler_slack_m: state.runtime.couplers.iter().map(|c| c.slack_m).collect(),
            brake_pipe_psi: state.runtime.air.pipe_psi.clone(),
            brake_cylinder_psi: state.runtime.air.cylinder_psi.clone(),
            tilt_rad: state.runtime.cars.iter().map(|c| c.tilt_state).collect(),
            brake_command: state.runtime.brake_command,
            time_of_day: settings.time_of_day.rem_euclid(24.0),
            weather: settings.weather,
            branch_switches: settings.branch_switches.clone(),
        }
    }

    /// Put a loaded save into the train and camera state. Returns an error
    /// and changes nothing if a value is out of range.
    pub fn apply(&self, state: &mut TrainState, rig: &mut CameraRig) -> Result<(), String> {
        self.validate()?;
        state.s_front = self.s_front;
        state.speed_mps = self.speed_mps;
        state.throttle = self.throttle;
        state.brake = self.brake;
        state.reverser = reverser_from_key(&self.reverser).ok_or("bad reverser")?;
        rig.mode = CameraMode::from_key(&self.camera_mode).ok_or("bad camera mode")?;
        rig.chase_yaw = self.chase_yaw;
        rig.chase_pitch = self.chase_pitch;
        rig.chase_distance = self.chase_distance;
        rig.cab_yaw = self.cab_yaw;
        rig.cab_pitch = self.cab_pitch;
        rig.free_pos = self.free_pos.map(|p| Vec3::new(p[0], p[1], p[2]));
        rig.free_yaw = self.free_yaw;
        rig.free_pitch = self.free_pitch;
        // Restore the per-car running gear state when it matches this train.
        let same_cars = self.car_s_m.len() == state.runtime.cars.len()
            && self.car_speed_mps.len() == state.runtime.cars.len();
        if same_cars {
            for (i, car) in state.runtime.cars.iter_mut().enumerate() {
                car.s_m = self.car_s_m[i];
                car.speed_mps = self.car_speed_mps[i];
                if let Some(t) = self.tilt_rad.get(i) {
                    car.tilt_state = *t;
                }
            }
        }
        if self.coupler_slack_m.len() == state.runtime.couplers.len() {
            for (i, c) in state.runtime.couplers.iter_mut().enumerate() {
                c.slack_m = self.coupler_slack_m[i];
                c.force_n = 0.0;
            }
        }
        if self.brake_pipe_psi.len() == state.runtime.air.pipe_psi.len() {
            state.runtime.air.pipe_psi = self.brake_pipe_psi.clone();
            state.runtime.air.pipe_at_command = self.brake_pipe_psi.clone();
        }
        if self.brake_cylinder_psi.len() == state.runtime.air.cylinder_psi.len() {
            state.runtime.air.cylinder_psi = self.brake_cylinder_psi.clone();
        }
        state.runtime.brake_command = self.brake_command;
        state.runtime.weather = match self.weather {
            Weather::Rain => crate::physics::Weather::Rain,
            Weather::Snow => crate::physics::Weather::Snow,
            Weather::Fog => crate::physics::Weather::Fog,
            Weather::Clear => crate::physics::Weather::Clear,
        };
        state.runtime.air.brake = self.brake_command;
        Ok(())
    }

    /// Put saved weather, clock time and switch settings back into the
    /// running settings, so the resumed world matches the saved one.
    pub fn apply_settings(&self, settings: &mut Settings) {
        settings.time_of_day = self.time_of_day.rem_euclid(24.0);
        settings.weather = self.weather;
        settings.branch_switches = self.branch_switches.clone();
        settings.drive_mode = crate::drive::DriveMode::from_key(&self.drive_mode);
    }

    /// Check every field. Returns a short reason on the first problem.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != SAVE_VERSION {
            return Err(format!(
                "Save format version {} is not supported (need {}).",
                self.version, SAVE_VERSION
            ));
        }
        if self.route_name.trim().is_empty() || self.train_name.trim().is_empty() {
            return Err("Saved session has no route or train name.".to_string());
        }
        if !self.s_front.is_finite() || self.s_front < 0.0 {
            return Err("Saved position is not valid.".to_string());
        }
        if !self.speed_mps.is_finite() || self.speed_mps.abs() > 150.0 {
            return Err("Saved speed is not valid.".to_string());
        }
        if !(0..=8).contains(&self.throttle) {
            return Err("Saved throttle is not valid.".to_string());
        }
        if !(0..=5).contains(&self.brake) {
            return Err("Saved brake is not valid.".to_string());
        }
        if reverser_from_key(&self.reverser).is_none() {
            return Err("Saved reverser is not valid.".to_string());
        }
        if !camera_key_ok(&self.camera_mode) {
            return Err("Saved camera is not valid.".to_string());
        }
        let angles = [
            self.chase_yaw,
            self.chase_pitch,
            self.cab_yaw,
            self.cab_pitch,
            self.free_yaw,
            self.free_pitch,
        ];
        if angles.iter().any(|a| !a.is_finite()) {
            return Err("Saved camera angles are not valid.".to_string());
        }
        if !self.chase_distance.is_finite() || !(1.0..=300.0).contains(&self.chase_distance) {
            return Err("Saved camera distance is not valid.".to_string());
        }
        if let Some(pos) = self.free_pos {
            if pos.iter().any(|v| !v.is_finite()) {
                return Err("Saved free camera position is not valid.".to_string());
            }
        }
        if !self.in_game_time_s.is_finite() || self.in_game_time_s < 0.0 {
            return Err("Saved time is not valid.".to_string());
        }
        if self
            .car_s_m
            .iter()
            .chain(self.car_speed_mps.iter())
            .any(|v| !v.is_finite())
            || self.car_speed_mps.iter().any(|v| v.abs() > 150.0)
            || self.car_s_m.len() > 128
            || self.car_speed_mps.len() > 128
        {
            return Err("Saved car positions or speeds are not valid.".to_string());
        }
        if self
            .coupler_slack_m
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1.0)
        {
            return Err("Saved coupler state is not valid.".to_string());
        }
        if self
            .brake_pipe_psi
            .iter()
            .chain(self.brake_cylinder_psi.iter())
            .any(|v| !v.is_finite() || *v < 0.0 || *v > 250.0)
        {
            return Err("Saved brake pressure is not valid.".to_string());
        }
        if self
            .tilt_rad
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1.0)
        {
            return Err("Saved tilt is not valid.".to_string());
        }
        if !self.brake_command.is_finite() || !(0.0..=1.0).contains(&self.brake_command) {
            return Err("Saved brake command is not valid.".to_string());
        }
        if !self.time_of_day.is_finite() || !(0.0..24.0).contains(&self.time_of_day) {
            return Err("Saved clock time is not valid.".to_string());
        }
        if self.branch_switches.iter().any(|name| name.len() > 200) {
            return Err("Saved switch list is not valid.".to_string());
        }
        Ok(())
    }

    /// Short one-line summary for the menu.
    pub fn summary(&self) -> String {
        let minutes = (self.in_game_time_s / 60.0).floor() as u64;
        let seconds = (self.in_game_time_s % 60.0).floor() as u64;
        format!(
            "{} / {} / {:.1} km / {:02}:{:02} / {}",
            self.route_name,
            self.train_name,
            self.s_front / 1000.0,
            minutes,
            seconds,
            format_time_of_day(self.time_of_day)
        )
    }
}

/// Encode a save as text.
pub fn encode(data: &SaveData) -> Result<String, String> {
    data.validate()?;
    ron::ser::to_string_pretty(data, ron::ser::PrettyConfig::default())
        .map_err(|e| format!("Could not encode save: {e}"))
}

/// Decode a save from text, checking version and values.
pub fn decode(text: &str) -> Result<SaveData, String> {
    match declared_version(text) {
        None => {
            return Err(
                "Saved session is in an old format with no version number. Start a new session."
                    .to_string(),
            );
        }
        Some(version) if version != SAVE_VERSION => {
            return Err(format!(
                "Saved session is in an old format (version {version}, this game uses {SAVE_VERSION}). Start a new session."
            ));
        }
        Some(_) => {}
    }
    let data: SaveData = ron::from_str(text)
        .map_err(|_| "Saved session file is damaged or incomplete.".to_string())?;
    data.validate()?;
    Ok(data)
}

/// Where the save file lives.
pub fn save_path() -> PathBuf {
    Settings::config_dir().join("save.ron")
}

/// Write the save file. The old file is only replaced after the new one is
/// fully written.
pub fn write_save(data: &SaveData) -> Result<(), String> {
    let text = encode(data)?;
    let path = save_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create save folder {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("ron.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Could not write save: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Could not replace save: {e}"))?;
    Ok(())
}

/// Read and check the save file.
pub fn read_save() -> Result<SaveData, String> {
    let path = save_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("No saved session yet.".to_string());
        }
        Err(error) => return Err(format!("Could not read save file: {error}")),
    };
    decode(&text)
}

/// Elapsed driving time of the current session, in seconds. Paused time does
/// not count, because the clock system only runs while playing.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct SessionClock {
    pub elapsed_s: f64,
}

/// A save waiting to be loaded on the next start of the Playing state.
#[derive(Resource, Default, Debug)]
pub struct PendingLoad(pub Option<SaveData>);

/// State of the save slot, shown in the main menu near the Resume button.
#[derive(Resource, Default, Debug, Clone)]
pub struct SaveSlotState {
    pub summary: Option<String>,
    pub error: Option<String>,
}

impl SaveSlotState {
    /// Re-read the save file and update the summary or the error message.
    pub fn refresh(&mut self) {
        match read_save() {
            Ok(data) => {
                self.summary = Some(data.summary());
                self.error = None;
            }
            Err(error) => {
                self.summary = None;
                self.error = Some(error);
            }
        }
    }
}

/// Last message about saving, shown in the pause menu.
#[derive(Resource, Default, Debug, Clone)]
pub struct SaveNotice(pub String);

/// Add playing time while the game runs, and move the in-game clock at the
/// same rate (one real second = one in-game second). The clock system only
/// runs while driving, so paused time does not count.
pub fn advance_clock(
    time: Res<Time>,
    mut clock: ResMut<SessionClock>,
    mut settings: ResMut<Settings>,
) {
    let dt = time.delta_secs_f64();
    if dt.is_finite() && dt > 0.0 {
        let step = dt.min(0.5);
        clock.elapsed_s += step;
        settings.time_of_day = (settings.time_of_day + (step / 3600.0) as f32).rem_euclid(24.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{drive::DriveMode, trains::TrainCatalog};

    fn sample_save() -> SaveData {
        let track = TrackPath::load_default().unwrap();
        let state = TrainState::new(track.length, TrainCatalog::builtin().trains[1].spec.clone());
        let rig = CameraRig {
            mode: CameraMode::Free,
            free_pos: Some(Vec3::new(1.0, 2.0, 3.0)),
            ..CameraRig::default()
        };
        let mut settings = Settings::default();
        settings.drive_mode = DriveMode::Explore;
        SaveData::capture(&settings, &track, &state, &rig, 83.5)
    }

    #[test]
    fn save_round_trips_and_applies() {
        let mut save = sample_save();
        save.s_front = 1234.5;
        save.speed_mps = 12.0;
        save.throttle = 5;
        save.brake = 2;
        save.reverser = "Reverse".to_string();
        let text = encode(&save).unwrap();
        let back = decode(&text).unwrap();
        assert_eq!(back, save);

        let track = TrackPath::load_default().unwrap();
        let mut state =
            TrainState::new(track.length, TrainCatalog::builtin().trains[1].spec.clone());
        let mut rig = CameraRig::default();
        back.apply(&mut state, &mut rig).unwrap();
        assert!((state.s_front - 1234.5).abs() < 1e-3);
        assert_eq!(state.throttle, 5);
        assert_eq!(state.brake, 2);
        assert_eq!(state.reverser, Reverser::Reverse);
        assert_eq!(rig.mode, CameraMode::Free);
        assert_eq!(rig.free_pos, Some(Vec3::new(1.0, 2.0, 3.0)));
    }

    #[test]
    fn broken_old_and_missing_version_saves_fail_safely() {
        assert!(decode("this is not a save").is_err());
        assert!(decode("(version: 1, route_name: \"x\"").is_err());
        // Old format without a version number.
        let no_version = "(route_name: \"x\", train_name: \"y\")";
        assert!(decode(no_version).unwrap_err().contains("old format"));
        // Version from the future or the past.
        let old_version = "(version: 0, route_name: \"x\", train_name: \"y\")";
        assert!(decode(old_version).unwrap_err().contains("old format"));
        let mut save = sample_save();
        save.version = 99;
        let text = ron::ser::to_string(&save).unwrap();
        assert!(decode(&text).unwrap_err().contains("old format"));
    }

    #[test]
    fn bad_values_are_rejected() {
        let mut save = sample_save();
        save.throttle = 42;
        assert!(decode(&ron::ser::to_string(&save).unwrap()).is_err());
        save = sample_save();
        save.s_front = f32::NAN;
        assert!(encode(&save).is_err());
        save = sample_save();
        save.camera_mode = "Spaceship".to_string();
        assert!(encode(&save).is_err());
        save = sample_save();
        save.speed_mps = 999.0;
        assert!(encode(&save).is_err());
        save = sample_save();
        save.brake = -1;
        assert!(encode(&save).is_err());
    }

    #[test]
    fn summary_is_readable() {
        let save = sample_save();
        let summary = save.summary();
        assert!(summary.contains("Cedar Valley Line"));
        assert!(summary.contains("01:23"));
    }

    #[test]
    fn save_captures_weather_clock_and_switches() {
        let track = TrackPath::load_default().unwrap();
        let state = TrainState::new(track.length, TrainCatalog::builtin().trains[1].spec.clone());
        let rig = CameraRig::default();
        let mut settings = Settings::default();
        settings.weather = Weather::Rain;
        settings.time_of_day = 13.5;
        settings.branch_switches = vec!["Loop".to_string()];
        let save = SaveData::capture(&settings, &track, &state, &rig, 42.0);
        let back = decode(&encode(&save).unwrap()).unwrap();
        assert_eq!(back.weather, Weather::Rain);
        assert!((back.time_of_day - 13.5).abs() < 1e-4);
        assert_eq!(back.branch_switches, vec!["Loop".to_string()]);
        let mut fresh = Settings::default();
        back.apply_settings(&mut fresh);
        assert_eq!(fresh.weather, Weather::Rain);
        assert!((fresh.time_of_day - 13.5).abs() < 1e-4);
        assert_eq!(fresh.branch_switches, vec!["Loop".to_string()]);
        // A bad clock value is refused.
        let mut bad = sample_save();
        bad.time_of_day = 25.0;
        assert!(encode(&bad).is_err());
    }
}
