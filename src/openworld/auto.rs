//! Proof-shot harness for the Open World renderer.
//!
//! Set `OW_AUTO_DIR` to a folder and start the game. The harness plans the
//! Stirling to Dunblane route from local Network Rail data when available,
//! with live OpenStreetMap as a fallback, loads it, drives
//! the camera through a fixed set of proof views and writes one PNG per view
//! into `OW_AUTO_DIR`, then exits. It is off unless `OW_AUTO_DIR` is set.

use bevy::prelude::*;
use bevy::render::view::window::screenshot::{Screenshot, save_to_disk};

use super::fetch::{self, FetchPurpose, NetClient};
use super::graph::{RoutePlan, plan_route};
use super::map::{OpenWorldUi, PickTarget, PreviewState, map_timing};
use super::map_data::Bbox;
use super::world::{CHUNK_LEN_M, OwData};
use super::{LatLon, PlacePoint, SessionKind};
use crate::camera::{CameraMode, CameraRig};
use crate::openworld::ui::{MapBasemap, MapPainter, start_search};
use crate::route::TrackPath;
use crate::settings::Settings;
use crate::train::TrainState;
use crate::trains::TrainCatalog;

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

#[derive(Clone, Debug, serde::Deserialize)]
pub struct SiteView {
    pub name: String,
    pub s: f32,
    pub eye: [f32; 3],
    pub look: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
enum ShotMode {
    /// Driver's eye view just behind the windscreen.
    Driver,
    Chase,
    /// Free camera at the lineside, looking along the track at `s`.
    Lineside,
    /// Look at a mapped tree near `s`.
    TreeLine,
    /// Look at a water receiver near `s`.
    Water,
    /// Camera placed by the proof harness from the world site report.
    Site(usize),
}

#[derive(Resource, Default)]
pub struct AutoShots {
    active: bool,
    started: bool,
    playing_frames: u32,
    shots: Vec<Shot>,
    shot: usize,
    site_views: Vec<SiteView>,
    report_written: bool,
    report_sent: bool,
    frames_in_shot: u32,
    requested: bool,
    saved: u32,
    done_frames: u32,
    stall: u32,
    from: LatLon,
    to: LatLon,
    from_name: String,
    to_name: String,
    route_plan: Option<std::sync::Mutex<std::sync::mpsc::Receiver<Result<RoutePlan, String>>>>,
    // Frame-time measurement (logged every `TIME_EVERY` frames and at the end).
    last_frame: Option<std::time::Instant>,
    time_sum_ms: f64,
    time_frames: u64,
    time_last_log_ms: f64,
    time_last_log_frames: u64,
    /// Frames to wait after a pose change before the grab (OW_AUTO_SETTLE).
    settle: u32,
    /// Folder for a choose-route map screenshot (OW_MAP_SHOT). Empty = off.
    map_dir: String,
    map_frames: u32,
    map_requested: bool,
    map_done: u32,
    /// When the rail overlay first arrived; the worker thread needs a moment
    /// to paint the new map image after that.
    map_rail_at: Option<std::time::Instant>,
    /// When the map screen first ran, and whether the ready time was logged.
    map_open_at: Option<std::time::Instant>,
    map_ready_logged: bool,
    /// `OW_PERF_FRAMES`: exit after this many playing frames and log the
    /// average frame time (used for weather frame-cost measurements).
    perf_frames: u32,
    /// `OW_PERF_SECONDS`: drive the line at line speed for this many seconds,
    /// log every frame time and exit with avg, worst, p95 and slow-frame count.
    perf_seconds: f32,
    perf_kmh: f32,
    perf_start_s: f32,
    perf_started: bool,
    perf_elapsed: f32,
    perf_prev: Option<std::time::Instant>,
    perf_times: Vec<f64>,
    perf_speed: f32,
    /// `OW_PERF_CAMERA=chase`: pose the moving train in chase view, else cab.
    perf_chase: bool,
    /// Optional proof screenshots during a drive-perf run (seconds, folder).
    perf_shot_at: Vec<f32>,
    perf_shot_dir: String,
    perf_shot_next: usize,
    /// With OW_MAP_PICK set the map shot also picks a start and an end
    /// (OW_MAP_FROM_LAT/LON, OW_MAP_TO_LAT/LON) like two clicks, waits for
    /// the route preview and stops when START DRIVING is enabled or the
    /// preview failed. Used to time the start screen end to end.
    map_pick: bool,
    /// OW_MAP_PERF: scripted map benchmark (open, pan, zoom, clicks).
    map_perf: bool,
    mp_stage: u8,
    mp_frames: u32,
    mp_t0: Option<std::time::Instant>,
    mp_stage_t: Option<std::time::Instant>,
    mp_prev: Option<std::time::Instant>,
    mp_times: Vec<f64>,
    mp_times_in: Vec<f64>,
    mp_times_out: Vec<f64>,
    mp_count: u32,
    mp_base_paint: Option<u64>,
    mp_click_paint: u64,
    mp_base_logged: bool,
    mp_rail_logged: bool,
    mp_preview_t: Option<std::time::Instant>,
    mp_open_logged: bool,
}

const TIME_EVERY: u64 = 20;

impl AutoShots {
    pub fn from_env() -> Self {
        // The map shot needs no corridor and no OW_AUTO_DIR: it only opens
        // the choose-route map, so check it first.
        if std::env::var_os("OW_MAP_PERF").is_some() {
            return Self {
                map_perf: true,
                ..default()
            };
        }
        let map_dir = std::env::var("OW_MAP_SHOT").unwrap_or_default();
        if !map_dir.trim().is_empty() {
            return Self {
                map_dir,
                map_pick: std::env::var_os("OW_MAP_PICK").is_some(),
                ..default()
            };
        }
        let Ok(dir) = std::env::var("OW_AUTO_DIR") else {
            return Self::default();
        };
        if dir.trim().is_empty() {
            return Self::default();
        }
        let site_views: Vec<SiteView> = std::env::var("OW_AUTO_SITE_VIEWS")
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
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
        // Proof views at junctions and sidings: comma-separated route
        // distances in metres. `OW_AUTO_CHASE_S` moves the chase camera (the
        // first value) and adds a chase view for each further value;
        // `OW_AUTO_LINESIDE_S` adds a lineside view per value. The side of
        // the line defaults to the right (1); `OW_AUTO_LINESIDE_SIDE=-1`
        // takes the left side.
        let env_list = |key: &str| -> Vec<f32> {
            std::env::var(key)
                .ok()
                .map(|v| {
                    v.split(',')
                        .filter_map(|x| x.trim().parse::<f32>().ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        let chase_list = env_list("OW_AUTO_CHASE_S");
        let lineside_list = env_list("OW_AUTO_LINESIDE_S");
        let mut shots = vec![
            Shot {
                name: "01_chase".into(),
                mode: ShotMode::Chase,
                s: chase_list.first().copied().unwrap_or(40.0),
                frac: 0.0,
            },
            Shot {
                name: "02_driver_eye".into(),
                mode: ShotMode::Driver,
                s: env_s("OW_AUTO_DRIVER_S").unwrap_or(20.0),
                frac: 0.0,
            },
            Shot {
                name: "03_tree_line".into(),
                mode: ShotMode::TreeLine,
                s: tree.unwrap_or(0.0),
                frac: if tree.is_some() { 0.0 } else { 0.25 },
            },
            Shot {
                name: "04_water".into(),
                mode: ShotMode::Water,
                s: water.unwrap_or(0.0),
                frac: if water.is_some() { 0.0 } else { 0.62 },
            },
        ];
        let mut extra_no = 5;
        for (i, s) in lineside_list.iter().enumerate() {
            let name = if lineside_list.len() > 1 {
                format!("{:02}_lineside_{}", extra_no, i + 1)
            } else {
                format!("{:02}_lineside", extra_no)
            };
            shots.push(Shot {
                name,
                mode: ShotMode::Lineside,
                s: *s,
                frac: 0.0,
            });
            extra_no += 1;
        }
        for (i, v) in site_views.iter().enumerate() {
            shots.push(Shot {
                name: format!("{:02}_site_{}", extra_no, v.name),
                mode: ShotMode::Site(i),
                s: v.s,
                frac: 0.0,
            });
            extra_no += 1;
        }
        for (i, s) in chase_list.iter().skip(1).enumerate() {
            shots.push(Shot {
                name: format!("{:02}_chase_{}", extra_no, i + 1),
                mode: ShotMode::Chase,
                s: *s,
                frac: 0.0,
            });
            extra_no += 1;
        }
        // Optional `OW_AUTO_ONLY=03` keeps one shot by number prefix;
        // a comma-separated list (`01,05`) keeps several.
        if let Ok(only) = std::env::var("OW_AUTO_ONLY") {
            let prefixes: Vec<String> = only
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !prefixes.is_empty() {
                shots.retain(|s| prefixes.iter().any(|p| s.name.starts_with(p)));
            }
        }
        info!("Open World auto shots: {} view(s) into {dir}", shots.len());
        let settle = std::env::var("OW_AUTO_SETTLE")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(12);
        let perf_frames = std::env::var("OW_PERF_FRAMES")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let perf_seconds = std::env::var("OW_PERF_SECONDS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let perf_kmh = std::env::var("OW_PERF_KMH")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let perf_start_s = std::env::var("OW_PERF_START_S")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(50.0);
        let perf_shot_at = env_list("OW_PERF_SHOT_AT");
        let perf_shot_dir = std::env::var("OW_PERF_SHOT_DIR").unwrap_or_else(|_| dir.clone());
        Self {
            active: true,
            shots,
            site_views,
            from,
            to,
            from_name,
            to_name,
            settle,
            perf_frames,
            perf_seconds,
            perf_kmh,
            perf_start_s,
            perf_chase: std::env::var("OW_PERF_CAMERA")
                .map(|v| v.trim().eq_ignore_ascii_case("chase"))
                .unwrap_or(false),
            perf_shot_at,
            perf_shot_dir,
            ..default()
        }
    }
}

fn perf_stats(times: &[f64]) -> (f64, f64, f64, usize) {
    if times.is_empty() {
        return (0.0, 0.0, 0.0, 0);
    }
    let mut v = times.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    let avg = v.iter().sum::<f64>() / n as f64;
    let p95 = v[(((n as f64 * 0.95).ceil() as usize).saturating_sub(1)).min(n - 1)];
    let over33 = v.iter().filter(|x| **x > 33.0).count();
    (avg, v[n - 1], p95, over33)
}

fn log_perf_group(name: &str, times: &[f64]) {
    let (avg, worst, p95, over33) = perf_stats(times);
    info!(
        "OW map perf {name}: frames {} avg {:.2} ms worst {:.2} ms p95 {:.2} ms over33 {}",
        times.len(),
        avg,
        worst,
        p95,
        over33
    );
    map_timing(&format!(
        "{name} summary: frames {} avg {:.2} worst {:.2} p95 {:.2} over33 {}",
        times.len(),
        avg,
        worst,
        p95,
        over33
    ));
}

/// Scripted map benchmark behind OW_MAP_PERF=1. It opens the map screen,
/// waits for a usable map, runs pan, zoom-in, zoom-out, start/end clicks and
/// a train click, then exits. Frame times are measured between updates, so
/// they include any UI work done on the render thread.
#[allow(clippy::too_many_arguments)]
fn map_perf_tick(
    auto: &mut AutoShots,
    ui: &mut OpenWorldUi,
    painter: &MapPainter,
    base: &MapBasemap,
    net: &NetClient,
    settings: &mut Settings,
    trains: &TrainCatalog,
    _time: &Time,
    exit: &mut MessageWriter<AppExit>,
    screen: &mut crate::menu::MenuScreen,
    dirty: &mut crate::menu::MenuDirty,
) {
    let now = std::time::Instant::now();
    let dt_ms = auto
        .mp_prev
        .map(|t| now.duration_since(t).as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    auto.mp_prev = Some(now);
    auto.mp_frames += 1;
    match auto.mp_stage {
        0 => {
            // Let the menu draw a few frames, then click Open World Mode.
            if auto.mp_frames < 8 {
                return;
            }
            let lat: f64 = std::env::var("OW_MAP_LAT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(56.1535);
            let lon: f64 = std::env::var("OW_MAP_LON")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(-3.9505);
            let zoom: f64 = std::env::var("OW_MAP_ZOOM")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(11.5);
            if std::env::var_os("OW_MAP_VIEW").is_some() {
                let span = super::map::zoom_to_span(zoom);
                ui.view.center =
                    super::map::clamp_center(super::map::lonlat_to_merc(lon, lat), span);
                ui.view.zoom = zoom.clamp(super::map::MIN_ZOOM, super::map::MAX_ZOOM);
            }
            auto.mp_t0 = Some(now);
            auto.mp_stage_t = Some(now);
            *screen = crate::menu::MenuScreen::OpenWorldMap;
            dirty.0 = true;
            map_timing("perf: open map clicked");
            auto.mp_stage = 1;
        }
        1 => {
            if base.0.is_some() && auto.mp_base_paint.is_none() {
                auto.mp_base_paint = Some(painter.painted);
            }
            if base.0.is_some() && !auto.mp_base_logged {
                auto.mp_base_logged = true;
                map_timing(&format!(
                    "perf: basemap ready at {:.1} ms",
                    auto.mp_t0.unwrap().elapsed().as_secs_f64() * 1000.0
                ));
            }
            if !ui.rail.ways.is_empty() && !auto.mp_rail_logged {
                auto.mp_rail_logged = true;
                map_timing(&format!(
                    "perf: rail ready at {:.1} ms (ways {} stations {})",
                    auto.mp_t0.unwrap().elapsed().as_secs_f64() * 1000.0,
                    ui.rail.ways.len(),
                    ui.rail.stations.len()
                ));
            }
            let usable = ui.map_rect.is_some()
                && base.0.is_some()
                && painter.painted > auto.mp_base_paint.unwrap_or(0);
            if !usable {
                return;
            }
            if !auto.mp_open_logged {
                auto.mp_open_logged = true;
                let ms = auto.mp_t0.unwrap().elapsed().as_secs_f64() * 1000.0;
                info!("OW map perf open usable: {:.1} ms", ms);
                map_timing(&format!("perf: map usable at {:.1} ms", ms));
            }
            let wait_rail = ui.view.zoom >= 8.5;
            let elapsed = auto.mp_t0.unwrap().elapsed().as_secs_f64();
            if (wait_rail && !ui.rail.ways.is_empty() && auto.mp_rail_logged)
                || (!wait_rail && elapsed > 0.6)
                || elapsed > 30.0
            {
                auto.mp_stage_t = Some(now);
                auto.mp_prev = Some(now);
                auto.mp_stage = 2;
            }
        }
        2 => {
            // Let the final open paint settle and record idle frame times,
            // then start the pan steps.
            auto.mp_times.push(dt_ms);
            if (elapsed_since(auto.mp_stage_t, now) > 0.4 && !painter.busy && !ui.image_dirty)
                || elapsed_since(auto.mp_stage_t, now) > 5.0
            {
                log_perf_group("idle", &auto.mp_times);
                auto.mp_times.clear();
                auto.mp_count = 0;
                auto.mp_prev = Some(now);
                auto.mp_stage = 3;
            }
        }
        3 => {
            if auto.mp_count > 0 {
                auto.mp_times.push(dt_ms);
            }
            let du = if auto.mp_count % 20 < 10 {
                0.006
            } else {
                -0.006
            };
            let dv = if auto.mp_count % 20 < 10 {
                0.002
            } else {
                -0.002
            };
            ui.view.pan_norm(du, dv);
            ui.last_view_change = _time.elapsed_secs() as f64;
            ui.image_dirty = true;
            auto.mp_count += 1;
            if auto.mp_count >= 40 {
                log_perf_group("pan", &auto.mp_times);
                auto.mp_stage_t = Some(now);
                auto.mp_count = 0;
                auto.mp_stage = 4;
            }
        }
        4 => {
            if (elapsed_since(auto.mp_stage_t, now) > 0.25 && !painter.busy && !ui.image_dirty)
                || elapsed_since(auto.mp_stage_t, now) > 4.0
            {
                auto.mp_times_in.clear();
                auto.mp_count = 0;
                auto.mp_prev = Some(now);
                auto.mp_stage = 5;
            }
        }
        5 => {
            if auto.mp_count > 0 {
                auto.mp_times_in.push(dt_ms);
            }
            ui.view.zoom_at(0.12, Some((0.5, 0.5)));
            ui.last_view_change = _time.elapsed_secs() as f64;
            ui.image_dirty = true;
            auto.mp_count += 1;
            if auto.mp_count >= 20 {
                log_perf_group("zoom in", &auto.mp_times_in);
                auto.mp_count = 0;
                auto.mp_prev = Some(now);
                auto.mp_stage = 6;
            }
        }
        6 => {
            if auto.mp_count > 0 {
                auto.mp_times_out.push(dt_ms);
            }
            ui.view.zoom_at(-0.12, Some((0.5, 0.5)));
            ui.last_view_change = _time.elapsed_secs() as f64;
            ui.image_dirty = true;
            auto.mp_count += 1;
            if auto.mp_count >= 20 {
                log_perf_group("zoom out", &auto.mp_times_out);
                auto.mp_stage_t = Some(now);
                auto.mp_count = 0;
                auto.mp_stage = 7;
            }
        }
        7 => {
            if (elapsed_since(auto.mp_stage_t, now) > 0.25 && !painter.busy && !ui.image_dirty)
                || elapsed_since(auto.mp_stage_t, now) > 4.0
            {
                // Return to the requested view for the click tests.
                ui.view.center = crate::openworld::load_last_area()
                    .map(|v| v.center)
                    .unwrap_or(ui.view.center);
                if std::env::var_os("OW_MAP_VIEW").is_some() {
                    let lat: f64 = std::env::var("OW_MAP_LAT")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(56.1535);
                    let lon: f64 = std::env::var("OW_MAP_LON")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(-3.9505);
                    let zoom: f64 = std::env::var("OW_MAP_ZOOM")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(11.5);
                    ui.view.zoom = zoom.clamp(super::map::MIN_ZOOM, super::map::MAX_ZOOM);
                    ui.view.center = super::map::clamp_center(
                        super::map::lonlat_to_merc(lon, lat),
                        ui.view.span(),
                    );
                }
                ui.image_dirty = true;
                let p = ui.view.lonlat_at_norm(0.36, 0.46);
                ui.pick = Some(PickTarget::Start);
                auto.mp_click_paint = painter.painted;
                auto.mp_stage_t = Some(now);
                ui.set_point(PickTarget::Start, p);
                auto.mp_stage = 8;
            }
        }
        8 => {
            if painter.painted > auto.mp_click_paint && !ui.image_dirty {
                let ms = elapsed_since(auto.mp_stage_t, now) * 1000.0;
                info!("OW map perf click start: {:.1} ms to painted response", ms);
                map_timing(&format!("click start painted response {:.1} ms", ms));
                let p = ui.view.lonlat_at_norm(0.64, 0.54);
                ui.pick = Some(PickTarget::End);
                auto.mp_click_paint = painter.painted;
                auto.mp_stage_t = Some(now);
                auto.mp_preview_t = Some(now);
                ui.set_point(PickTarget::End, p);
                auto.mp_stage = 9;
            } else if elapsed_since(auto.mp_stage_t, now) > 10.0 {
                map_timing("click start timed out waiting for paint");
                auto.mp_stage = 13;
            }
        }
        9 => {
            if painter.painted > auto.mp_click_paint && !ui.image_dirty {
                let ms = elapsed_since(auto.mp_stage_t, now) * 1000.0;
                info!("OW map perf click end: {:.1} ms to painted response", ms);
                map_timing(&format!("click end painted response {:.1} ms", ms));
                auto.mp_stage = 10;
                auto.mp_stage_t = Some(now);
            } else if elapsed_since(auto.mp_stage_t, now) > 10.0 {
                map_timing("click end timed out waiting for paint");
                auto.mp_stage = 10;
                auto.mp_stage_t = Some(now);
            }
        }
        10 => {
            let settled = !matches!(ui.preview, PreviewState::Loading) && !ui.preview_pending;
            if settled || elapsed_since(auto.mp_stage_t, now) > 30.0 {
                let ms = auto
                    .mp_preview_t
                    .map(|t| t.elapsed().as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                info!(
                    "OW map perf click end preview: {:.1} ms ({} ways)",
                    ms,
                    ui.rail.ways.len()
                );
                map_timing(&format!("preview settled after end click in {:.1} ms", ms));
                auto.mp_stage_t = Some(now);
                auto.mp_stage = 11;
            }
        }
        11 => {
            // Click a different train; the full screen must rebuild.
            let n = trains.trains.len();
            if n > 1 {
                settings.selected_train = (settings.selected_train + 1) % n;
            }
            ui.dirty_text = true;
            dirty.0 = true;
            auto.mp_stage_t = Some(now);
            auto.mp_stage = 12;
        }
        12 => {
            if !dirty.0 {
                let ms = elapsed_since(auto.mp_stage_t, now) * 1000.0;
                info!("OW map perf click train: {:.1} ms to rebuilt screen", ms);
                map_timing(&format!("click train screen rebuilt in {:.1} ms", ms));
                // Station-only search check: a matching name and a name with
                // no match (which must fall back to the nearest stations).
                let query = std::env::var("OW_MAP_SEARCH")
                    .ok()
                    .filter(|q| !q.trim().is_empty())
                    .unwrap_or_else(|| "stirling".to_string());
                ui.search_query = query;
                let t = std::time::Instant::now();
                let changed = start_search(ui, net);
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                info!(
                    "OW map perf search '{}': {:.2} ms changed={} results={} note='{}' error='{}'",
                    ui.search_query,
                    ms,
                    changed,
                    ui.search_results
                        .iter()
                        .map(|r| format!("{} [{}]", r.name, r.display_name))
                        .collect::<Vec<_>>()
                        .join(" | "),
                    ui.search_note,
                    ui.search_error
                );
                map_timing(&format!(
                    "search '{}' initial {:.2} ms: {} result(s), note '{}', error '{}'",
                    ui.search_query,
                    ms,
                    ui.search_results.len(),
                    ui.search_note,
                    ui.search_error
                ));
                auto.mp_stage_t = Some(now);
                auto.mp_stage = 13;
            } else if elapsed_since(auto.mp_stage_t, now) > 10.0 {
                map_timing("click train timed out");
                auto.mp_stage = 13;
            }
        }
        13 => {
            let waiting = ui.search_note.contains("Searching")
                || ui.search_note.contains("while other stations load");
            if !waiting || elapsed_since(auto.mp_stage_t, now) > 25.0 {
                let ms = elapsed_since(auto.mp_stage_t, now) * 1000.0;
                info!(
                    "OW map perf search '{}' settled: {:.0} ms results={} note='{}' error='{}'",
                    ui.search_query,
                    ms,
                    ui.search_results
                        .iter()
                        .map(|r| format!("{} [{}]", r.name, r.display_name))
                        .collect::<Vec<_>>()
                        .join(" | "),
                    ui.search_note,
                    ui.search_error
                );
                map_timing(&format!(
                    "search '{}' settled after {:.0} ms: {} result(s), note '{}', error '{}'",
                    ui.search_query,
                    ms,
                    ui.search_results.len(),
                    ui.search_note,
                    ui.search_error
                ));
                ui.search_query = "zzzz no such station".to_string();
                let t = std::time::Instant::now();
                let changed = start_search(ui, net);
                let ms2 = t.elapsed().as_secs_f64() * 1000.0;
                info!(
                    "OW map perf search '{}': {:.2} ms changed={} results={} note='{}' error='{}'",
                    ui.search_query,
                    ms2,
                    changed,
                    ui.search_results
                        .iter()
                        .map(|r| format!("{} [{}]", r.name, r.display_name))
                        .collect::<Vec<_>>()
                        .join(" | "),
                    ui.search_note,
                    ui.search_error
                );
                map_timing(&format!(
                    "search '{}' {:.2} ms: {} result(s), note '{}', error '{}'",
                    ui.search_query,
                    ms2,
                    ui.search_results.len(),
                    ui.search_note,
                    ui.search_error
                ));
                ui.search_query.clear();
                ui.search_results.clear();
                ui.search_note.clear();
                ui.search_error.clear();
                map_timing("perf complete");
                auto.mp_stage_t = Some(now);
                auto.mp_stage = 14;
            }
        }
        14 => {
            if elapsed_since(auto.mp_stage_t, now) > 0.2 {
                exit.write(AppExit::Success);
            }
        }
        _ => {}
    }
}

fn elapsed_since(t: Option<std::time::Instant>, now: std::time::Instant) -> f64 {
    t.map(|t| now.duration_since(t).as_secs_f64())
        .unwrap_or(0.0)
}

/// Proof capture of the choose-route map. Set `OW_MAP_SHOT` to a folder; the
/// game opens the Open World map screen, waits for the map to settle, writes
/// `map.png` there and exits. Optional `OW_MAP_ZOOM` sets the map zoom so the
/// label layout can be checked at a given scale.
pub fn map_shot_tick(
    mut auto: ResMut<AutoShots>,
    mut ui: ResMut<OpenWorldUi>,
    painter: Res<MapPainter>,
    base: Res<MapBasemap>,
    net: Res<NetClient>,
    mut settings: ResMut<Settings>,
    trains: Res<TrainCatalog>,
    time: Res<Time>,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
    mut screen: ResMut<crate::menu::MenuScreen>,
    mut dirty: ResMut<crate::menu::MenuDirty>,
) {
    if auto.map_perf {
        map_perf_tick(
            &mut auto,
            &mut ui,
            &painter,
            &base,
            &net,
            &mut settings,
            &trains,
            &time,
            &mut exit,
            &mut screen,
            &mut dirty,
        );
        return;
    }
    if auto.map_dir.is_empty() {
        return;
    }
    // Open the choose-route map first, and wait until the menu has rebuilt
    // the map screen before counting frames for the shot.
    if *screen != crate::menu::MenuScreen::OpenWorldMap {
        *screen = crate::menu::MenuScreen::OpenWorldMap;
        dirty.0 = true;
        return;
    }
    auto.map_frames += 1;
    if auto.map_frames == 1 {
        auto.map_open_at = Some(std::time::Instant::now());
        super::timing("map screen opened");
        super::map::map_timing("map screen opened");
    }
    if auto.map_frames == 1 {
        if let Ok(z) = std::env::var("OW_MAP_ZOOM") {
            if let Ok(z) = z.trim().parse::<f64>() {
                ui.view.zoom = z.clamp(super::map::MIN_ZOOM, super::map::MAX_ZOOM);
            }
        }
        if std::env::var_os("OW_MAP_VIEW").is_some() {
            let lat = std::env::var("OW_MAP_LAT")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(56.1535);
            let lon = std::env::var("OW_MAP_LON")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(-3.9505);
            ui.view.center =
                super::map::clamp_center(super::map::lonlat_to_merc(lon, lat), ui.view.span());
        } else {
            ui.view.center = super::map::clamp_center(ui.view.center, ui.view.span());
        }
    }
    if auto.map_pick && auto.map_frames == 4 {
        let from = env_lat_lon("OW_MAP_FROM", LatLon::new(56.1180, -3.9360));
        let to = env_lat_lon("OW_MAP_TO", LatLon::new(56.1880, -3.9650));
        ui.set_point(super::map::PickTarget::Start, from);
        ui.set_point(super::map::PickTarget::End, to);
        super::timing(&format!(
            "pick start {:.4},{:.4} and end {:.4},{:.4}",
            from.lat, from.lon, to.lat, to.lon
        ));
    }
    // With OW_MAP_PICK the shot waits until the route preview is ready (the
    // START DRIVING button is enabled) or has failed.
    let preview_done = !auto.map_pick
        || matches!(
            ui.preview,
            super::map::PreviewState::Ready(_) | super::map::PreviewState::Failed(_)
        );
    if auto.map_pick && !auto.map_ready_logged {
        match &ui.preview {
            super::map::PreviewState::Ready(plan) => {
                auto.map_ready_logged = true;
                let ms = auto
                    .map_open_at
                    .map(|t| t.elapsed().as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                super::timing(&format!(
                    "START DRIVING enabled {:.0} ms after map open ({:.2} km, can_drive {})",
                    ms,
                    plan.length_km(),
                    plan.can_drive()
                ));
                super::map::map_timing(&format!(
                    "START DRIVING enabled {:.0} ms after map open",
                    ms
                ));
                eprintln!(
                    "OW_PROOF_MAP_READY ms={:.0} length_km={:.2} can_drive={}",
                    ms,
                    plan.length_km(),
                    plan.can_drive()
                );
            }
            super::map::PreviewState::Failed(message) => {
                auto.map_ready_logged = true;
                let ms = auto
                    .map_open_at
                    .map(|t| t.elapsed().as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                super::timing(&format!(
                    "preview stopped after {:.0} ms with message: {message}",
                    ms
                ));
                eprintln!("OW_PROOF_MAP_FAILED ms={:.0} message={message}", ms);
            }
            _ => {}
        }
    }
    // Give the map rail overlay time to arrive from the network (it is
    // fetched off the UI thread), up to a few minutes at menu frame rate.
    // Low zoom levels do not fetch the rail overlay (the painter hides it
    // below zoom 4), so there is nothing to wait for there.
    let rail_waiting = ui.view.zoom >= 8.5
        && ui.rail.ways.is_empty()
        && ui.rail_error.is_empty()
        && auto.map_frames < 15000
        && !(auto.map_pick
            && preview_done
            && auto
                .map_open_at
                .map(|t| t.elapsed().as_secs_f32() > 4.0)
                .unwrap_or(false));
    if (!ui.rail.ways.is_empty() || ui.view.zoom < 8.5) && auto.map_rail_at.is_none() {
        auto.map_rail_at = Some(std::time::Instant::now());
    }
    // The map image is painted on a worker thread: wait 1.5 s after the rail
    // overlay arrives so the saved shot shows the finished image.
    let painted = auto
        .map_rail_at
        .map(|t| t.elapsed().as_secs_f32() > 1.5)
        .unwrap_or(false);
    if auto.map_frames >= 90 && !rail_waiting && painted && preview_done && !auto.map_requested {
        super::timing("map shot saved");
        auto.map_requested = true;
        let path = std::path::PathBuf::from(&auto.map_dir).join("map.png");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        info!("Open World auto: saving map {}", path.display());
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
    }
    if auto.map_requested {
        auto.map_done += 1;
        if auto.map_done >= 8 {
            exit.write(AppExit::Success);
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
    if !auto.active || *state.get() != crate::AppState::Menu {
        return;
    }
    if !auto.started {
        auto.started = true;
        let from = auto.from;
        let to = auto.to;
        let from_name = auto.from_name.clone();
        let to_name = auto.to_name.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        auto.route_plan = Some(std::sync::Mutex::new(rx));
        let spawned = std::thread::Builder::new()
            .name("ow-auto-route-plan".into())
            .spawn(move || {
                let _ = tx.send(plan_auto_route(from, to, &from_name, &to_name));
            });
        if let Err(error) = spawned {
            auto.route_plan = None;
            error!("Open World auto: could not start route planning worker: {error}");
        }
        return;
    }
    let received = {
        let Some(receiver) = auto.route_plan.as_ref() else {
            return;
        };
        match receiver.lock() {
            Ok(receiver) => Ok(receiver.try_recv()),
            Err(error) => Err(error.to_string()),
        }
    };
    let plan = match received {
        Ok(Ok(Ok(plan))) => plan,
        Ok(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
        Ok(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
            auto.route_plan = None;
            error!("Open World auto: route planning worker stopped without a result");
            return;
        }
        Ok(Ok(Err(error))) => {
            auto.route_plan = None;
            error!("Open World auto: route planning failed: {error}");
            return;
        }
        Err(error) => {
            auto.route_plan = None;
            error!("Open World auto: could not receive route plan: {error}");
            return;
        }
    };
    auto.route_plan = None;
    let from = auto.from;
    let to = auto.to;
    let from_name = auto.from_name.clone();
    let to_name = auto.to_name.clone();
    info!(
        "Open World auto: plan {:.2} km, {} station(s), start snap {:.2} m, end snap {:.2} m",
        plan.length_m / 1000.0,
        plan.stations.len(),
        plan.start_snap_m,
        plan.end_snap_m
    );
    ui.start = Some(PlacePoint {
        picked: from,
        snapped: plan.start,
        name: from_name,
        snap_m: plan.start_snap_m,
    });
    ui.end = Some(PlacePoint {
        picked: to,
        snapped: plan.end,
        name: to_name,
        snap_m: plan.end_snap_m,
    });
    ui.preview = PreviewState::Ready(plan);
    *kind = SessionKind::OpenWorld;
    next.set(crate::AppState::Loading);
}

fn plan_auto_route(
    from: LatLon,
    to: LatLon,
    from_name: &str,
    to_name: &str,
) -> Result<RoutePlan, String> {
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
    let nwr_plan = super::nwr::find_nwr_zip().and_then(|path| {
        let started = std::time::Instant::now();
        match super::nwr::plan_route_indexed(
            &path,
            from,
            to,
            from_name,
            to_name,
            Vec::new(),
            None,
        ) {
            Ok(indexed) => {
                info!(
                    "Open World auto: route planned from NWR index in {:.2} s, read {} of {} links, {:.2} km",
                    started.elapsed().as_secs_f32(),
                    indexed.links_loaded,
                    indexed.links_total,
                    indexed.total_length_m / 1000.0
                );
                Some(indexed.plan)
            }
            Err(error) => {
                warn!("Open World auto: NWR route plan failed: {error}");
                None
            }
        }
    });
    let plan = if let Some(plan) = nwr_plan {
        plan
    } else {
        let (rail, cached) = fetch::fetch_rail_for_auto(bbox, FetchPurpose::Preview);
        let rail = rail.map_err(|error| format!("rail fetch failed: {error}"))?;
        info!(
            "Open World auto: fallback rail data from {}",
            if cached { "cache" } else { "network" }
        );
        plan_route(&rail, from, to, from_name, to_name)
            .map_err(|error| format!("route plan failed: {}", error.message(from_name, to_name)))?
    };
    Ok(plan)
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

fn write_site_report(
    path: &str,
    alignment: &super::route_build::Alignment,
    track: &crate::route::TrackPath,
    data: &OwData,
) {
    use super::route_build::AlignStructureKind;
    let mut sites = Vec::new();
    let mut add = |_id: String, kind: &str, name: &str, s: f32, extent: [f32; 3], ground: f32| {
        let len = alignment.length_m;
        let smp = track.sample(s.clamp(0.0, len));
        let r = smp.right();
        let fwd = Vec3::new(r.z, 0.0, -r.x);
        let lat = alignment.origin.lat + (smp.position.z as f64) / 111320.0;
        let lon = alignment.origin.lon
            + (smp.position.x as f64)
                / (111320.0 * alignment.origin.lat.to_radians().cos().max(0.2));
        let id = format!("{kind}_{lat:.5}_{lon:.5}");
        sites.push(serde_json::json!({
            "id": id, "kind": kind, "name": name, "s": s,
            "x": smp.position.x, "y": smp.position.y, "z": smp.position.z,
            "lat": lat, "lon": lon,
            "rx": r.x, "rz": r.z, "fx": fwd.x, "fz": fwd.z,
            "extent": extent, "ground": ground
        }));
    };
    for (i, st) in alignment.structures.iter().enumerate() {
        let s = (st.s0 + st.s1) * 0.5;
        let smp = track.sample(s.clamp(0.0, alignment.length_m));
        let kind = match st.kind {
            AlignStructureKind::Bridge => "bridge",
            AlignStructureKind::Tunnel => "tunnel",
            AlignStructureKind::Cutting => "cutting",
            AlignStructureKind::Embankment => "embankment",
        };
        let ground = if st.kind == AlignStructureKind::Bridge {
            smp.position.y - st.height_m
        } else {
            smp.position.y
        };
        add(
            format!("{kind}_{i}"),
            kind,
            &st.name,
            s,
            [st.s1 - st.s0, 8.5, st.height_m],
            ground,
        );
    }
    for (i, pf) in data.features.platforms.iter().enumerate() {
        let smp = track.sample(pf.s.clamp(0.0, alignment.length_m));
        add(
            format!("platform_{i}"),
            "platform",
            "",
            pf.s,
            [pf.radius * 2.0, pf.radius * 2.0, 0.0],
            smp.position.y,
        );
    }
    let mut sw = 0usize;
    for rail in &data.features.rails {
        if !rail.connector || rail.points.is_empty() {
            continue;
        }
        let a = rail.points.first().copied().unwrap_or(Vec2::ZERO);
        let b = rail.points.last().copied().unwrap_or(a);
        let c = (a + b) * 0.5;
        let mut best = (f32::INFINITY, 0.0f32);
        for smp in &alignment.samples {
            let dv = smp.local - c;
            let d = dv.dot(dv);
            if d < best.0 {
                best = (d, smp.s_m);
            }
        }
        let smp = track.sample(best.1.clamp(0.0, alignment.length_m));
        add(
            format!("switch_{sw}"),
            "switch",
            "",
            best.1,
            [a.distance(b), 4.0, 0.0],
            smp.position.y,
        );
        sw += 1;
    }
    let body = serde_json::json!({
        "route": data.route_name,
        "base_elev_m": alignment.base_elev_m,
        "sites": sites
    });
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(
        path,
        serde_json::to_string_pretty(&body).unwrap_or_default(),
    );
}

fn from_track_length(smp: &crate::route::TrackSample, world: Vec2) -> f32 {
    Vec2::new(smp.position.x, smp.position.z).distance(world)
}

fn dir_for(name: &str) -> std::path::PathBuf {
    let dir = std::env::var("OW_AUTO_DIR").unwrap_or_else(|_| "proof".into());
    std::path::PathBuf::from(dir).join(format!("{name}.png"))
}

/// True when every chunk covering `from..=to` along the line is installed.
/// A shot waits for this, so a teleport to a far point never grabs an empty
/// frame before the streamer has built the ground and track there.
fn chunks_installed(data: &OwData, len: f32, from: f32, to: f32) -> bool {
    let first = (from.max(0.0) / CHUNK_LEN_M).floor() as i32;
    let last = (to.clamp(0.0, (len - 0.01).max(0.0)) / CHUNK_LEN_M).floor() as i32;
    (first..=last).all(|i| data.chunks.contains(&i))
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
    // Drive-perf mode: move the train at line speed for a fixed time, pose a
    // moving driver's-eye camera, log every frame time and print the summary.
    if auto.active && auto.perf_seconds > 0.0 {
        let Some(alignment) = data.alignment.as_ref() else {
            return;
        };
        let now = std::time::Instant::now();
        if !auto.perf_started {
            state.s_front = auto
                .perf_start_s
                .clamp(1.0, (alignment.length_m - 5.0).max(1.0));
            if auto.perf_chase {
                rig.mode = CameraMode::Chase;
                rig.chase_yaw = 0.35;
                rig.chase_pitch = 0.12;
                rig.chase_distance = 22.0;
            } else {
                let smp = track.sample(state.s_front);
                let look = track.sample((state.s_front + 140.0).clamp(0.0, alignment.length_m));
                let eye = smp.position + Vec3::new(0.0, 3.0, 0.0) - smp.right() * 0.62;
                aim_free(&mut rig, eye, look.position + Vec3::new(0.0, 2.6, 0.0));
            }
            auto.playing_frames += 1;
            if auto.playing_frames >= 20 {
                auto.perf_started = true;
                auto.perf_prev = Some(now);
                auto.perf_speed = if auto.perf_kmh > 1.0 {
                    auto.perf_kmh / 3.6
                } else {
                    (alignment.maxspeed_kmh.unwrap_or(120.0) as f32).clamp(20.0, 200.0) / 3.6
                };
                state.speed_mps = auto.perf_speed;
                info!(
                    "Open World perf start: s {:.0} km/h {:.0} seconds {:.0}",
                    state.s_front,
                    auto.perf_speed * 3.6,
                    auto.perf_seconds
                );
            }
            auto.last_frame = Some(now);
            return;
        }
        if let Some(prev) = auto.perf_prev {
            let ms = prev.elapsed().as_secs_f64() * 1000.0;
            let dt = ms / 1000.0;
            auto.perf_elapsed += dt as f32;
            state.s_front += auto.perf_speed * dt as f32;
            state.speed_mps = auto.perf_speed;
            let len = alignment.length_m;
            auto.perf_times.push(ms);
            let n = auto.perf_times.len();
            info!(
                "Open World perf frame {} {:.2} ms s {:.0} stream {:.2} ms pieces {}",
                n, ms, state.s_front, data.stream_ms, data.stream_pieces
            );
            let s = state.s_front.clamp(1.0, (len - 5.0).max(1.0));
            if !auto.perf_chase {
                // Driver's eye view just ahead of the train front: 3 m above
                // rail level, left of the centre line, looking along the
                // line. Placing it at the train's own s looks into the cab.
                let eye_s = (s + 30.0).clamp(0.0, len);
                let smp = track.sample(eye_s);
                let look = track.sample((eye_s + 140.0).clamp(0.0, len));
                let eye = smp.position + Vec3::new(0.0, 3.0, 0.0) - smp.right() * 0.62;
                aim_free(&mut rig, eye, look.position + Vec3::new(0.0, 2.6, 0.0));
            }
            while auto.perf_shot_next < auto.perf_shot_at.len()
                && auto.perf_elapsed >= auto.perf_shot_at[auto.perf_shot_next]
            {
                let at = auto.perf_shot_at[auto.perf_shot_next];
                let path = std::path::PathBuf::from(&auto.perf_shot_dir)
                    .join(format!("perf_{:03}s.png", at as u32));
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                info!("Open World perf: saving shot {}", path.display());
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path));
                auto.perf_shot_next += 1;
            }
            let extra = if auto.perf_shot_at.is_empty() {
                0.0
            } else {
                4.0
            };
            let done =
                auto.perf_elapsed >= auto.perf_seconds + extra || state.s_front >= len - 20.0;
            auto.perf_prev = Some(now);
            if done {
                let mut sorted = auto.perf_times.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let n = sorted.len().max(1);
                let avg: f64 = sorted.iter().sum::<f64>() / n as f64;
                let worst = sorted[n - 1];
                let p95_idx = (((n as f64 * 0.95).ceil() as usize).saturating_sub(1)).min(n - 1);
                let p95 = sorted[p95_idx];
                let over33 = sorted.iter().filter(|v| **v > 33.0).count();
                let over50 = sorted.iter().filter(|v| **v > 50.0).count();
                info!(
                    "Open World perf result: frames {} avg {:.2} ms worst {:.2} ms p95 {:.2} ms over33 {} over50 {} s {:.0}..{:.0} km/h {:.0}",
                    n,
                    avg,
                    worst,
                    p95,
                    over33,
                    over50,
                    auto.perf_start_s,
                    state.s_front,
                    auto.perf_speed * 3.6
                );
                exit.write(AppExit::Success);
            }
        }
        auto.last_frame = Some(now);
        return;
    }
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
    if !auto.active
        || auto.shots.is_empty()
        || auto.saved as usize >= auto.shots.len()
        || auto.shot >= auto.shots.len()
    {
        if auto.active
            && (auto.saved as usize >= auto.shots.len() || auto.shot >= auto.shots.len())
            && !auto.shots.is_empty()
        {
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
    // Perf mode: run a fixed number of playing frames, log the average frame
    // time and exit without taking shots.
    if auto.perf_frames > 0 && auto.playing_frames >= auto.perf_frames {
        let avg = auto.time_sum_ms / auto.time_frames.max(1) as f64;
        info!(
            "Open World perf: frame avg {:.1} ms over {} frames",
            avg, auto.time_frames
        );
        exit.write(AppExit::Success);
        return;
    }
    // Give the streamer and the shaders a moment to settle.
    if auto.playing_frames % 10 == 1 {
        info!("Open World auto: playing frame {}", auto.playing_frames);
    }
    let Some(alignment) = data.alignment.as_ref() else {
        return;
    };
    if !auto.report_written {
        if let Ok(path) = std::env::var("OW_AUTO_SITE_REPORT") {
            auto.report_written = true;
            write_site_report(&path, alignment, &track, &data);
            if std::env::var_os("OW_AUTO_REPORT_ONLY").is_some() {
                if !auto.report_sent {
                    auto.report_sent = true;
                    info!("Open World auto: site report written to {path}");
                    exit.write(AppExit::Success);
                }
                return;
            }
        } else {
            auto.report_written = true;
        }
    }
    if auto.playing_frames < 12 {
        return;
    }
    let shot = auto.shots[auto.shot].clone();
    let s_max = (alignment.length_m - 5.0).max(1.0);
    let s_raw = if shot.frac > 0.0 {
        shot.frac * alignment.length_m
    } else {
        shot.s
    };
    let s = s_raw.clamp(1.0, s_max);
    // Move the train to the shot position first, then wait for the chunks
    // the view needs before posing and saving. Waiting here (before the
    // settle counter) keeps a hide-layer proof run from grabbing the sky
    // before the ground and track exist.
    match shot.mode {
        ShotMode::Driver | ShotMode::Chase | ShotMode::Lineside => {
            state.s_front = s;
            let (from, to) = match shot.mode {
                ShotMode::Driver => (s, s + 150.0),
                ShotMode::Chase => (s - 60.0, s + 90.0),
                _ => (s - 30.0, s + 120.0),
            };
            if !chunks_installed(&data, alignment.length_m, from, to) {
                return;
            }
        }
        _ => {}
    }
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
        ShotMode::Lineside => {
            // Lineside view: stand beside the line, a little to the side and
            // above the rail, looking along the track toward `s`. This shows
            // a turnout split from the side without using the cab view.
            state.s_front = s;
            let len = alignment.length_m;
            let smp = track.sample(s.clamp(0.0, len));
            let side = std::env::var("OW_AUTO_LINESIDE_SIDE")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| *v != 0.0)
                .unwrap_or(1.0)
                .signum();
            let right = smp.right();
            let dist = std::env::var("OW_AUTO_LINESIDE_DIST")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| (1.0..=80.0).contains(v))
                .unwrap_or(24.0);
            let height = std::env::var("OW_AUTO_LINESIDE_HEIGHT")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| (-20.0..=80.0).contains(v))
                .unwrap_or(7.5);
            let ahead_m = std::env::var("OW_AUTO_LINESIDE_AHEAD")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| (2.0..=600.0).contains(v))
                .unwrap_or(26.0);
            let look_h = std::env::var("OW_AUTO_LINESIDE_LOOK_H")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| (-20.0..=40.0).contains(v))
                .unwrap_or(0.8);
            let eye = smp.position + right * (side * dist) + Vec3::Y * height;
            let ahead = track.sample((s + ahead_m).clamp(0.0, len));
            let look = ahead.position + Vec3::Y * look_h;
            info!(
                "Open World auto: lineside s {:.0} side {:.0} dist {:.0} height {:.0} eye {:?} look {:?}",
                s, side, dist, height, eye, look
            );
            aim_free(&mut rig, eye, look);
        }
        ShotMode::Site(i) => {
            let Some(v) = auto.site_views.get(i).cloned() else {
                return;
            };
            // Keep the train clear of a close site view; the streamer still
            // loads the chunks around the site camera.
            state.s_front = (s - 60.0).clamp(1.0, (alignment.length_m - 5.0).max(1.0));
            aim_free(&mut rig, Vec3::from_array(v.eye), Vec3::from_array(v.look));
            info!(
                "Open World auto: site view {} eye {:?} look {:?}",
                v.name, v.eye, v.look
            );
        }
        ShotMode::TreeLine => {
            // Move the train so the streamer loads the chunks around the wood.
            state.s_front = s;
            let len = alignment.length_m;
            // Pick the largest wood, orchard or scrub area ahead of the train;
            // the view is from above the track just before it, so the eye is
            // always in open air and the trees are seen along the line.
            // Pick a wood beside the line ahead of the train and aim at the
            // point of that wood which is nearest to the track: the trees
            // fill the view and the chunk streamer has them loaded.
            let xy = |q: Vec2, shift: Vec2| Vec3::new(q.x + shift.x, 0.0, q.y + shift.y);
            let on_water = |p: Vec2| {
                data.features.water_areas.iter().any(|w| {
                    super::mesh::point_in_poly(p, &w.outline)
                        || w.outline
                            .iter()
                            .map(|q| q.distance(p))
                            .fold(f32::INFINITY, f32::min)
                            < 25.0
                })
            };
            let mut best: Option<(f32, f32, Vec3)> = None;
            for a in &data.features.areas {
                if !matches!(
                    a.kind,
                    super::corridor::AreaKind::Wood | super::corridor::AreaKind::Orchard
                ) {
                    continue;
                }
                if a.radius < 25.0 {
                    continue;
                }
                let ts = a.s.clamp(0.0, len);
                if ts < s + 150.0 || ts > s + 1100.0 {
                    continue;
                }
                let shift = super::mesh::frame_shift(alignment, &track, ts);
                // Nearest outline vertex to the track inside the window.
                let mut near: Option<(f32, f32, Vec3)> = None;
                for q in a.outline.iter().step_by((a.outline.len() / 48).max(1)) {
                    let mut dmin = f32::INFINITY;
                    let mut sm = 0.0f32;
                    for smp in alignment.samples.iter().step_by(4) {
                        let d = (smp.local + shift - *q).length();
                        if d < dmin {
                            dmin = d;
                            sm = smp.s_m;
                        }
                    }
                    if !(16.0..=120.0).contains(&dmin) || sm < s + 150.0 || sm > s + 1100.0 {
                        continue;
                    }
                    if on_water(*q) {
                        continue;
                    }
                    if near.as_ref().is_none_or(|n| dmin < n.1) {
                        near = Some((sm, dmin, xy(*q, shift)));
                    }
                }
                if let Some((sm, d, target)) = near {
                    let key = (sm - s) * 0.05 + d * 0.01 - a.radius.min(120.0) * 0.01;
                    if best.as_ref().is_none_or(|b| key < b.0) {
                        best = Some((key, sm, target));
                    }
                }
            }
            let (ts, target) = best.map(|b| (b.1, Some(b.2))).unwrap_or((s + 300.0, None));
            // Standing above the line clears cuttings and bridges; looking
            // level at the wood shows the crowns against the sky.
            let eye_s = (ts - 90.0).clamp(0.0, len);
            let eye = track.sample(eye_s).position + Vec3::Y * 42.0;
            let look = match target {
                Some(t) => Vec3::new(t.x, eye.y - 4.0, t.z),
                None => track.sample(ts.clamp(0.0, len)).position + Vec3::Y * 30.0,
            };
            info!(
                "Open World auto: tree view eye {:?} look {:?} area s {:.0}",
                eye, look, ts
            );
            aim_free(&mut rig, eye, look);
        }
        ShotMode::Water => {
            // Find the largest still water area (lake, pond, reservoir) ahead
            // and move the train so the streamer loads the chunks around it.
            let len = alignment.length_m;
            let mut pick: Option<(f32, f32, Vec2, f32, Vec<Vec2>)> = None;
            for w in &data.features.water_areas {
                if !matches!(
                    w.kind,
                    super::corridor::WaterKind::Lake
                        | super::corridor::WaterKind::Pond
                        | super::corridor::WaterKind::Reservoir
                        | super::corridor::WaterKind::Basin
                ) {
                    continue;
                }
                if w.radius < 12.0 {
                    continue;
                }
                let ts = w.s.clamp(0.0, len);
                let score = w.radius - (ts - s).abs() * 0.004;
                if pick.as_ref().is_none_or(|b| score > b.0) {
                    pick = Some((
                        score,
                        ts,
                        super::mesh::centroid(&w.outline),
                        w.radius,
                        w.outline.clone(),
                    ));
                }
            }
            let Some((_, ts, c_local, w_radius, outline)) = pick else {
                auto.stall += 1;
                if auto.stall > 240 {
                    auto.shot += 1;
                    auto.frames_in_shot = 0;
                    auto.requested = false;
                    auto.stall = 0;
                }
                return;
            };
            state.s_front = ts;
            let shift = super::mesh::frame_shift(alignment, &track, ts);
            let poly: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
            let target = Vec2::new(c_local.x + shift.x, c_local.y + shift.y);
            info!(
                "Open World auto: water pick s {:.0} radius {:.0} target {:?}",
                ts, w_radius, target
            );
            // The flat receiver of that water body, once its chunk is loaded.
            let mut best: Option<(f32, Vec3, f32, f32)> = None;
            for recs in data.receivers.values() {
                for r in recs {
                    if r.kind != 0 {
                        continue;
                    }
                    // Only the water body that actually contains the target,
                    // and of those the smallest, so a big river does not
                    // swallow a small pond.
                    let dx = (target.x - r.centre.x).abs();
                    let dz = (target.y - r.centre.z).abs();
                    if dx > r.half_w * 0.85 || dz > r.half_h * 0.85 {
                        continue;
                    }
                    let area = r.half_w * r.half_h;
                    if best.as_ref().is_none_or(|b| area < b.0) {
                        best = Some((area, r.centre, r.half_w, r.half_h));
                    }
                }
            }
            let Some((_, c, half_w, half_h)) = best else {
                auto.stall += 1;
                if auto.stall > 120 {
                    auto.shot += 1;
                    auto.frames_in_shot = 0;
                    auto.requested = false;
                    auto.stall = 0;
                }
                return;
            };
            // Stand over the water on the side away from the sun, looking
            // across it toward the sun: Fresnel reflection and glitter show.
            let view_dir = sky
                .as_ref()
                .map(|s| super::sky::sun_azimuth(s))
                .unwrap_or(Vec2::Y);
            let extent = half_w.min(half_h);
            // Find an interior anchor near the bounding-box centre. The
            // receiver box can span land on a curved loch, so the eye must
            // stay inside the real outline, then step back from the shore on
            // the side away from the sun and look across the water toward it.
            let inside = |p: Vec2| super::mesh::point_in_poly(p, &poly);
            let box_centre = Vec2::new(c.x, c.z);
            let mut anchor = box_centre;
            if !inside(anchor) {
                let mut best_d = f32::INFINITY;
                for iy in 0..=12 {
                    for ix in 0..=12 {
                        let q = Vec2::new(
                            c.x - half_w + 2.0 * half_w * ix as f32 / 12.0,
                            c.z - half_h + 2.0 * half_h * iy as f32 / 12.0,
                        );
                        if inside(q) {
                            let d = (q - box_centre).length_squared();
                            if d < best_d {
                                best_d = d;
                                anchor = q;
                            }
                        }
                    }
                }
            }
            let mut back = 0.0f32;
            for step in 1..=24 {
                let d = step as f32 * 5.0;
                if inside(anchor - view_dir * d) {
                    back = d;
                } else {
                    break;
                }
            }
            let mut fwd = 0.0f32;
            for step in 1..=24 {
                let d = step as f32 * 5.0;
                if inside(anchor + view_dir * d) {
                    fwd = d;
                } else {
                    break;
                }
            }
            let lift = (back - 4.0).max(0.0).min(60.0);
            let height = 3.0 + (extent * 0.08).min(4.0);
            let ahead = (fwd - 3.0).max(6.0).min(120.0);
            let eye = Vec3::new(
                anchor.x - view_dir.x * lift,
                c.y + height,
                anchor.y - view_dir.y * lift,
            );
            let look = Vec3::new(
                anchor.x + view_dir.x * ahead,
                c.y + 0.4,
                anchor.y + view_dir.y * ahead,
            );
            let area = half_w * half_h;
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
