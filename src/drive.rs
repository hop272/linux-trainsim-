//! Drive modes: Explore Route (free driving) and a Timetable placeholder.
//!
//! Explore Route lets the player pick any start point and direction on any
//! route. Timetable mode is a stub for now: it stores a list of entries but
//! never forces a schedule, so the player can always drive freely.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    route::TrackPath,
    settings::Settings,
    train::{MAX_BRAKE, Reverser, TrainState},
};

/// Tracks how long the train has been over the limit and whether the light
/// automatic brake (speed limit assist) is active.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct OverspeedState {
    pub over_s: f32,
    pub auto_brake: bool,
}

/// Minimum overspeed before the assist starts, in km/h.
pub const ASSIST_OVER_KMH: f32 = 5.0;
/// Grace time over the limit before the assist applies its light brake, in s.
pub const ASSIST_GRACE_S: f32 = 3.0;
/// Highest brake notch the assist may apply (out of 5). It is released again
/// as soon as the speed is back within 1 km/h of the limit.
pub const ASSIST_MAX_BRAKE: i32 = 2;

/// Speed limit assist. Overspeed always produces a warning on the HUD. When
/// `settings.enforce_speed_limit` is on, more than 5 km/h over the limit for
/// 3 seconds applies a light brake (at most notch 2), and the brake is
/// released once the speed is back down. It never stops the train. With the
/// switch off, the game only warns.
pub fn speed_limit_assist(
    settings: Res<Settings>,
    track: Res<TrackPath>,
    time: Res<Time>,
    mut state: ResMut<TrainState>,
    mut over: ResMut<OverspeedState>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.1);
    let forward = state.reverser != Reverser::Reverse;
    let limit = track.speed_limit_for(state.s_front, state.consist_length, forward);
    let excess = state.speed_kmh() - limit;
    if over.auto_brake && excess <= 1.0 {
        if state.brake > 0 {
            state.brake -= 1;
        }
        over.auto_brake = false;
        over.over_s = 0.0;
    }
    if !settings.enforce_speed_limit || excess <= ASSIST_OVER_KMH {
        over.over_s = 0.0;
        return;
    }
    over.over_s += dt;
    if over.over_s > ASSIST_GRACE_S && state.speed_mps.abs() > 0.5 && state.brake < ASSIST_MAX_BRAKE
    {
        state.brake += 1;
        over.auto_brake = true;
    }
}

/// How the session is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum DriveMode {
    /// Free drive: no timetable, any start point and direction.
    #[default]
    Explore,
    /// Timetable mode stub. Nothing forces a schedule yet.
    Timetable,
}

impl DriveMode {
    pub fn label(self) -> &'static str {
        match self {
            DriveMode::Explore => "Explore Route",
            DriveMode::Timetable => "Timetable (stub)",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            DriveMode::Explore => "Explore",
            DriveMode::Timetable => "Timetable",
        }
    }

    pub fn from_key(key: &str) -> Self {
        if key.eq_ignore_ascii_case("Timetable") {
            DriveMode::Timetable
        } else {
            DriveMode::Explore
        }
    }

    pub fn next(self, step: i32) -> Self {
        if step.rem_euclid(2) == 1 {
            match self {
                DriveMode::Explore => DriveMode::Timetable,
                DriveMode::Timetable => DriveMode::Explore,
            }
        } else {
            self
        }
    }
}

/// One planned stop. Timetable mode is a stub, so these are stored but do
/// not control the train.
#[derive(Debug, Clone, PartialEq)]
pub struct TimetableEntry {
    pub name: String,
    /// Distance along the route where the stop is, in metres.
    pub at_m: f32,
    /// Seconds after the session starts when the stop is planned.
    pub after_s: f64,
}

/// Timetable entries for the session. Empty by default.
#[derive(Resource, Default, Debug, Clone)]
pub struct Timetable {
    pub entries: Vec<TimetableEntry>,
}

/// Number of steps used to pick a start point on a route.
pub const START_STEPS: i32 = 8;

/// Distance along the route for the front of the locomotive at the chosen
/// start fraction (0.0 to 1.0) and direction. Zero is always the point where
/// the whole train is on the route and can run the full length.
pub fn explore_start_s(track: &TrackPath, state: &TrainState, fraction: f32, reverse: bool) -> f32 {
    let low = state.lower_bound().min(track.length);
    let span = (track.length - low).max(0.0);
    let fraction = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if reverse {
        track.length - fraction * span
    } else {
        low + fraction * span
    }
}

/// Put a new train at the chosen Explore Route start point and direction.
/// The train starts parked with the brake fully applied, so it holds on a
/// gradient; release it with A / Left, then open the throttle.
pub fn apply_explore_start(
    state: &mut TrainState,
    track: &TrackPath,
    fraction: f32,
    reverse: bool,
) {
    state.s_front = explore_start_s(track, state, fraction, reverse);
    state.speed_mps = 0.0;
    state.throttle = 0;
    state.brake = MAX_BRAKE;
    state.reverser = if reverse {
        Reverser::Reverse
    } else {
        Reverser::Forward
    };
}

/// Short text for the chosen start fraction.
pub fn start_label(fraction: f32) -> String {
    let f = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if f <= 0.001 {
        "Start of line".to_string()
    } else if f >= 0.999 {
        "End of line".to_string()
    } else {
        format!("{:.0}% along", f * 100.0)
    }
}

/// Change the start fraction by whole steps and clamp it to 0..1.
pub fn cycle_start(settings: &mut Settings, step: i32) {
    let steps = (settings.explore_start * START_STEPS as f32).round() as i32;
    let next = (steps + step).clamp(0, START_STEPS);
    settings.explore_start = next as f32 / START_STEPS as f32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trains::TrainCatalog;

    #[test]
    fn drive_mode_cycles_both_ways() {
        assert_eq!(DriveMode::Explore.next(1), DriveMode::Timetable);
        assert_eq!(DriveMode::Timetable.next(1), DriveMode::Explore);
        assert_eq!(DriveMode::Explore.next(-1), DriveMode::Timetable);
        assert_eq!(DriveMode::from_key("Timetable"), DriveMode::Timetable);
        assert_eq!(DriveMode::from_key("Explore"), DriveMode::Explore);
    }

    #[test]
    fn explore_start_stays_on_the_route_for_both_directions() {
        let track = TrackPath::load_default().unwrap();
        let train = TrainCatalog::builtin().trains[0].spec.clone();
        let mut state = TrainState::new(track.length, train);
        let low = state.lower_bound();
        // Forward: start at the low end, end at the buffer stop.
        assert!((explore_start_s(&track, &state, 0.0, false) - low).abs() < 0.01);
        assert!((explore_start_s(&track, &state, 1.0, false) - track.length).abs() < 0.01);
        // Reverse: zero starts at the far end so the full line can be driven back.
        assert!((explore_start_s(&track, &state, 0.0, true) - track.length).abs() < 0.01);
        assert!((explore_start_s(&track, &state, 1.0, true) - low).abs() < 0.01);
        apply_explore_start(&mut state, &track, 0.5, true);
        assert_eq!(state.reverser, Reverser::Reverse);
        assert_eq!(state.brake, MAX_BRAKE);
        assert!(state.s_front > low && state.s_front < track.length);
        apply_explore_start(&mut state, &track, 0.25, false);
        assert_eq!(state.reverser, Reverser::Forward);
        assert!((state.speed_mps).abs() < 1e-6);
    }

    #[test]
    fn start_steps_clamp_at_both_ends() {
        let mut settings = Settings::default();
        cycle_start(&mut settings, -1);
        assert_eq!(settings.explore_start, 0.0);
        for _ in 0..20 {
            cycle_start(&mut settings, 1);
        }
        assert_eq!(settings.explore_start, 1.0);
        assert_eq!(start_label(0.0), "Start of line");
        assert_eq!(start_label(1.0), "End of line");
        assert_eq!(start_label(0.5), "50% along");
    }
}
