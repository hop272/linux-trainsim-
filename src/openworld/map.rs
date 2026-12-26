//! Map projection, view state and the CPU map painter for Open World Mode.
//!
//! The map uses Web Mercator. Pan and zoom change only the view; the painter
//! redraws the map image (Natural Earth land, lakes and borders plus OSM
//! railways, stations, the chosen route and pins) into a small RGBA image.

use bevy::prelude::*;
use std::sync::Arc;

use crate::openworld::basemap::Basemap;
use crate::openworld::graph::RoutePlan;
use crate::openworld::map_data::{Bbox, RailData, RailWay, SearchResult};
use crate::openworld::{LatLon, PlacePoint};

pub type PreviewKey = (i64, i64, i64, i64, i64);

/// Message shown while the rail tiles for a route are being fetched.
pub const NEED_DATA_PREFIX: &str = "getting data for this area";
/// Message shown only after an area was fetched and has no railway.
pub const NO_RAIL_DATA_PREFIX: &str = "no railway data for this area";

pub struct PreviewJob {
    pub key: PreviewKey,
    pub from: LatLon,
    pub to: LatLon,
    pub start_name: String,
    pub end_name: String,
    pub rail: RailData,
    /// Tiles that the straight line between the points crosses.
    pub line: Vec<Bbox>,
    /// Tiles beside the line, tried when a cached route is not found on the
    /// line tiles alone.
    pub rest: Vec<Bbox>,
}

pub struct PreviewResult {
    pub key: PreviewKey,
    pub result: Result<RoutePlan, String>,
    pub elapsed_ms: f32,
    pub ways: usize,
}

/// Menu route preview planner. Planning runs on a worker thread so the map
/// and menu stay responsive while a long route is worked out. The worker
/// reads cached rail tiles from disk itself and never fetches the network:
/// the route is planned from cached OSM rails only.
#[derive(Resource)]
pub struct PreviewPlanner {
    tx: std::sync::mpsc::Sender<PreviewJob>,
    rx: std::sync::Mutex<std::sync::mpsc::Receiver<PreviewResult>>,
}

impl PreviewPlanner {
    /// Build a planner around a custom planning function. Used by tests to
    /// prove that a slow or failed plan never blocks the UI thread.
    pub fn spawn_with<F>(work: F) -> Self
    where
        F: Fn(&PreviewJob) -> Result<RoutePlan, String> + Send + 'static,
    {
        let (tx, job_rx) = std::sync::mpsc::channel::<PreviewJob>();
        let (result_tx, result_rx) = std::sync::mpsc::channel::<PreviewResult>();
        let _ = std::thread::Builder::new()
            .name("ow-preview-plan".to_string())
            .spawn(move || {
                for job in job_rx {
                    let started = std::time::Instant::now();
                    let ways = job.rail.ways.len();
                    let result = work(&job);
                    crate::openworld::proof_load(
                        "route.plan",
                        &format!(
                            "{}, {:.5},{:.5}",
                            job.start_name, job.from.lat, job.from.lon
                        ),
                        &format!("{}, {:.5},{:.5}", job.end_name, job.to.lat, job.to.lon),
                        started,
                        match &result {
                            Ok(plan) => Ok(format!(
                                "source=cached-OSM-rail-or-NWR length_km={:.2} ways_in_tiles={}",
                                plan.length_m / 1000.0,
                                ways
                            )),
                            Err(error) => {
                                Err(format!("source=cached-OSM-rail-or-NWR error={error}"))
                            }
                        },
                    );
                    let out = PreviewResult {
                        key: job.key,
                        result,
                        elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
                        ways,
                    };
                    if result_tx.send(out).is_err() {
                        break;
                    }
                }
            });
        Self {
            tx,
            rx: std::sync::Mutex::new(result_rx),
        }
    }

    pub fn submit(&self, job: PreviewJob) {
        let _ = self.tx.send(job);
    }

    pub fn poll(&self) -> Vec<PreviewResult> {
        let Ok(rx) = self.rx.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(result) = rx.try_recv() {
            out.push(result);
        }
        out
    }
}

impl FromWorld for PreviewPlanner {
    fn from_world(_world: &mut World) -> Self {
        Self::spawn_with(plan_preview_job)
    }
}

/// Worker side of route preview: load cached rail tiles from disk, try the
/// disk plan cache, then plan from cached rails (or the NWR Track Model).
/// It never sends a network request.
pub fn plan_preview_job(job: &PreviewJob) -> Result<RoutePlan, String> {
    // The plan cache key uses only rail cache file metadata, so a second
    // visit finds its plan before parsing any rail geometry.
    let tiles: Vec<Bbox> = job.line.iter().chain(job.rest.iter()).copied().collect();
    let key = crate::openworld::fetch::plan_cache_key_tiles(job.from, job.to, &tiles);
    if let Some(plan) = crate::openworld::fetch::load_cached_plan(&key) {
        map_timing("preview plan cache hit");
        return Ok(plan);
    }
    let mut rail = job.rail.clone();
    for tile in job.line.iter().chain(job.rest.iter()) {
        if !rail.covers(tile) {
            if let Some(data) = crate::openworld::fetch::load_cached_rail(*tile) {
                rail.merge(data);
            }
        }
    }
    let line_covered = job.line.iter().all(|t| rail.covers(t));
    if !line_covered {
        // The UI fetches the missing route tiles on its own and plans again
        // when they arrive. The map view does not matter.
        return Err(NEED_DATA_PREFIX.to_string());
    }
    // Cached OSM rails for the line are the fastest source; use them first.
    match crate::openworld::nwr::plan_route_from_osm(
        &rail,
        job.from,
        job.to,
        &job.start_name,
        &job.end_name,
    ) {
        Ok(plan) => {
            crate::openworld::fetch::store_cached_plan(&key, &plan);
            return Ok(plan);
        }
        Err(osm_error) => {
            // NWR Track Model is the fallback for Britain when OSM rails do
            // not connect the two points.
            match crate::openworld::nwr::plan_preview_route(
                job.from,
                job.to,
                &job.start_name,
                &job.end_name,
                &rail,
            ) {
                Ok(plan) => {
                    crate::openworld::fetch::store_cached_plan(&key, &plan);
                    Ok(plan)
                }
                Err(nwr_error) => {
                    // Try the tiles beside the straight line before saying
                    // the area has no railway data.
                    let rest_covered = job.rest.iter().all(|t| rail.covers(t));
                    if !rest_covered {
                        return Err(NEED_DATA_PREFIX.to_string());
                    }
                    if rail.ways.is_empty() {
                        return Err(NO_RAIL_DATA_PREFIX.to_string());
                    }
                    Err(if nwr_error.trim().is_empty() {
                        osm_error
                    } else {
                        nwr_error
                    })
                }
            }
        }
    }
}

pub const MAP_W: usize = 1024;
pub const MAP_H: usize = 640;
pub const MIN_ZOOM: f64 = 0.0;
pub const MAX_ZOOM: f64 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickTarget {
    Start,
    End,
}

#[derive(Debug, Clone)]
pub enum PreviewState {
    Idle,
    Loading,
    Ready(RoutePlan),
    Failed(String),
}

/// Map view: centre in normalised Web Mercator units and a zoom level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// (x, y) in 0..1 Web Mercator units, y down.
    pub center: (f64, f64),
    pub zoom: f64,
}

impl Default for View {
    fn default() -> Self {
        // Open on the area of the last route, so the map starts where the
        // player is about to drive rather than on a fixed country view.
        if let Some(v) = crate::openworld::load_last_area() {
            return v;
        }
        // First launch: fit the default corridor (Stirling to Dunblane) so
        // the map opens on the line about to be driven, not on a country
        // view.
        Self::fit_lonlat(LatLon::new(56.1195, -3.9368), LatLon::new(56.1882, -3.9645))
    }
}

/// Mercator units covered by the map image width at a zoom level. Zoom 0
/// shows the whole world; zoom 18 shows a few hundred metres.
pub fn zoom_to_span(zoom: f64) -> f64 {
    (4.0 / 2.0_f64.powf(zoom.clamp(MIN_ZOOM, MAX_ZOOM))).min(1.0)
}

pub fn span_to_zoom(span: f64) -> f64 {
    (4.0 / span.max(1e-9)).log2().clamp(MIN_ZOOM, MAX_ZOOM)
}

pub fn lonlat_to_merc(lon: f64, lat: f64) -> (f64, f64) {
    let lat = lat.clamp(-85.05112878, 85.05112878);
    let x = (lon + 180.0) / 360.0;
    let sin = lat.to_radians().sin();
    let y = 0.5 - (((1.0 + sin) / (1.0 - sin)).ln()) / (4.0 * std::f64::consts::PI);
    (x, y)
}

pub fn merc_to_lonlat(x: f64, y: f64) -> (f64, f64) {
    let lon = x * 360.0 - 180.0;
    let n = std::f64::consts::PI * (1.0 - 2.0 * y);
    let lat = n.sinh().atan().to_degrees();
    (lon, lat)
}

pub fn clamp_center(center: (f64, f64), span: f64) -> (f64, f64) {
    let half_x = (span * 0.5).min(0.5);
    // The map image height in world units depends on aspect; keep y inside
    // 0..1 with a small margin.
    let half_y = (span * 0.5).min(0.5);
    let x = if span >= 1.0 {
        0.5
    } else {
        center.0.clamp(half_x, 1.0 - half_x)
    };
    let y = center.1.clamp(half_y.min(0.5), 1.0 - half_y.min(0.5));
    (x, y)
}

impl View {
    /// A view that fits the lon/lat box (two opposite corners) with a small
    /// margin, so the whole route is on screen.
    pub fn fit_lonlat(a: LatLon, b: LatLon) -> Self {
        let (x0, y0) = lonlat_to_merc(a.lon, a.lat);
        let (x1, y1) = lonlat_to_merc(b.lon, b.lat);
        let aspect = MAP_H as f64 / MAP_W as f64;
        let need_w = ((x1 - x0).abs() * 1.20).max(1e-6);
        let need_h = ((y1 - y0).abs() * 1.20 / aspect).max(1e-6);
        let span = need_w.max(need_h).max(zoom_to_span(13.0));
        let zoom = span_to_zoom(span).clamp(7.5, 13.0);
        Self {
            center: clamp_center(((x0 + x1) * 0.5, (y0 + y1) * 0.5), zoom_to_span(zoom)),
            zoom,
        }
    }

    pub fn span(&self) -> f64 {
        zoom_to_span(self.zoom)
    }

    /// Normalised (0..1) position on the map image to lon/lat.
    pub fn lonlat_at_norm(&self, u: f64, v: f64) -> LatLon {
        let span = self.span();
        // Image aspect follows MAP_W / MAP_H.
        let aspect = MAP_H as f64 / MAP_W as f64;
        let x = self.center.0 + (u - 0.5) * span;
        let y = self.center.1 + (v - 0.5) * span * aspect;
        let (lon, lat) = merc_to_lonlat(x, y);
        LatLon::new(lat, lon)
    }

    /// lon/lat to normalised (0..1) position on the map image.
    pub fn norm_at_lonlat(&self, p: LatLon) -> (f32, f32) {
        let (x, y) = lonlat_to_merc(p.lon, p.lat);
        let span = self.span();
        let aspect = MAP_H as f64 / MAP_W as f64;
        (
            ((x - self.center.0) / span + 0.5) as f32,
            ((y - self.center.1) / (span * aspect) + 0.5) as f32,
        )
    }

    /// Move the view by a drag in normalised image units (u right, v down).
    pub fn pan_norm(&mut self, du: f64, dv: f64) {
        let span = self.span();
        let aspect = MAP_H as f64 / MAP_W as f64;
        self.center.0 -= du * span;
        self.center.1 -= dv * span * aspect;
        self.center = clamp_center(self.center, span);
    }

    /// Zoom by `delta` keeping the world point under `anchor` (normalised
    /// image position) in place.
    pub fn zoom_at(&mut self, delta: f64, anchor: Option<(f64, f64)>) {
        let before = anchor.map(|(u, v)| self.lonlat_at_norm(u, v));
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
        if let (Some(p), Some((u, v))) = (before, anchor) {
            let span = self.span();
            let aspect = MAP_H as f64 / MAP_W as f64;
            let (x, y) = lonlat_to_merc(p.lon, p.lat);
            self.center.0 = x - (u - 0.5) * span;
            self.center.1 = y - (v - 0.5) * span * aspect;
        }
        self.center = clamp_center(self.center, self.span());
    }

    /// Geodetic box visible in the map image.
    pub fn visible_bbox(&self) -> Bbox {
        let tl = self.lonlat_at_norm(0.0, 0.0);
        let br = self.lonlat_at_norm(1.0, 1.0);
        Bbox::new(br.lat, tl.lon, tl.lat, br.lon)
    }
}

/// UI state of the Open World map screen.
#[derive(Resource)]
pub struct OpenWorldUi {
    pub view: View,
    pub start: Option<PlacePoint>,
    pub end: Option<PlacePoint>,
    pub pick: Option<PickTarget>,
    pub search_query: String,
    pub search_active: bool,
    pub search_loading: bool,
    pub search_results: Vec<SearchResult>,
    pub search_marker: Option<LatLon>,
    pub search_error: String,
    /// Note shown under the search box (for example nearest-station fallback).
    pub search_note: String,
    /// Rail data for the map overlay and preview.
    pub rail: RailData,
    /// Fitted NWR rail ways near the map view, loaded off the UI thread.
    pub nwr_ways: Arc<Vec<RailWay>>,
    pub nwr_ways_key: Option<(i64, i64, i64, i64)>,
    pub nwr_ways_rx:
        Option<std::sync::Mutex<std::sync::mpsc::Receiver<((i64, i64, i64, i64), Vec<RailWay>)>>>,
    /// Spatial index for stations and track, rebuilt when `rail` changes.
    pub rail_index: crate::openworld::map_data::RailIndex,
    /// View area for which station-only seed data was already requested.
    pub stations_area: Option<(i64, i64, i64, i64)>,
    pub rail_loading: bool,
    pub rail_error: String,
    pub map_rail_key: Option<(i64, i64, i64, i64)>,
    pub map_rail_pending: bool,
    pub rail_failures: u32,
    pub last_view_change: f64,
    pub preview: PreviewState,
    pub preview_key: Option<(i64, i64, i64, i64, i64)>,
    pub preview_pending: bool,
    /// Preview stopped because the fetched area has no railway data.
    pub preview_no_rail: bool,
    /// Route tiles whose data fetch is still running.
    pub preview_fetching: Vec<(i64, i64, i64, i64)>,
    /// The preview is waiting for route tile fetches, then plans again.
    pub preview_waiting_data: bool,
    /// Start time of the current preview (for the on-screen progress line).
    pub preview_started: Option<f64>,
    pub preview_stage: String,
    pub preview_rail: RailData,
    pub single_preview: bool,
    pub status: String,
    /// UI text changed; labels need a refresh.
    pub dirty_text: bool,
    pub image_dirty: bool,
    /// Time of the last map image repaint, to keep dragging smooth.
    pub last_paint: f64,
    pub image: Option<Handle<Image>>,
    /// Map viewport rectangle in logical window pixels: (x0, y0, x1, y1).
    pub map_rect: Option<(f32, f32, f32, f32)>,
    /// (press position, last position, moved past the click threshold)
    pub dragging: Option<(Vec2, Vec2, bool)>,
    pub pins: Vec<crate::openworld::AreaPin>,
    pub credit_index: usize,
}

impl Default for OpenWorldUi {
    fn default() -> Self {
        Self {
            view: View::default(),
            start: None,
            end: None,
            pick: None,
            search_query: String::new(),
            search_active: false,
            search_loading: false,
            search_results: Vec::new(),
            search_marker: None,
            search_error: String::new(),
            search_note: String::new(),
            rail: RailData::default(),
            nwr_ways: Arc::new(Vec::new()),
            nwr_ways_key: None,
            nwr_ways_rx: None,
            rail_index: crate::openworld::map_data::RailIndex::new(),
            stations_area: None,
            rail_loading: false,
            rail_error: String::new(),
            map_rail_key: None,
            map_rail_pending: false,
            rail_failures: 0,
            last_view_change: 0.0,
            preview: PreviewState::Idle,
            preview_key: None,
            preview_pending: false,
            preview_no_rail: false,
            preview_fetching: Vec::new(),
            preview_waiting_data: false,
            preview_started: None,
            preview_stage: String::new(),
            preview_rail: RailData::default(),
            single_preview: false,
            status: String::new(),
            dirty_text: true,
            image_dirty: true,
            last_paint: 0.0,
            image: None,
            map_rect: None,
            dragging: None,
            pins: Vec::new(),
            credit_index: 0,
        }
    }
}

impl PreviewState {
    pub fn plan(&self) -> Option<&RoutePlan> {
        match self {
            PreviewState::Ready(plan) => Some(plan),
            _ => None,
        }
    }
}

impl OpenWorldUi {
    pub fn can_start(&self, trains_available: bool) -> bool {
        trains_available && matches!(&self.preview, PreviewState::Ready(plan) if plan.can_drive())
    }

    /// Stop a start request with a clear message on the map screen.
    pub fn fail_start(&mut self, message: String) {
        self.status = message;
        self.dirty_text = true;
    }

    /// Set the active start or end point from a map click. The point snaps
    /// to the nearest railway when rail data is loaded.
    pub fn set_point(&mut self, target: PickTarget, picked: LatLon) {
        let t_click = std::time::Instant::now();
        if !self.rail_index.matches(&self.rail) {
            let t_idx = std::time::Instant::now();
            self.rail_index.rebuild(&self.rail);
            crate::openworld::map::map_timing(&format!(
                "rail spatial index rebuilt in {:.2} ms",
                t_idx.elapsed().as_secs_f32() * 1000.0
            ));
        }
        let snapped = self.snap_hint(picked);
        crate::openworld::map::map_timing(&format!(
            "set_point {:?} snap {:.2} ms",
            target,
            t_click.elapsed().as_secs_f32() * 1000.0
        ));
        let point = match snapped {
            Some((pos, name, dist)) => PlacePoint {
                picked,
                snapped: pos,
                name,
                snap_m: dist,
            },
            None => PlacePoint {
                picked,
                snapped: picked,
                name: String::new(),
                snap_m: f64::NAN,
            },
        };
        match target {
            PickTarget::Start => self.start = Some(point),
            PickTarget::End => self.end = Some(point),
        }
        self.pick = None;
        self.preview_key = None;
        self.dirty_text = true;
        self.image_dirty = true;
    }

    fn snap_hint(&self, p: LatLon) -> Option<(LatLon, String, f64)> {
        // Use the grid spatial index: only stations and ways in nearby cells
        // are tested, instead of every station and every way in memory.
        if let Some(station) = self.rail_index.nearest_station(&self.rail, p, 2000.0) {
            return Some(station);
        }
        self.rail_index
            .nearest_track(&self.rail, p, 500.0)
            .map(|(pos, d)| (pos, String::new(), d))
    }
}

// --- Painting ---------------------------------------------------------------

const SEA: [u8; 3] = [24, 52, 86];
const LAND: [u8; 3] = [36, 54, 50];
const LAKE: [u8; 3] = [30, 66, 104];
const BORDER: [u8; 3] = [92, 104, 112];
const RAIL_MAIN: [u8; 3] = [232, 196, 120];
const RAIL_LIGHT: [u8; 3] = [240, 150, 70];
const RAIL_GREY: [u8; 3] = [130, 138, 146];
/// Bridge casing: the dark outline drawn under a rail across a bridge.
const RAIL_CASING: [u8; 3] = [8, 14, 20];
/// A tunnel line is darker and dashed.
const RAIL_TUNNEL: [u8; 3] = [52, 60, 74];
const ROUTE: [u8; 3] = [70, 210, 255];
/// Maximum screen-space deviation, in pixels, allowed when the route
/// polyline is simplified before drawing. A pixel tolerance keeps a curved
/// line accurate at every zoom while a straight run collapses to its ends.
const ROUTE_SCREEN_TOL_PX: f32 = 0.05;
const PIN_START: [u8; 3] = [80, 230, 120];
const PIN_END: [u8; 3] = [255, 90, 80];
const MARKER: [u8; 3] = [255, 240, 120];

struct Canvas<'a> {
    px: &'a mut [u8],
    w: usize,
    h: usize,
}

impl Canvas<'_> {
    #[inline]
    fn put(&mut self, x: i32, y: i32, c: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 4;
        if alpha >= 255 {
            self.px[i] = c[0];
            self.px[i + 1] = c[1];
            self.px[i + 2] = c[2];
        } else {
            let a = alpha as u32;
            for k in 0..3 {
                self.px[i + k] =
                    ((self.px[i + k] as u32 * (255 - a) + c[k] as u32 * a) / 255) as u8;
            }
        }
        self.px[i + 3] = 255;
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), c: [u8; 3], width: f32) {
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let steps = dx.abs().max(dy.abs()).ceil() as i32;
        if steps <= 0 {
            self.stamp(a.0, a.1, c, width);
            return;
        }
        let steps = steps.min(4096);
        let r = (width * 0.5).max(0.5);
        if r < 0.8 {
            // Thin lines are one pixel wide: step along the segment with a
            // simple DDA instead of doing a multiply and divide per pixel.
            let sx = dx / steps as f32;
            let sy = dy / steps as f32;
            let mut x = a.0;
            let mut y = a.1;
            for i in 0..=steps {
                if i == steps {
                    x = b.0;
                    y = b.1;
                }
                self.put(x.round() as i32, y.round() as i32, c, 255);
                x += sx;
                y += sy;
            }
            return;
        }
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.stamp(a.0 + dx * t, a.1 + dy * t, c, width);
        }
    }

    fn stamp(&mut self, x: f32, y: f32, c: [u8; 3], width: f32) {
        let r = (width * 0.5).max(0.5);
        if r < 0.8 {
            self.put(x.round() as i32, y.round() as i32, c, 255);
            return;
        }
        let ri = r.ceil() as i32;
        let cx = x.round() as i32;
        let cy = y.round() as i32;
        for oy in -ri..=ri {
            for ox in -ri..=ri {
                let d = ((ox * ox + oy * oy) as f32).sqrt();
                if d <= r + 0.3 {
                    let alpha = ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                    self.put(cx + ox, cy + oy, c, alpha);
                }
            }
        }
    }

    fn disc(&mut self, x: f32, y: f32, r: f32, c: [u8; 3], alpha: u8) {
        let ri = r.ceil() as i32;
        let cx = x.round() as i32;
        let cy = y.round() as i32;
        for oy in -ri..=ri {
            for ox in -ri..=ri {
                if (ox * ox + oy * oy) as f32 <= r * r {
                    self.put(cx + ox, cy + oy, c, alpha);
                }
            }
        }
    }

    /// Even-odd scanline fill of a polygon (all rings together). Edges are
    /// bucketed by their first row and only active edges are scanned per
    /// row, so a huge land ring costs roughly its own edges plus the filled
    /// pixels instead of rows times every edge in the ring.
    fn fill_polygon(&mut self, rings: &[Vec<(f32, f32)>], c: [u8; 3]) {
        // (y_min, y_max, x at y_min, dx/dy)
        let mut edges: Vec<(f32, f32, f32, f32)> = Vec::new();
        let mut ymin = f32::INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        for ring in rings {
            if ring.len() < 2 {
                continue;
            }
            let mut prev = ring[ring.len() - 1];
            for &p in ring {
                let (a, b) = (prev, p);
                prev = p;
                if a.1 == b.1 {
                    continue;
                }
                let (ya, xa, yb, xb) = if a.1 < b.1 {
                    (a.1, a.0, b.1, b.0)
                } else {
                    (b.1, b.0, a.1, a.0)
                };
                ymin = ymin.min(ya);
                ymax = ymax.max(yb);
                edges.push((ya, yb, xa, (xb - xa) / (yb - ya)));
            }
        }
        if edges.is_empty() {
            return;
        }
        let y0 = (ymin.floor().max(0.0)) as i32;
        let y1 = (ymax.ceil().min(self.h as f32)) as i32;
        if y0 >= y1 {
            return;
        }
        let rows = (y1 - y0) as usize;
        let mut start_buckets: Vec<Vec<u32>> = vec![Vec::new(); rows];
        for (i, e) in edges.iter().enumerate() {
            let start = (e.0 - 0.5).ceil() as i32;
            let row = start.clamp(y0, y1);
            if row < y1 {
                start_buckets[(row - y0) as usize].push(i as u32);
            }
        }
        let mut active: Vec<u32> = Vec::new();
        let mut xs: Vec<f32> = Vec::new();
        for row in y0..y1 {
            let sy = row as f32 + 0.5;
            active.retain(|&i| edges[i as usize].1 > sy);
            for &i in &start_buckets[(row - y0) as usize] {
                if edges[i as usize].1 > sy {
                    active.push(i);
                }
            }
            if active.is_empty() {
                continue;
            }
            xs.clear();
            for &i in &active {
                let e = &edges[i as usize];
                xs.push(e.2 + (sy - e.0) * e.3);
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut i = 0;
            while i + 1 < xs.len() {
                let xa = xs[i].ceil().max(0.0) as i32;
                let xb = xs[i + 1].floor().min((self.w - 1) as f32) as i32;
                for x in xa..=xb {
                    self.put(x, row, c, 255);
                }
                i += 2;
            }
        }
    }
}

/// Draw a polyline as a dashed line: `dash` pixels on, `gap` pixels off,
/// with the dash phase carried along the whole line.
fn dashed_polyline(
    c: &mut Canvas<'_>,
    pts: &[(f32, f32)],
    colour: [u8; 3],
    width: f32,
    dash: f32,
    gap: f32,
) {
    let period = (dash + gap).max(0.5);
    let mut acc = 0.0f32;
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.01 {
            continue;
        }
        let mut t0 = 0.0f32;
        while t0 < len {
            let phase = (acc + t0) % period;
            let (t1, on) = if phase < dash {
                ((t0 + (dash - phase)).min(len), true)
            } else {
                ((t0 + (period - phase)).min(len), false)
            };
            if on {
                let p0 = (a.0 + dx * (t0 / len), a.1 + dy * (t0 / len));
                let p1 = (a.0 + dx * (t1 / len), a.1 + dy * (t1 / len));
                c.line(p0, p1, colour, width);
            }
            if t1 <= t0 {
                break;
            }
            t0 = t1;
        }
        acc += len;
    }
}

fn project(view: &View, p: (f32, f32)) -> (f32, f32) {
    let (x, y) = lonlat_to_merc(p.0 as f64, p.1 as f64);
    let span = view.span();
    let aspect = MAP_H as f64 / MAP_W as f64;
    (
        (((x - view.center.0) / span + 0.5) * MAP_W as f64) as f32,
        (((y - view.center.1) / (span * aspect) + 0.5) * MAP_H as f64) as f32,
    )
}

/// Screen-space points of a route, simplified within `ROUTE_SCREEN_TOL_PX`.
/// The tolerance is in pixels, so the same rule adapts to every zoom: a
/// tight curve keeps dense samples, while a straight stretch stays cheap.
fn route_screen_points(points: &[LatLon], view: &View) -> Vec<(f32, f32)> {
    let pts: Vec<(f32, f32)> = points
        .iter()
        .map(|p| project(view, (p.lon as f32, p.lat as f32)))
        .collect();
    simplify_screen_polyline(&pts, ROUTE_SCREEN_TOL_PX)
}

/// Ramer-Douglas-Peucker simplification in screen pixels. Endpoints are
/// always kept; a point is kept only when it lies farther than `tol` from
/// the chord between the surrounding kept points.
fn simplify_screen_polyline(points: &[(f32, f32)], tol: f32) -> Vec<(f32, f32)> {
    if points.len() <= 2 || tol <= 0.0 {
        return points.to_vec();
    }
    let n = points.len();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    let tol2 = tol * tol;
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (ax, ay) = points[a];
        let (bx, by) = points[b];
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let mut best = usize::MAX;
        let mut best_d2 = tol2;
        for (i, &(px, py)) in points.iter().enumerate().take(b).skip(a + 1) {
            let t = if len2 > 1e-12 {
                (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let ex = px - (ax + dx * t);
            let ey = py - (ay + dy * t);
            let d2 = ex * ex + ey * ey;
            if d2 > best_d2 {
                best_d2 = d2;
                best = i;
            }
        }
        if best != usize::MAX {
            keep[best] = true;
            stack.push((a, best));
            stack.push((best, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

/// Inverse of `project`: a map-image pixel to lon/lat through the view.
fn screen_to_lonlat(view: &View, x: f32, y: f32) -> LatLon {
    let u = x as f64 / MAP_W as f64;
    let v = y as f64 / MAP_H as f64;
    view.lonlat_at_norm(u, v)
}

fn offscreen_box(points: &[(f32, f32)], margin: f32) -> bool {
    let mut xmin = f32::INFINITY;
    let mut xmax = f32::NEG_INFINITY;
    let mut ymin = f32::INFINITY;
    let mut ymax = f32::NEG_INFINITY;
    for p in points {
        xmin = xmin.min(p.0);
        xmax = xmax.max(p.0);
        ymin = ymin.min(p.1);
        ymax = ymax.max(p.1);
    }
    xmax < -margin || xmin > MAP_W as f32 + margin || ymax < -margin || ymin > MAP_H as f32 + margin
}

/// Detached copy of everything the map painter reads. Building it is cheap
/// (shared handles), so the pixel work can run on a worker thread while the
/// UI thread keeps handling pan and zoom.
#[derive(Clone)]
pub struct MapScene {
    pub view: View,
    pub base: Option<Arc<Basemap>>,
    pub rail: Arc<RailData>,
    /// Fitted NWR rail ways near the view, drawn with the same source rule
    /// as the world: NWR links win and ghost OSM ways beside them are hidden.
    pub nwr_ways: Arc<Vec<RailWay>>,
    /// Route preview: the driven path and the names of its stations.
    pub preview: Option<Arc<RoutePlan>>,
    /// Cached raster map tiles painted under the rail overlay.
    pub tiles: Option<Arc<crate::openworld::tiles::TileStore>>,
    pub start: Option<LatLon>,
    pub end: Option<LatLon>,
    pub marker: Option<LatLon>,
}

#[derive(Clone, Copy)]
struct Proj {
    cx: f64,
    cy: f64,
    scale: f64,
}

impl Proj {
    fn new(view: &View) -> Self {
        let span = view.span();
        Self {
            cx: view.center.0,
            cy: view.center.1,
            scale: MAP_W as f64 / span,
        }
    }

    #[inline]
    fn at(&self, lon: f64, lat: f64) -> (f32, f32) {
        let lat = lat.clamp(-85.05112878, 85.05112878);
        let x = (lon + 180.0) / 360.0;
        let sin = lat.to_radians().sin();
        let y = 0.5 - (((1.0 + sin) / (1.0 - sin)).ln()) / (4.0 * std::f64::consts::PI);
        (
            ((x - self.cx) * self.scale + MAP_W as f64 * 0.5) as f32,
            ((y - self.cy) * self.scale + MAP_H as f64 * 0.5) as f32,
        )
    }
}

#[derive(Clone, Copy)]
struct Seg {
    a: (f32, f32),
    b: (f32, f32),
}

fn seg_on_canvas(a: (f32, f32), b: (f32, f32), margin: f32) -> bool {
    let w = MAP_W as f32 + margin;
    let h = MAP_H as f32 + margin;
    !((a.0 < -margin && b.0 < -margin)
        || (a.0 > w && b.0 > w)
        || (a.1 < -margin && b.1 < -margin)
        || (a.1 > h && b.1 > h))
}

fn way_in_view(
    way: &crate::openworld::map_data::RailWay,
    west: f32,
    south: f32,
    east: f32,
    north: f32,
) -> bool {
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    for p in &way.points {
        min_lon = min_lon.min(p.lon);
        max_lon = max_lon.max(p.lon);
        min_lat = min_lat.min(p.lat);
        max_lat = max_lat.max(p.lat);
    }
    !(max_lon < west as f64
        || min_lon > east as f64
        || max_lat < south as f64
        || min_lat > north as f64)
}

/// Paint the map into an RGBA8 buffer of `MAP_W * MAP_H` pixels.
pub fn paint(scene: &MapScene, out: &mut [u8]) {
    let w = MAP_W;
    let h = MAP_H;
    debug_assert_eq!(out.len(), w * h * 4);
    let mut c = Canvas { px: out, w, h };
    for i in 0..w * h {
        c.px[i * 4] = SEA[0];
        c.px[i * 4 + 1] = SEA[1];
        c.px[i * 4 + 2] = SEA[2];
        c.px[i * 4 + 3] = 255;
    }
    let view = &scene.view;
    let proj = Proj::new(view);
    let mut t_phase = std::time::Instant::now();
    let vis = view.visible_bbox();
    let margin_deg = ((vis.north - vis.south).abs() * 0.03).max(0.01);
    let west = (vis.west - margin_deg) as f32;
    let south = (vis.south - margin_deg) as f32;
    let east = (vis.east + margin_deg) as f32;
    let north = (vis.north + margin_deg) as f32;
    if let Some(base) = &scene.base {
        for (i, poly) in base.land.iter().enumerate() {
            if let Some(b) = base.land_bounds.get(i) {
                if !Basemap::bounds_visible(*b, west, south, east, north) {
                    continue;
                }
            }
            let projected: Vec<Vec<(f32, f32)>> = poly
                .iter()
                .map(|ring| {
                    ring.iter()
                        .map(|p| proj.at(p.0 as f64, p.1 as f64))
                        .collect()
                })
                .collect();
            if projected
                .first()
                .map(|r| offscreen_box(r, 8.0))
                .unwrap_or(true)
            {
                continue;
            }
            c.fill_polygon(&projected, LAND);
        }
        for (i, poly) in base.lakes.iter().enumerate() {
            if let Some(b) = base.lake_bounds.get(i) {
                if !Basemap::bounds_visible(*b, west, south, east, north) {
                    continue;
                }
            }
            let projected: Vec<Vec<(f32, f32)>> = poly
                .iter()
                .map(|ring| {
                    ring.iter()
                        .map(|p| proj.at(p.0 as f64, p.1 as f64))
                        .collect()
                })
                .collect();
            if projected
                .first()
                .map(|r| offscreen_box(r, 8.0))
                .unwrap_or(true)
            {
                continue;
            }
            c.fill_polygon(&projected, LAKE);
        }
        let zoom = view.zoom;
        if zoom >= 2.5 {
            for (i, line) in base.borders.iter().enumerate() {
                if let Some(b) = base.border_bounds.get(i) {
                    if !Basemap::bounds_visible(*b, west, south, east, north) {
                        continue;
                    }
                }
                let pts: Vec<(f32, f32)> = line
                    .iter()
                    .map(|p| proj.at(p.0 as f64, p.1 as f64))
                    .collect();
                for pair in pts.windows(2) {
                    if (pair[0].0 - pair[1].0).abs() > MAP_W as f32
                        && (pair[0].1 - pair[1].1).abs() > MAP_H as f32
                    {
                        continue; // wrapped around the antimeridian
                    }
                    if !seg_on_canvas(pair[0], pair[1], 2.0) {
                        continue;
                    }
                    c.line(pair[0], pair[1], BORDER, 0.9);
                }
            }
        }
    }
    let ms_base = t_phase.elapsed().as_secs_f32() * 1000.0;
    t_phase = std::time::Instant::now();
    // Cached ordinary map tiles sit on top of the fallback basemap. Missing
    // tiles keep the basemap colour until the download worker fills them in.
    if let Some(store) = &scene.tiles {
        let drawn = crate::openworld::tiles::paint_background(view, store, &mut *c.px);
        if drawn > 0 {
            map_timing(&format!("paint tiles: {} tile(s)", drawn));
        }
    }
    // OSM railway lines: cull ways by the view, then batch all visible
    // segments of the same style into one list before drawing.
    let zoom = view.zoom;
    if zoom >= 4.0 {
        let overlay = crate::openworld::nwr::overlay_rail_data(&scene.rail, &scene.nwr_ways);
        let mut main_segs: Vec<Seg> = Vec::new();
        let mut light_segs: Vec<Seg> = Vec::new();
        let mut grey_segs: Vec<Seg> = Vec::new();
        let mut casing_segs: Vec<Seg> = Vec::new();
        let mut pts: Vec<(f32, f32)> = Vec::new();
        for way in &overlay.ways {
            // Shared filter: a line that is not in use is never drawn, even
            // if it reached the scene from another source.
            if !way.tags.is_live() {
                continue;
            }
            if !way_in_view(way, west, south, east, north) {
                continue;
            }
            pts.clear();
            pts.extend(way.points.iter().map(|p| proj.at(p.lon, p.lat)));
            let bucket = match way.tags.railway.as_str() {
                "rail" => {
                    if way.tags.service == "spur"
                        || way.tags.service == "siding"
                        || way.tags.service == "yard"
                    {
                        2
                    } else if way.tags.is_drivable() {
                        0
                    } else {
                        2
                    }
                }
                "light_rail" => 1,
                "tram" | "subway" | "narrow_gauge" => 2,
                _ => 2,
            };
            let width = match bucket {
                0 => 1.4,
                1 => 1.3,
                _ => 1.0,
            };
            let tunnel = way.tags.is_tunnel();
            let bridge = way.tags.is_bridge();
            if tunnel {
                dashed_polyline(&mut c, &pts, RAIL_TUNNEL, width, 6.0, 4.0);
                continue;
            }
            let target = match bucket {
                0 => &mut main_segs,
                1 => &mut light_segs,
                _ => &mut grey_segs,
            };
            for pair in pts.windows(2) {
                if !seg_on_canvas(pair[0], pair[1], 6.0) {
                    continue;
                }
                if bridge {
                    casing_segs.push(Seg {
                        a: pair[0],
                        b: pair[1],
                    });
                }
                target.push(Seg {
                    a: pair[0],
                    b: pair[1],
                });
            }
        }
        for s in &casing_segs {
            c.line(s.a, s.b, RAIL_CASING, 4.4);
        }
        for s in &main_segs {
            c.line(s.a, s.b, RAIL_MAIN, 1.4);
        }
        for s in &light_segs {
            c.line(s.a, s.b, RAIL_LIGHT, 1.3);
        }
        for s in &grey_segs {
            c.line(s.a, s.b, RAIL_GREY, 1.0);
        }
    }
    let ms_rail = t_phase.elapsed().as_secs_f32() * 1000.0;
    t_phase = std::time::Instant::now();
    // Preview route highlight with a dark halo. The route points are the
    // solved alignment polyline; screen-space simplification drops points
    // that a straight run does not need while curves keep their shape.
    if let Some(plan) = &scene.preview {
        let pts = route_screen_points(&plan.points, &view);
        for pair in pts.windows(2) {
            if seg_on_canvas(pair[0], pair[1], 8.0) {
                c.line(pair[0], pair[1], [8, 20, 30], 6.0);
            }
        }
        for pair in pts.windows(2) {
            if seg_on_canvas(pair[0], pair[1], 8.0) {
                c.line(pair[0], pair[1], ROUTE, 3.4);
            }
        }
    }
    // Labels: towns and villages first, then stations. A label is skipped
    // when its box would overlap a label already placed, so the map stays
    // clear at every zoom. The text scale grows with the zoom in use.
    let mut placed: Vec<(f32, f32, f32, f32)> = Vec::new();
    let overlaps = |placed: &Vec<(f32, f32, f32, f32)>, x: f32, y: f32, tw: f32, th: f32| {
        placed
            .iter()
            .any(|b| x < b.2 + 7.0 && x + tw + 7.0 > b.0 && y < b.3 + 5.0 && y + th + 5.0 > b.1)
    };
    let label_margin = margin_deg;
    if zoom >= 6.5 {
        let mut places: Vec<&crate::openworld::map_data::Place> =
            scene.rail.places.iter().collect();
        places.sort_by_key(|p| p.rank);
        for p in places {
            let min_zoom = match p.rank {
                0 => 6.5,
                1 => 8.5,
                2 => 11.0,
                _ => 13.0,
            };
            if zoom < min_zoom {
                continue;
            }
            if p.pos.lon < (vis.west - label_margin)
                || p.pos.lon > (vis.east + label_margin)
                || p.pos.lat < (vis.south - label_margin)
                || p.pos.lat > (vis.north + label_margin)
            {
                continue;
            }
            let (x, y) = proj.at(p.pos.lon, p.pos.lat);
            // Town labels: 21 px tall for the main towns (rank 0), 14 px for
            // the rest, on the 1024 px canvas. Larger labels crowd together
            // at the corridor zoom and overrun the panel edge.
            let scale = match p.rank {
                0 => 3,
                _ => 2,
            };
            let (tw, th) = text_size(&p.name, scale);
            if x < -tw || y < -th || x > w as f32 + tw || y > h as f32 + th {
                continue;
            }
            // Keep the whole label on the canvas: a name at the right or
            // left edge slides inward instead of being cut by the panel.
            let lx = (x - tw * 0.5).clamp(3.0, (w as f32 - tw - 3.0).max(3.0));
            let ly = (y - th * 0.5).clamp(3.0, (h as f32 - th - 3.0).max(3.0));
            if overlaps(&placed, lx, ly, tw, th) {
                continue;
            }
            placed.push((lx, ly, lx + tw, ly + th));
            if p.rank <= 1 {
                c.disc(x, y, 2.2, [240, 236, 222], 255);
            }
            draw_text(&mut c, lx, ly, &p.name, [246, 242, 228], scale, true);
        }
    }
    if zoom >= 9.0 {
        let st_scale = if zoom >= 13.0 { 3 } else { 2 };
        for s in &scene.rail.stations {
            if s.pos.lon < (vis.west - label_margin)
                || s.pos.lon > (vis.east + label_margin)
                || s.pos.lat < (vis.south - label_margin)
                || s.pos.lat > (vis.north + label_margin)
            {
                continue;
            }
            let (x, y) = proj.at(s.pos.lon, s.pos.lat);
            if x < -10.0 || y < -10.0 || x > w as f32 + 10.0 || y > h as f32 + 10.0 {
                continue;
            }
            c.disc(x, y, 3.4, [12, 20, 28], 230);
            c.disc(x, y, 2.3, [250, 250, 250], 255);
            if s.name.is_empty() {
                continue;
            }
            let (tw, th) = text_size(&s.name, st_scale);
            let mut ly = y - th * 0.5;
            let mut lx = x + 6.0;
            if overlaps(&placed, lx, ly, tw, th) {
                lx = x - 6.0 - tw;
                if overlaps(&placed, lx, ly, tw, th) {
                    continue;
                }
            }
            lx = lx.clamp(3.0, (w as f32 - tw - 3.0).max(3.0));
            ly = ly.clamp(3.0, (h as f32 - th - 3.0).max(3.0));
            if overlaps(&placed, lx, ly, tw, th) {
                continue;
            }
            placed.push((lx, ly, lx + tw, ly + th));
            let on_route = scene
                .preview
                .as_ref()
                .map(|plan| plan.stations.iter().any(|n| n == &s.name))
                .unwrap_or(false);
            let colour = if on_route {
                [255, 222, 128]
            } else {
                [232, 237, 244]
            };
            draw_text(&mut c, lx, ly, &s.name, colour, st_scale, true);
        }
    }
    // Pins.
    if let Some(ll) = &scene.start {
        let (x, y) = proj.at(ll.lon, ll.lat);
        c.disc(x, y, 7.5, [10, 16, 22], 240);
        c.disc(x, y, 5.5, PIN_START, 255);
        draw_text(&mut c, x - 2.6, y - 3.5, "A", [8, 24, 12], 1, true);
    }
    if let Some(ll) = &scene.end {
        let (x, y) = proj.at(ll.lon, ll.lat);
        c.disc(x, y, 7.5, [10, 16, 22], 240);
        c.disc(x, y, 5.5, PIN_END, 255);
        draw_text(&mut c, x - 2.6, y - 3.5, "B", [30, 8, 8], 1, true);
    }
    if let Some(m) = scene.marker {
        let (x, y) = proj.at(m.lon, m.lat);
        c.disc(x, y, 5.0, MARKER, 230);
        c.disc(x, y, 2.0, [30, 30, 30], 255);
    }
    map_timing(&format!(
        "paint split: basemap {:.1} ms, rail {:.1} ms, labels {:.1} ms",
        ms_base,
        ms_rail,
        t_phase.elapsed().as_secs_f32() * 1000.0
    ));
}

// --- Tiny 5x7 bitmap font ---------------------------------------------------

/// Width and height in pixels of a label at a text scale.
pub fn text_size(text: &str, scale: i32) -> (f32, f32) {
    let n = text.chars().take(48).count() as i32;
    (((n * 6 - 1).max(0) * scale) as f32, (7 * scale) as f32)
}

pub(crate) fn glyph(ch: char) -> Option<[u8; 7]> {
    // Common accented letters map to their plain capital so place names in
    // any Latin-script country stay readable.
    let up = match ch {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'A',
        'Ç' | 'ç' => 'C',
        'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' => 'I',
        'Ñ' | 'ñ' => 'N',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' => 'U',
        'Ý' | 'Ÿ' | 'ý' | 'ÿ' => 'Y',
        'Ž' | 'ž' => 'Z',
        'Š' | 'š' => 'S',
        'Ł' | 'ł' => 'L',
        other => other.to_ascii_uppercase(),
    };
    let g = match up {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ' ' => [0x00; 7],
        _ => return None,
    };
    Some(g)
}

/// Draw a short bitmap label with a dark halo so it reads on any background.
pub fn draw_text(
    c: &mut impl TextSink,
    x: f32,
    y: f32,
    text: &str,
    colour: [u8; 3],
    scale: i32,
    halo: bool,
) {
    let mut cx = x;
    for ch in text.chars().take(48) {
        if let Some(rows) = glyph(ch) {
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5 {
                    if bits & (0x10 >> col) != 0 {
                        let px = cx + (col as i32 * scale) as f32;
                        let py = y + (row as i32 * scale) as f32;
                        if halo {
                            for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                                c.text_pixel(px + ox as f32, py + oy as f32, scale, [8, 12, 18]);
                            }
                        }
                        c.text_pixel(px, py, scale, colour);
                    }
                }
            }
        }
        cx += (6 * scale) as f32;
    }
}

/// Pixel drawing target used by [`draw_text`].
pub trait TextSink {
    fn text_pixel(&mut self, x: f32, y: f32, scale: i32, colour: [u8; 3]);
}

impl TextSink for Canvas<'_> {
    fn text_pixel(&mut self, x: f32, y: f32, scale: i32, colour: [u8; 3]) {
        for oy in 0..scale {
            for ox in 0..scale {
                self.put(x as i32 + ox, y as i32 + oy, colour, 235);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mercator_round_trips() {
        for (lon, lat) in [
            (-3.9355, 56.1195),
            (0.0, 51.5),
            (-120.0, -33.9),
            (10.0, 0.0),
        ] {
            let (x, y) = lonlat_to_merc(lon, lat);
            let (lon2, lat2) = merc_to_lonlat(x, y);
            assert!((lon - lon2).abs() < 1e-9, "{lon} vs {lon2}");
            assert!((lat - lat2).abs() < 1e-9, "{lat} vs {lat2}");
        }
    }

    #[test]
    fn view_pixel_and_lonlat_round_trip() {
        let p = LatLon::new(56.11965, -3.93430);
        let mut view = View::default();
        view.zoom = 12.0;
        view.center = lonlat_to_merc(p.lon, p.lat);
        let (u, v) = view.norm_at_lonlat(p);
        let back = view.lonlat_at_norm(u as f64, v as f64);
        assert!((back.lat - p.lat).abs() < 1e-5);
        assert!((back.lon - p.lon).abs() < 1e-5);
        assert!(u > 0.0 && u < 1.0 && v > 0.0 && v < 1.0);
    }

    #[test]
    fn zoom_clamps_and_keeps_anchor_point() {
        let mut view = View::default();
        view.zoom = 10.0;
        let anchor = (0.7, 0.3);
        let before = view.lonlat_at_norm(anchor.0, anchor.1);
        view.zoom_at(2.0, Some(anchor));
        let after = view.lonlat_at_norm(anchor.0, anchor.1);
        assert!((before.lat - after.lat).abs() < 1e-5);
        assert!((before.lon - after.lon).abs() < 1e-5);
        view.zoom_at(100.0, None);
        assert_eq!(view.zoom, MAX_ZOOM);
        view.zoom_at(-100.0, None);
        assert_eq!(view.zoom, MIN_ZOOM);
    }

    #[test]
    fn pan_stays_inside_world() {
        let mut view = View::default();
        view.zoom = 3.0;
        view.pan_norm(100.0, 100.0);
        let span = view.span();
        assert!(
            view.center.0 >= 0.0 && view.center.0 <= 1.0,
            "{:?}",
            view.center
        );
        assert!(
            (view.center.0 - span * 0.5).abs() < 1e-6,
            "{:?} {span}",
            view.center
        );
    }

    #[test]
    fn visible_bbox_contains_center_point() {
        let mut view = View::default();
        view.zoom = 9.0;
        let c = view.lonlat_at_norm(0.5, 0.5);
        let bbox = view.visible_bbox();
        assert!(bbox.contains(c));
        assert!(bbox.north > bbox.south && bbox.east > bbox.west);
    }

    fn local_point(lat0: f64, lon0: f64, east_m: f64, north_m: f64) -> LatLon {
        LatLon::new(
            lat0 + north_m / 110_574.0,
            lon0 + east_m / (111_320.0 * lat0.to_radians().cos()),
        )
    }

    #[test]
    fn curved_route_stays_within_one_metre_on_the_map_at_1_10k_zoom() {
        // A 500 m radius curve sampled like coarse source data. The fitted
        // route is the alignment the world uses; the map must draw that
        // alignment, not a chord between source points.
        let (lat0, lon0) = (56.12, -3.94);
        // The real alignment is a 200 m radius curve. Source points 10 m
        // apart are what the NWR link fit accepts; the fit resamples them.
        let arc = |t: f64| local_point(lat0, lon0, 200.0 * t.sin(), 200.0 * (1.0 - t.cos()));
        let source: Vec<LatLon> = (0..=31).map(|i| arc(i as f64 * 0.05)).collect();
        let truth: Vec<LatLon> = (0..=600).map(|i| arc(i as f64 * 0.0001)).collect();
        let fitted = crate::openworld::nwr::fit_plan_points_with_switches(&source, &[]);
        assert!(
            fitted.len() > 50,
            "curve was not resampled: {}",
            fitted.len()
        );
        let mid = arc(0.775);
        let mut view = View::default();
        view.zoom = 13.0; // about 1:10 000 on a 1024 px map
        view.center = lonlat_to_merc(mid.lon, mid.lat);
        let draw = |points: &[LatLon]| -> f64 {
            let screen = route_screen_points(points, &view);
            let drawn: Vec<LatLon> = screen
                .iter()
                .map(|&(x, y)| screen_to_lonlat(&view, x, y))
                .collect();
            truth
                .iter()
                .map(|p| super::super::map_data::distance_to_polyline_m(*p, &drawn))
                .fold(0.0f64, f64::max)
        };
        // A raw draw using only coarse 15 degree source end points cuts
        // across the curve by several metres, the bug the fit removes.
        let coarse_arc = |t: f64| local_point(lat0, lon0, 500.0 * t.sin(), 500.0 * (1.0 - t.cos()));
        let coarse: Vec<LatLon> = (0..=4)
            .map(|i| coarse_arc((i as f64 * 15.0f64).to_radians()))
            .collect();
        let raw_error = draw(&coarse);
        assert!(
            raw_error > 1.0,
            "coarse chord baseline too close: {raw_error} m"
        );
        let fitted_error = draw(&fitted);
        assert!(
            fitted_error < 1.0,
            "fitted map route drifts {fitted_error:.3} m from the real curve at 1:10k"
        );
    }

    #[test]
    fn long_route_is_drawn_whole_when_both_ends_are_outside_the_view() {
        let points: Vec<LatLon> = (0..=800)
            .map(|i| LatLon::new(55.0, -6.0 + i as f64 * 0.01))
            .collect();
        let plan = RoutePlan {
            start: points[0],
            end: *points.last().unwrap(),
            points,
            length_m: 500_000.0,
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: true,
            electrified_fraction: 1.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 2,
            warnings: Vec::new(),
            way_count: 1,
        };
        let mut view = View::default();
        view.zoom = 8.0;
        view.center = lonlat_to_merc(-2.0, 55.0);
        // Both route ends are off the canvas; the line must still cross it.
        let (u0, _) = view.norm_at_lonlat(LatLon::new(55.0, -6.0));
        let (u1, _) = view.norm_at_lonlat(LatLon::new(55.0, 2.0));
        assert!(u0 < 0.0 && u1 > 1.0, "ends must be outside the view");
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let scene = MapScene {
            view,
            base: None,
            rail: Arc::new(RailData::default()),
            nwr_ways: Arc::new(Vec::new()),
            preview: Some(Arc::new(plan)),
            tiles: None,
            start: None,
            end: None,
            marker: None,
        };
        paint(&scene, &mut out);
        let (_, v) = view.norm_at_lonlat(LatLon::new(55.0, 0.0));
        let y = (v * MAP_H as f32).round() as i32;
        for x in [8usize, MAP_W / 2, MAP_W - 9] {
            let found = (-4..=4).any(|dy| {
                let yy = (y + dy).clamp(0, MAP_H as i32 - 1) as usize;
                out[(yy * MAP_W + x) * 4..(yy * MAP_W + x) * 4 + 3] == ROUTE
            });
            assert!(found, "whole route must draw at x={x}");
        }
    }

    #[test]
    fn route_simplification_is_adaptive_to_zoom() {
        let (lat0, lon0) = (56.12, -3.94);
        let straight: Vec<LatLon> = (0..=1000)
            .map(|i| local_point(lat0, lon0, i as f64 * 10.0, 0.0))
            .collect();
        let mut view = View::default();
        view.center = lonlat_to_merc(lon0, lat0);
        for zoom in [10.0, 13.0, 16.0] {
            view.zoom = zoom;
            assert_eq!(
                route_screen_points(&straight, &view).len(),
                2,
                "straight run must stay two points at zoom {zoom}"
            );
        }
        let curve: Vec<LatLon> = (0..=2000)
            .map(|i| {
                let t = i as f64 * 30.0 / 2000.0;
                local_point(lat0, lon0, 400.0 * t.sin(), 400.0 * (1.0 - t.cos()))
            })
            .collect();
        view.zoom = 10.0;
        let low = route_screen_points(&curve, &view).len();
        view.zoom = 16.0;
        let high = route_screen_points(&curve, &view).len();
        assert!(
            high > low,
            "a curve needs more samples at high zoom: {low} vs {high}"
        );
    }

    #[test]
    fn line_without_a_live_track_is_not_drawn() {
        let json = r#"{"elements":[
            {"type":"way","id":1,"tags":{"railway":"rail","usage":"main"},
             "geometry":[{"lat":56.100,"lon":-3.920},{"lat":56.100,"lon":-3.900}]},
            {"type":"way","id":2,"tags":{"railway":"dismantled"},
             "geometry":[{"lat":56.110,"lon":-3.920},{"lat":56.110,"lon":-3.900}]},
            {"type":"way","id":3,"tags":{"railway":"rail","abandoned:railway":"rail"},
             "geometry":[{"lat":56.120,"lon":-3.920},{"lat":56.120,"lon":-3.900}]}
        ]}"#;
        let bbox = Bbox::new(56.0, -4.0, 56.2, -3.8);
        let data = crate::openworld::fetch::parse_overpass_rail(json, bbox).unwrap();
        assert_eq!(data.ways.len(), 1, "only the live line is source data");
        assert_eq!(data.ways[0].tags.way_id, 1);
        let mut view = View::default();
        view.zoom = 15.0;
        view.center = lonlat_to_merc(-3.910, 56.100);
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let scene = MapScene {
            view,
            base: None,
            rail: Arc::new(data),
            nwr_ways: Arc::new(Vec::new()),
            preview: None,
            tiles: None,
            start: None,
            end: None,
            marker: None,
        };
        paint(&scene, &mut out);
        let px = |lat: f64, lon: f64| -> [u8; 3] {
            let (u, v) = view.norm_at_lonlat(LatLon::new(lat, lon));
            let x = (u * MAP_W as f32).round() as usize;
            let y = (v * MAP_H as f32).round() as usize;
            let i = (y.min(MAP_H - 1) * MAP_W + x.min(MAP_W - 1)) * 4;
            [out[i], out[i + 1], out[i + 2]]
        };
        // The live OSM line is drawn in its main-line colour.
        assert_eq!(px(56.100, -3.910), RAIL_MAIN);
        // The dismantled line and the line with an abandoned railway key are
        // not drawn: the bare background is still there.
        assert_eq!(px(56.110, -3.910), SEA);
        assert_eq!(px(56.120, -3.910), SEA);
        assert!(
            out.chunks(4)
                .all(|p| p[..3] != RAIL_GREY[..] && p[..3] != RAIL_TUNNEL[..])
        );
    }

    #[test]
    fn map_overlay_keeps_nwr_and_real_osm_but_drops_ghost_osm() {
        let json = r#"{"elements":[
            {"type":"way","id":1,"tags":{"railway":"rail","usage":"main"},
             "geometry":[{"lat":56.1000,"lon":-3.9200},{"lat":56.1000,"lon":-3.9000}]},
            {"type":"way","id":2,"tags":{"railway":"rail","usage":"main"},
             "geometry":[{"lat":56.1300,"lon":-3.9200},{"lat":56.1300,"lon":-3.9000}]}
        ]}"#;
        let bbox = Bbox::new(56.0, -4.0, 56.2, -3.8);
        let osm = crate::openworld::fetch::parse_overpass_rail(json, bbox).unwrap();
        // NWR link follows almost the same line as OSM way 1 (a ghost).
        let nwr = vec![RailWay {
            tags: crate::openworld::map_data::RailTags {
                railway: "rail".to_string(),
                usage: "main".to_string(),
                way_id: -2_000_001,
                ..Default::default()
            },
            points: vec![
                LatLon::new(56.10002, -3.9200),
                LatLon::new(56.10002, -3.9000),
            ],
        }];
        let combined = crate::openworld::nwr::overlay_rail_data(&osm, &nwr);
        let ids: Vec<i64> = combined.ways.iter().map(|w| w.tags.way_id).collect();
        assert!(ids.contains(&-2_000_001), "NWR link must show: {ids:?}");
        assert!(ids.contains(&2), "far OSM line must show: {ids:?}");
        assert!(
            !ids.contains(&1),
            "ghost OSM line beside NWR must be dropped: {ids:?}"
        );
        let mut view = View::default();
        view.zoom = 13.5;
        view.center = lonlat_to_merc(-3.910, 56.115);
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let scene = MapScene {
            view,
            base: None,
            rail: Arc::new(osm),
            nwr_ways: Arc::new(nwr),
            preview: None,
            tiles: None,
            start: None,
            end: None,
            marker: None,
        };
        paint(&scene, &mut out);
        let has = |lat: f64, lon: f64, colour: [u8; 3]| -> bool {
            let (u, v) = view.norm_at_lonlat(LatLon::new(lat, lon));
            let x = (u * MAP_W as f32).round() as i32;
            let y = (v * MAP_H as f32).round() as i32;
            (-2..=2).any(|dy| {
                (-2..=2).any(|dx| {
                    let xx = (x + dx).clamp(0, MAP_W as i32 - 1) as usize;
                    let yy = (y + dy).clamp(0, MAP_H as i32 - 1) as usize;
                    let i = (yy * MAP_W + xx) * 4;
                    out[i..i + 3] == colour
                })
            })
        };
        assert!(has(56.100, -3.910, RAIL_MAIN), "NWR line must paint");
        assert!(has(56.130, -3.910, RAIL_MAIN), "far OSM line must paint");
    }

    #[test]
    fn painter_draws_sea_and_land() {
        let ui = OpenWorldUi::default();
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let scene = MapScene {
            view: ui.view,
            base: None,
            rail: Arc::new(ui.rail.clone()),
            nwr_ways: Arc::new(Vec::new()),
            preview: None,
            tiles: None,
            start: ui.start.as_ref().map(|s| s.snapped),
            end: ui.end.as_ref().map(|s| s.snapped),
            marker: ui.search_marker,
        };
        paint(&scene, &mut out);
        assert!(out.chunks(4).all(|p| p[3] == 255));
        assert_eq!(&out[0..3], &SEA);
        // text helper does not panic on unknown characters
        let mut c = Canvas {
            px: &mut out,
            w: MAP_W,
            h: MAP_H,
        };
        draw_text(
            &mut c,
            10.0,
            10.0,
            "Stirling (UK) & Dunblane",
            [255, 255, 255],
            1,
            true,
        );
    }
}

#[test]
fn slow_or_failed_plan_does_not_block_and_ends_with_a_plain_message() {
    let planner = PreviewPlanner::spawn_with(|_job| {
        std::thread::sleep(std::time::Duration::from_millis(250));
        Err(
            "The map service did not answer. Check your internet connection, then click Retry."
                .to_string(),
        )
    });
    let job = PreviewJob {
        key: (1, 2, 3, 4, 5),
        from: LatLon::new(56.1, -3.9),
        to: LatLon::new(56.2, -3.9),
        start_name: "A".to_string(),
        end_name: "B".to_string(),
        rail: RailData::default(),
        line: Vec::new(),
        rest: Vec::new(),
    };
    let started = std::time::Instant::now();
    planner.submit(job);
    assert!(
        started.elapsed() < std::time::Duration::from_millis(100),
        "submit must return to the UI thread at once"
    );
    // The worker is still busy: the UI thread can keep painting, and no
    // result is forced out early.
    assert!(planner.poll().is_empty());
    let wait = std::time::Instant::now();
    let mut got = Vec::new();
    while wait.elapsed() < std::time::Duration::from_secs(2) {
        got = planner.poll();
        if !got.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(got.len(), 1, "slow plan must finish off-thread");
    let message = got[0]
        .result
        .as_ref()
        .err()
        .expect("failed plan gives an error")
        .clone();
    assert!(message.contains("map service did not answer"), "{message}");
    let mut ui = OpenWorldUi::default();
    ui.preview = PreviewState::Failed(message);
    assert!(!ui.can_start(true));
}

#[test]
fn start_driving_enabled_once_a_plan_exists_without_tiles_or_rail_loaded() {
    let mut tags = crate::openworld::map_data::RailTags {
        railway: "rail".to_string(),
        gauge_mm: Some(1435.0),
        way_id: 1,
        ..Default::default()
    };
    tags.usage = "main".to_string();
    let data = RailData {
        ways: vec![RailWay {
            tags,
            points: vec![LatLon::new(56.0, -3.0), LatLon::new(56.05, -3.0)],
        }],
        ..Default::default()
    };
    let plan = crate::openworld::graph::plan_route(
        &data,
        LatLon::new(56.0, -3.0),
        LatLon::new(56.05, -3.0),
        "A",
        "B",
    )
    .expect("route exists");
    let mut ui = OpenWorldUi::default();
    // No map rail data and no map tiles are loaded, yet the route plan
    // alone is enough to enable Start driving.
    assert!(ui.rail.ways.is_empty());
    assert!(ui.nwr_ways.is_empty());
    ui.preview = PreviewState::Loading;
    assert!(!ui.can_start(true));
    ui.preview = PreviewState::Ready(plan);
    assert!(ui.can_start(true));
    assert!(!ui.can_start(false));
}

/// Timing line for the map screen, on with OW_MAP_TIMING=1. Kept behind an
/// env hook so the benchmark can be rerun later without touching the code.
pub fn map_timing(msg: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("OW_MAP_TIMING").is_some()) {
        return;
    }
    let t = START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32();
    bevy::log::info!("OW map timing: {t:6.2} s  {msg}");
}
