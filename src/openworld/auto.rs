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

const FROM: LatLon = LatLon {
    lat: 56.1195,
    lon: -3.9368,
};
const TO: LatLon = LatLon {
    lat: 56.1882,
    lon: -3.9645,
};

#[derive(Clone, Debug)]
struct Shot {
    name: String,
    mode: ShotMode,
    s: f32,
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
}

impl AutoShots {
    pub fn from_env() -> Self {
        let Ok(dir) = std::env::var("OW_AUTO_DIR") else {
            return Self::default();
        };
        if dir.trim().is_empty() {
            return Self::default();
        }
        let mut shots = vec![
            Shot {
                name: "01_chase_stirling".into(),
                mode: ShotMode::Chase,
                s: 40.0,
            },
            Shot {
                name: "02_driver_eye_stirling".into(),
                mode: ShotMode::Driver,
                s: 20.0,
            },
            Shot {
                name: "03_tree_line".into(),
                mode: ShotMode::TreeLine,
                s: 5220.0,
            },
            Shot {
                name: "04_water".into(),
                mode: ShotMode::Water,
                s: 3900.0,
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
        Self {
            active: true,
            shots,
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
    let pad = 0.08;
    let bbox = Bbox::new(
        FROM.lat - pad,
        FROM.lon - 0.12,
        TO.lat + pad,
        FROM.lon + 0.12,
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
    let plan = match plan_route(&rail, FROM, TO, "Stirling", "Dunblane") {
        Ok(p) => p,
        Err(e) => {
            error!(
                "Open World auto: plan failed: {}",
                e.message("Stirling", "Dunblane")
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
        picked: FROM,
        snapped: plan.start,
        name: "Stirling".into(),
        snap_m: plan.start_snap_m,
    });
    ui.end = Some(PlacePoint {
        picked: TO,
        snapped: plan.end,
        name: "Dunblane".into(),
        snap_m: plan.end_snap_m,
    });
    ui.preview = PreviewState::Ready(plan);
    *kind = SessionKind::OpenWorld;
    next.set(crate::AppState::Loading);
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
    mut exit: MessageWriter<AppExit>,
) {
    if !auto.active || auto.shots.is_empty() || auto.saved as usize >= auto.shots.len() {
        if auto.active && auto.saved as usize >= auto.shots.len() && !auto.shots.is_empty() {
            auto.done_frames += 1;
            if auto.done_frames == 25 {
                info!("Open World auto: all shots saved");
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
    let s = shot.s.clamp(1.0, s_max);
    match shot.mode {
        ShotMode::Driver => {
            // Driver sits left of the centre line, 3 m above rail level.
            state.s_front = s;
            let smp = track.sample(s.clamp(0.0, alignment.length_m));
            let eye = smp.position + Vec3::new(0.0, 3.0, 0.0) - smp.right() * 0.62
                + Vec3::new(smp.heading.sin(), 0.0, smp.heading.cos()) * 0.4;
            let smp2 = track.sample((s + 140.0).clamp(0.0, alignment.length_m));
            let look = smp2.position + Vec3::new(0.0, 2.4, 0.0);
            let d = look - eye;
            rig.mode = CameraMode::Free;
            rig.free_pos = Some(eye);
            rig.free_yaw = d.x.atan2(d.z);
            rig.free_pitch = (d.y / d.x.hypot(d.z)).atan();
        }
        ShotMode::Chase => {
            state.s_front = s;
            rig.mode = CameraMode::Chase;
            rig.chase_yaw = 0.35;
            rig.chase_pitch = 0.12;
            rig.chase_distance = 22.0;
        }
        ShotMode::TreeLine => {
            // Move the train so the streamer loads the chunks around the tree.
            state.s_front = s;
            // Pick a lineside tree inside the loaded window ahead of `s`.
            let len = alignment.length_m;
            let mut best: Option<(f32, Vec2, f32)> = None;
            for t in &data.features.trees {
                let ts = t.s.clamp(0.0, len);
                if ts < s - 5.0 || ts > s + 900.0 {
                    continue;
                }
                let smpt = track.sample(ts);
                let world = t.pos + super::mesh::frame_shift(alignment, &track, ts);
                let lateral = Vec2::new(smpt.position.x, smpt.position.z).distance(world);
                if lateral > 120.0 {
                    continue;
                }
                let score = (ts - s).abs() + lateral * 2.0;
                if best.as_ref().is_none_or(|b| score < b.0) {
                    best = Some((score, world, ts));
                }
            }
            let smp_here = track.sample(s.clamp(0.0, len));
            let (world, ts) = best
                .map(|(_, w, ts)| (w, ts))
                .unwrap_or((Vec2::new(smp_here.position.x, smp_here.position.z), s));
            let smpt = track.sample(ts.clamp(0.0, len));
            let target = Vec3::new(world.x, smpt.position.y, world.y);
            // Raised three-quarter view from the track side.
            let to_track = Vec2::new(smpt.position.x - world.x, smpt.position.z - world.y);
            let dir = to_track.normalize_or(Vec2::Y);
            let eye = Vec3::new(
                world.x + dir.x * 22.0,
                smpt.position.y + 20.0,
                world.y + dir.y * 22.0,
            );
            let look = Vec3::new(world.x, smpt.position.y + 4.0, world.y);
            let d = look - eye;
            rig.mode = CameraMode::Free;
            rig.free_pos = Some(eye);
            rig.free_yaw = d.x.atan2(d.z);
            rig.free_pitch = (d.y / d.x.hypot(d.z)).atan();
        }
        ShotMode::Water => {
            // Move the train so the streamer loads the chunks around the water.
            state.s_front = s;
            // Nearest water receiver to `s`.
            let smp_w = track.sample(s.clamp(0.0, alignment.length_m)).position;
            let mut best: Option<(f32, Vec3, Vec3, Vec3, f32, f32)> = None;
            for recs in data.receivers.values() {
                for r in recs {
                    if r.kind != 0 {
                        continue;
                    }
                    let c2 = Vec2::new(r.centre.x, r.centre.z);
                    let d = Vec2::new(smp_w.x, smp_w.z).distance(c2);
                    if best.as_ref().is_none_or(|b| d < b.0) {
                        best = Some((d, r.centre, r.right, r.up, r.half_w, r.half_h));
                    }
                }
            }
            // Wait for the streamer to load the chunks around `s` before the
            // water receivers of that area exist.
            let Some((dist, c, right, up, half_w, half_h)) = best.filter(|b| b.0 < 1500.0) else {
                auto.stall += 1;
                if auto.stall > 240 {
                    auto.shot += 1;
                    auto.frames_in_shot = 0;
                    auto.requested = false;
                    auto.stall = 0;
                }
                return;
            };
            let _ = dist;
            // Raised view from the track side over the receiver rectangle.
            let _ = (right, up, half_w, half_h);
            let toward_track = Vec2::new(smp_w.x - c.x, smp_w.z - c.z);
            let dir = toward_track.normalize_or(Vec2::Y);
            let eye = Vec3::new(c.x + dir.x * 38.0, c.y + 26.0, c.z + dir.y * 38.0);
            let look = c;
            let d = look - eye;
            rig.mode = CameraMode::Free;
            rig.free_pos = Some(eye);
            rig.free_yaw = d.x.atan2(d.z);
            rig.free_pitch = (d.y / d.x.hypot(d.z)).atan();
        }
    }
    auto.stall = 0;
    auto.frames_in_shot += 1;
    // The first frames after a pose change settle AA and shadows.
    if auto.frames_in_shot < 12 {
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
    if auto.frames_in_shot >= 18 {
        auto.saved += 1;
        auto.shot += 1;
        auto.frames_in_shot = 0;
        auto.requested = false;
        info!("Open World auto: shot {} saved", auto.saved);
    }
}
