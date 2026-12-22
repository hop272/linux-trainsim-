//! Proof-shot harness for the Open World renderer.
//!
//! Set `OW_AUTO_DIR` to a folder and start the game. The harness plans the
//! Stirling to Dunblane route from live OpenStreetMap data, loads it, drives
//! the camera through a fixed set of proof views and writes one PNG per view
//! into `OW_AUTO_DIR`, then exits. It is off unless `OW_AUTO_DIR` is set.

use bevy::prelude::*;
use bevy::render::view::window::screenshot::{Screenshot, save_to_disk};

use super::fetch::{self, FetchPurpose};
use super::graph::plan_route;
use super::map::{OpenWorldUi, PreviewState};
use super::map_data::Bbox;
use super::world::OwData;
use super::{LatLon, PlacePoint, SessionKind};
use crate::camera::{CameraMode, CameraRig};
use crate::route::TrackPath;
use crate::train::TrainState;

/// Default proof corridor: Stirling to Dunblane. Any corridor can be given
/// with `OW_AUTO_FROM_LAT/LON`, `OW_AUTO_TO_LAT/LON` and optional
/// `OW_AUTO_FROM_NAME` / `OW_AUTO_TO_NAME`.
const DEFAULT_FROM: LatLon = LatLon {
    lat: 56.1195,
    lon: -3.9368,
};
const DEFAULT_TO: LatLon = LatLon {
    lat: 56.1882,
    lon: -3.9645,
};

fn env_lat_lon(prefix: &str, fallback: LatLon) -> LatLon {
    let lat = std::env::var(format!("{prefix}_LAT"))
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok());
    let lon = std::env::var(format!("{prefix}_LON"))
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok());
    match (lat, lon) {
        (Some(lat), Some(lon)) => LatLon { lat, lon },
        _ => fallback,
    }
}

fn env_name(key: &str, fallback: &str) -> String {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

#[derive(Clone, Debug)]
struct Shot {
    name: String,
    mode: ShotMode,
    /// Absolute start position in metres (0 = use `frac` instead).
    s: f32,
    /// Start position as a fraction of the route length (works on any line).
    frac: f32,
}

#[derive(Clone, Copy, Debug)]
enum ShotMode {
    /// Driver's eye view just behind the windscreen.
    Driver,
    Chase,
    /// Look at a mapped tree near `s`.
    TreeLine,
    /// Look at a water receiver near `s`.
    Water,
}

#[derive(Resource, Default)]
pub struct AutoShots {
    active: bool,
    started: bool,
    playing_frames: u32,
    shots: Vec<Shot>,
    shot: usize,
    frames_in_shot: u32,
    requested: bool,
    saved: u32,
    done_frames: u32,
    stall: u32,
    from: LatLon,
    to: LatLon,
    from_name: String,
    to_name: String,
    // Frame-time measurement (logged every `TIME_EVERY` frames and at the end).
    last_frame: Option<std::time::Instant>,
    time_sum_ms: f64,
    time_frames: u64,
    time_last_log_ms: f64,
    time_last_log_frames: u64,
    /// Frames to wait after a pose change before the grab (OW_AUTO_SETTLE).
    settle: u32,
}

const TIME_EVERY: u64 = 20;

impl AutoShots {
    pub fn from_env() -> Self {
        let Ok(dir) = std::env::var("OW_AUTO_DIR") else {
            return Self::default();
        };
        if dir.trim().is_empty() {
            return Self::default();
        }
        let from = env_lat_lon("OW_AUTO_FROM", DEFAULT_FROM);
        let to = env_lat_lon("OW_AUTO_TO", DEFAULT_TO);
        let from_name = env_name("OW_AUTO_FROM_NAME", "Start");
        let to_name = env_name("OW_AUTO_TO_NAME", "End");
        // The tree-line and water views use route fractions so the same
        // harness works on any corridor; absolute metres can be forced with
        // `OW_AUTO_TREE_S` / `OW_AUTO_WATER_S`.
        let env_s = |key: &str| -> Option<f32> {
            std::env::var(key)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
        };
        let tree = env_s("OW_AUTO_TREE_S");
        let water = env_s("OW_AUTO_WATER_S");
        let mut shots = vec![
            Shot {
                name: "01_chase".into(),
                mode: ShotMode::Chase,
                s: 40.0,
                frac: 0.0,
            },
            Shot {
                name: "02_driver_eye".into(),
                mode: ShotMode::Driver,
                s: 20.0,
                frac: 0.0,
            },
            Shot {
                name: "03_tree_line".into(),
                mode: ShotMode::TreeLine,
                s: tree.unwrap_or(0.0),
                frac: if tree.is_some() { 0.0 } else { 0.62 },
            },
            Shot {
                name: "04_water".into(),
                mode: ShotMode::Water,
                s: water.unwrap_or(0.0),
                frac: if water.is_some() { 0.0 } else { 0.62 },
            },
        ];
        // Optional `OW_AUTO_ONLY=03` keeps one shot by number prefix.
        if let Ok(only) = std::env::var("OW_AUTO_ONLY") {
            let only = only.trim().to_string();
            if !only.is_empty() {
                shots.retain(|s| s.name.starts_with(&only));
            }
        }
        info!("Open World auto shots: {} view(s) into {dir}", shots.len());
        let settle = std::env::var("OW_AUTO_SETTLE")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(12);
        Self {
            active: true,
            shots,
            from,
            to,
            from_name,
            to_name,
            settle,
            ..default()
        }
    }
}

/// Menu state: plan the route from live data and jump straight into loading.
#[allow(clippy::too_many_arguments)]
pub fn auto_start(
    mut auto: ResMut<AutoShots>,
    mut ui: ResMut<OpenWorldUi>,
    mut kind: ResMut<SessionKind>,
    mut next: ResMut<NextState<crate::AppState>>,
    state: Res<State<crate::AppState>>,
) {
    if !auto.active || auto.started || *state.get() != crate::AppState::Menu {
        return;
    }
    auto.started = true;
    let from = auto.from;
    let to = auto.to;
    // Tight corridor box around both end points, with a margin that fits
    // long and short lines in any country (a fixed pad would be far too big
    // for a dense city and too small for a long rural line).
    let dlat = (to.lat - from.lat).abs();
    let dlon = (to.lon - from.lon).abs();
    let pad_lat = (dlat * 0.25).max(0.015);
    let pad_lon = (dlon * 0.25).max(0.020);
    let bbox = Bbox::new(
        from.lat.min(to.lat) - pad_lat,
        from.lon.min(to.lon) - pad_lon,
        from.lat.max(to.lat) + pad_lat,
        from.lon.max(to.lon) + pad_lon,
    );
    let (rail, cached) = fetch::fetch_rail_for_auto(bbox, FetchPurpose::Preview);
    let rail = match rail {
        Ok(r) => r,
        Err(e) => {
            error!("Open World auto: rail fetch failed: {e}");
            return;
        }
    };
    info!(
        "Open World auto: rail data from {}",
        if cached { "cache" } else { "network" }
    );
    let plan = match plan_route(&rail, from, to, &auto.from_name, &auto.to_name) {
        Ok(p) => p,
        Err(e) => {
            error!(
                "Open World auto: plan failed: {}",
                e.message(&auto.from_name, &auto.to_name)
            );
            return;
        }
    };
    info!(
        "Open World auto: plan {:.2} km, {} station(s)",
        plan.length_m / 1000.0,
        plan.stations.len()
    );
    ui.start = Some(PlacePoint {
        picked: from,
        snapped: plan.start,
        name: auto.from_name.clone(),
        snap_m: plan.start_snap_m,
    });
    ui.end = Some(PlacePoint {
        picked: to,
        snapped: plan.end,
        name: auto.to_name.clone(),
        snap_m: plan.end_snap_m,
    });
    ui.preview = PreviewState::Ready(plan);
    *kind = SessionKind::OpenWorld;
    next.set(crate::AppState::Loading);
}

/// Point the free camera from `eye` at `look`. `CameraRig::free_pitch` is
/// positive when looking down (see `camera::direction_from_angles`).
fn aim_free(rig: &mut CameraRig, eye: Vec3, look: Vec3) {
    let d = look - eye;
    rig.mode = CameraMode::Free;
    rig.free_pos = Some(eye);
    rig.free_yaw = d.x.atan2(d.z);
    rig.free_pitch = -(d.y).atan2(d.x.hypot(d.z));
}

fn from_track_length(smp: &crate::route::TrackSample, world: Vec2) -> f32 {
    Vec2::new(smp.position.x, smp.position.z).distance(world)
}

fn dir_for(name: &str) -> std::path::PathBuf {
    let dir = std::env::var("OW_AUTO_DIR").unwrap_or_else(|_| "proof".into());
    std::path::PathBuf::from(dir).join(format!("{name}.png"))
}

/// Playing state: pose the camera per shot, grab the frame, then exit.
#[allow(clippy::too_many_arguments)]
pub fn auto_shoot(
    mut auto: ResMut<AutoShots>,
    mut commands: Commands,
    data: Res<OwData>,
    track: Res<TrackPath>,
    mut state: ResMut<TrainState>,
    mut rig: ResMut<CameraRig>,
    sky: Option<Res<super::sky::OwSkyState>>,
    mut exit: MessageWriter<AppExit>,
) {
    if auto.active {
        // Frame-time measurement: milliseconds between Update calls.
        if let Some(t) = auto.last_frame {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            auto.time_sum_ms += ms;
            auto.time_frames += 1;
            if auto.time_frames % TIME_EVERY == 0 {
                let avg = (auto.time_sum_ms - auto.time_last_log_ms)
                    / (auto.time_frames - auto.time_last_log_frames).max(1) as f64;
                info!(
                    "Open World auto: frame avg {:.1} ms over last {} frames",
                    avg,
                    auto.time_frames - auto.time_last_log_frames
                );
                auto.time_last_log_ms = auto.time_sum_ms;
                auto.time_last_log_frames = auto.time_frames;
            }
        }
        auto.last_frame = Some(std::time::Instant::now());
    }
    if !auto.active || auto.shots.is_empty() || auto.saved as usize >= auto.shots.len() {
        if auto.active && auto.saved as usize >= auto.shots.len() && !auto.shots.is_empty() {
            auto.done_frames += 1;
            if auto.done_frames == 25 {
                let avg = auto.time_sum_ms / auto.time_frames.max(1) as f64;
                info!(
                    "Open World auto: all shots saved, frame avg {:.1} ms over {} frames",
                    avg, auto.time_frames
                );
                exit.write(AppExit::Success);
            }
        }
        return;
    }
    auto.playing_frames += 1;
    // Give the streamer and the shaders a moment to settle.
    if auto.playing_frames % 10 == 1 {
        info!("Open World auto: playing frame {}", auto.playing_frames);
    }
    if auto.playing_frames < 12 {
        return;
    }
    let Some(alignment) = data.alignment.as_ref() else {
        return;
    };
    let shot = auto.shots[auto.shot].clone();
    let s_max = (alignment.length_m - 5.0).max(1.0);
    let s_raw = if shot.frac > 0.0 {
        shot.frac * alignment.length_m
    } else {
        shot.s
    };
    let s = s_raw.clamp(1.0, s_max);
    match shot.mode {
        ShotMode::Driver => {
            // Driver's eye view just ahead of the train front: 3 m above rail
            // level, left of the centre line, looking along the line.
            state.s_front = s;
            let len = alignment.length_m;
            let eye_s = (s + 30.0).clamp(0.0, len);
            let smp = track.sample(eye_s);
            let eye = smp.position + Vec3::new(0.0, 3.0, 0.0) - smp.right() * 0.62;
            let smp2 = track.sample((eye_s + 140.0).clamp(0.0, len));
            let look = smp2.position + Vec3::new(0.0, 2.6, 0.0);
            info!(
                "Open World auto: driver eye {:?} rail {:?} look {:?} s_front {}",
                eye, smp.position, look, state.s_front
            );
            aim_free(&mut rig, eye, look);
        }
        ShotMode::Chase => {
            state.s_front = s;
            rig.mode = CameraMode::Chase;
            rig.chase_yaw = 0.35;
            rig.chase_pitch = 0.12;
            rig.chase_distance = 22.0;
        }
        ShotMode::TreeLine => {
            // Move the train so the streamer loads the chunks around the wood.
            state.s_front = s;
            let len = alignment.length_m;
            // Pick the largest wood, orchard or scrub area ahead of the train;
            // the view is from above the track just before it, so the eye is
            // always in open air and the trees are seen along the line.
            let mut best: Option<(f32, f32)> = None;
            for a in &data.features.areas {
                if !matches!(
                    a.kind,
                    super::corridor::AreaKind::Wood
                        | super::corridor::AreaKind::Orchard
                        | super::corridor::AreaKind::Scrub
                ) {
                    continue;
                }
                let ts = a.s.clamp(0.0, len);
                if ts < s + 180.0 || ts > s + 950.0 {
                    continue;
                }
                let score = a.radius - (ts - s) * 0.03;
                if best.as_ref().is_none_or(|b| score > b.0) {
                    best = Some((score, ts));
                }
            }
            let ts = best.map(|b| b.1).unwrap_or((s + 300.0).clamp(0.0, len));
            // Raised view above the line looking down toward the wood: high
            // enough to clear cuttings, bridges and the train.
            let eye_s = (ts - 100.0).clamp(0.0, len);
            let eye = track.sample(eye_s).position + Vec3::Y * 42.0;
            let look = track.sample(ts.clamp(0.0, len)).position + Vec3::Y * 2.0;
            info!(
                "Open World auto: tree view eye {:?} look {:?} area s {:.0}",
                eye, look, ts
            );
            aim_free(&mut rig, eye, look);
        }
        ShotMode::Water => {
            // Move the train so the streamer loads the chunks around the water.
            state.s_front = s;
            // Largest water receiver near `s` (a lake or wide river).
            let smp_w = track.sample(s.clamp(0.0, alignment.length_m)).position;
            let mut best: Option<(f32, Vec3, f32, f32)> = None;
            for recs in data.receivers.values() {
                for r in recs {
                    if r.kind != 0 {
                        continue;
                    }
                    let c2 = Vec2::new(r.centre.x, r.centre.z);
                    let d = Vec2::new(smp_w.x, smp_w.z).distance(c2);
                    if d > 2500.0 {
                        continue;
                    }
                    let area = r.half_w * r.half_h;
                    let score = area / (1.0 + d * 0.0005);
                    if best.as_ref().is_none_or(|b| score > b.0) {
                        best = Some((score, r.centre, r.half_w, r.half_h));
                    }
                }
            }
            // Wait for the streamer to load the chunks around `s` before the
            // water receivers of that area exist.
            let Some((area, c, half_w, half_h)) = best else {
                auto.stall += 1;
                if auto.stall > 240 {
                    auto.shot += 1;
                    auto.frames_in_shot = 0;
                    auto.requested = false;
                    auto.stall = 0;
                }
                return;
            };
            // Stand just above the water near one edge, looking across it
            // toward the sun: this shows Fresnel reflection and the glitter.
            let view_dir = sky
                .as_ref()
                .map(|s| super::sky::sun_azimuth(s))
                .unwrap_or(Vec2::Y);
            let extent = half_w.max(half_h);
            let back = (extent * 0.30 + 8.0).min(140.0);
            let eye = Vec3::new(c.x - view_dir.x * back, c.y + 2.2, c.z - view_dir.y * back);
            let look = Vec3::new(
                c.x + view_dir.x * back * 0.6,
                c.y,
                c.z + view_dir.y * back * 0.6,
            );
            info!(
                "Open World auto: water view eye {:?} centre {:?} area {:.0} half {:.0}x{:.0}",
                eye, c, area, half_w, half_h
            );
            aim_free(&mut rig, eye, look);
        }
    }
    auto.stall = 0;
    auto.frames_in_shot += 1;
    // The first frames after a pose change settle AA and shadows.
    if auto.frames_in_shot < auto.settle {
        return;
    }
    if !auto.requested {
        auto.requested = true;
        let path = dir_for(&shot.name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        info!("Open World auto: saving {}", path.display());
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
        return;
    }
    // Wait for the capture, then go to the next shot.
    if auto.frames_in_shot >= auto.settle + 4 {
        auto.saved += 1;
        auto.shot += 1;
        auto.frames_in_shot = 0;
        auto.requested = false;
        info!("Open World auto: shot {} saved", auto.saved);
    }
}
