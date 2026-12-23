//! Single authority for the Open World time of day and weather choice.
//!
//! The menu and settings file hold the choice (`OwTimeMode` / `OwWeatherMode`).
//! This module turns that choice, the real clock, the place and the developer
//! hooks (`OW_TIME`, `OW_WEATHER`) into the values the rest of Open World
//! reads: `OwSkyState` for the sky, sun and moon, and `OwWeather` for the
//! weather look, particles, wet ground and water. Everything else (sun light,
//! ambient light, fog, clouds, rain and snow, headlights, signal lamps) reads
//! those resources, so there is no second path.
//!
//! Precedence: a developer hook wins over the menu setting; the menu setting
//! wins over live real time and live weather.

use bevy::prelude::*;

use super::SessionKind;
use super::sky::OwSkyState;
use super::weather::{self, OwWeather, WeatherState};
use crate::settings::{OwTimeMode, OwWeatherMode, Settings, format_time_of_day};

/// Time and place the Open World renders for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedTime {
    /// Day of year (1 = 1 January).
    pub doy: f32,
    /// Hours since 00:00 UTC, used by the solar and lunar position.
    pub hour_utc: f32,
    /// Local hour of day when the choice or a hook fixes it; `None` for live
    /// real time.
    pub local_hour: Option<f32>,
}

impl ResolvedTime {
    /// Local hour of day for display: the fixed local hour or the UTC hour.
    pub fn local_time(&self) -> f32 {
        self.local_hour.unwrap_or(self.hour_utc).rem_euclid(24.0)
    }
}

impl Default for ResolvedTime {
    fn default() -> Self {
        Self {
            doy: 172.0,
            hour_utc: 13.0,
            local_hour: None,
        }
    }
}

/// Running clock state and the last resolved time. Owned by the conditions
/// systems; kept as a resource so the running clock survives between frames.
#[derive(Resource, Debug, Clone)]
pub struct OwConditions {
    /// Seconds the running clock has advanced since its mode was chosen.
    pub elapsed_s: f32,
    /// Time mode of the last update, so a change restarts a running clock.
    pub last_time_mode: OwTimeMode,
    /// Last resolved time.
    pub time: ResolvedTime,
    /// True when the `OW_TIME` hook fixed the time.
    pub time_from_env: bool,
    /// Text for the UI and logs: what decides the current time.
    pub time_label: String,
}

impl Default for OwConditions {
    fn default() -> Self {
        Self {
            elapsed_s: 0.0,
            last_time_mode: OwTimeMode::Live,
            time: ResolvedTime::default(),
            time_from_env: false,
            time_label: "Live real time".to_string(),
        }
    }
}

/// Timezone offset in hours from the live report, or a longitude estimate
/// until the report arrives.
pub fn tz_offset_hours(lon_deg: f32, tz_offset_s: i32) -> f32 {
    if tz_offset_s != 0 {
        tz_offset_s as f32 / 3600.0
    } else {
        (lon_deg / 15.0).round()
    }
}

/// Pure time resolution: the settings choice, real clock and place in, the
/// sky time out. `elapsed_s` is how long a running clock has run.
#[allow(clippy::too_many_arguments)]
pub fn resolve_time(
    mode: OwTimeMode,
    fixed_hour: f32,
    start_hour: f32,
    speed: f32,
    elapsed_s: f32,
    now_unix: u64,
    lon_deg: f32,
    tz_offset_s: i32,
) -> ResolvedTime {
    match mode {
        OwTimeMode::Live => {
            let (doy, hour_utc) = weather::utc_doy_hour(now_unix);
            ResolvedTime {
                doy,
                hour_utc,
                local_hour: None,
            }
        }
        OwTimeMode::Fixed => {
            let (doy, _) = weather::utc_doy_hour(now_unix);
            let local = fixed_hour.rem_euclid(24.0);
            let offset = tz_offset_hours(lon_deg, tz_offset_s);
            ResolvedTime {
                doy,
                hour_utc: (local - offset).rem_euclid(24.0),
                local_hour: Some(local),
            }
        }
        OwTimeMode::Running => {
            let (doy, _) = weather::utc_doy_hour(now_unix);
            let local = (start_hour + elapsed_s * speed.max(0.0) / 3600.0).rem_euclid(24.0);
            let offset = tz_offset_hours(lon_deg, tz_offset_s);
            ResolvedTime {
                doy,
                hour_utc: (local - offset).rem_euclid(24.0),
                local_hour: Some(local),
            }
        }
    }
}

/// Resolve with the `OW_TIME` hook taking precedence over the menu choice.
/// The hook value is `(doy, local_hour)`, as `parse_ow_time_env` returns.
pub fn resolve_time_with_hook(
    hook: Option<(f32, f32)>,
    settings: &Settings,
    elapsed_s: f32,
    now_unix: u64,
    lon_deg: f32,
    tz_offset_s: i32,
) -> (ResolvedTime, bool) {
    if let Some((doy, local_hour)) = hook {
        let offset = (lon_deg / 15.0).round();
        return (
            ResolvedTime {
                doy,
                hour_utc: (local_hour - offset).rem_euclid(24.0),
                local_hour: Some(local_hour),
            },
            true,
        );
    }
    let time = resolve_time(
        settings.ow_time_mode,
        settings.ow_fixed_hour,
        settings.ow_start_hour,
        settings.ow_time_speed,
        elapsed_s,
        now_unix,
        lon_deg,
        tz_offset_s,
    );
    (time, false)
}

/// Resolve the time choice including the live `OW_TIME` environment hook.
pub fn resolve_time_with_env(
    settings: &Settings,
    elapsed_s: f32,
    now_unix: u64,
    lon_deg: f32,
    tz_offset_s: i32,
) -> (ResolvedTime, bool) {
    resolve_time_with_hook(
        weather::parse_ow_time_env(),
        settings,
        elapsed_s,
        now_unix,
        lon_deg,
        tz_offset_s,
    )
}

/// Text label for the current time choice.
pub fn time_label(settings: &Settings, env: bool, time: ResolvedTime) -> String {
    if env {
        format!("OW_TIME hook {}", format_time_of_day(time.local_time()))
    } else {
        match settings.ow_time_mode {
            OwTimeMode::Live => "Live real time".to_string(),
            OwTimeMode::Fixed => format!("Fixed {}", format_time_of_day(settings.ow_fixed_hour)),
            OwTimeMode::Running => format!(
                "Running from {} at {}x",
                format_time_of_day(settings.ow_start_hour),
                settings.ow_time_speed.round() as i64
            ),
        }
    }
}

/// Fixed weather state for a menu preset with the chosen wind and
/// visibility. `None` when the preset name is not known.
pub fn preset_state(name: &str, wind_ms: f32, visibility_m: f32) -> Option<WeatherState> {
    let mut state = WeatherState::preset(name)?;
    state.wind_ms = wind_ms.max(0.0);
    state.visibility_m = visibility_m.clamp(40.0, 40_000.0);
    Some(state.derive())
}

/// Resolve the weather choice: the `OW_WEATHER` hook wins, else the menu
/// preset, else `None` for live real weather.
pub fn resolve_weather(
    settings: &Settings,
    env: Option<(WeatherState, String)>,
) -> Option<(WeatherState, String)> {
    if let Some(env) = env {
        return Some(env);
    }
    match settings.ow_weather_mode {
        OwWeatherMode::Live => None,
        OwWeatherMode::Preset => {
            let name = settings.ow_weather_preset.trim().to_ascii_lowercase();
            preset_state(&name, settings.ow_wind_ms, settings.ow_visibility_m)
                .map(|state| (state, name))
        }
    }
}

/// Step the conditions by `dt` seconds and write the resolved time and
/// weather into the resources every Open World system reads. With `dt = 0`
/// this is the initial state for the world build.
///
/// `now_unix` and `lon_deg` come from the caller so tests can pin the clock
/// and place. Returns the resolved time.
#[allow(clippy::too_many_arguments)]
pub fn apply_choice(
    settings: &Settings,
    weather: &mut OwWeather,
    mut sky: Option<&mut OwSkyState>,
    cond: &mut OwConditions,
    dt: f32,
    now_unix: u64,
    lon_deg: f32,
) -> ResolvedTime {
    // Running clock: reset when the mode changes, advance while it runs.
    if settings.ow_time_mode != cond.last_time_mode {
        cond.elapsed_s = 0.0;
        cond.last_time_mode = settings.ow_time_mode;
    }
    if settings.ow_time_mode == OwTimeMode::Running && dt > 0.0 {
        cond.elapsed_s += dt.clamp(0.0, 0.5);
    }
    let lon = sky.as_ref().map(|s| s.lon).unwrap_or(lon_deg);
    let (time, from_env) =
        resolve_time_with_env(settings, cond.elapsed_s, now_unix, lon, weather.tz_offset_s);
    cond.time = time;
    cond.time_from_env = from_env;
    cond.time_label = time_label(settings, from_env, time);
    if let Some(sky) = sky.as_mut() {
        sky.doy = time.doy;
        sky.hour_utc = time.hour_utc;
        sky.local_hour = time.local_hour;
    }

    // Weather: the OW_WEATHER hook stays in charge when present.
    if !weather.injected {
        let chosen = resolve_weather(settings, None);
        match chosen {
            Some((state, name)) => {
                let label = weather::preset_label(&name);
                if weather.manual != Some(state) || weather.manual_name.as_deref() != Some(&name) {
                    weather.manual = Some(state);
                    weather.manual_name = Some(name.clone());
                    weather.set_target(state);
                    weather.status = format!("Fixed weather: {label}");
                    info!("Open World weather: {}", weather.status);
                    crate::content::info("Weather", weather.status.clone());
                }
            }
            None => {
                if weather.manual.is_some() || weather.manual_name.is_some() {
                    weather.manual = None;
                    weather.manual_name = None;
                    let target = weather.live.unwrap_or_default();
                    weather.set_target(target);
                    weather.status = if weather.live.is_some() {
                        "Live weather".to_string()
                    } else {
                        "Live weather: waiting for first report".to_string()
                    };
                    info!("Open World weather: {}", weather.status);
                    crate::content::info("Weather", weather.status.clone());
                }
            }
        }
    }
    time
}

/// Longitude of the start of the loaded corridor: the prepared route before
/// the build takes it, else the built alignment, else the fallback place.
pub fn corridor_lon(data: Option<&super::world::OwData>) -> f32 {
    data.and_then(|d| {
        d.prepared
            .as_ref()
            .map(|p| p.alignment.origin.lon as f32)
            .or_else(|| d.alignment.as_ref().map(|a| a.origin.lon as f32))
    })
    .unwrap_or(super::sky::STIRLING_LON)
}

/// Each frame while playing Open World: keep the sky time and weather target
/// in step with the settings choice, and handle the driving keys F7/F8
/// (time back/forward by half an hour) and Y (next weather choice).
#[allow(clippy::too_many_arguments)]
pub fn ow_conditions_update(
    kind: Res<SessionKind>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<Settings>,
    mut weather: ResMut<OwWeather>,
    mut sky: Option<ResMut<OwSkyState>>,
    mut cond: ResMut<OwConditions>,
    data: Option<Res<super::world::OwData>>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    let lon = sky
        .as_ref()
        .map(|s| s.lon)
        .unwrap_or_else(|| corridor_lon(data.as_deref()));
    let mut changed = false;
    // F7 / F8: step the fixed hour by half an hour from the time on screen.
    if keys.just_pressed(KeyCode::F7) || keys.just_pressed(KeyCode::F8) {
        let step = if keys.just_pressed(KeyCode::F8) {
            0.5
        } else {
            -0.5
        };
        let base = cond.time.local_time();
        settings.ow_time_mode = OwTimeMode::Fixed;
        settings.ow_fixed_hour = (base + step).rem_euclid(24.0);
        changed = true;
    }
    // Y: next weather choice (Live, clear, partly cloudy, overcast, rain,
    // heavy rain, snow, fog, thunder).
    if keys.just_pressed(KeyCode::KeyY) {
        settings.cycle_ow_weather(1);
        changed = true;
    }
    if changed {
        settings.sanitize();
        settings.save();
    }
    let dt = time.delta_secs().min(0.5);
    let now = weather::unix_now();
    apply_choice(
        &settings,
        &mut weather,
        sky.as_deref_mut(),
        &mut cond,
        dt,
        now,
        lon,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::sky::{sky_look, solar_position};
    use crate::openworld::weather::{WeatherKind, weather_look};
    use crate::settings::{OwTimeMode, OwWeatherMode};

    const LON: f32 = -3.94;
    const LAT: f32 = 56.12;
    // 21 June 2026 12:00 UTC.
    const NOON_JUNE: u64 = 1_782_043_200;

    fn dummy_sky() -> OwSkyState {
        OwSkyState {
            doy: 0.0,
            hour_utc: 0.0,
            lat: LAT,
            lon: LON,
            local_hour: None,
            cloud_cover: 0.0,
            cloud_speed: 0.0,
            material: Handle::default(),
        }
    }

    #[test]
    fn fixed_hour_sets_local_time_and_utc_with_timezone() {
        let t = resolve_time(
            OwTimeMode::Fixed,
            14.5,
            8.0,
            60.0,
            999.0,
            NOON_JUNE,
            LON,
            3600,
        );
        assert!((t.local_hour.unwrap() - 14.5).abs() < 1e-4);
        assert!((t.hour_utc - 13.5).abs() < 1e-4, "utc {}", t.hour_utc);
        assert_eq!(t.doy, 172.0);
        // Without a report the longitude gives the rough offset (0 for the UK).
        let winter = resolve_time(OwTimeMode::Fixed, 2.0, 8.0, 60.0, 0.0, NOON_JUNE, LON, 0);
        assert!((winter.local_hour.unwrap() - 2.0).abs() < 1e-4);
        assert!((winter.hour_utc - 2.0).abs() < 1e-4);
    }

    #[test]
    fn running_clock_advances_from_start_at_speed() {
        // At 60x, 30 seconds is 30 minutes of game time.
        let start = resolve_time(OwTimeMode::Running, 14.0, 8.0, 60.0, 0.0, NOON_JUNE, LON, 0);
        assert!((start.local_hour.unwrap() - 8.0).abs() < 1e-4);
        let half_min = resolve_time(
            OwTimeMode::Running,
            14.0,
            8.0,
            60.0,
            15.0,
            NOON_JUNE,
            LON,
            0,
        );
        assert!((half_min.local_hour.unwrap() - 8.25).abs() < 1e-4);
        // At 1x, one hour of real time is one hour of game time.
        let real = resolve_time(
            OwTimeMode::Running,
            14.0,
            23.5,
            1.0,
            3600.0,
            NOON_JUNE,
            LON,
            0,
        );
        assert!(
            (real.local_hour.unwrap() - 0.5).abs() < 1e-4,
            "wraps midnight"
        );
        // The UTC hour follows the local hour.
        let utc = resolve_time(
            OwTimeMode::Running,
            14.0,
            8.0,
            3600.0,
            2.0,
            NOON_JUNE,
            LON,
            3600,
        );
        assert!((utc.local_hour.unwrap() - 10.0).abs() < 1e-4);
        assert!((utc.hour_utc - 9.0).abs() < 1e-4);
    }

    #[test]
    fn live_mode_follows_real_utc_clock() {
        let t = resolve_time(
            OwTimeMode::Live,
            14.5,
            8.0,
            60.0,
            500.0,
            NOON_JUNE,
            LON,
            3600,
        );
        assert_eq!(t.doy, 172.0);
        assert!((t.hour_utc - 12.0).abs() < 1e-4);
        assert!(t.local_hour.is_none());
    }

    #[test]
    fn ow_time_hook_wins_over_the_setting() {
        let mut settings = Settings::default();
        settings.ow_time_mode = OwTimeMode::Fixed;
        settings.ow_fixed_hour = 14.0;
        let (hook_time, env) =
            resolve_time_with_hook(Some((355.0, 2.0)), &settings, 0.0, NOON_JUNE, LON, 0);
        assert!(env);
        assert_eq!(hook_time.doy, 355.0);
        assert!((hook_time.local_hour.unwrap() - 2.0).abs() < 1e-4);
        let (setting_time, env) = resolve_time_with_hook(None, &settings, 0.0, NOON_JUNE, LON, 0);
        assert!(!env);
        assert!((setting_time.local_hour.unwrap() - 14.0).abs() < 1e-4);
    }

    #[test]
    fn all_presets_resolve_and_honour_wind_and_visibility() {
        let mut settings = Settings::default();
        settings.ow_weather_mode = OwWeatherMode::Preset;
        for name in weather::WEATHER_PRESETS {
            let preset = weather::WeatherState::preset(name)
                .unwrap_or_else(|| panic!("{name} must resolve"));
            settings.ow_weather_preset = name.to_string();
            settings.ow_wind_ms = preset.wind_ms;
            settings.ow_visibility_m = preset.visibility_m;
            let (state, label) =
                resolve_weather(&settings, None).unwrap_or_else(|| panic!("{name} must resolve"));
            assert_eq!(label, name);
            assert!((state.visibility_m - preset.visibility_m).abs() < 1e-3);
            assert!((state.wind_ms - preset.wind_ms).abs() < 1e-3);
        }
        settings.ow_weather_preset = "heavy rain".to_string();
        let heavy_defaults = weather::WeatherState::preset("heavy rain").unwrap();
        settings.ow_wind_ms = heavy_defaults.wind_ms;
        settings.ow_visibility_m = heavy_defaults.visibility_m;
        let heavy = resolve_weather(&settings, None).unwrap().0;
        let rain = weather::WeatherState::preset("rain").unwrap();
        assert!(heavy.rain_intensity > rain.rain_intensity);
        assert!(heavy.visibility_m < rain.visibility_m);
        // Setting wind and visibility changes the state everything reads.
        settings.ow_wind_ms = 14.0;
        settings.ow_visibility_m = 300.0;
        let custom = resolve_weather(&settings, None).unwrap().0;
        assert!((custom.wind_ms - 14.0).abs() < 1e-4);
        assert!((custom.visibility_m - 300.0).abs() < 1e-4);
        assert!(custom.fog > heavy.fog);
        // Live gives no override; the OW_WEATHER hook wins over a preset.
        settings.ow_weather_mode = OwWeatherMode::Live;
        assert!(resolve_weather(&settings, None).is_none());
        let hook = (
            weather::WeatherState::preset("fog").unwrap(),
            "fog".to_string(),
        );
        settings.ow_weather_mode = OwWeatherMode::Preset;
        settings.ow_weather_preset = "clear".to_string();
        let (state, name) = resolve_weather(&settings, Some(hook)).unwrap();
        assert_eq!(name, "fog");
        assert_eq!(state.kind, WeatherKind::Fog);
    }

    #[test]
    fn setting_choices_changes_the_values_everything_reads() {
        let mut settings = Settings::default();
        let mut weather = OwWeather::default();
        // June in the UK: one hour of summer time.
        weather.tz_offset_s = 3600;
        let mut sky = dummy_sky();
        let mut cond = OwConditions::default();

        // Fixed 02:00 at night, clear.
        settings.ow_time_mode = OwTimeMode::Fixed;
        settings.ow_fixed_hour = 2.0;
        settings.ow_weather_mode = OwWeatherMode::Preset;
        settings.ow_weather_preset = "clear".to_string();
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert!((sky.local_hour.unwrap() - 2.0).abs() < 0.01);
        assert_eq!(weather.manual.unwrap().kind, WeatherKind::Clear);
        assert!(cond.time_label.contains("Fixed 02:00"));
        let night_pos = solar_position(sky.doy, sky.hour_utc, sky.lat, sky.lon);
        let night_look = sky_look(night_pos);
        assert!(night_look.day < 0.05, "02:00 is night: {}", night_look.day);

        // Fixed 14:00: same sky resource now holds daytime values.
        settings.ow_fixed_hour = 14.0;
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert!((sky.local_hour.unwrap() - 14.0).abs() < 0.01);
        assert!((sky.hour_utc - 13.0).abs() < 0.01);
        let day_pos = solar_position(sky.doy, sky.hour_utc, sky.lat, sky.lon);
        let day_look = sky_look(day_pos);
        assert!(day_look.day > 0.95, "14:00 is day: {}", day_look.day);
        assert!(day_look.sun_illuminance > night_look.sun_illuminance * 5.0);

        // Fixed weather snow: the weather resource and its look change.
        settings.ow_weather_preset = "snow".to_string();
        if let Some(state) = weather::WeatherState::preset("snow") {
            settings.ow_wind_ms = state.wind_ms;
            settings.ow_visibility_m = state.visibility_m;
        }
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert_eq!(weather.manual.unwrap().kind, WeatherKind::Snow);
        weather.step(100.0);
        let snow_look = weather_look(day_look, &weather.shown);
        assert!(snow_look.snow_intensity > 0.3 && snow_look.snow_cover > 0.8);

        // Back to Live time: the sky follows the real clock again.
        settings.ow_time_mode = OwTimeMode::Live;
        settings.ow_weather_mode = OwWeatherMode::Live;
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert!(sky.local_hour.is_none());
        assert!((sky.hour_utc - 12.0).abs() < 0.01);
        assert!(weather.manual.is_none());
        assert!(cond.time_label.starts_with("Live"));
    }

    #[test]
    fn running_clock_advances_through_apply_choice() {
        let mut settings = Settings::default();
        settings.ow_time_mode = OwTimeMode::Running;
        settings.ow_start_hour = 8.0;
        settings.ow_time_speed = 60.0;
        let mut weather = OwWeather::default();
        let mut sky = dummy_sky();
        let mut cond = OwConditions::default();
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert!((sky.local_hour.unwrap() - 8.0).abs() < 0.01);
        for _ in 0..60 {
            apply_choice(
                &settings,
                &mut weather,
                Some(&mut sky),
                &mut cond,
                0.5,
                NOON_JUNE,
                LON,
            );
        }
        // 30 seconds at 60x is 30 minutes.
        assert!(
            (sky.local_hour.unwrap() - 8.5).abs() < 0.02,
            "local {}",
            sky.local_hour.unwrap()
        );
        // Changing the mode restarts the clock.
        settings.ow_time_mode = OwTimeMode::Fixed;
        settings.ow_fixed_hour = 21.0;
        apply_choice(
            &settings,
            &mut weather,
            Some(&mut sky),
            &mut cond,
            0.0,
            NOON_JUNE,
            LON,
        );
        assert!((sky.local_hour.unwrap() - 21.0).abs() < 0.01);
        assert!(cond.elapsed_s == 0.0);
    }
}
