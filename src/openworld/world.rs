//! Open World world builder and streamer.
//!
//! Builds the 3D world along a planned corridor from live data: rail profile
//! on the Copernicus DEM, real track (ballast, sleepers, rails, and masts
//! and wires where the ways are tagged electrified), the terrain around the
//! corridor, station platforms, buildings from footprints with real roofs,
//! roads, water, woodland and trees. The corridor is built in chunks. Only
//! chunks a few kilometres ahead of the train are kept in the scene; chunks
//! behind the train are freed.
//!
//! This is the first build of the world (stage c). Textured PBR materials,
//! wind sway and the photoreal look follow in the renderer stages.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::builder::{Receiver as RtReceiver, build_photo_chunk};
use super::clearance;
use super::corridor::{CorridorData, TreeKind};
use super::corridor_stream::{
    CORRIDOR_CACHE_VERSION, CORRIDOR_CHUNK_LEN_M, CORRIDOR_SOURCE_OVERPASS, ChunkFetchOutcome,
    CorridorChunkSpec, fetch_corridor_reply, load_corridor_chunk_cached, plan_corridor_chunks,
};
use super::dem::DemCache;
use super::graph::RoutePlan;
use super::map_data::{Bbox, RailWay, haversine_m};
use super::materials::{OwMaterials, Surface};
use super::route_build::{self, Alignment, from_local, to_local};
use super::route_build::{AlignStructureKind, RoadCrossing};
use super::{LatLon, SessionKind};
use crate::route::TrackPath;
use crate::settings::{Quality, SessionEntity, Settings};

/// Length of one streamed chunk in metres along the track.
pub const CHUNK_LEN_M: f32 = CORRIDOR_CHUNK_LEN_M;

/// OS Open Zoomstack is off for Open World. Britain is built from the
/// Network Rail Track Model plus OpenStreetMap, the same as everywhere else.
pub(crate) const OPENWORLD_USE_OS: bool = false;

/// True when a map feature with this source may be drawn in Open World.
pub(crate) fn os_source_allowed(source: &str) -> bool {
    OPENWORLD_USE_OS || (!source.contains("OS Open") && source != "OS")
}
/// Length of the route alignment built before driving starts, metres.
/// Later stretches are built in the background as the train moves.
const START_ALIGN_M: f32 = 4500.0;
/// How much of the route is added by one background extension, metres.
const EXTEND_M: f32 = 4000.0;
/// Overlap with the built alignment kept when building a new stretch, metres.
const EXTEND_OVERLAP_M: f32 = 300.0;
/// Start building the next stretch when this much built track is left, metres.
const EXTEND_TRIGGER_M: f32 = 2200.0;
/// Install budget while the loading screen is up (larger batches).
const LOADING_INSTALL_MAX_PIECES: usize = 48;
const LOADING_INSTALL_BUDGET_MS: u64 = 12;
/// How far ahead of the train chunks are kept built. About two 500 m chunks
/// ahead of the current one, which is enough for the worker pool to finish a
/// chunk before it comes into view without keeping several extra chunks' mesh
/// buffers resident.
pub const AHEAD_M: f32 = 1100.0;
/// How far behind the train a chunk stays.
pub const BEHIND_M: f32 = 200.0;
/// Half width of the terrain built around the track.
pub const TERRAIN_HALF_WIDTH_M: f32 = 360.0;
/// Lateral distance from the track within which OSM features are built.
pub const FEATURE_RANGE_M: f32 = 225.0;
/// Standard gauge in metres (1435 mm).
pub const GAUGE_M: f32 = 1.435;
pub const RAIL_HALF_SPACING_M: f32 = GAUGE_M * 0.5 + 0.036;
pub const SLEEPER_SPACING_M: f32 = 0.65;
pub const SLEEPER_LEN_M: f32 = 2.6;
pub const BALLAST_HALF_W: f32 = 2.35;
/// Default distance between the centres of two tracks of a double line
/// (UK standard, about 11 ft 4 in). Used only when the data has no mapped
/// companion line and the way is tagged with more than one track.
pub const DEFAULT_TRACK_CENTRE_M: f32 = 3.4;
/// Two ways closer than this are the same centre line, not two tracks. This is
/// above OS/OSM generalisation error and below real double-track spacing.
pub const SAME_CENTRELINE_M: f32 = 2.4;
/// A way is a duplicate when at least this fraction of its length lies within
/// `SAME_CENTRELINE_M` of an accepted line (or the route).
const DUPLICATE_COVER_FRACTION: f32 = 0.8;
/// Sampling step for the geometric duplicate test, metres.
const DEDUPE_SAMPLE_STEP_M: f64 = 5.0;
/// A way with more than this fraction of points on the route centre line is
/// the route's own way and is not drawn again as another line.
const SAME_CENTRELINE_FRACTION: f32 = 0.5;
pub const BALLAST_DEPTH_M: f32 = 0.32;
pub const CONTACT_WIRE_HEIGHT_M: f32 = 5.3;
pub const MESSENGER_WIRE_HEIGHT_M: f32 = 6.5;

/// Source priority for the geometric duplicate filter: Network Rail links
/// first, then OS rail lines, then OpenStreetMap ways. This is a source
/// priority only; duplicates are matched by geometry, never by name.
pub fn rail_way_priority(way_id: i64) -> u8 {
    if way_id <= -2_000_000 {
        0
    } else if way_id < 0 {
        1
    } else {
        2
    }
}
fn latlon_length_m(pts: &[LatLon]) -> f64 {
    pts.windows(2).map(|w| haversine_m(w[0], w[1])).sum()
}

fn sample_latlon(pts: &[LatLon]) -> Vec<LatLon> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    let mut next = DEDUPE_SAMPLE_STEP_M;
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let seg = haversine_m(w[0], w[1]);
        if seg <= 1e-6 {
            continue;
        }
        let mut d = next - acc;
        while d <= seg {
            let t = d / seg;
            out.push(LatLon::new(
                w[0].lat + (w[1].lat - w[0].lat) * t,
                w[0].lon + (w[1].lon - w[0].lon) * t,
            ));
            next += DEDUPE_SAMPLE_STEP_M;
            d += DEDUPE_SAMPLE_STEP_M;
        }
        acc += seg;
    }
    if let Some(last) = pts.last() {
        if out.last().map_or(true, |p| haversine_m(*p, *last) > 0.05) {
            out.push(*last);
        }
    }
    out
}

const DEDUPE_CELL_DEG: f64 = 0.001;

#[derive(Default)]
struct AcceptedRailIndex {
    segments: Vec<(LatLon, LatLon)>,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl AcceptedRailIndex {
    fn insert(&mut self, line: &[LatLon]) {
        let cell = |lat: f64, lon: f64| {
            (
                (lat / DEDUPE_CELL_DEG).floor() as i32,
                (lon / DEDUPE_CELL_DEG).floor() as i32,
            )
        };
        let tolerance = f64::from(SAME_CENTRELINE_M);
        for pair in line.windows(2) {
            let mid_lat = (pair[0].lat + pair[1].lat) * 0.5;
            let lat_margin = tolerance / 110_574.0;
            let lon_margin = tolerance / (111_320.0 * mid_lat.to_radians().cos().abs().max(0.01));
            let min_lat = pair[0].lat.min(pair[1].lat) - lat_margin;
            let max_lat = pair[0].lat.max(pair[1].lat) + lat_margin;
            let min_lon = pair[0].lon.min(pair[1].lon) - lon_margin;
            let max_lon = pair[0].lon.max(pair[1].lon) + lon_margin;
            let (min_y, min_x) = cell(min_lat, min_lon);
            let (max_y, max_x) = cell(max_lat, max_lon);
            let index = self.segments.len();
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    self.cells.entry((y, x)).or_default().push(index);
                }
            }
            self.segments.push((pair[0], pair[1]));
        }
    }

    fn is_near(&self, point: LatLon) -> bool {
        let cell = (
            (point.lat / DEDUPE_CELL_DEG).floor() as i32,
            (point.lon / DEDUPE_CELL_DEG).floor() as i32,
        );
        self.cells.get(&cell).is_some_and(|indices| {
            indices.iter().any(|&index| {
                point_segment_distance_m(point, self.segments[index])
                    <= f64::from(SAME_CENTRELINE_M)
            })
        })
    }
}

fn point_segment_distance_m(point: LatLon, segment: (LatLon, LatLon)) -> f64 {
    let mx = 111_320.0 * point.lat.to_radians().cos();
    let my = 110_574.0;
    let (a, b) = (segment.0, segment.1);
    let (ax, ay) = ((a.lon - point.lon) * mx, (a.lat - point.lat) * my);
    let (bx, by) = ((b.lon - point.lon) * mx, (b.lat - point.lat) * my);
    let (dx, dy) = (bx - ax, by - ay);
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared <= f64::EPSILON {
        0.0
    } else {
        (-(ax * dx + ay * dy) / length_squared).clamp(0.0, 1.0)
    };
    (ax + t * dx).hypot(ay + t * dy)
}

fn latlon_covered_by(pts: &[LatLon], accepted: &AcceptedRailIndex) -> bool {
    let samples = sample_latlon(pts);
    if samples.is_empty() {
        return false;
    }
    let near = samples
        .iter()
        .filter(|point| accepted.is_near(**point))
        .count();
    near as f32 >= samples.len() as f32 * DUPLICATE_COVER_FRACTION
}

fn sample_local_points(pts: &[Vec2]) -> Vec<Vec2> {
    sample_local_points_at_step(pts, DEDUPE_SAMPLE_STEP_M as f32)
}

fn sample_local_points_at_step(pts: &[Vec2], step: f32) -> Vec<Vec2> {
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    let mut next = step;
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let seg = w[0].distance(w[1]);
        if seg <= 1e-6 {
            continue;
        }
        let mut d = next - acc;
        while d <= seg {
            out.push(w[0] + (w[1] - w[0]) * (d / seg));
            next += step;
            d += step;
        }
        acc += seg;
    }
    if let Some(last) = pts.last() {
        if out.last().map_or(true, |p| p.distance(*last) > 0.05) {
            out.push(*last);
        }
    }
    out
}

fn local_polyline_length(pts: &[Vec2]) -> f32 {
    pts.windows(2).map(|w| w[0].distance(w[1])).sum()
}

const LOCAL_SPATIAL_CELL_M: f32 = 100.0;

#[derive(Clone, Copy)]
struct LocalSegment {
    a: Vec2,
    b: Vec2,
    s0: f32,
    s1: f32,
}

#[derive(Default)]
struct LocalSegmentIndex {
    segments: Vec<LocalSegment>,
    cells: HashMap<(i32, i32), Vec<usize>>,
    bounds: Option<(i32, i32, i32, i32)>,
}

impl LocalSegmentIndex {
    fn from_alignment(alignment: &Alignment) -> Self {
        let mut index = Self::default();
        for pair in alignment.samples.windows(2) {
            index.insert_segment(LocalSegment {
                a: pair[0].local,
                b: pair[1].local,
                s0: pair[0].s_m,
                s1: pair[1].s_m,
            });
        }
        index
    }

    fn insert_polyline(&mut self, points: &[Vec2]) {
        for pair in points.windows(2) {
            self.insert_segment(LocalSegment {
                a: pair[0],
                b: pair[1],
                s0: 0.0,
                s1: 0.0,
            });
        }
    }

    fn insert_segment(&mut self, segment: LocalSegment) {
        let cell = |p: Vec2| {
            (
                (p.x / LOCAL_SPATIAL_CELL_M).floor() as i32,
                (p.y / LOCAL_SPATIAL_CELL_M).floor() as i32,
            )
        };
        let min = cell(segment.a.min(segment.b));
        let max = cell(segment.a.max(segment.b));
        let index = self.segments.len();
        for y in min.1..=max.1 {
            for x in min.0..=max.0 {
                self.cells.entry((x, y)).or_default().push(index);
            }
        }
        self.bounds = Some(match self.bounds {
            Some((min_x, min_y, max_x, max_y)) => (
                min_x.min(min.0),
                min_y.min(min.1),
                max_x.max(max.0),
                max_y.max(max.1),
            ),
            None => (min.0, min.1, max.0, max.1),
        });
        self.segments.push(segment);
    }

    fn project(&self, point: Vec2, max_distance: f32) -> Option<(f32, f32, f32)> {
        if !max_distance.is_finite() || max_distance < 0.0 {
            return None;
        }
        let cell_x = (point.x / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let cell_y = (point.y / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let radius_cells = (max_distance / LOCAL_SPATIAL_CELL_M).ceil() as i32 + 1;
        let mut best = (max_distance * max_distance, 0.0, 0.0, max_distance);
        let mut found = false;
        for y in cell_y - radius_cells..=cell_y + radius_cells {
            for x in cell_x - radius_cells..=cell_x + radius_cells {
                let Some(indices) = self.cells.get(&(x, y)) else {
                    continue;
                };
                for &index in indices {
                    let segment = self.segments[index];
                    let delta = segment.b - segment.a;
                    let len2 = delta.length_squared();
                    let t = if len2 > 1e-8 {
                        ((point - segment.a).dot(delta) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let closest = segment.a + delta * t;
                    let offset = point - closest;
                    let d2 = offset.length_squared();
                    if d2 <= best.0 {
                        let tangent = if len2 > 1e-8 {
                            delta / len2.sqrt()
                        } else {
                            Vec2::Y
                        };
                        let right = Vec2::new(tangent.y, -tangent.x);
                        best = (
                            d2,
                            segment.s0 + (segment.s1 - segment.s0) * t,
                            offset.dot(right),
                            d2.sqrt(),
                        );
                        found = true;
                    }
                }
            }
        }
        found.then_some((best.1, best.2, best.3))
    }

    fn nearest(&self, point: Vec2) -> Option<(f32, f32, f32)> {
        if self.segments.is_empty() {
            return None;
        }
        let cell_x = (point.x / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let cell_y = (point.y / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let Some((min_x, min_y, max_x, max_y)) = self.bounds else {
            return None;
        };
        let max_ring = (cell_x - min_x)
            .abs()
            .max((cell_x - max_x).abs())
            .max((cell_y - min_y).abs())
            .max((cell_y - max_y).abs());
        let mut best = (f32::INFINITY, 0.0, 0.0);
        for ring in 0..=max_ring {
            for y in cell_y - ring..=cell_y + ring {
                for x in cell_x - ring..=cell_x + ring {
                    if ring > 0
                        && x != cell_x - ring
                        && x != cell_x + ring
                        && y != cell_y - ring
                        && y != cell_y + ring
                    {
                        continue;
                    }
                    let Some(indices) = self.cells.get(&(x, y)) else {
                        continue;
                    };
                    for &index in indices {
                        let segment = self.segments[index];
                        let delta = segment.b - segment.a;
                        let len2 = delta.length_squared();
                        let t = if len2 > 1e-8 {
                            ((point - segment.a).dot(delta) / len2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let closest = segment.a + delta * t;
                        let offset = point - closest;
                        let d2 = offset.length_squared();
                        if d2 < best.0 {
                            let tangent = if len2 > 1e-8 {
                                delta / len2.sqrt()
                            } else {
                                Vec2::Y
                            };
                            best = (
                                d2,
                                segment.s0 + (segment.s1 - segment.s0) * t,
                                offset.dot(Vec2::new(tangent.y, -tangent.x)),
                            );
                        }
                    }
                }
            }
            if best.0.is_finite()
                && best.0.sqrt() <= (ring.saturating_sub(1) as f32) * LOCAL_SPATIAL_CELL_M
            {
                break;
            }
        }
        best.0
            .is_finite()
            .then_some((best.1, best.2, best.0.sqrt()))
    }

    fn is_near(&self, point: Vec2, max_distance: f32) -> bool {
        self.project(point, max_distance).is_some()
    }

    /// True when `point` lies on an accepted line within `max_distance` and
    /// runs parallel to it (same direction within about 45 degrees).
    fn parallel_near(&self, point: Vec2, dir: Vec2, max_distance: f32) -> bool {
        if dir.length_squared() < 0.25 {
            return false;
        }
        let cell_x = (point.x / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let cell_y = (point.y / LOCAL_SPATIAL_CELL_M).floor() as i32;
        let radius_cells = (max_distance / LOCAL_SPATIAL_CELL_M).ceil() as i32 + 1;
        let max2 = max_distance * max_distance;
        for y in cell_y - radius_cells..=cell_y + radius_cells {
            for x in cell_x - radius_cells..=cell_x + radius_cells {
                let Some(indices) = self.cells.get(&(x, y)) else {
                    continue;
                };
                for &index in indices {
                    let segment = self.segments[index];
                    let delta = segment.b - segment.a;
                    let len2 = delta.length_squared();
                    if len2 <= 1e-8 {
                        continue;
                    }
                    let t = ((point - segment.a).dot(delta) / len2).clamp(0.0, 1.0);
                    let closest = segment.a + delta * t;
                    if point.distance_squared(closest) > max2 {
                        continue;
                    }
                    let tangent = delta / len2.sqrt();
                    if tangent.dot(dir).abs() >= 0.7 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn local_covered_by(pts: &[Vec2], accepted: &LocalSegmentIndex) -> bool {
    let samples = sample_local_points(pts);
    if samples.is_empty() || accepted.segments.is_empty() {
        return false;
    }
    let near = samples
        .iter()
        .filter(|p| accepted.is_near(**p, SAME_CENTRELINE_M))
        .count();
    near as f32 >= samples.len() as f32 * DUPLICATE_COVER_FRACTION
}

/// Cut out the stretches of a rail line that run on top of a line already
/// accepted (the route or a higher-priority track). A crossing stays whole;
/// only a shared parallel stretch is removed, so every rail has one owner.
fn split_parallel_overlap(pts: &[Vec2], accepted: &LocalSegmentIndex) -> Vec<Vec<Vec2>> {
    let samples = sample_local_points(pts);
    if samples.len() < 2 {
        return Vec::new();
    }
    let mut pieces: Vec<Vec<Vec2>> = Vec::new();
    let mut cur: Vec<Vec2> = Vec::new();
    let flush = |cur: &mut Vec<Vec2>, pieces: &mut Vec<Vec<Vec2>>| {
        if cur.len() >= 2 && local_polyline_length(cur) >= 2.0 {
            pieces.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for (i, p) in samples.iter().enumerate() {
        let prev = if i > 0 { samples[i - 1] } else { *p };
        let next = if i + 1 < samples.len() {
            samples[i + 1]
        } else {
            *p
        };
        let dir = (next - prev).normalize_or_zero();
        if accepted.parallel_near(*p, dir, SAME_CENTRELINE_M) {
            flush(&mut cur, &mut pieces);
        } else {
            cur.push(*p);
        }
    }
    flush(&mut cur, &mut pieces);
    pieces
}

/// Drop rail ways that describe the same rails as a higher-priority source
/// (or an earlier, longer way of the same source). Geometry decides: a way is
/// dropped when most of its length lies within `SAME_CENTRELINE_M` of the
/// lines already accepted. Network Rail links win over OS rail lines, which
/// win over OpenStreetMap ways; lines unique to a source are all kept.
pub fn dedupe_rail_ways(ways: &mut Vec<RailWay>) {
    if ways.len() < 2 {
        return;
    }
    let mut order: Vec<usize> = (0..ways.len()).collect();
    order.sort_by(|&a, &b| {
        rail_way_priority(ways[a].tags.way_id)
            .cmp(&rail_way_priority(ways[b].tags.way_id))
            .then_with(|| {
                latlon_length_m(&ways[b].points).total_cmp(&latlon_length_m(&ways[a].points))
            })
    });
    let mut keep = vec![false; ways.len()];
    let mut accepted = AcceptedRailIndex::default();
    for idx in order {
        if latlon_covered_by(&ways[idx].points, &accepted) {
            continue;
        }
        keep[idx] = true;
        accepted.insert(&ways[idx].points);
    }
    let mut i = 0;
    ways.retain(|_| {
        let k = keep[i];
        i += 1;
        k
    });
}

// --- Prepared session data --------------------------------------------------

/// How the rest of the route plan is produced as the train moves.
pub struct RouteContinuation {
    /// Final destination click point.
    pub destination: LatLon,
    /// True when the next stretch is planned from the NWR index.
    pub nwr_indexed: bool,
    /// Remaining plan points for a non-NWR route (trimmed as it is used).
    pub remaining_plan: Vec<LatLon>,
    /// Full route length from the route plan, metres.
    pub total_length_m: f64,
    /// True when the initial alignment already reaches the route end.
    pub complete: bool,
}

/// Everything the loading thread prepared for an Open World session.
pub struct OwPrepared {
    pub route_name: String,
    pub alignment: Alignment,
    pub track: Option<TrackPath>,
    pub corridor: CorridorData,
    pub dem: DemCache,
    pub bbox: Bbox,
    pub summary: String,
    pub osm_timestamp: String,
    pub corridor_cached: bool,
    pub nwr_path: Option<PathBuf>,
    /// End distance of the chunks fetched before driving starts.
    pub corridor_ready_until_s: f32,
    pub continuation: RouteContinuation,
    pub has_nwr: bool,
    pub has_os: bool,
    /// True when the startup OS read was applied to the prepared corridor.
    pub startup_os_applied: bool,
}

#[derive(Resource, Default)]
pub struct OwPreparedSlot(pub Option<OwPrepared>);

/// Channel and progress shared with the Open World loading thread.
#[derive(Resource)]
pub struct OwLoadingTask {
    pub receiver: Mutex<Option<Receiver<Result<OwPrepared, String>>>>,
    pub progress: Arc<Mutex<crate::LoadingProgress>>,
}

impl Default for OwLoadingTask {
    fn default() -> Self {
        Self {
            receiver: Mutex::new(None),
            progress: Arc::new(Mutex::new(crate::LoadingProgress::stage("Waiting..."))),
        }
    }
}

// --- Local features ---------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OwBuilding {
    pub outline: Vec<Vec2>,
    /// Inner rings (courtyards, light wells) in the local frame.
    pub holes: Vec<Vec<Vec2>>,
    pub height: f32,
    pub kind: String,
    pub roof: f32,
    pub roof_shape: String,
    /// `building:colour` / `roof:colour` as sRGB bytes when tagged.
    pub wall_colour: Option<[u8; 3]>,
    pub roof_colour: Option<[u8; 3]>,
    pub levels: u32,
    pub name: String,
    /// Source map and layer that supplied this footprint.
    pub source: &'static str,
    pub layer: &'static str,
    /// True when the footprint contains the railway line: an over-track
    /// shed (built with its ends open toward the platforms).
    pub shed: bool,
    /// A shop, cafe, pub or other public building (`shop`/`amenity` tag).
    pub shop: bool,
    /// Centre along the track and reach, for chunk assignment.
    pub s: f32,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct OwRoad {
    pub id: i64,
    pub points: Vec<Vec2>,
    pub width: f32,
    pub kind: super::corridor::RoadKind,
    pub bridge: bool,
    pub tunnel: bool,
    /// OSM `cutting=yes` / `embankment=yes` tags on the road way.
    pub cutting: bool,
    pub embankment: bool,
    /// Where and how this road crosses the railway, when it does.
    pub crossing: Option<RoadCrossing>,
    pub lanes: Option<u32>,
    pub oneway: bool,
    pub maxspeed_kmh: Option<f32>,
    pub sidewalk: super::corridor::Sidewalk,
    pub surface: String,
    pub source: &'static str,
    pub layer: &'static str,
    pub s: f32,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct OwWaterLine {
    pub points: Vec<Vec2>,
    pub kind: super::corridor::WaterKind,
    pub source: &'static str,
    pub layer: &'static str,
    pub s: f32,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct OwWaterArea {
    pub outline: Vec<Vec2>,
    /// River, stream, canal or drain: the surface follows the valley slope.
    pub kind: super::corridor::WaterKind,
    pub source: &'static str,
    pub layer: &'static str,
    pub level: f32,
    pub s: f32,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct OwArea {
    pub outline: Vec<Vec2>,
    pub kind: super::corridor::AreaKind,
    pub bbox: (f32, f32, f32, f32),
    pub leaf_type: String,
    pub source: &'static str,
    pub layer: &'static str,
    pub s: f32,
    pub radius: f32,
}

#[derive(Debug, Clone)]
pub struct OwTree {
    pub pos: Vec2,
    pub kind: super::corridor::TreeKind,
    pub height: f32,
    pub s: f32,
}

#[derive(Debug, Clone)]
pub struct OwPlatform {
    pub outline: Vec<Vec2>,
    pub area: bool,
    pub source: &'static str,
    pub layer: &'static str,
    pub s: f32,
    pub radius: f32,
}

/// A named railway station beside the route. It carries the name board,
/// station building and canopy; the platform geometry comes from its mapped
/// platform ways, or is laid along the track when the source has none.
#[derive(Debug, Clone)]
pub struct OwStation {
    pub name: String,
    pub pos: Vec2,
    pub kind: String,
    pub s: f32,
    pub radius: f32,
    /// True when mapped platform geometry already sits at this station.
    pub has_platform: bool,
    /// Half the platform length along the track, metres.
    pub platform_half_len: f32,
}

/// Another railway line near the train: a loop, a siding, a branch, a
/// preserved or light line, or another main line. The planned route is
/// built as the drivable track and is not repeated here.
#[derive(Debug, Clone)]
pub struct OwRail {
    pub points: Vec<Vec2>,
    pub s: f32,
    pub radius: f32,
    /// A short switch or crossover connector. It uses the same complete
    /// track bed (ballast, sleepers and rails) as plain line.
    pub connector: bool,
    /// Track data source that drew this line: NWR, OS or OSM.
    pub source: &'static str,
    /// Use class for colour tint: 0 main, 1 siding/yard, 2 disused.
    pub look: u8,
}

/// Wall, fence or guard-rail polyline near the route.
#[derive(Debug, Clone)]
pub struct OwBarrier {
    pub kind: super::corridor::BarrierKind,
    pub points: Vec<Vec2>,
    pub s: f32,
    pub radius: f32,
}

/// A bench, shelter, bin or other piece of street furniture.
#[derive(Debug, Clone)]
pub struct OwFurniture {
    pub kind: super::corridor::FurnitureKind,
    pub pos: Vec2,
    pub s: f32,
}

/// A street lamp or other single point prop.
#[derive(Debug, Clone)]
pub struct OwPoint {
    pub pos: Vec2,
    pub s: f32,
}

/// A gantry way crossing the tracks.
#[derive(Debug, Clone)]
pub struct OwGantry {
    pub points: Vec<Vec2>,
    pub s: f32,
    pub radius: f32,
}

/// One Network Rail switch node (VALANCY 3): the through route, the
/// diverging route and the three link centrelines that meet at the node.
/// The chunk builder makes one shared turnout assembly for this node.
#[derive(Debug, Clone, PartialEq)]
pub struct OwTurnout {
    pub node: Vec2,
    /// Through centre line, ordered from the backward link through the node
    /// to the forward link.
    pub through: Vec<Vec2>,
    /// Diverging centre line, ordered from the node outward.
    pub diverging: Vec<Vec2>,
    /// The three link centrelines, each ordered outward from the node.
    pub links: Vec<Vec<Vec2>>,
    pub s: f32,
    pub radius: f32,
}

/// Corridor features projected into the local track frame (x east, z north).
#[derive(Debug, Clone, Default)]
pub struct OwFeatures {
    pub buildings: Vec<OwBuilding>,
    pub roads: Vec<OwRoad>,
    pub water_lines: Vec<OwWaterLine>,
    pub water_areas: Vec<OwWaterArea>,
    pub areas: Vec<OwArea>,
    pub trees: Vec<OwTree>,
    /// Hedgerows as local polylines (planted as dense bush rows).
    pub hedges: Vec<Vec<Vec2>>,
    hedge_ranges: Vec<(f32, f32)>,
    pub platforms: Vec<OwPlatform>,
    /// Named stations beside the route.
    pub stations: Vec<OwStation>,
    pub masts: Vec<Vec2>,
    mast_s: Vec<f32>,
    pub signals: Vec<Vec2>,
    signal_s: Vec<f32>,
    /// Every other railway line near the route (screened, sidings, loops,
    /// branches and other main lines).
    pub rails: Vec<OwRail>,
    /// Source that drew the driven route line: NWR, OS or OSM.
    pub route_source: &'static str,
    /// One shared assembly per Network Rail switch node.
    pub turnouts: Vec<OwTurnout>,
    /// Wall, fence and guard-rail lines near the route.
    pub barriers: Vec<OwBarrier>,
    /// Small street furniture near the route: benches, shelters, bins...
    pub furniture: Vec<OwFurniture>,
    /// Street lamps near the route.
    pub lamps: Vec<OwPoint>,
    /// Road traffic signal poles near the route.
    pub traffic_signals: Vec<OwPoint>,
    /// Gantries spanning the tracks.
    pub gantries: Vec<OwGantry>,
}

impl OwFeatures {
    /// Add features projected from a newly fetched corridor chunk, keeping
    /// one copy of objects that the chunk boxes returned twice.
    pub fn merge_from(&mut self, other: OwFeatures) {
        let road_ids: HashSet<i64> = self.roads.iter().map(|r| r.id).collect();
        for r in other.roads {
            if !road_ids.contains(&r.id) {
                self.roads.push(r);
            }
        }
        for b in other.buildings {
            let c = centroid(&b.outline);
            if !self.buildings.iter().any(|x| {
                centroid(&x.outline).distance(c) < 0.5 && (x.height - b.height).abs() < 0.2
            }) {
                self.buildings.push(b);
            }
        }
        for t in other.trees {
            if !self.trees.iter().any(|x| x.pos.distance(t.pos) < 0.2) {
                self.trees.push(t);
            }
        }
        for w in other.water_lines {
            if !self
                .water_lines
                .iter()
                .any(|x| x.s == w.s && x.radius == w.radius)
            {
                self.water_lines.push(w);
            }
        }
        for w in other.water_areas {
            if !self
                .water_areas
                .iter()
                .any(|x| x.s == w.s && x.radius == w.radius)
            {
                self.water_areas.push(w);
            }
        }
        for a in other.areas {
            if !self
                .areas
                .iter()
                .any(|x| x.bbox == a.bbox && x.kind == a.kind)
            {
                self.areas.push(a);
            }
        }
        for p in other.platforms {
            if !self
                .platforms
                .iter()
                .any(|x| x.s == p.s && x.radius == p.radius)
            {
                self.platforms.push(p);
            }
        }
        for st in other.stations {
            if !self.stations.iter().any(|x| {
                (x.pos.distance(st.pos) < 120.0 || (x.s - st.s).abs() < 120.0)
                    && (x.name == st.name || x.name.is_empty() || st.name.is_empty())
            }) {
                self.stations.push(st);
            }
        }
        let mut rails: Vec<OwRail> = self.rails.drain(..).chain(other.rails).collect();
        rails.sort_by(|a, b| {
            feature_rail_priority(a.source)
                .cmp(&feature_rail_priority(b.source))
                .then_with(|| {
                    local_polyline_length(&b.points).total_cmp(&local_polyline_length(&a.points))
                })
        });
        let mut accepted = LocalSegmentIndex::default();
        self.rails = rails
            .into_iter()
            .filter_map(|rail| {
                if local_covered_by(&rail.points, &accepted) {
                    return None;
                }
                accepted.insert_polyline(&rail.points);
                Some(rail)
            })
            .collect();
        for t in other.turnouts {
            if !self.turnouts.iter().any(|x| x.node.distance(t.node) < 0.5) {
                self.turnouts.push(t);
            }
        }
        for b in other.barriers {
            if !self
                .barriers
                .iter()
                .any(|x| x.s == b.s && x.radius == b.radius)
            {
                self.barriers.push(b);
            }
        }
        for g in other.gantries {
            if !self
                .gantries
                .iter()
                .any(|x| x.s == g.s && x.radius == g.radius)
            {
                self.gantries.push(g);
            }
        }
        for f in other.furniture {
            if !self.furniture.iter().any(|x| x.pos.distance(f.pos) < 0.2) {
                self.furniture.push(f);
            }
        }
        for l in other.lamps {
            if !self.lamps.iter().any(|x| x.pos.distance(l.pos) < 0.2) {
                self.lamps.push(l);
            }
        }
        for s in other.traffic_signals {
            if !self
                .traffic_signals
                .iter()
                .any(|x| x.pos.distance(s.pos) < 0.2)
            {
                self.traffic_signals.push(s);
            }
        }
        for (index, h) in other.hedges.into_iter().enumerate() {
            if !self
                .hedges
                .iter()
                .any(|x| x.len() == h.len() && x.first() == h.first())
            {
                self.hedges.push(h);
                self.hedge_ranges
                    .push(other.hedge_ranges.get(index).copied().unwrap_or((0.0, 0.0)));
            }
        }
        for (index, m) in other.masts.into_iter().enumerate() {
            if !self.masts.iter().any(|x| x.distance(m) < 0.2) {
                self.masts.push(m);
                self.mast_s
                    .push(other.mast_s.get(index).copied().unwrap_or(0.0));
            }
        }
        for (index, s) in other.signals.into_iter().enumerate() {
            if !self.signals.iter().any(|x| x.distance(s) < 0.2) {
                self.signals.push(s);
                self.signal_s
                    .push(other.signal_s.get(index).copied().unwrap_or(0.0));
            }
        }
    }

    pub(crate) fn retain_s_window(&mut self, lo: f32, hi: f32) -> bool {
        let before = self.feature_count();
        self.buildings
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.roads
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.water_lines
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.water_areas
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.areas
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.trees
            .retain(|feature| s_in_window(feature.s, 0.0, lo, hi));
        self.platforms
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.stations
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.rails
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.turnouts
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.barriers
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        self.furniture
            .retain(|feature| s_in_window(feature.s, 0.0, lo, hi));
        self.lamps
            .retain(|feature| s_in_window(feature.s, 0.0, lo, hi));
        self.traffic_signals
            .retain(|feature| s_in_window(feature.s, 0.0, lo, hi));
        self.gantries
            .retain(|feature| s_in_window(feature.s, feature.radius, lo, hi));
        retain_s_parallel(&mut self.masts, &mut self.mast_s, lo, hi);
        retain_s_parallel(&mut self.signals, &mut self.signal_s, lo, hi);
        retain_hedges(&mut self.hedges, &mut self.hedge_ranges, lo, hi);
        before != self.feature_count()
    }

    fn feature_count(&self) -> usize {
        self.buildings.len()
            + self.roads.len()
            + self.water_lines.len()
            + self.water_areas.len()
            + self.areas.len()
            + self.trees.len()
            + self.hedges.len()
            + self.platforms.len()
            + self.stations.len()
            + self.masts.len()
            + self.signals.len()
            + self.rails.len()
            + self.turnouts.len()
            + self.barriers.len()
            + self.furniture.len()
            + self.lamps.len()
            + self.traffic_signals.len()
            + self.gantries.len()
    }

    /// Real allocated bytes of every feature vector and nested outline.
    pub fn memory_bytes(&self) -> usize {
        use super::memory::{string_bytes, vec_bytes};
        let mut bytes = vec_bytes(&self.buildings)
            + vec_bytes(&self.roads)
            + vec_bytes(&self.water_lines)
            + vec_bytes(&self.water_areas)
            + vec_bytes(&self.areas)
            + vec_bytes(&self.trees)
            + vec_bytes(&self.hedges)
            + vec_bytes(&self.hedge_ranges)
            + vec_bytes(&self.platforms)
            + vec_bytes(&self.stations)
            + vec_bytes(&self.masts)
            + vec_bytes(&self.mast_s)
            + vec_bytes(&self.signals)
            + vec_bytes(&self.signal_s)
            + vec_bytes(&self.rails)
            + vec_bytes(&self.turnouts)
            + vec_bytes(&self.barriers)
            + vec_bytes(&self.furniture)
            + vec_bytes(&self.lamps)
            + vec_bytes(&self.traffic_signals)
            + vec_bytes(&self.gantries);
        for b in &self.buildings {
            bytes += vec_bytes(&b.outline)
                + string_bytes(&b.kind)
                + string_bytes(&b.roof_shape)
                + string_bytes(&b.name);
        }
        for r in &self.roads {
            bytes += vec_bytes(&r.points) + string_bytes(&r.surface);
        }
        for w in &self.water_lines {
            bytes += vec_bytes(&w.points);
        }
        for w in &self.water_areas {
            bytes += vec_bytes(&w.outline);
        }
        for a in &self.areas {
            bytes += vec_bytes(&a.outline) + string_bytes(&a.leaf_type);
        }
        for p in &self.platforms {
            bytes += vec_bytes(&p.outline);
        }
        for st in &self.stations {
            bytes += string_bytes(&st.name) + string_bytes(&st.kind);
        }
        for h in &self.hedges {
            bytes += vec_bytes(h);
        }
        for r in &self.rails {
            bytes += vec_bytes(&r.points);
        }
        for t in &self.turnouts {
            bytes += vec_bytes(&t.through) + vec_bytes(&t.diverging) + vec_bytes(&t.links);
            for line in &t.links {
                bytes += vec_bytes(line);
            }
        }
        for b in &self.barriers {
            bytes += vec_bytes(&b.points);
        }
        for g in &self.gantries {
            bytes += vec_bytes(&g.points);
        }
        bytes
    }
}

impl OwData {
    fn memory_remaining_plan_bytes(&self) -> usize {
        self.route_continuation
            .as_ref()
            .map(|c| c.remaining_plan.capacity() * std::mem::size_of::<LatLon>())
            .unwrap_or(0)
    }

    fn memory_stream_bytes(&self) -> usize {
        let Some(stream) = self.stream.as_ref() else {
            return 0;
        };
        let mut bytes = 0usize;
        for chunk in stream.ready.values() {
            for piece in &chunk.pieces {
                bytes += super::memory::mesh_bytes(&piece.mesh);
            }
        }
        if let Some(install) = stream.installing.as_ref() {
            for piece in &install.pieces {
                bytes += super::memory::mesh_bytes(&piece.mesh);
            }
        }
        bytes
    }
}

/// Collect the real allocated bytes of every tracked Open World holder.
fn collect_ow_memory_rows(
    data: &OwData,
    meshes: &Assets<Mesh>,
    images: &Assets<Image>,
    chunks: &Query<&Mesh3d, With<OwChunk>>,
    textures: Option<&super::textures::OwTextures>,
    scene: Option<&super::rt::OwRtScene>,
    atlas: Option<&super::rt::OwRtAtlas>,
    basemap: Option<&super::ui::MapBasemap>,
) -> (Vec<(&'static str, usize, String)>, usize) {
    use super::memory::{arc_vec_bytes, image_bytes, mesh_bytes, vec_bytes};
    let mut rows: Vec<(&'static str, usize, String)> = Vec::new();
    let last_nwr = super::nwr::last_index_bytes();
    rows.push((
        "NWR index and cached windows",
        0,
        format!(
            "0 B held (not kept open; index per window read {} B); window data freed after merge",
            last_nwr
        ),
    ));
    let tail = data.memory_remaining_plan_bytes();
    rows.push((
        "route plan and tail",
        tail,
        format!(
            "{} B plan tail, route_complete={}",
            tail, data.route_complete
        ),
    ));
    let align = data
        .alignment
        .as_ref()
        .map(|a| a.memory_bytes())
        .unwrap_or(0);
    let align_samples = data
        .alignment
        .as_ref()
        .map(|a| a.samples.len())
        .unwrap_or(0);
    rows.push((
        "alignment samples",
        align,
        format!("{align_samples} sample(s)"),
    ));
    rows.push((
        "feature vectors (buildings/roads/trees/platforms/areas/masts)",
        data.features.memory_bytes(),
        format!(
            "{} building(s), {} road(s), {} tree(s), {} platform(s), {} area(s), {} mast(s)",
            data.features.buildings.len(),
            data.features.roads.len(),
            data.features.trees.len(),
            data.features.platforms.len(),
            data.features.areas.len(),
            data.features.masts.len()
        ),
    ));
    let dem = data.dem.as_ref().map(|d| d.memory_bytes()).unwrap_or(0);
    rows.push(("DEM tile cache", dem, String::new()));
    let mut chunk_mesh = 0usize;
    for handle in chunks {
        if let Some(mesh) = meshes.get(&handle.0) {
            chunk_mesh += mesh_bytes(mesh);
        }
    }
    let stream_mesh = data.memory_stream_bytes();
    rows.push((
        "chunk meshes (ground, solids, plants)",
        chunk_mesh + stream_mesh,
        format!(
            "{} B installed CPU mesh data, {} B build queue",
            chunk_mesh, stream_mesh
        ),
    ));
    let render_mesh = super::memory::RENDER_MESH_BYTES.load(std::sync::atomic::Ordering::Relaxed);
    rows.push((
        "render-world mesh slabs (GPU vertex/index buffers)",
        render_mesh,
        "Bevy mesh slab buffers, sampled in the render world".to_string(),
    ));
    let mut rt_source = 0usize;
    for tris in data.rt_tris.values() {
        rt_source += vec_bytes(tris);
    }
    let (rt_nodes, rt_tris, rt_chunks) = scene
        .map(|s| {
            (
                arc_vec_bytes(&s.nodes),
                arc_vec_bytes(&s.tris),
                s.tri_count as usize,
            )
        })
        .unwrap_or((0, 0, 0));
    rows.push((
        "RT BVH triangle and node buffers",
        rt_source + rt_nodes + rt_tris,
        format!(
            "{} B chunk RT triangles, {} B BVH nodes, {} B flat triangles, {} chunk(s)",
            rt_source, rt_nodes, rt_tris, rt_chunks
        ),
    ));
    let mut tex = 0usize;
    if let Some(t) = textures {
        for handle in &t.all {
            if let Some(img) = images.get(handle) {
                tex += image_bytes(img);
            }
        }
        if let Some(img) = images.get(&t.water_normal) {
            tex += image_bytes(img);
        }
    }
    rows.push(("textures", tex, String::new()));
    let mut water = 0usize;
    if let Some(a) = atlas {
        if let Some(img) = images.get(&a.reflection) {
            water += image_bytes(img);
        }
        if let Some(img) = images.get(&a.refraction) {
            water += image_bytes(img);
        }
    }
    rows.push((
        "water (ray-traced reflection/refraction atlases)",
        water,
        String::new(),
    ));
    let base = basemap
        .and_then(|b| b.0.as_ref())
        .map(|b| b.memory_bytes())
        .unwrap_or(0);
    rows.push(("basemap", base, String::new()));
    let total: usize = rows.iter().map(|(_, b, _)| *b).sum();
    (rows, total)
}

/// Log a real memory report after Route ready and again after 10 km.
#[allow(clippy::too_many_arguments)]
pub fn log_openworld_memory(
    kind: Res<SessionKind>,
    data: Res<OwData>,
    state: Res<crate::train::TrainState>,
    meshes: Res<Assets<Mesh>>,
    images: Res<Assets<Image>>,
    chunks: Query<&Mesh3d, With<OwChunk>>,
    textures: Option<Res<super::textures::OwTextures>>,
    scene: Option<Res<super::rt::OwRtScene>>,
    atlas: Option<Res<super::rt::OwRtAtlas>>,
    basemap: Option<Res<super::ui::MapBasemap>>,
    mut log: ResMut<super::memory::OwMemoryLog>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    // Optional peak breakdown trace: when OW_MEM_TRACE is set, log the holder
    // rows whenever RSS or peak RSS reaches a new high. This finds the real
    // peak moment during loading and driving, not only the ready/10 km rows.
    if std::env::var_os("OW_MEM_TRACE").is_some() {
        let (rss_now, hwm_now) = super::memory::rss_bytes();
        let step = 16 * 1024 * 1024u64;
        if rss_now > log.trace_peak_rss + step || hwm_now > log.trace_peak_hwm + step {
            let (rows, total) = collect_ow_memory_rows(
                &data,
                &meshes,
                &images,
                &chunks,
                textures.as_deref(),
                scene.as_deref(),
                atlas.as_deref(),
                basemap.as_deref(),
            );
            use super::memory::format_bytes;
            let unlisted = (rss_now as usize).saturating_sub(total);
            info!(
                "OW mem trace: RSS {}, peak RSS {}, listed holders {} ({}), unlisted {} ({})",
                format_bytes(rss_now as usize),
                format_bytes(hwm_now as usize),
                format_bytes(total),
                total,
                format_bytes(unlisted),
                unlisted
            );
            for (name, bytes, note) in rows {
                if note.is_empty() {
                    info!(
                        "OW mem trace:   {name}: {bytes} B ({})",
                        format_bytes(bytes)
                    );
                } else {
                    info!(
                        "OW mem trace:   {name}: {bytes} B ({}) - {note}",
                        format_bytes(bytes)
                    );
                }
            }
            log.trace_peak_rss = log.trace_peak_rss.max(rss_now);
            log.trace_peak_hwm = log.trace_peak_hwm.max(hwm_now);
        }
    }
    log.playing_frames = log.playing_frames.saturating_add(1);
    let label = if !log.ready_logged {
        if log.playing_frames < 2 {
            return;
        }
        log.ready_logged = true;
        Some("Route ready".to_string())
    } else if !log.ten_km_logged {
        let align_len = data.alignment.as_ref().map(|a| a.length_m).unwrap_or(0.0);
        let at_route_end =
            data.route_complete && align_len > 0.0 && state.s_front >= align_len - 400.0;
        if state.s_front >= 10_000.0 || at_route_end {
            log.ten_km_logged = true;
            if state.s_front >= 10_000.0 {
                Some(format!("10 km (s {:.0} m)", state.s_front))
            } else {
                Some(format!("route end (s {:.0} m)", state.s_front))
            }
        } else {
            None
        }
    } else {
        None
    };
    let Some(label) = label else {
        return;
    };
    let (rows, total) = collect_ow_memory_rows(
        &data,
        &meshes,
        &images,
        &chunks,
        textures.as_deref(),
        scene.as_deref(),
        atlas.as_deref(),
        basemap.as_deref(),
    );
    let (rss, hwm) = super::memory::rss_bytes();
    use super::memory::format_bytes;
    let unlisted = (rss as usize).saturating_sub(total);
    info!(
        "OW memory [{label}]: RSS {}, peak RSS {}, listed holders {} ({})",
        format_bytes(rss as usize),
        format_bytes(hwm as usize),
        format_bytes(total),
        total
    );
    for (name, bytes, note) in rows {
        if note.is_empty() {
            info!(
                "OW memory [{label}]:   {name}: {bytes} B ({})",
                format_bytes(bytes)
            );
        } else {
            info!(
                "OW memory [{label}]:   {name}: {bytes} B ({}) - {note}",
                format_bytes(bytes)
            );
        }
    }
    info!(
        "OW memory [{label}]:   unlisted (renderer baseline, allocator gaps, thread stacks): {unlisted} B ({})",
        format_bytes(unlisted)
    );
}

/// Building, road, tree and platform counts for one chunk span.
pub fn scenery_counts_for_chunk(
    features: &OwFeatures,
    s0: f32,
    s1: f32,
) -> (usize, usize, usize, usize) {
    let buildings = features
        .buildings
        .iter()
        .filter(|b| s_in_window(b.s, b.radius, s0, s1))
        .count();
    let roads = features
        .roads
        .iter()
        .filter(|r| s_in_window(r.s, r.radius, s0, s1))
        .count();
    let trees = features
        .trees
        .iter()
        .filter(|t| t.s >= s0 && t.s <= s1)
        .count();
    let platforms = features
        .platforms
        .iter()
        .filter(|p| s_in_window(p.s, p.radius, s0, s1))
        .count();
    (buildings, roads, trees, platforms)
}

fn s_in_window(s: f32, radius: f32, lo: f32, hi: f32) -> bool {
    s + radius >= lo && s - radius <= hi
}

fn feature_rail_priority(source: &str) -> u8 {
    match source {
        "NWR" => 0,
        "OS" => 1,
        _ => 2,
    }
}

fn retain_s_parallel<T>(items: &mut Vec<T>, distances: &mut Vec<f32>, lo: f32, hi: f32) {
    let mut index = 0;
    items.retain(|_| {
        let keep = distances
            .get(index)
            .is_some_and(|s| s_in_window(*s, 0.0, lo, hi));
        index += 1;
        keep
    });
    distances.retain(|s| s_in_window(*s, 0.0, lo, hi));
}

fn retain_hedges(lines: &mut Vec<Vec<Vec2>>, ranges: &mut Vec<(f32, f32)>, lo: f32, hi: f32) {
    let mut index = 0;
    lines.retain(|_| {
        let keep = ranges
            .get(index)
            .is_some_and(|(s, radius)| s_in_window(*s, *radius, lo, hi));
        index += 1;
        keep
    });
    ranges.retain(|(s, radius)| s_in_window(*s, *radius, lo, hi));
}

/// Session state of the Open World world: prepared route, features and the
/// chunks that are currently in the scene.
#[derive(Resource)]
pub struct OwData {
    /// Background corridor chunk fetcher for the rest of the route.
    pub corridor_fetch: Option<CorridorFetcher>,
    corridor_specs: Vec<CorridorChunkSpec>,
    corridor_fetched: HashSet<i32>,
    nwr_specs: Vec<CorridorChunkSpec>,
    nwr_fetched: HashSet<i32>,
    nwr_path: Option<PathBuf>,
    nwr_routed_way_ids: Vec<i64>,
    nwr_fetcher: Option<NwrFetcher>,
    os_fetcher: Option<OsFetcher>,
    projection: Option<ProjectionContext>,
    os_specs: Vec<CorridorChunkSpec>,
    os_fetched: HashSet<i32>,
    has_nwr: bool,
    has_os: bool,
    /// True while the first window waits for per-chunk OS data to arrive.
    startup_os_pending: bool,
    /// True once the initial chunks have been queued on the worker pool.
    initial_queued: bool,
    /// Scenery totals of the first installed window.
    initial_scenery: (usize, usize, usize, usize),
    use_osm: bool,
    corridor_spec_next_idx: i32,
    route_continuation: Option<RouteContinuation>,
    route_complete: bool,
    align_extend: Option<Mutex<std::sync::mpsc::Receiver<Result<ExtensionResult, String>>>>,
    alignment_extension_started: Option<std::time::Instant>,
    route_name_track: String,
    /// End distance of the contiguous corridor chunks ready to build into.
    pub corridor_ready_until_s: f32,
    /// Whether all planned corridor data has arrived.
    pub corridor_data_complete: bool,
    /// Chunks whose full span has corridor data, or for which no more corridor
    /// data is pending.
    pub corridor_ready_chunks: HashSet<i32>,
    /// Prepared session data handed over by `prepare_session`.
    pub prepared: Option<OwPrepared>,
    pub alignment: Option<Alignment>,
    route_index: Option<Arc<LocalSegmentIndex>>,
    pub features: Arc<OwFeatures>,
    pub corridors: Option<CorridorData>,
    pub dem: Option<DemCache>,
    pub chunks: HashSet<i32>,
    pub route_name: String,
    pub summary: String,
    pub osm_timestamp: String,
    /// Ray-tracing receivers (water planes and window glass) per chunk.
    pub receivers: BTreeMap<i32, Vec<RtReceiver>>,
    /// Ray-tracing triangles of the spawned chunks (BVH source).
    pub rt_tris: BTreeMap<i32, Vec<super::rt::RtTri>>,
    /// Camera blocker boxes (world-axis min, max) of the spawned chunks.
    pub cam_boxes: BTreeMap<i32, Vec<(Vec3, Vec3)>>,
    /// Background chunk builder and its bounded queues.
    pub stream: Option<ChunkStreamer>,
    /// Chunks still to install behind the loading screen, and their total.
    pub initial_indices: HashSet<i32>,
    pub initial_total: usize,
    /// Feature revision used for the queued initial chunks.
    initial_feature_revision: u64,
    /// Clear text from a failed or panicking chunk worker, shown instead of
    /// hanging the loading screen.
    pub chunk_error: Option<String>,
    /// When each chunk first had to wait for a slow or missing map source.
    chunk_wait: HashMap<i32, Instant>,
    /// When the loading screen first waited for the first chunks, so a
    /// stalled build can end with a plain message instead of hanging.
    pub loading_wait_started: Option<Instant>,
    /// Start of the first-window wait for OS map data.
    startup_os_started: Option<Instant>,
    /// Consecutive route extension failures, and the next retry time.
    extension_failures: u32,
    extension_retry_at: Option<Instant>,
    /// Old chunk entities kept on screen until their rebuilt replacement is
    /// installed, so a map update never blanks a visible chunk.
    stale_chunks: std::collections::HashMap<i32, Vec<Entity>>,
    /// Old chunk entities ready to despawn after their replacement commits.
    pending_despawns: Vec<Entity>,
    /// Pieces of a cancelled partial install, despawned at once so they can
    /// never sit beside the rebuilt chunk as a second ground surface.
    orphan_despawns: Vec<Entity>,
    /// Chunks whose ground was withheld because only some DEM heights were
    /// real; they are rebuilt when the DEM data is complete.
    dem_partial_chunks: HashSet<i32>,
    /// Next time to rebuild the withheld chunks.
    dem_retry_at: Option<Instant>,
    /// Render-thread chunk streaming cost of the last frame (for timing logs).
    pub stream_ms: f32,
    /// Mesh buffers added to the scene in the last frame.
    pub stream_pieces: u32,
    feature_revision: u64,
}

impl Default for OwData {
    fn default() -> Self {
        Self {
            prepared: None,
            corridor_fetch: None,
            corridor_specs: Vec::new(),
            corridor_fetched: HashSet::new(),
            nwr_specs: Vec::new(),
            nwr_fetched: HashSet::new(),
            nwr_path: None,
            nwr_routed_way_ids: Vec::new(),
            nwr_fetcher: None,
            os_fetcher: None,
            projection: None,
            os_specs: Vec::new(),
            os_fetched: HashSet::new(),
            has_nwr: false,
            has_os: false,
            startup_os_pending: false,
            initial_queued: false,
            initial_feature_revision: 0,
            initial_scenery: (0, 0, 0, 0),
            use_osm: true,
            corridor_spec_next_idx: 0,
            route_continuation: None,
            route_complete: false,
            align_extend: None,
            alignment_extension_started: None,
            route_name_track: String::new(),
            corridor_ready_until_s: 0.0,
            corridor_data_complete: true,
            corridor_ready_chunks: HashSet::new(),
            alignment: None,
            route_index: None,
            features: Arc::new(OwFeatures::default()),
            corridors: None,
            dem: None,
            chunks: HashSet::new(),
            route_name: String::new(),
            summary: String::new(),
            osm_timestamp: String::new(),
            receivers: BTreeMap::new(),
            rt_tris: BTreeMap::new(),
            cam_boxes: BTreeMap::new(),
            stale_chunks: std::collections::HashMap::new(),
            pending_despawns: Vec::new(),
            orphan_despawns: Vec::new(),
            dem_partial_chunks: HashSet::new(),
            dem_retry_at: None,
            stream: None,
            initial_indices: HashSet::new(),
            initial_total: 0,
            chunk_error: None,
            chunk_wait: HashMap::new(),
            loading_wait_started: None,
            startup_os_started: None,
            extension_failures: 0,
            extension_retry_at: None,
            stream_ms: 0.0,
            stream_pieces: 0,
            feature_revision: 0,
        }
    }
}

/// Background fetcher for the corridor chunks after the initial look-ahead.
pub struct CorridorFetcher {
    rx: Mutex<Receiver<Result<CorridorFetchOutcome, (i32, String)>>>,
    join: Option<JoinHandle<()>>,
    remaining: usize,
    indices: Vec<i32>,
}

/// Snapshot needed by a fetch worker to project features into the local
/// track frame and find road crossings without using the render thread.
#[derive(Clone)]
struct ProjectionContext {
    alignment: Arc<Alignment>,
    route_index: Arc<LocalSegmentIndex>,
    dem_root: PathBuf,
}

impl ProjectionContext {
    fn project(
        &self,
        corridor: &CorridorData,
        with_crossings: bool,
    ) -> (OwFeatures, Vec<RoadCrossing>) {
        let mut dem = DemCache::with_root(self.dem_root.clone());
        let mut align = (*self.alignment).clone();
        let mut crossings = Vec::new();
        if with_crossings {
            route_build::extend_road_crossings(&mut align, corridor, &mut dem);
            let ids: HashSet<i64> = corridor.roads.iter().map(|r| r.id).collect();
            crossings = align
                .road_crossings
                .iter()
                .filter(|c| ids.contains(&c.road_id))
                .cloned()
                .collect();
        }
        // Project the roads with the crossings already resolved, so every
        // OwRoad carries its crossing and the bridge builder draws its deck.
        let features = project_features_indexed(&align, corridor, &mut dem, &self.route_index);
        (features, crossings)
    }
}

struct CorridorFetchOutcome {
    outcome: ChunkFetchOutcome,
    precomputed: Option<(OwFeatures, Vec<RoadCrossing>)>,
}

struct OsFetchOutcome {
    spec: CorridorChunkSpec,
    data: super::os::OsCorridor,
    cached: bool,
    precomputed: Option<(OwFeatures, Vec<RoadCrossing>, String)>,
}

struct NwrFetchOutcome {
    specs: Vec<CorridorChunkSpec>,
    data: CorridorData,
    features: Option<OwFeatures>,
}

struct NwrFetcher {
    rx: Mutex<Receiver<Result<NwrFetchOutcome, (Vec<i32>, String)>>>,
    join: Option<JoinHandle<()>>,
    remaining: usize,
    indices: Vec<i32>,
}

struct OsFetcher {
    rx: Mutex<Receiver<Result<OsFetchOutcome, (i32, String)>>>,
    join: Option<JoinHandle<()>>,
    remaining: usize,
    indices: Vec<i32>,
}

impl Drop for NwrFetcher {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl NwrFetcher {
    fn spawn(
        path: PathBuf,
        chunks: Vec<CorridorChunkSpec>,
        routed_way_ids: Vec<i64>,
        projection: Option<ProjectionContext>,
    ) -> Option<Self> {
        if chunks.is_empty() {
            return None;
        }
        let indices = chunks.iter().map(|spec| spec.index).collect::<Vec<_>>();
        let window = CorridorChunkSpec {
            index: chunks.first()?.index,
            s0: chunks
                .iter()
                .map(|spec| spec.s0)
                .fold(f32::INFINITY, f32::min),
            s1: chunks
                .iter()
                .map(|spec| spec.s1)
                .fold(f32::NEG_INFINITY, f32::max),
            bbox: Bbox::new(
                chunks
                    .iter()
                    .map(|spec| spec.bbox.south)
                    .fold(f64::INFINITY, f64::min),
                chunks
                    .iter()
                    .map(|spec| spec.bbox.west)
                    .fold(f64::INFINITY, f64::min),
                chunks
                    .iter()
                    .map(|spec| spec.bbox.north)
                    .fold(f64::NEG_INFINITY, f64::max),
                chunks
                    .iter()
                    .map(|spec| spec.bbox.east)
                    .fold(f64::NEG_INFINITY, f64::max),
            ),
        };
        let (tx, rx) = mpsc::channel();
        let error_indices = indices.clone();
        let join = std::thread::Builder::new()
            .name("ow-nwr-read".into())
            .spawn(move || {
                let read_started = std::time::Instant::now();
                let result = super::nwr::read_zip_near(&path, window.bbox);
                let read_s = read_started.elapsed().as_secs_f32();
                match result {
                    Ok(model) => {
                        let mut data = CorridorData::default();
                        data.bbox = window.bbox;
                        if !model.links.is_empty() {
                            model.apply_to_corridor(&mut data);
                            data.nwr_routed_way_ids = routed_way_ids;
                        }
                        let features = projection.as_ref().map(|p| p.project(&data, false).0);
                        info!(
                            "Open World NWR window {:.0}-{:.0} m: zip index read {:.2} s, {} link(s)",
                            window.s0, window.s1, read_s, model.links.len()
                        );
                        let _ = tx.send(Ok(NwrFetchOutcome {
                            specs: chunks,
                            data,
                            features,
                        }));
                    }
                    Err(error) if error == "Track Model zip has no links in the corridor" => {
                        let mut data = CorridorData::default();
                        data.bbox = window.bbox;
                        let features = projection.as_ref().map(|p| p.project(&data, false).0);
                        let _ = tx.send(Ok(NwrFetchOutcome {
                            specs: chunks,
                            data,
                            features,
                        }));
                    }
                    Err(error) => {
                        let _ = tx.send(Err((error_indices, error)));
                    }
                }
            })
            .ok()?;
        Some(Self {
            rx: Mutex::new(rx),
            join: Some(join),
            remaining: 1,
            indices,
        })
    }
}

impl Drop for OsFetcher {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl OsFetcher {
    fn spawn(
        chunks: Vec<CorridorChunkSpec>,
        projection: Option<ProjectionContext>,
    ) -> Option<Self> {
        if chunks.is_empty() {
            return None;
        }
        let indices: Vec<i32> = chunks.iter().map(|spec| spec.index).collect();
        let worker_indices = indices.clone();
        let remaining = chunks.len();
        let (tx, rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("ow-os-read".into())
            .spawn(move || {
                let store = match super::os::OsStore::open_if_present() {
                    Some(Ok(store)) => store,
                    Some(Err(error)) => {
                        for index in &worker_indices {
                            let _ = tx.send(Err((*index, error.clone())));
                        }
                        return;
                    }
                    None => {
                        for index in &worker_indices {
                            let _ = tx.send(Err((*index, "OS maps file is not installed".into())));
                        }
                        return;
                    }
                };
                for spec in chunks {
                    let started = std::time::Instant::now();
                    match store.read_corridor_cached(spec.bbox, |_, _, _| {}) {
                        Ok((data, cached)) => {
                            let precomputed = projection.as_ref().map(|ctx| {
                                let mut local = CorridorData::default();
                                local.bbox = spec.bbox;
                                let summary = super::os::apply_os_to_corridor(&mut local, &data);
                                for way in &mut local.rail.ways {
                                    way.tags.way_id = stable_os_feature_id(&way.points);
                                }
                                for road in &mut local.roads {
                                    road.id = stable_os_feature_id(&road.points);
                                }
                                for water in &mut local.water {
                                    water.id = stable_os_feature_id(&water.points);
                                }
                                let (features, crossings) = ctx.project(&local, true);
                                (features, crossings, summary)
                            });
                            info!(
                                "Open World OS chunk {}: read {:.2} s ({}), projection off render thread",
                                spec.index,
                                started.elapsed().as_secs_f32(),
                                if cached { "cache" } else { "spatial read" }
                            );
                            if tx
                                .send(Ok(OsFetchOutcome {
                                    spec,
                                    data,
                                    cached,
                                    precomputed,
                                }))
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(error) => {
                            if tx.send(Err((spec.index, error))).is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            rx: Mutex::new(rx),
            join: Some(join),
            remaining,
            indices,
        })
    }
}

impl Drop for CorridorFetcher {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl CorridorFetcher {
    fn spawn(
        remaining: Vec<CorridorChunkSpec>,
        projection: Option<ProjectionContext>,
    ) -> Option<Self> {
        if remaining.is_empty() {
            return None;
        }
        let count = remaining.len();
        let indices: Vec<i32> = remaining.iter().map(|spec| spec.index).collect();
        let (tx, rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("ow-corridor-fetch".into())
            .spawn(move || {
                for spec in remaining {
                    let mut attempts = 0usize;
                    loop {
                        let chunk_started = std::time::Instant::now();
                        let (result, cached) = load_corridor_chunk_cached(
                            &spec,
                            CORRIDOR_SOURCE_OVERPASS,
                            CORRIDOR_CACHE_VERSION,
                            |bbox| fetch_corridor_reply(bbox, &|_, _| {}),
                        );
                        super::proof_load(
                            "load.osm_corridor_chunk",
                            &format!("s {:.0}-{:.0} m", spec.s0, spec.s1),
                            &format!(
                                "bbox {:.4},{:.4},{:.4},{:.4}",
                                spec.bbox.south,
                                spec.bbox.west,
                                spec.bbox.north,
                                spec.bbox.east
                            ),
                            chunk_started,
                            match &result {
                                Ok(data) => Ok(format!(
                                    "cached={} ways={} stations={} buildings={}",
                                    cached,
                                    data.rail.ways.len(),
                                    data.rail.stations.len(),
                                    data.buildings.len()
                                )),
                                Err(error) => Err(format!(
                                    "source=OpenStreetMap Overpass bbox={:.4},{:.4},{:.4},{:.4} error={error}",
                                    spec.bbox.south,
                                    spec.bbox.west,
                                    spec.bbox.north,
                                    spec.bbox.east
                                )),
                            },
                        );
                        match result {
                            Ok(mut data) => {
                                let precomputed = projection.as_ref().map(|ctx| {
                                    let mut local = data.clone();
                                    let _ = super::track_align::fit_corridor_osm_rail(&mut local);
                                    local.osm_live_ways = local
                                        .rail
                                        .ways
                                        .iter()
                                        .filter(|w| w.tags.is_live())
                                        .cloned()
                                        .collect();
                                    let (features, crossings) = ctx.project(&local, true);
                                    local.bbox = data.bbox;
                                    (features, crossings)
                                });
                                let _ = &mut data;
                                if tx
                                    .send(Ok(CorridorFetchOutcome {
                                        outcome: ChunkFetchOutcome { spec, data, cached },
                                        precomputed,
                                    }))
                                    .is_err()
                                {
                                    return;
                                }
                                break;
                            }
                            Err(error) => {
                                attempts += 1;
                                if attempts >= 3 {
                                    let _ = tx.send(Err((
                                        spec.index,
                                        format!(
                                            "corridor chunk {} ({:.0}-{:.0} m): {error}",
                                            spec.index, spec.s0, spec.s1
                                        ),
                                    )));
                                    return;
                                }
                                std::thread::sleep(std::time::Duration::from_secs(1));
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            rx: Mutex::new(rx),
            join: Some(join),
            remaining: count,
            indices,
        })
    }
}

/// Marks every entity that belongs to a built chunk.
#[derive(Component)]
pub struct OwChunk(pub i32);

// --- Background chunk streaming ---------------------------------------------
//
// A 400 m chunk costs 150-300 ms to generate (terrain heights, roads, plants).
// That work now runs on one worker thread while the frame loop keeps drawing.
// The render thread only admits a bounded number of finished mesh buffers per
// frame, and only uploads/spawns a chunk that was requested far ahead.

/// Build lookahead in seconds of travel, so fast trains still get chunks early.
/// At 140 mph (62.6 m/s) 60 s is about 3.8 km.
const PREFETCH_SECONDS: f32 = 20.0;
/// Upper limit on adaptive lookahead, to keep memory bounded.
const PREFETCH_MAX_M: f32 = 1100.0;
/// Most chunks that may be building or waiting for upload at the same time.
/// Three covers one installing, one finished and one building, which is enough
/// to prefetch a dense chunk before it enters the kept window.
const MAX_OUTSTANDING_CHUNKS: usize = 2;
/// Most jobs queued to the builder pool at once.
const MAX_PENDING_JOBS: usize = 2;
/// Mesh buffers admitted to the scene per frame (the work is spread over frames).
const INSTALL_MAX_PIECES: usize = 2;
/// Time budget for admitting mesh buffers per frame.
const INSTALL_BUDGET_MS: u64 = 2;
/// A missing chunk this close to the train is needed now: build it on the
/// render thread rather than draw a hole. Normal play prefetches long before.
const URGENT_BEHIND_M: f32 = 80.0;
const URGENT_AHEAD_M: f32 = 180.0;
/// A chunk never waits longer than this for a slow or missing map source.
/// After the limit it builds with the data known now and rebuilds when more
/// source data arrives.
const SOURCE_WAIT_LIMIT: Duration = Duration::from_secs(6);
/// Wait before a failed route extension is tried again.
const EXTENSION_RETRY_DELAY: Duration = Duration::from_millis(1500);
/// After this many extension failures, build a direct fallback stretch so the
/// line never stops under the train.
const EXTENSION_FALLBACK_AFTER: u32 = 2;

struct ChunkInputs {
    /// Shared with the render thread so a route extension rebuilds the track
    /// path the workers use as well as the one the train rides.
    track: Arc<std::sync::RwLock<TrackPath>>,
    quality: Quality,
    /// Root of the DEM cache each worker reads. Production uses the user
    /// data folder; tests use a private folder with a small known ground.
    dem_root: std::path::PathBuf,
}

/// Lock-protected job queue with a condition variable. A worker never holds
/// the lock while it builds a chunk, and an idle worker releases the lock
/// while it waits for the next job.
struct ChunkQueue {
    jobs: Mutex<VecDeque<ChunkJob>>,
    cv: Condvar,
    closed: std::sync::atomic::AtomicBool,
}

impl ChunkQueue {
    fn new() -> Self {
        Self {
            jobs: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn close(&self) {
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        self.cv.notify_all();
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::Acquire)
    }
}

struct ChunkJob {
    idx: i32,
    /// Snapshot of the world data when the job is queued, so new corridor
    /// chunks fetched while driving are used by the chunks built after them.
    alignment: Arc<Alignment>,
    features: Arc<OwFeatures>,
}

enum PieceKind {
    Ground,
    GroundEdgeStart,
    GroundEdgeEnd,
    Glass,
    Surface(Surface),
    Broad,
    Conifer,
    Bush,
    Grass,
    Water,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChunkEdgeSide {
    Start,
    End,
}

/// Closed wall on a chunk end. It hides while the neighbouring chunk covers
/// that edge, and shows again when no neighbour covers it.
#[derive(Component)]
pub(crate) struct OwChunkEdge {
    idx: i32,
    side: ChunkEdgeSide,
}

struct InstallPiece {
    kind: PieceKind,
    mesh: Mesh,
    shadow: bool,
    probe: Option<super::builder::SheetProbe>,
}

struct BuiltChunk {
    idx: i32,
    pieces: Vec<InstallPiece>,
    receivers: Vec<RtReceiver>,
    obstacles: Vec<(Vec3, Vec3)>,
    rt_tris: Vec<super::rt::RtTri>,
    tree_count: usize,
    dem_partial: bool,
}

impl BuiltChunk {
    fn into_install(self) -> ChunkInstall {
        ChunkInstall {
            idx: self.idx,
            pieces: VecDeque::from(self.pieces),
            spawned: Vec::new(),
            receivers: self.receivers,
            obstacles: self.obstacles,
            rt_tris: self.rt_tris,
            tree_count: self.tree_count,
            dem_partial: self.dem_partial,
        }
    }
}

struct ChunkInstall {
    idx: i32,
    pieces: VecDeque<InstallPiece>,
    /// Entities already spawned for this install, so a cancelled partial
    /// install can despawn every piece it put in the world.
    spawned: Vec<Entity>,
    receivers: Vec<RtReceiver>,
    obstacles: Vec<(Vec3, Vec3)>,
    rt_tris: Vec<super::rt::RtTri>,
    tree_count: usize,
    dem_partial: bool,
}

pub struct ChunkStreamer {
    queue: Option<Arc<ChunkQueue>>,
    shared_track: Arc<std::sync::RwLock<TrackPath>>,
    rx: Mutex<Receiver<Result<BuiltChunk, (i32, String)>>>,
    workers: Vec<JoinHandle<()>>,
    /// Jobs sent to the builder but not returned yet.
    pending: HashSet<i32>,
    /// Built chunks waiting for their turn to be added to the scene.
    ready: BTreeMap<i32, BuiltChunk>,
    /// Chunk whose mesh buffers are being added a few per frame.
    installing: Option<ChunkInstall>,
    /// Chunks whose in-flight worker result is out of date after new corridor
    /// features arrived; the result is dropped and the chunk is built again.
    stale: HashSet<i32>,
    last_dir: f32,
    snapshot: Option<(u64, Arc<Alignment>, Arc<OwFeatures>)>,
}

impl Drop for ChunkStreamer {
    fn drop(&mut self) {
        // Tell idle workers to exit, then wake any worker waiting for work.
        if let Some(queue) = self.queue.take() {
            queue.close();
        }
        for join in self.workers.drain(..) {
            let _ = join.join();
        }
    }
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

fn build_chunk_worker(
    inputs: Arc<ChunkInputs>,
    queue: Arc<ChunkQueue>,
    done: Sender<Result<BuiltChunk, (i32, String)>>,
) {
    let mut dem = DemCache::with_root(inputs.dem_root.clone());
    loop {
        let job = {
            let mut q = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = q.pop_front() {
                    break Some(job);
                }
                if queue.is_closed() {
                    break None;
                }
                q = queue.cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Some(job) = job else { break };
        let idx = job.idx;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            build_chunk_off_thread(&inputs, &mut dem, &job)
        }));
        let sent = match result {
            Ok(built) => done.send(Ok(built)),
            Err(payload) => {
                let msg = panic_text(payload);
                bevy::log::error!(
                    "Open World chunk worker panic in chunk {idx} (s {:.0}-{:.0} m): {msg}; building the chunk without map features so the line stays drawn",
                    idx as f32 * CHUNK_LEN_M,
                    (idx as f32 + 1.0) * CHUNK_LEN_M
                );
                // Never leave a hole in the line because one feature failed.
                // Build the same chunk with no map features: track, ballast,
                // sleepers and ground still come from the alignment and DEM.
                let fallback_job = ChunkJob {
                    idx,
                    alignment: job.alignment.clone(),
                    features: Arc::new(OwFeatures::default()),
                };
                let fallback = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    build_chunk_off_thread(&inputs, &mut dem, &fallback_job)
                }));
                match fallback {
                    Ok(built) => {
                        bevy::log::warn!(
                            "Open World chunk {idx}: fallback chunk built with track and ground only"
                        );
                        done.send(Ok(built))
                    }
                    Err(_) => done.send(Err((idx, msg))),
                }
            }
        };
        if sent.is_err() {
            break;
        }
    }
}

fn spawn_chunk_pool(inputs: Arc<ChunkInputs>) -> ChunkStreamer {
    let shared_track = inputs.track.clone();
    let queue = Arc::new(ChunkQueue::new());
    let (res_tx, res_rx) = mpsc::channel::<Result<BuiltChunk, (i32, String)>>();
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(2, 4);
    let mut workers = Vec::new();
    for w in 0..worker_count {
        let inputs = inputs.clone();
        let jobs = queue.clone();
        let done = res_tx.clone();
        match std::thread::Builder::new()
            .name(format!("ow-chunk-builder-{w}"))
            .spawn(move || build_chunk_worker(inputs, jobs, done))
        {
            Ok(join) => workers.push(join),
            Err(e) => {
                warn!("Open World: chunk worker {w} failed to start ({e})");
                break;
            }
        }
    }
    drop(res_tx);
    ChunkStreamer {
        queue: Some(queue),
        shared_track,
        rx: Mutex::new(res_rx),
        workers,
        pending: HashSet::new(),
        ready: BTreeMap::new(),
        installing: None,
        stale: HashSet::new(),
        last_dir: 1.0,
        snapshot: None,
    }
}

/// Try to take every finished chunk from the worker pool. A worker panic is
/// logged with its chunk and message and does not abort the process; the
/// failed chunk is dropped from the pending set so it cannot hang the load.
fn drain_chunk_results(data: &mut OwData, stream: &mut ChunkStreamer) -> Vec<BuiltChunk> {
    let mut raw = Vec::new();
    if let Ok(rx) = stream.rx.lock() {
        while let Ok(item) = rx.try_recv() {
            raw.push(item);
        }
    }
    let mut out = Vec::new();
    for item in raw {
        match item {
            Ok(done) => {
                stream.pending.remove(&done.idx);
                if stream.stale.remove(&done.idx) {
                    continue;
                }
                out.push(done);
            }
            Err((idx, msg)) => {
                stream.pending.remove(&idx);
                stream.stale.remove(&idx);
                data.initial_indices.remove(&idx);
                data.chunk_error = Some(format!("chunk {idx} failed: {msg}"));
                bevy::log::error!("Open World chunk {idx} failed: {msg}");
            }
        }
    }
    out
}

type ProofSourceMap =
    std::collections::BTreeMap<String, std::collections::BTreeSet<(&'static str, &'static str)>>;

fn proof_sheets_hidden(mesh: &super::builder::PhotoMesh) -> bool {
    super::builder::proof_sheets() && mesh.is_empty()
}

fn photo_mesh_probe(
    sources: &ProofSourceMap,
    key: &str,
    kind: &str,
    positions: &[[f32; 3]],
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    idx: i32,
    hidden: bool,
) -> Option<super::builder::SheetProbe> {
    if !super::builder::proof_sheets() {
        return None;
    }
    let (source, layer) = super::builder::sheet_probe_labels(sources, key);
    Some(super::builder::sheet_probe(
        kind, &source, &layer, positions, alignment, dem, track, s0, s1, idx, hidden,
    ))
}

/// Build one chunk (geometry and mesh buffers) away from the render thread.
fn build_chunk_off_thread(inputs: &ChunkInputs, dem: &mut DemCache, job: &ChunkJob) -> BuiltChunk {
    let idx = job.idx;
    let s0 = idx as f32 * CHUNK_LEN_M;
    let s1 = (s0 + CHUNK_LEN_M).min(job.alignment.length_m);
    if s1 <= s0 {
        return BuiltChunk {
            idx,
            pieces: Vec::new(),
            receivers: Vec::new(),
            obstacles: Vec::new(),
            rt_tris: Vec::new(),
            tree_count: 0,
            dem_partial: false,
        };
    }
    let started = std::time::Instant::now();
    dem.clear_failures();
    let track = inputs
        .track
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut chunk = build_photo_chunk(
        &job.alignment,
        &job.features,
        dem,
        &track,
        s0,
        s1,
        inputs.quality,
    );
    let tree_count = chunk.tree_count;
    let dem_partial = chunk.dem_partial;
    let proof_sources = std::mem::take(&mut chunk.proof_sources);
    let mut rt_tris = Vec::new();
    super::rt::collect_chunk_tris(&chunk, &mut rt_tris);
    // A worker only needs the ground around the chunk it is building; release
    // decoded DEM sub-tiles behind it so the pool does not hold the route.
    let (mut s_lat, mut w_lon, mut n_lat, mut e_lon) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for sm in &job.alignment.samples {
        if sm.s_m >= s0 - 300.0 && sm.s_m <= s1 + 300.0 {
            s_lat = s_lat.min(sm.pos.lat);
            n_lat = n_lat.max(sm.pos.lat);
            w_lon = w_lon.min(sm.pos.lon);
            e_lon = e_lon.max(sm.pos.lon);
        }
    }
    if s_lat.is_finite() {
        dem.retain_bbox(s_lat - 0.01, w_lon - 0.01, n_lat + 0.01, e_lon + 0.01);
    }
    let receivers = std::mem::take(&mut chunk.receivers);
    let obstacles = std::mem::take(&mut chunk.obstacles);
    let mut pieces = Vec::new();
    if proof_sheets_hidden(&chunk.ground) {
        if let Some(p) = photo_mesh_probe(
            &proof_sources,
            "ground",
            "ground",
            &[],
            &job.alignment,
            dem,
            &track,
            s0,
            s1,
            idx,
            true,
        ) {
            super::builder::log_sheet_line(&p, true);
        }
    }
    let ground_probe = photo_mesh_probe(
        &proof_sources,
        "ground",
        "ground",
        &chunk.ground.positions,
        &job.alignment,
        dem,
        &track,
        s0,
        s1,
        idx,
        chunk.dem_partial,
    );
    if let Some(mesh) = chunk.ground.into_mesh(false) {
        pieces.push(InstallPiece {
            kind: PieceKind::Ground,
            mesh,
            shadow: false,
            probe: ground_probe,
        });
    }
    for (buf, kind) in [
        (chunk.ground_edge_start, PieceKind::GroundEdgeStart),
        (chunk.ground_edge_end, PieceKind::GroundEdgeEnd),
    ] {
        if let Some(mesh) = buf.into_mesh(false) {
            pieces.push(InstallPiece {
                kind,
                mesh,
                shadow: false,
                probe: None,
            });
        }
    }
    // Solid surfaces: one buffer per material, as in the synchronous builder.
    for (surface, buf) in chunk.solid {
        let probe = if super::builder::proof_sheets() && !buf.is_empty() {
            let key = super::builder::surface_proof_key(surface);
            let kind = format!("surface:{surface:?}");
            photo_mesh_probe(
                &proof_sources,
                key,
                &kind,
                &buf.positions,
                &job.alignment,
                dem,
                &track,
                s0,
                s1,
                idx,
                false,
            )
        } else {
            None
        };
        let tangents = surface.spec().0.is_some() && surface != Surface::Glass;
        let Some(mesh) = buf.into_mesh(tangents) else {
            continue;
        };
        let shadow = !matches!(
            surface,
            Surface::Glass | Surface::Wire | Surface::PlatformLine
        );
        let kind = if surface == Surface::Glass {
            PieceKind::Glass
        } else {
            PieceKind::Surface(surface)
        };
        pieces.push(InstallPiece {
            kind,
            mesh,
            shadow,
            probe,
        });
    }
    for (buf, kind, name) in [
        (chunk.broad, PieceKind::Broad, "broad"),
        (chunk.conifer, PieceKind::Conifer, "conifer"),
        (chunk.bush, PieceKind::Bush, "bush"),
    ] {
        let probe = photo_mesh_probe(
            &proof_sources,
            "area",
            name,
            &buf.positions,
            &job.alignment,
            dem,
            &track,
            s0,
            s1,
            idx,
            false,
        );
        if let Some(mesh) = buf.into_mesh(false) {
            pieces.push(InstallPiece {
                kind,
                mesh,
                shadow: true,
                probe,
            });
        }
    }
    let grass_probe = photo_mesh_probe(
        &proof_sources,
        "area",
        "grass",
        &chunk.grass.positions,
        &job.alignment,
        dem,
        &track,
        s0,
        s1,
        idx,
        false,
    );
    if let Some(mesh) = chunk.grass.into_mesh(false) {
        pieces.push(InstallPiece {
            kind: PieceKind::Grass,
            mesh,
            shadow: false,
            probe: grass_probe,
        });
    }
    if proof_sheets_hidden(&chunk.water) {
        if let Some(p) = photo_mesh_probe(
            &proof_sources,
            "water",
            "water",
            &[],
            &job.alignment,
            dem,
            &track,
            s0,
            s1,
            idx,
            true,
        ) {
            super::builder::log_sheet_line(&p, true);
        }
    }
    let water_probe = photo_mesh_probe(
        &proof_sources,
        "water",
        "water",
        &chunk.water.positions,
        &job.alignment,
        dem,
        &track,
        s0,
        s1,
        idx,
        false,
    );
    if let Some(mesh) = chunk.water.into_mesh(false) {
        pieces.push(InstallPiece {
            kind: PieceKind::Water,
            mesh,
            shadow: false,
            probe: water_probe,
        });
    }
    info!(
        "Open World async chunk {:.0}-{:.0}: built in {} ms on worker ({} mesh buffer(s))",
        s0,
        s1,
        started.elapsed().as_millis(),
        pieces.len()
    );
    BuiltChunk {
        idx,
        pieces,
        receivers,
        obstacles,
        rt_tris,
        tree_count,
        dem_partial,
    }
}

fn spawn_chunk_edge(
    commands: &mut Commands,
    mats: &OwMaterials,
    idx: i32,
    side: ChunkEdgeSide,
    mesh: Handle<Mesh>,
) -> Entity {
    commands
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(mats.ground.clone()),
            Transform::IDENTITY,
            NotShadowCaster,
            Visibility::Visible,
            OwChunk(idx),
            OwChunkEdge { idx, side },
            SessionEntity,
        ))
        .id()
}

fn spawn_chunk_piece(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    mats: &OwMaterials,
    idx: i32,
    piece: InstallPiece,
) -> Entity {
    if let Some(probe) = &piece.probe {
        super::builder::log_sheet_line(probe, true);
    }
    let mesh = meshes.add(piece.mesh);
    match piece.kind {
        PieceKind::Ground => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.ground.clone()),
                Transform::IDENTITY,
                NotShadowCaster,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::GroundEdgeStart => {
            spawn_chunk_edge(commands, mats, idx, ChunkEdgeSide::Start, mesh)
        }
        PieceKind::GroundEdgeEnd => spawn_chunk_edge(commands, mats, idx, ChunkEdgeSide::End, mesh),
        PieceKind::Glass => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.glass.clone()),
                Transform::IDENTITY,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::Surface(surface) => {
            if piece.shadow {
                commands
                    .spawn((
                        Mesh3d(mesh),
                        MeshMaterial3d(mats.surface(surface)),
                        Transform::IDENTITY,
                        OwChunk(idx),
                        SessionEntity,
                    ))
                    .id()
            } else {
                commands
                    .spawn((
                        Mesh3d(mesh),
                        MeshMaterial3d(mats.surface(surface)),
                        Transform::IDENTITY,
                        NotShadowCaster,
                        OwChunk(idx),
                        SessionEntity,
                    ))
                    .id()
            }
        }
        PieceKind::Broad => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.foliage_broad.clone()),
                Transform::IDENTITY,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::Conifer => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.foliage_conifer.clone()),
                Transform::IDENTITY,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::Bush => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.bush.clone()),
                Transform::IDENTITY,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::Grass => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.grass.clone()),
                Transform::IDENTITY,
                NotShadowCaster,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
        PieceKind::Water => commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(mats.water.clone()),
                Transform::IDENTITY,
                NotShadowCaster,
                OwChunk(idx),
                SessionEntity,
            ))
            .id(),
    }
}

fn commit_install(data: &mut OwData, install: ChunkInstall) {
    if install.dem_partial {
        data.dem_partial_chunks.insert(install.idx);
    } else {
        data.dem_partial_chunks.remove(&install.idx);
    }
    // The replacement is fully spawned in this same command buffer, so the
    // old chunk entities can go without ever leaving a blank frame.
    if let Some(old) = data.stale_chunks.remove(&install.idx) {
        if super::builder::proof_sheets() {
            info!(
                "OW_SHEET commit chunk={} replaces {} old entity(ies)",
                install.idx,
                old.len()
            );
        }
        data.pending_despawns.extend(old);
    }
    if !install.rt_tris.is_empty() {
        let mut tris = install.rt_tris;
        tris.truncate(super::rt::MAX_RT_SOURCE_TRIS_PER_CHUNK);
        tris.shrink_to_fit();
        data.rt_tris.insert(install.idx, tris);
    }
    if !install.obstacles.is_empty() {
        data.cam_boxes.insert(install.idx, install.obstacles);
    }
    if !install.receivers.is_empty() {
        data.receivers.insert(install.idx, install.receivers);
    }
    data.chunks.insert(install.idx);
    let (s0, s1) = (
        install.idx as f32 * CHUNK_LEN_M,
        (install.idx as f32 + 1.0) * CHUNK_LEN_M,
    );
    let (b, r, _, p) = scenery_counts_for_chunk(&data.features, s0, s1);
    info!(
        "Open World chunk scenery {} ({:.0}-{:.0} m): {} building(s), {} road(s), {} tree(s), {} platform(s)",
        install.idx, s0, s1, b, r, install.tree_count, p
    );
    let in_first_window = data.initial_indices.contains(&install.idx);
    if in_first_window {
        data.initial_scenery.0 += b;
        data.initial_scenery.1 += r;
        data.initial_scenery.2 += install.tree_count;
        data.initial_scenery.3 += p;
    }
    let initial_done = data.initial_indices.remove(&install.idx);
    if initial_done && data.initial_total > 0 {
        let done = data.initial_total - data.initial_indices.len();
        info!(
            "Open World initial chunks: {done} of {} ready",
            data.initial_total
        );
        if data.initial_indices.is_empty() {
            let (b, r, t, p) = data.initial_scenery;
            info!(
                "Open World first installed window: {} building(s), {} road(s), {} tree(s) placed, {} platform(s)",
                b, r, t, p
            );
            super::proof_load(
                "load.first_chunk",
                &data.route_name,
                &data.route_name,
                std::time::Instant::now(),
                Ok(format!(
                    "in_initial_window chunks={} buildings={} roads={} trees={} platforms={} last_chunk={}",
                    data.initial_total, b, r, t, p, install.idx
                )),
            );
            // Loading builds chunks with the default allocator settings so it
            // stays fast. Once the window is up, switch large transient buffers
            // to mmap and trim the heap so driving does not accumulate freed
            // chunk and BVH buffers for the rest of the route.
            super::memory::tune_allocator();
            super::memory::trim_heap();
        }
        super::timing(&format!(
            "install: chunk {} committed ({done}/{})",
            install.idx, data.initial_total
        ));
    }
    if !in_first_window {
        // Driving frees large transient buffers around a chunk install; return
        // them to the OS now instead of carrying them in the allocator heap for
        // the rest of the route.
        super::memory::trim_heap();
    }
}

/// Add mesh buffers of the current chunk to the scene. `limit` is the
/// per-frame (piece count, time) budget; `None` finishes it in this frame.
fn step_install(
    commands: &mut Commands,
    data: &mut OwData,
    stream: &mut ChunkStreamer,
    meshes: &mut Assets<Mesh>,
    mats: &OwMaterials,
    centre: f32,
    limit: Option<(usize, std::time::Duration)>,
) -> usize {
    if stream.installing.is_none() {
        let pick = stream
            .ready
            .keys()
            .min_by(|a, b| {
                let da = ((**a as f32 + 0.5) * CHUNK_LEN_M - centre).abs();
                let db = ((**b as f32 + 0.5) * CHUNK_LEN_M - centre).abs();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .copied();
        if let Some(idx) = pick {
            if let Some(built) = stream.ready.remove(&idx) {
                stream.installing = Some(built.into_install());
            }
        }
    }
    let Some(inst) = stream.installing.as_mut() else {
        return 0;
    };
    let started = std::time::Instant::now();
    let mut added = 0usize;
    while let Some(piece) = inst.pieces.pop_front() {
        let entity = spawn_chunk_piece(commands, meshes, mats, inst.idx, piece);
        inst.spawned.push(entity);
        added += 1;
        if let Some((max_pieces, budget)) = limit {
            if added >= max_pieces || started.elapsed() >= budget {
                break;
            }
        }
    }
    let finished = inst.pieces.is_empty();
    if finished {
        if let Some(install) = stream.installing.take() {
            commit_install(data, install);
            for entity in data.pending_despawns.drain(..) {
                commands.entity(entity).try_despawn();
            }
        }
    }
    added
}

fn in_keep(idx: i32, lo: i32, hi: i32) -> bool {
    idx >= lo && idx <= hi
}

/// A chunk end wall is visible only when no neighbouring chunk covers it.
fn chunk_edge_visible(chunks: &HashSet<i32>, idx: i32, side: ChunkEdgeSide) -> bool {
    let neighbour = match side {
        ChunkEdgeSide::Start => idx - 1,
        ChunkEdgeSide::End => idx + 1,
    };
    !chunks.contains(&neighbour)
}

fn update_chunk_edge_visibility(data: &OwData, edges: &mut Query<(&OwChunkEdge, &mut Visibility)>) {
    for (edge, mut visibility) in edges.iter_mut() {
        *visibility = if chunk_edge_visible(&data.chunks, edge.idx, edge.side) {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

fn prune_chunks(
    commands: &mut Commands,
    data: &mut OwData,
    chunks: &Query<(Entity, &OwChunk)>,
    lo: i32,
    hi: i32,
) {
    for (entity, chunk) in chunks {
        if !in_keep(chunk.0, lo, hi) {
            if super::builder::proof_sheets() {
                info!(
                    "OW_SHEET despawn chunk={} entity={entity:?} (left range)",
                    chunk.0
                );
            }
            commands.entity(entity).try_despawn();
            // Forget the freed chunk as well, so the streamer builds it
            // again when the train comes back to it.
            data.chunks.remove(&chunk.0);
        }
    }
    let keep = |i: &i32| in_keep(*i, lo, hi);
    let gone: Vec<i32> = data
        .stale_chunks
        .keys()
        .copied()
        .filter(|i| !keep(i))
        .collect();
    for idx in gone {
        if let Some(old) = data.stale_chunks.remove(&idx) {
            for entity in old {
                commands.entity(entity).try_despawn();
            }
        }
    }
    let before = data.chunks.len();
    data.chunks.retain(keep);
    data.receivers.retain(|i, _| keep(i));
    data.rt_tris.retain(|i, _| keep(i));
    data.cam_boxes.retain(|i, _| keep(i));
    if data.chunks.len() != before {
        // Hand freed chunk buffers back to the OS now instead of carrying them
        // in the allocator heap for the rest of the route.
        super::memory::trim_heap();
    }
}

/// Bounding box of the alignment samples covering [s0, s1], plus a 380 m
/// margin on each side for features beside the track.
fn alignment_span_bbox(alignment: &Alignment, s0: f32, s1: f32) -> Bbox {
    let (mut south, mut north, mut west, mut east) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    let mut any = false;
    for sm in &alignment.samples {
        if sm.s_m >= s0 - 2.0 && sm.s_m <= s1 + 2.0 {
            south = south.min(sm.pos.lat);
            north = north.max(sm.pos.lat);
            west = west.min(sm.pos.lon);
            east = east.max(sm.pos.lon);
            any = true;
        }
    }
    if !any {
        south = alignment.origin.lat;
        north = alignment.origin.lat;
        west = alignment.origin.lon;
        east = alignment.origin.lon;
    }
    let mid_lat = (south + north) * 0.5;
    let margin_lat = 380.0 / 110_574.0;
    let margin_lon = 380.0 / (111_320.0 * mid_lat.to_radians().cos().abs().max(0.01));
    Bbox::new(
        south - margin_lat,
        west - margin_lon,
        north + margin_lat,
        east + margin_lon,
    )
}

/// Append chunk specs for any part of the alignment that does not have one
/// yet, and update which chunks have map data ready.
fn append_alignment_specs(data: &mut OwData) {
    let Some(alignment) = data.alignment.as_ref() else {
        return;
    };
    let len = alignment.length_m;
    let complete = data.route_complete || data.route_continuation.is_none();
    let chunk_count = if complete {
        (len / CHUNK_LEN_M).ceil() as i32
    } else {
        (len / CHUNK_LEN_M).floor() as i32
    };
    let start = data.corridor_spec_next_idx.max(0);
    for idx in start..chunk_count {
        let s0 = idx as f32 * CHUNK_LEN_M;
        let s1 = if complete {
            (s0 + CHUNK_LEN_M).min(len)
        } else {
            s0 + CHUNK_LEN_M
        };
        if s1 <= s0 + 0.5 {
            continue;
        }
        let spec = CorridorChunkSpec {
            index: idx,
            s0,
            s1,
            bbox: alignment_span_bbox(alignment, s0, s1),
        };
        if data.use_osm {
            data.corridor_specs.push(spec.clone());
        }
        if data.has_nwr {
            data.nwr_specs.push(spec.clone());
        }
        if OPENWORLD_USE_OS && data.has_os {
            data.os_specs.push(spec);
        }
    }
    if chunk_count > data.corridor_spec_next_idx {
        data.corridor_spec_next_idx = chunk_count;
    }
    let authoritative = data.has_nwr || data.has_os || !data.use_osm;
    if authoritative || complete {
        data.corridor_data_complete = true;
        data.corridor_ready_until_s = data.corridor_ready_until_s.max(len);
    } else {
        data.corridor_data_complete = false;
    }
    refresh_corridor_ready_chunks(data);
}

fn refresh_corridor_ready_chunks(data: &mut OwData) {
    let Some(alignment) = data.alignment.as_ref() else {
        return;
    };
    let ready_until = if data.corridor_data_complete {
        alignment.length_m
    } else {
        data.corridor_ready_until_s
    };
    let count = (alignment.length_m / CHUNK_LEN_M).ceil() as i32;
    for idx in 0..count {
        let s1 = ((idx + 1) as f32 * CHUNK_LEN_M).min(alignment.length_m);
        if s1 <= ready_until + 0.01 {
            data.corridor_ready_chunks.insert(idx);
        }
    }
}

fn in_fetch_window(
    spec: &CorridorChunkSpec,
    centre: f32,
    behind: f32,
    ahead: f32,
    dir: f32,
) -> bool {
    let (lo, hi) = if dir >= 0.0 {
        (centre - behind, centre + ahead)
    } else {
        (centre - ahead, centre + behind)
    };
    spec.s1 >= lo && spec.s0 <= hi
}

fn can_request_nwr_chunk(data: &OwData, spec: &CorridorChunkSpec) -> bool {
    !data.nwr_fetched.contains(&spec.index)
}

/// OS windows are fetched at the same time as NWR windows, not after them.
fn can_request_os_chunk(data: &OwData, spec: &CorridorChunkSpec) -> bool {
    !data.os_fetched.contains(&spec.index)
}

/// OSM gap data waits until both NWR and OS windows for the chunk are in.
fn can_request_osm_chunk(data: &OwData, spec: &CorridorChunkSpec) -> bool {
    (data.nwr_specs.is_empty() || data.nwr_fetched.contains(&spec.index))
        && (data.os_specs.is_empty() || data.os_fetched.contains(&spec.index))
        && !data.corridor_fetched.contains(&spec.index)
}

fn corridor_chunk_ready(data: &OwData, idx: i32) -> bool {
    if data.nwr_specs.iter().any(|spec| spec.index == idx) && !data.nwr_fetched.contains(&idx) {
        return false;
    }
    if data.os_specs.iter().any(|spec| spec.index == idx) && !data.os_fetched.contains(&idx) {
        return false;
    }
    let authoritative = !data.nwr_specs.is_empty() || !data.os_specs.is_empty();
    if !authoritative && !data.corridor_specs.is_empty() && !data.corridor_fetched.contains(&idx) {
        return false;
    }
    data.corridor_ready_chunks.contains(&idx)
}

/// A chunk can build when its map sources are ready, or when a source is
/// missing or too slow and the wait limit has passed. In the second case the
/// chunk still draws track and ground with the best data known now, and is
/// rebuilt if the source arrives later.
fn chunk_buildable(data: &OwData, idx: i32) -> bool {
    if corridor_chunk_ready(data, idx) {
        return true;
    }
    data.chunk_wait
        .get(&idx)
        .is_some_and(|since| since.elapsed() >= SOURCE_WAIT_LIMIT)
}

/// Keep only the features of the loaded chunk window and forget the map
/// source marks of every chunk outside it. A chunk that unloads therefore
/// fetches its map data again, so all of its scenery comes back when the
/// train returns in either direction. Memory stays bounded by the window.
fn retain_features_for_window(data: &mut OwData, lo: i32, hi: i32) {
    let lo_s = (lo as f32 * CHUNK_LEN_M).max(0.0);
    let hi_s = (hi + 1) as f32 * CHUNK_LEN_M;
    if Arc::make_mut(&mut data.features).retain_s_window(lo_s, hi_s) {
        data.feature_revision = data.feature_revision.wrapping_add(1);
    }
    let keep = |i: &i32| in_keep(*i, lo, hi);
    let mut unloaded: Vec<i32> = data
        .nwr_fetched
        .iter()
        .chain(data.os_fetched.iter())
        .chain(data.corridor_fetched.iter())
        .copied()
        .filter(|i| !keep(i))
        .collect();
    unloaded.sort_unstable();
    unloaded.dedup();
    for idx in unloaded {
        data.nwr_fetched.remove(&idx);
        data.os_fetched.remove(&idx);
        data.corridor_fetched.remove(&idx);
    }
}

fn invalidate_chunk(data: &mut OwData, idx: i32) {
    data.chunks.remove(&idx);
    data.rt_tris.remove(&idx);
    data.cam_boxes.remove(&idx);
    data.receivers.remove(&idx);
    if let Some(stream) = data.stream.as_mut() {
        stream.ready.remove(&idx);
        if stream.installing.as_ref().is_some_and(|i| i.idx == idx) {
            if let Some(install) = stream.installing.take() {
                // Pieces already spawned for the cancelled install must go at
                // once; otherwise they stay beside the rebuilt chunk as a
                // second ground sheet.
                data.orphan_despawns.extend(install.spawned);
            }
        }
        if stream.pending.contains(&idx) {
            stream.stale.insert(idx);
        }
    }
}

/// Build one chunk immediately (render thread). Used only when a chunk is
/// already needed and the worker has not delivered it, and for the initial
/// load behind the loading screen.
fn build_chunk_now(
    commands: &mut Commands,
    data: &mut OwData,
    meshes: &mut Assets<Mesh>,
    mats: &OwMaterials,
    track: &TrackPath,
    idx: i32,
    quality: Quality,
) {
    let Some(alignment) = data.alignment.take() else {
        return;
    };
    let s0 = idx as f32 * CHUNK_LEN_M;
    let s1 = (s0 + CHUNK_LEN_M).min(alignment.length_m);
    if s1 > s0 {
        spawn_chunk(
            commands, data, meshes, mats, track, &alignment, idx, quality,
        );
        data.chunks.insert(idx);
    }
    data.alignment = Some(alignment);
}

/// Wind sway for a tree or a grass tuft. The entity's origin is at its base,
/// so a small rotation about the base makes the top move in the wind.
#[derive(Component)]
pub struct OwSway {
    pub phase: f32,
    pub freq: f32,
    pub amp: f32,
    /// Wind direction in radians in the ground plane.
    pub dir: f32,
}

/// Sway trees and grass in the wind. The wind is steady in direction with a
/// slow gust envelope, so the whole lineside moves together.
pub fn sway_vegetation(
    time: Res<Time>,
    weather: Option<Res<super::weather::OwWeather>>,
    mut q: Query<(&OwSway, &mut Transform)>,
) {
    let t = time.elapsed_secs();
    let gust = 0.72 + 0.28 * (t * 0.37).sin() * (t * 0.61 + 1.3).cos();
    // Live wind speed and direction set the sway strength and axis; the
    // stored direction is the calm-day default.
    let (wind_scale, wind_dir) = weather
        .as_ref()
        .map(|w| {
            let s = w.shown;
            (
                (0.28 + s.wind_ms * 0.11).clamp(0.15, 2.4),
                Some(s.wind_dir_deg.to_radians()),
            )
        })
        .unwrap_or((1.0, None));
    for (sway, mut tf) in &mut q {
        let dir = wind_dir.unwrap_or(sway.dir);
        let amp = sway.amp * wind_scale;
        let a = (t * sway.freq + sway.phase).sin() * gust
            + (t * sway.freq * 2.17 + sway.phase * 1.7).sin() * 0.32;
        let b = (t * sway.freq * 0.83 + sway.phase * 0.6).cos() * 0.45 * gust;
        let tilt = Quat::from_axis_angle(Vec3::new(-dir.sin(), 0.0, -dir.cos()), a * amp);
        let side = Quat::from_axis_angle(Vec3::new(dir.cos(), 0.0, -dir.sin()), b * amp);
        tf.rotation = tilt * side;
    }
}

// --- Loading -----------------------------------------------------------------

fn set_progress(
    progress: &Arc<Mutex<crate::LoadingProgress>>,
    message: &str,
    done: usize,
    total: Option<usize>,
) {
    let update = total
        .map(|total| crate::LoadingProgress::measured(message, done, total))
        .unwrap_or_else(|| crate::LoadingProgress::stage(message));
    crate::report_loading_progress(progress, update);
}

/// Start the background Open World build for the route in the map preview.
pub fn start_openworld_loading(
    commands: &mut Commands,
    ui: &super::map::OpenWorldUi,
    task: &OwLoadingTask,
    existing: &Query<Entity, With<crate::LoadingRoot>>,
    use_osm: bool,
) {
    let Some(plan) = ui.preview.plan().cloned() else {
        return;
    };
    let start_name = ui
        .start
        .as_ref()
        .map(|p| super::ui::display_name(p, "Start"))
        .unwrap_or_else(|| "Start".to_string());
    let end_name = ui
        .end
        .as_ref()
        .map(|p| super::ui::display_name(p, "End"))
        .unwrap_or_else(|| "End".to_string());
    let route_name = format!("{start_name} to {end_name}");
    let proof_started = std::time::Instant::now();
    let proof_from = format!(
        "{}, {:.5},{:.5}",
        start_name, plan.start.lat, plan.start.lon
    );
    let proof_to = format!("{}, {:.5},{:.5}", end_name, plan.end.lat, plan.end.lon);
    super::proof_load(
        "load.start",
        &proof_from,
        &proof_to,
        proof_started,
        Ok(format!(
            "plan_length_km={:.2} ways={}",
            plan.length_m / 1000.0,
            plan.way_count
        )),
    );
    let thread_name = route_name.clone();
    let progress = task.progress.clone();
    set_progress(&progress, "Reading the route...", 0, None);
    let (tx, rx) = std::sync::mpsc::channel();
    if let Ok(mut slot) = task.receiver.lock() {
        *slot = Some(rx);
    }
    let progress_thread = progress.clone();
    let spawned = std::thread::Builder::new()
        .name("openworld-build".to_string())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                prepare_openworld(&plan, &thread_name, &progress_thread, use_osm)
            }))
            .unwrap_or_else(|payload| {
                Err(format!(
                    "Open World preparation thread panicked: {}",
                    panic_text(payload)
                ))
            });
            let _ = tx.send(result);
        });
    if let Err(e) = spawned {
        error!("Open World: could not start builder thread: {e}");
        let msg = format!("Could not start the world builder thread: {e}");
        set_progress(&progress, &msg, 0, None);
        return;
    }
    spawn_loading_screen(commands, existing, route_name);
}

fn spawn_loading_screen(
    commands: &mut Commands,
    existing: &Query<Entity, With<crate::LoadingRoot>>,
    route_name: String,
) {
    for entity in existing {
        commands.entity(entity).try_despawn();
    }
    commands
        .spawn((
            crate::LoadingRoot,
            Camera2d,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.02, 0.03, 0.05)),
        ))
        .with_children(|root| {
            root.spawn((
                Text::new("OPEN WORLD MODE"),
                crate::ui_theme::text_font(12.0),
                TextColor(Color::srgb(0.62, 0.70, 0.80)),
            ));
            root.spawn((
                Text::new(route_name),
                crate::ui_theme::bold_font(26.0),
                TextColor(Color::srgb(1.0, 1.0, 1.0)),
                Node {
                    margin: UiRect::top(Val::Px(6.0)),
                    ..default()
                },
            ));
            root.spawn((
                crate::LoadingText,
                Text::new("Building the world...  (3%)"),
                crate::ui_theme::text_font(13.0),
                TextColor(Color::srgb(0.78, 0.82, 0.88)),
                Node {
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                },
            ));
            root.spawn((
                crate::LoadingSpinner,
                Text::new("|"),
                crate::ui_theme::text_font(20.0),
                TextColor(Color::srgb(0.35, 0.72, 1.0)),
                Node {
                    margin: UiRect::top(Val::Px(8.0)),
                    ..default()
                },
            ));
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    height: Val::Px(10.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.14, 0.17, 0.22)),
            ))
            .with_children(|bar| {
                bar.spawn((
                    crate::LoadingFill,
                    Node {
                        width: Val::Percent(3.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.35, 0.72, 1.0)),
                ));
            });
        });
}

/// Off-thread build: corridor OSM data, DEM ground height, rail profile and
/// the game track path. Runs on the Open World loading thread only.
fn proof_corridor_params() -> Option<(f64, f64, f64)> {
    let lat: f64 = std::env::var("OW_PROOF_CORRIDOR_LAT").ok()?.parse().ok()?;
    let lon: f64 = std::env::var("OW_PROOF_CORRIDOR_LON").ok()?.parse().ok()?;
    let half: f64 = std::env::var("OW_PROOF_CORRIDOR_HALF_M")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2000.0);
    Some((lat, lon, half.max(1.0)))
}

/// Keep only the part of a plan within half_m along the polyline around the
/// point nearest the site. Test-only proof corridor limit.
fn proof_corridor_window(
    points: &[LatLon],
    lat: f64,
    lon: f64,
    half_m: f64,
) -> Option<Vec<LatLon>> {
    if points.len() < 2 {
        return None;
    }
    let site = LatLon { lat, lon };
    let mut near = 0usize;
    let mut best = f64::INFINITY;
    for (i, p) in points.iter().enumerate() {
        let d = haversine_m(*p, site);
        if d < best {
            best = d;
            near = i;
        }
    }
    let mut a = near;
    let mut b = near;
    let mut left = 0.0;
    while a > 0 && left + haversine_m(points[a], points[a - 1]) <= half_m {
        left += haversine_m(points[a], points[a - 1]);
        a -= 1;
    }
    let mut right = 0.0;
    while b + 1 < points.len() && right + haversine_m(points[b], points[b + 1]) <= half_m {
        right += haversine_m(points[b], points[b + 1]);
        b += 1;
    }
    if a == b {
        return None;
    }
    let mut out = points[a..=b].to_vec();
    // Keep the ends inside the window by interpolation when the site is not
    // in the middle of the full route.
    let _ = (&mut out, left, right);
    Some(out)
}

const OS_STARTUP_CHUNKS: usize = 8;
/// OSM corridor chunks fetched before the loading screen ends: the chunk at
/// the train and the look-ahead window. The rest load while driving.
const STARTUP_OSM_CHUNKS: usize = 3;

/// Fetch and merge a small OSM window at the start of the route. Each chunk
/// goes through the same cache and mirror failover as the streaming fetch.
/// Returns the merged data, the chunks fetched, the contiguous ready length
/// and the first error if any chunk failed.
fn fetch_startup_osm(specs: &[CorridorChunkSpec]) -> (CorridorData, Vec<i32>, f32, Option<String>) {
    let mut merged = CorridorData::default();
    let mut fetched = Vec::new();
    let mut ready_until = 0.0f32;
    let mut contiguous = true;
    let mut first_error: Option<String> = None;
    for spec in specs {
        let started = std::time::Instant::now();
        let (result, cached) = load_corridor_chunk_cached(
            spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            |bbox| fetch_corridor_reply(bbox, &|_d, _t| {}),
        );
        match result {
            Ok(data) => {
                super::proof_load(
                    "load.osm_corridor_chunk",
                    &format!(
                        "{:.5},{:.5},{:.5},{:.5}",
                        spec.bbox.south, spec.bbox.west, spec.bbox.north, spec.bbox.east
                    ),
                    "",
                    started,
                    Ok(format!(
                        "chunk={} cache={} ways={} roads={} buildings={}",
                        spec.index,
                        cached,
                        data.rail.ways.len(),
                        data.roads.len(),
                        data.buildings.len()
                    )),
                );
                merged.merge_from(&data);
                fetched.push(spec.index);
                if contiguous {
                    ready_until = ready_until.max(spec.s1);
                }
            }
            Err(error) => {
                contiguous = false;
                super::proof_load(
                    "load.osm_corridor_chunk",
                    &format!(
                        "{:.5},{:.5},{:.5},{:.5}",
                        spec.bbox.south, spec.bbox.west, spec.bbox.north, spec.bbox.east
                    ),
                    "",
                    started,
                    Err(format!(
                        "chunk={} source=OpenStreetMap Overpass error={error}",
                        spec.index
                    )),
                );
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    (merged, fetched, ready_until, first_error)
}

fn startup_os_bbox(points: &[LatLon]) -> Option<Bbox> {
    let first = *points.first()?;
    let target = (f64::from(CORRIDOR_CHUNK_LEN_M) * OS_STARTUP_CHUNKS as f64)
        .max(f64::from(START_ALIGN_M) + 100.0);
    let mut path = vec![first];
    let mut distance = 0.0;
    for pair in points.windows(2) {
        let segment = haversine_m(pair[0], pair[1]);
        if distance + segment >= target {
            let fraction = ((target - distance) / segment.max(1e-6)).clamp(0.0, 1.0);
            path.push(LatLon::new(
                pair[0].lat + (pair[1].lat - pair[0].lat) * fraction,
                pair[0].lon + (pair[1].lon - pair[0].lon) * fraction,
            ));
            break;
        }
        path.push(pair[1]);
        distance += segment;
    }
    let (south, north, west, east) = path.iter().fold(
        (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ),
        |(south, north, west, east), point| {
            (
                south.min(point.lat),
                north.max(point.lat),
                west.min(point.lon),
                east.max(point.lon),
            )
        },
    );
    let mid_lat = (south + north) * 0.5;
    let margin_lat = 380.0 / 110_574.0;
    let margin_lon = 380.0 / (111_320.0 * mid_lat.to_radians().cos().abs().max(0.01));
    Some(Bbox::new(
        south - margin_lat,
        west - margin_lon,
        north + margin_lat,
        east + margin_lon,
    ))
}

fn prepare_openworld(
    full_plan: &RoutePlan,
    route_name: &str,
    progress: &Arc<Mutex<crate::LoadingProgress>>,
    use_osm: bool,
) -> Result<OwPrepared, String> {
    let build_t0 = std::time::Instant::now();
    let mut trimmed_plan: Option<RoutePlan> = None;
    if let Some((lat, lon, half)) = proof_corridor_params() {
        if let Some(win) = proof_corridor_window(&full_plan.points, lat, lon, half) {
            info!(
                "Open World proof corridor: {:.0} m window, {} plan points",
                half * 2.0,
                win.len()
            );
            let mut p = full_plan.clone();
            p.start = *win.first().unwrap_or(&p.start);
            p.end = *win.last().unwrap_or(&p.end);
            p.length_m = win.windows(2).map(|w| haversine_m(w[0], w[1])).sum();
            p.points = win;
            trimmed_plan = Some(p);
        }
    }
    let plan = trimmed_plan.as_ref().unwrap_or(full_plan);
    let load_proof_started = std::time::Instant::now();
    let load_proof_from = format!(
        "{}, {:.5},{:.5}",
        route_name, plan.start.lat, plan.start.lon
    );
    let load_proof_to = format!("{}, {:.5},{:.5}", route_name, plan.end.lat, plan.end.lon);
    let (mut south, mut north, mut west, mut east) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for p in &plan.points {
        south = south.min(p.lat);
        north = north.max(p.lat);
        west = west.min(p.lon);
        east = east.max(p.lon);
    }
    let margin = 0.012;
    let full_bbox = Bbox::new(south - margin, west - margin, north + margin, east + margin);
    // Proof hook: keep the full route plan and full rail data, but fetch and
    // build map features only inside a small box around one site.
    let bbox = match std::env::var("OW_PROOF_MAP_BOX") {
        Ok(v) => {
            let nums: Vec<f64> = v
                .split(',')
                .filter_map(|x| x.trim().parse::<f64>().ok())
                .collect();
            if nums.len() == 4 {
                Bbox::new(nums[0], nums[1], nums[2], nums[3])
            } else {
                full_bbox
            }
        }
        Err(_) => full_bbox,
    };
    info!(
        "Open World corridor box {:.4}, {:.4}, {:.4}, {:.4}",
        bbox.south, bbox.west, bbox.north, bbox.east
    );

    // Source order for Britain: Network Rail Track Model first, then OS Open
    // Zoomstack, then OpenStreetMap only for gaps. The route is planned from
    // the cached NWR spatial index, reading links in pieces as they are
    // needed instead of loading the whole graph.
    let nwr_read_started = std::time::Instant::now();
    super::timing("startup: route plan + NWR index start");
    set_progress(
        progress,
        "Reading Network Rail Track Model index...",
        0,
        None,
    );
    let nwr_path = super::nwr::find_nwr_zip();
    let mut corridor = CorridorData::default();
    corridor.bbox = bbox;
    let mut plan = plan.clone();
    let mut nwr_active = false;
    let mut nwr_routed_way_ids = Vec::new();
    let mut nwr_destination: Option<LatLon> = None;
    let mut nwr_reached_end = false;
    let mut nwr_total_override: Option<f64> = None;
    match nwr_path.as_ref() {
        None => {
            crate::content::info(
                "Open World sources",
                format!(
                    "NWR: no Track Model zip was found in {}; using OS/OpenStreetMap rail",
                    super::nwr::nwr_data_dir().display()
                ),
            );
        }
        Some(path) => {
            let index_started = std::time::Instant::now();
            match super::nwr::NwrIndex::open(path) {
                Ok(index) => {
                    info!(
                        "OW timing: NWR index open {:.2} s",
                        index_started.elapsed().as_secs_f32()
                    );
                    let total_links = index.total_links();
                    let coverage_started = std::time::Instant::now();
                    let has_nwr_coverage = index.has_links_near(&plan.points, 250.0);
                    info!(
                        "Open World NWR coverage check: {:.2} s",
                        coverage_started.elapsed().as_secs_f32()
                    );
                    super::proof_load(
                        "load.nwr_coverage",
                        &load_proof_from,
                        &load_proof_to,
                        coverage_started,
                        Ok(format!(
                            "file={} total_links={} covers_route={}",
                            path.display(),
                            total_links,
                            has_nwr_coverage
                        )),
                    );
                    drop(index);
                    if has_nwr_coverage {
                        let start = plan.points[0];
                        let end = *plan.points.last().unwrap_or(&start);
                        let route_started = std::time::Instant::now();
                        let nwr_stage_started = route_started;
                        // Plan only the start stretch now. The next stretches are
                        // planned from the same index as the train moves, so the
                        // full NWR route is never held in memory at startup.
                        match super::nwr::plan_route_stretch_indexed(
                            path,
                            start,
                            end,
                            route_name,
                            route_name,
                            f64::from(START_ALIGN_M + 500.0),
                        ) {
                            Ok(indexed) => {
                                info!(
                                    "Open World route start stretch follows {} NWR link(s), {:.0} m (planned in {:.2} s, read {} of {} links, reached end: {})",
                                    indexed.way_ids.len(),
                                    indexed.plan.length_m,
                                    route_started.elapsed().as_secs_f32(),
                                    indexed.links_loaded,
                                    indexed.links_total,
                                    indexed.reached_end
                                );
                                nwr_routed_way_ids = indexed.way_ids.clone();
                                nwr_destination = Some(indexed.end_snap);
                                nwr_reached_end = indexed.reached_end;
                                nwr_total_override = Some(if indexed.reached_end {
                                    indexed.total_length_m
                                } else {
                                    full_plan.length_m
                                });
                                super::proof_load(
                                    "load.nwr_plan",
                                    &load_proof_from,
                                    &load_proof_to,
                                    nwr_stage_started,
                                    Ok(format!(
                                        "file={} length_km={:.2} links={} reached_end={}",
                                        path.display(),
                                        indexed.plan.length_m / 1000.0,
                                        indexed.way_ids.len(),
                                        indexed.reached_end
                                    )),
                                );
                                plan = indexed.plan;
                                nwr_active = true;
                            }
                            Err(error) => {
                                super::proof_load(
                                    "load.nwr_plan",
                                    &load_proof_from,
                                    &load_proof_to,
                                    nwr_stage_started,
                                    Err(format!("file={} error={error}", path.display())),
                                );
                                crate::content::problem(
                                    "Network Rail",
                                    format!(
                                        "{error}; NWR could not plan this route, so using OS/OpenStreetMap rail instead"
                                    ),
                                );
                            }
                        }
                    } else {
                        super::proof_load(
                            "load.nwr_plan",
                            &load_proof_from,
                            &load_proof_to,
                            std::time::Instant::now(),
                            Ok(format!(
                                "file={} skipped=no NWR link near route; using OSM rail",
                                path.display()
                            )),
                        );
                        crate::content::info(
                            "Open World sources",
                            format!(
                                "NWR: no NWR link lies near this route ({total_links} links in index); using {} rail",
                                if use_osm { "OS/OpenStreetMap" } else { "OS" }
                            ),
                        );
                    }
                }
                Err(error) => {
                    crate::content::problem(
                        "Network Rail",
                        format!("{error}; no valid NWR data, using OS/OpenStreetMap rail"),
                    );
                }
            }
        }
    }
    info!(
        "OW timing: NWR read and route plan {:.2} s",
        nwr_read_started.elapsed().as_secs_f32()
    );
    super::timing("startup: route plan done");
    // Build only the start stretch of the alignment now. The rest follows in
    // the background as the train moves; the full NWR graph is never loaded.
    let start_plan = clip_plan_prefix(&plan, START_ALIGN_M);
    let startup_osm_specs: Vec<CorridorChunkSpec> = if use_osm {
        plan_corridor_chunks(&start_plan.points, CORRIDOR_CHUNK_LEN_M)
            .into_iter()
            .take(STARTUP_OSM_CHUNKS)
            .collect()
    } else {
        Vec::new()
    };
    // Read only the OS area needed to start driving. Later chunks use the
    // same spatial index and cache as the train moves along the route.
    let os_bbox_started = std::time::Instant::now();
    let os_startup_bbox = startup_os_bbox(&start_plan.points).unwrap_or(bbox);
    info!(
        "Open World OS startup area: computed in {:.2} s",
        os_bbox_started.elapsed().as_secs_f32()
    );
    // Fetch the NWR start window and the OS start window at the same time;
    // apply NWR first, then OS, so NWR stays the top rail source.
    let nwr_startup_started = std::time::Instant::now();
    let os_startup_started = std::time::Instant::now();
    set_progress(
        progress,
        "Reading NWR and OS windows near the start...",
        0,
        None,
    );
    let nwr_path_for_thread = if nwr_active { nwr_path.clone() } else { None };
    let nwr_thread = std::thread::Builder::new()
        .name("ow-nwr-start".to_string())
        .spawn(
            move || -> Result<Option<super::nwr::NwrTrackModel>, String> {
                let Some(path) = nwr_path_for_thread else {
                    return Ok(None);
                };
                super::nwr::read_zip_near(&path, os_startup_bbox).map(Some)
            },
        );
    let os_thread: std::io::Result<
        Option<std::thread::JoinHandle<Option<(super::os::OsCorridor, bool, String)>>>,
    > = if OPENWORLD_USE_OS {
        std::thread::Builder::new()
            .name("ow-os-start".to_string())
            .spawn(move || -> Option<(super::os::OsCorridor, bool, String)> {
                let store = match super::os::OsStore::open_if_present() {
                    None => {
                        info!(
                            "OS maps data: no OS GeoPackage was found in {}",
                            super::os::os_data_dir().display()
                        );
                        return None;
                    }
                    Some(Err(error)) => {
                        crate::content::problem("OS maps", format!("{error}"));
                        return None;
                    }
                    Some(Ok(store)) => store,
                };
                let started = std::time::Instant::now();
                match store.read_corridor_cached(os_startup_bbox, |_d, _t, _l| {}) {
                    Ok((os, cached)) => {
                        info!(
                            "Open World OS maps: {} in {:.2} s: {}",
                            if cached { "cache hit" } else { "spatial read" },
                            started.elapsed().as_secs_f32(),
                            os.summary()
                        );
                        Some((os, cached, String::new()))
                    }
                    Err(error) => {
                        crate::content::problem("OS maps", format!("{error}"));
                        None
                    }
                }
            })
            .map(Some)
    } else {
        info!("Open World mode: OS Open Zoomstack is off; NWR and OpenStreetMap only");
        Ok(None)
    };
    let osm_startup_started = std::time::Instant::now();
    let startup_osm_for_thread = startup_osm_specs.clone();
    let osm_thread = if startup_osm_for_thread.is_empty() {
        None
    } else {
        std::thread::Builder::new()
            .name("ow-osm-start".to_string())
            .spawn(move || fetch_startup_osm(&startup_osm_for_thread))
            .ok()
    };
    let nwr_local_result = match nwr_thread {
        Ok(handle) => match handle.join() {
            Ok(result) => result,
            Err(_) => Err("NWR startup read thread panicked".to_string()),
        },
        Err(e) => Err(format!("could not start NWR startup read thread: {e}")),
    };
    info!(
        "OW timing: NWR start window read {:.2} s",
        nwr_startup_started.elapsed().as_secs_f32()
    );
    super::timing("startup: NWR read done");
    let os_corridor: Option<super::os::OsCorridor> = match os_thread {
        Ok(Some(handle)) => match handle.join() {
            Ok(result) => result.map(|(os, _cached, _)| os),
            Err(_) => {
                crate::content::problem("OS maps", "OS startup read thread panicked");
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            crate::content::problem(
                "OS maps",
                format!("could not start OS startup read thread: {e}"),
            );
            None
        }
    };
    info!(
        "OW timing: OS start window read {:.2} s",
        os_startup_started.elapsed().as_secs_f32()
    );
    let (osm_startup, _osm_startup_fetched, osm_startup_ready_until, osm_startup_error) =
        match osm_thread {
            Some(handle) => match handle.join() {
                Ok(result) => result,
                Err(_) => (
                    CorridorData::default(),
                    Vec::new(),
                    0.0,
                    Some("OpenStreetMap startup fetch thread panicked".to_string()),
                ),
            },
            None => (CorridorData::default(), Vec::new(), 0.0, None),
        };
    if let Some(error) = &osm_startup_error {
        let bbox_text = format!(
            "{:.5},{:.5},{:.5},{:.5}",
            os_startup_bbox.south,
            os_startup_bbox.west,
            os_startup_bbox.north,
            os_startup_bbox.east
        );
        super::proof_load(
            "load.osm_start",
            &load_proof_from,
            &load_proof_to,
            osm_startup_started,
            Err(format!(
                "source=OpenStreetMap Overpass bbox={bbox_text} chunks={} error={error}",
                startup_osm_specs.len()
            )),
        );
        let message = super::fetch::map_source_error(&format!(
            "no usable map data arrived for the start of this route (area {bbox_text}): {error}"
        ));
        crate::content::problem("OpenStreetMap", &message);
        return Err(message);
    } else {
        super::proof_load(
            "load.osm_start",
            &load_proof_from,
            &load_proof_to,
            osm_startup_started,
            Ok(format!(
                "source=OpenStreetMap Overpass chunks={} ready_until_m={:.0} ways={} roads={} buildings={}",
                startup_osm_specs.len(),
                osm_startup_ready_until,
                osm_startup.rail.ways.len(),
                osm_startup.roads.len(),
                osm_startup.buildings.len()
            )),
        );
    }
    super::proof_load(
        "load.os_start",
        &load_proof_from,
        &load_proof_to,
        os_startup_started,
        Ok(format!(
            "os_data_dir={} present={} enabled={}",
            super::os::os_data_dir().display(),
            os_corridor.is_some(),
            OPENWORLD_USE_OS
        )),
    );
    super::timing("startup: OS read done");

    // Apply the OSM base first, then NWR, then OS. NWR links stay on top
    // where they exist, OS wins over OSM rail, and OSM keeps the gaps.
    let mut osm_raw = (0usize, 0usize, 0usize);
    let mut osm_fit_flagged = 0usize;
    if use_osm
        && (!osm_startup.rail.ways.is_empty()
            || !osm_startup.roads.is_empty()
            || !osm_startup.buildings.is_empty())
    {
        let mut base = osm_startup;
        osm_raw = (
            base.rail.ways.iter().filter(|w| w.tags.is_live()).count(),
            base.roads.len(),
            base.buildings.len(),
        );
        osm_fit_flagged = super::track_align::fit_corridor_osm_rail(&mut base);
        corridor.merge_from(&base);
        // Keep the live OSM ways: they carry the bridge and tunnel tags
        // when OS maps or the Network Rail Track Model supply geometry,
        // and NWR uses nearby OSM tags on its links.
        corridor.osm_live_ways = corridor
            .rail
            .ways
            .iter()
            .filter(|w| w.tags.is_live())
            .cloned()
            .collect();
    }
    info!(
        "Open World OSM rail alignment fit: {osm_fit_flagged} way(s) flagged; raw OSM rail {} road(s) {} building(s) {}",
        osm_raw.0, osm_raw.1, osm_raw.2
    );

    let mut nwr_local_model = None;
    let nwr_summary = match nwr_local_result {
        Ok(Some(model)) => {
            corridor.nwr_routed_way_ids = nwr_routed_way_ids.clone();
            let mut summary = model.apply_to_corridor(&mut corridor);
            if let Some(vp) = super::nwr::vertical_profile_for_route(
                &model,
                &plan.points,
                &corridor.nwr_routed_way_ids,
            ) {
                let line = vp.summary();
                crate::content::info("Network Rail vertical", &line);
                info!("Open World NWR vertical profile: {line}");
                if !summary.is_empty() {
                    summary.push_str("; ");
                }
                summary.push_str(&line);
                corridor.nwr_vertical = Some(vp);
            }
            nwr_local_model = Some(model);
            Some(summary)
        }
        Ok(None) => None,
        Err(error) => {
            crate::content::problem(
                "Network Rail",
                format!("{error}; continuing without local NWR window"),
            );
            None
        }
    };
    let corridor_cached = if !use_osm {
        info!(
            "Open World mode: Use OSM in Open World = Off; using NWR and DEM only, with zero OpenStreetMap features and OS off"
        );
        true
    } else {
        info!(
            "Open World mode: OSM data loads around the train first, then the rest streams in the background"
        );
        false
    };
    corridor.bbox = bbox;

    // Chunk specs are added from the alignment as it grows, so only the
    // area around the train and the next stretch are ever fetched.
    // Apply OS data after NWR: OS rail wins over OSM rail, while NWR links
    // stay the top rail source. OSM keeps only the gaps OS does not cover.
    if let Some(os) = &os_corridor {
        let os_apply_started = std::time::Instant::now();
        let summary = super::os::apply_os_to_corridor(&mut corridor, os);
        info!("Open World OS maps: {summary}");
        info!(
            "Open World OS corridor apply: {:.2} s",
            os_apply_started.elapsed().as_secs_f32()
        );
    }
    report_openworld_sources(
        &corridor,
        nwr_local_model.as_ref(),
        os_corridor.as_ref(),
        use_osm,
        osm_raw,
    );
    drop(nwr_local_model);

    set_progress(
        progress,
        "Sampling ground height along the route...",
        0,
        None,
    );
    let mut dem = DemCache::new();

    set_progress(
        progress,
        "Building the rail profile on the ground...",
        0,
        None,
    );
    let os_ref = os_corridor.as_ref();
    // With the Network Rail Track Model in use the route follows the NWR link
    // geometry. Do not snap it to an OS rail centre line, which can sit
    // between the two tracks of a double line and pull the route off them.
    let os_snap = if nwr_active {
        None
    } else {
        os_ref.map(|os| os.rail.as_slice())
    };
    let profile_started = std::time::Instant::now();
    let mut startup_last_h: Option<f32> = None;
    let mut dem_ok = 0usize;
    let mut dem_tries = 0usize;
    let mut dem_error: Option<String> = None;
    let alignment_started = std::time::Instant::now();
    let alignment = route_build::build_alignment_with_os_progress(
        &start_plan,
        &corridor,
        os_snap,
        |p| {
            // If the DEM source is missing, keep the last good height so the
            // route and its flat ground still build. Never fail the session
            // for a slow or absent height source.
            let h = match super::mesh::dem_ground(&mut dem, p.lat, p.lon) {
                Some(h) => {
                    dem_ok += 1;
                    h
                }
                None => {
                    dem_tries += 1;
                    if dem_error.is_none() {
                        dem_error = Some(dem.last_error(p.lat, p.lon).unwrap_or_else(|| {
                            format!(
                                "no Copernicus DEM height is available at {:.5},{:.5}",
                                p.lat, p.lon
                            )
                        }));
                    }
                    startup_last_h.unwrap_or(0.0)
                }
            };
            startup_last_h = Some(h);
            Ok(os_ref.and_then(|os| os.steady_height(p, h)).unwrap_or(h))
        },
        |done, total| {
            set_progress(progress, "Sampling route ground height", done, Some(total));
        },
    );
    let alignment = match alignment {
        Ok(alignment) => alignment,
        Err(error) => {
            super::proof_load(
                "load.alignment",
                &load_proof_from,
                &load_proof_to,
                alignment_started,
                Err(format!("source=DEM-and-rail-profile error={error}")),
            );
            return Err(error);
        }
    };
    super::proof_load(
        "load.alignment",
        &load_proof_from,
        &load_proof_to,
        alignment_started,
        Ok(format!(
            "start_stretch_km={:.2} samples={} stations={}",
            alignment.length_m / 1000.0,
            alignment.samples.len(),
            alignment.stations.len()
        )),
    );
    let dem_stage_started = std::time::Instant::now();
    if let Some(error) = &dem_error {
        super::proof_load(
            "load.dem",
            &load_proof_from,
            &load_proof_to,
            dem_stage_started,
            Err(format!(
                "source=Copernicus DEM({}) samples_ok={dem_ok} samples_failed={dem_tries} error={error}",
                super::dem::DEM_BUCKET
            )),
        );
        if dem_ok == 0 {
            let message = super::dem::dem_source_error(error);
            crate::content::problem("Copernicus DEM", &message);
            return Err(message);
        }
        crate::content::problem(
            "Copernicus DEM",
            format!("{error}; some ground heights are missing, continuing with nearby heights"),
        );
    } else {
        super::proof_load(
            "load.dem",
            &load_proof_from,
            &load_proof_to,
            dem_stage_started,
            Ok(format!(
                "source=Copernicus DEM({}) samples_ok={dem_ok}",
                super::dem::DEM_BUCKET
            )),
        );
    }
    info!(
        "Open World rail profile build: {:.2} s",
        profile_started.elapsed().as_secs_f32()
    );
    for st in &alignment.structures {
        info!(
            "Open World structure {:?} s {:.0}-{:.0} m, height {:.1} m, name {:?}",
            st.kind, st.s0, st.s1, st.height_m, st.name
        );
    }
    for w in &alignment.profile_warnings {
        info!("Open World rail profile: {w}");
    }
    let source = if use_osm {
        match (nwr_active, os_corridor.is_some()) {
            (true, true) => {
                "Network Rail Track Model, OS Open Zoomstack, OpenStreetMap and Copernicus DEM"
            }
            (true, false) => "Network Rail Track Model, OpenStreetMap and Copernicus DEM",
            (false, true) => "OpenStreetMap, OS Open Zoomstack and Copernicus DEM",
            (false, false) => "OpenStreetMap and Copernicus DEM",
        }
    } else {
        match (nwr_active, os_corridor.is_some()) {
            (true, true) => {
                "Network Rail Track Model, OS Open Zoomstack and Copernicus DEM (OSM off)"
            }
            (true, false) => "Network Rail Track Model and Copernicus DEM (OSM off)",
            (false, true) => "OS Open Zoomstack and Copernicus DEM (OSM off)",
            (false, false) => "Copernicus DEM only (OSM off; no rail source present)",
        }
    };
    let description = format!(
        "Open World corridor, {:.2} km, built from {source}",
        alignment.length_m / 1000.0
    );
    let mut summary = corridor.summary();
    if let Some(os) = &os_corridor {
        summary.push_str("; ");
        summary.push_str(&os.summary());
    }
    if let Some(nwr) = &nwr_summary {
        summary.push_str("; ");
        summary.push_str(nwr);
    }
    if !alignment.profile_warnings.is_empty() {
        summary.push_str(&format!(
            "; {} DEM/profile warning(s)",
            alignment.profile_warnings.len()
        ));
    }
    let track = route_build::track_from_alignment(&alignment, route_name, &description)?;
    let corridor_ready_until_s = osm_startup_ready_until.min(alignment.length_m);
    // Remaining non-NWR plan points for the background stretch builder. For
    // NWR routes the next stretch is planned from the index on demand, so no
    // route plan tail is kept.
    let remaining_plan = if nwr_active {
        Vec::new()
    } else {
        plan_tail_after(&plan.points, alignment.length_m)
    };
    let total_length_m = if nwr_active {
        nwr_total_override.unwrap_or(f64::from(alignment.length_m))
    } else {
        f64::from(alignment.length_m) + plan_tail_length(&remaining_plan)
    };
    let complete = if nwr_active {
        nwr_reached_end
    } else {
        f64::from(alignment.length_m) + 1.0 >= total_length_m
    };
    set_progress(progress, "World data ready.", 0, None);
    info!(
        "OW timing: alignment and profile {:.2} s, start stretch {:.0} m of {:.0} m route",
        profile_started.elapsed().as_secs_f32(),
        alignment.length_m,
        total_length_m
    );
    super::timing("startup: alignment/profile done");
    info!(
        "Open World build: {:.2} s, start stretch {:.2} km, route {:.2} km, bbox {:.4},{:.4},{:.4},{:.4}",
        build_t0.elapsed().as_secs_f32(),
        alignment.length_m / 1000.0,
        total_length_m / 1000.0,
        bbox.south,
        bbox.west,
        bbox.north,
        bbox.east
    );
    let startup_os_applied = OPENWORLD_USE_OS && os_corridor.is_some();
    // OS Open Zoomstack is off for Open World, so no OS layer is fetched or drawn.
    let has_os = OPENWORLD_USE_OS && (startup_os_applied || super::os::os_data_present());
    super::proof_load(
        "load.prepared",
        &load_proof_from,
        &load_proof_to,
        load_proof_started,
        Ok(format!(
            "route_length_km={:.2} start_stretch_km={:.2} nwr={} os={} corridor_ways={}",
            total_length_m / 1000.0,
            alignment.length_m / 1000.0,
            nwr_active,
            os_corridor.is_some(),
            corridor.rail.ways.len()
        )),
    );
    Ok(OwPrepared {
        route_name: route_name.to_string(),
        summary,
        osm_timestamp: corridor.osm_timestamp.clone(),
        corridor_cached,
        nwr_path: if nwr_active { nwr_path } else { None },
        corridor_ready_until_s,
        alignment,
        track: Some(track),
        corridor,
        dem,
        bbox,
        continuation: RouteContinuation {
            destination: nwr_destination
                .unwrap_or_else(|| plan.points.last().copied().unwrap_or(plan.end)),
            nwr_indexed: nwr_active,
            remaining_plan,
            total_length_m,
            complete,
        },
        has_nwr: nwr_active,
        has_os,
        startup_os_applied,
    })
}

/// First part of a route plan up to `limit_m` along the polyline.
fn clip_plan_prefix(plan: &RoutePlan, limit_m: f32) -> RoutePlan {
    let limit = f64::from(limit_m.max(10.0));
    if plan.length_m <= limit || plan.points.len() < 2 {
        return plan.clone();
    }
    let mut points = vec![plan.points[0]];
    let mut acc = 0.0;
    for pair in plan.points.windows(2) {
        let seg = haversine_m(pair[0], pair[1]);
        if acc + seg >= limit {
            let t = ((limit - acc) / seg.max(1e-9)).clamp(0.0, 1.0);
            points.push(LatLon::new(
                pair[0].lat + (pair[1].lat - pair[0].lat) * t,
                pair[0].lon + (pair[1].lon - pair[0].lon) * t,
            ));
            break;
        }
        points.push(pair[1]);
        acc += seg;
    }
    let length_m = points.windows(2).map(|w| haversine_m(w[0], w[1])).sum();
    let mut out = plan.clone();
    out.start = points[0];
    out.end = *points.last().unwrap_or(&points[0]);
    out.length_m = length_m;
    out.points = points;
    out
}

/// Plan points after `distance_m` along the polyline (first point is the cut).
fn plan_tail_after(points: &[LatLon], distance_m: f32) -> Vec<LatLon> {
    if points.len() < 2 {
        return Vec::new();
    }
    let target = f64::from(distance_m);
    let mut acc = 0.0;
    for (i, pair) in points.windows(2).enumerate() {
        let seg = haversine_m(pair[0], pair[1]);
        if acc + seg >= target {
            let t = ((target - acc) / seg.max(1e-9)).clamp(0.0, 1.0);
            let cut = LatLon::new(
                pair[0].lat + (pair[1].lat - pair[0].lat) * t,
                pair[0].lon + (pair[1].lon - pair[0].lon) * t,
            );
            let mut out = vec![cut];
            out.extend_from_slice(&points[i + 1..]);
            return out;
        }
        acc += seg;
    }
    Vec::new()
}

fn plan_tail_length(points: &[LatLon]) -> f64 {
    points.windows(2).map(|w| haversine_m(w[0], w[1])).sum()
}

/// Log and record in the F10 report exactly what each source gave and what
/// is drawn, in plain countable terms.
fn report_openworld_sources(
    corridor: &CorridorData,
    nwr: Option<&super::nwr::NwrTrackModel>,
    os: Option<&super::os::OsCorridor>,
    use_osm: bool,
    osm_raw: (usize, usize, usize),
) {
    let count = |pick: &dyn Fn(i64) -> bool| -> usize {
        corridor
            .rail
            .ways
            .iter()
            .filter(|w| pick(w.tags.way_id))
            .count()
    };
    let nwr_drawn = count(&|id| id <= -2_000_000);
    let os_drawn = count(&|id| id < 0 && id > -2_000_000);
    let osm_drawn = count(&|id| id >= 0);
    let os_roads_drawn = corridor.roads.iter().filter(|r| r.id < 0).count();
    let osm_roads_drawn = corridor.roads.iter().filter(|r| r.id >= 0).count();
    let route_source = if nwr_drawn > 0 {
        "NWR"
    } else if os_drawn > 0 {
        "OS"
    } else if osm_drawn > 0 {
        "OSM"
    } else {
        "none"
    };
    crate::content::info(
        "Open World sources",
        format!(
            "mode: Use OSM in Open World = {}; route track drawn by {route_source}; track lines drawn: NWR {}, OS {}, OSM {}",
            if use_osm { "On" } else { "Off" },
            nwr_drawn,
            os_drawn,
            osm_drawn
        ),
    );
    match nwr {
        Some(m) => {
            let dropped = m.links.len().saturating_sub(nwr_drawn);
            crate::content::info(
                "Open World sources",
                format!(
                    "NWR: read {} link record(s) from zip; dropped {} outside corridor box, {} invalid geometry; {} loaded in corridor, {} used/drawn, {} dropped from build (duplicate geometry); {} fit-flagged, {} kept raw source points",
                    m.links_scanned,
                    m.links_outside_box,
                    m.links_invalid,
                    m.links.len(),
                    nwr_drawn,
                    dropped,
                    corridor.nwr_fit_flagged,
                    corridor.nwr_raw_fallback
                ),
            );
        }
        None => crate::content::info(
            "Open World sources",
            "NWR: 0 link records used (no Track Model zip was read)",
        ),
    }
    if !OPENWORLD_USE_OS {
        crate::content::info(
            "Open World sources",
            "OS Open Zoomstack: off for Open World; 0 rail lines, 0 roads, 0 buildings",
        );
    } else {
        match os {
            Some(os) => crate::content::info(
                "Open World sources",
                format!(
                    "OS Open Zoomstack: {} rail line(s) read, {} drawn; {} road(s) read, {} drawn; {} building(s) read, {} added to corridor; {} station(s)",
                    os.rail.len(),
                    os_drawn,
                    os.roads.len(),
                    os_roads_drawn,
                    os.buildings.len(),
                    os.buildings.iter().filter(|b| b.points.len() >= 3).count(),
                    os.stations.len()
                ),
            ),
            None => crate::content::info(
                "Open World sources",
                "OS Open Zoomstack: not installed; 0 rail lines, 0 roads, 0 buildings",
            ),
        }
    }
    if use_osm {
        crate::content::info(
            "Open World sources",
            format!(
                "OSM: On; {} live rail way(s), {} road(s), {} building(s) read; drawn rail {}, roads {}, buildings {}",
                osm_raw.0,
                osm_raw.1,
                osm_raw.2,
                osm_drawn,
                osm_roads_drawn,
                corridor.buildings.len()
            ),
        );
    } else {
        crate::content::info(
            "Open World sources",
            "OSM: Off; 0 OSM ways read, 0 OSM rail lines, 0 OSM roads, 0 OSM buildings",
        );
    }
}

/// Poll the Open World loading thread. On success move to Preparing, on
/// error go back to the map screen with a clear message.
#[allow(clippy::too_many_arguments)]
pub fn poll_openworld_loading(
    task: Res<OwLoadingTask>,
    mut slot: ResMut<OwPreparedSlot>,
    mut next: ResMut<NextState<crate::AppState>>,
    mut labels: Query<&mut Text, With<crate::LoadingText>>,
    mut fills: Query<&mut Node, With<crate::LoadingFill>>,
    mut ui: ResMut<super::map::OpenWorldUi>,
    mut screen: ResMut<crate::menu::MenuScreen>,
    mut dirty: ResMut<crate::menu::MenuDirty>,
) {
    if let Ok(p) = task.progress.lock() {
        crate::set_loading_ui(&p, &mut labels, &mut fills);
    }
    let received = task
        .receiver
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|rx| rx.try_recv()));
    match received {
        Some(Ok(Ok(data))) => {
            slot.0 = Some(data);
            if let Ok(mut s) = task.receiver.lock() {
                *s = None;
            }
            if let Ok(mut p) = task.progress.lock() {
                *p = crate::LoadingProgress::stage("Preparing the world...");
            }
            next.set(crate::AppState::Preparing);
        }
        Some(Ok(Err(error))) => {
            error!("Open World build failed: {error}");
            if let Ok(mut s) = task.receiver.lock() {
                *s = None;
            }
            ui.fail_start(format!("Could not start driving: {error}"));
            *screen = crate::menu::MenuScreen::OpenWorldMap;
            dirty.0 = true;
            next.set(crate::AppState::Menu);
        }
        Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
            warn!("Open World build thread stopped early");
            if let Ok(mut s) = task.receiver.lock() {
                *s = None;
            }
            ui.fail_start("Could not start driving: the world builder stopped early.".to_string());
            *screen = crate::menu::MenuScreen::OpenWorldMap;
            dirty.0 = true;
            next.set(crate::AppState::Menu);
        }
        _ => {}
    }
}

// --- Projection of corridor features into the local track frame ------------

/// Distance from a point to a polyline (segment distance, not vertex distance).
fn dist_to_polyline(p: Vec2, pts: &[Vec2]) -> f32 {
    if pts.is_empty() {
        return f32::INFINITY;
    }
    if pts.len() == 1 {
        return p.distance(pts[0]);
    }
    let mut best = f32::INFINITY;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = b - a;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-12 {
            ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(p.distance(a + ab * t));
    }
    best
}

/// True when more than half of `pts` lie within `max_d` of `other`, and the
/// lines are not the same centre line. Used to decide whether a mapped
/// companion track already exists before adding the default one.
fn has_parallel_line(pts: &[Vec2], other: &[Vec2], max_d: f32) -> bool {
    if pts.len() < 2 || other.len() < 2 {
        return false;
    }
    let mut near = 0usize;
    let mut apart = 0usize;
    for p in pts {
        let d = dist_to_polyline(*p, other);
        if d <= max_d {
            near += 1;
            if d >= SAME_CENTRELINE_M {
                apart += 1;
            }
        }
    }
    near * 2 > pts.len() && apart * 2 > pts.len()
}

/// Offset a polyline sideways by `dist` to its right. The sign follows the
/// project's track frame: for a line heading north (+z) the right side is -x.
pub(crate) fn offset_polyline_right(pts: &[Vec2], dist: f32) -> Vec<Vec2> {
    let mut out = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let prev = if i > 0 {
            pts[i] - pts[i - 1]
        } else {
            Vec2::ZERO
        };
        let next = if i + 1 < pts.len() {
            pts[i + 1] - pts[i]
        } else {
            Vec2::ZERO
        };
        let mut n = Vec2::ZERO;
        for d in [prev, next] {
            if d.length_squared() > 1e-10 {
                n += Vec2::new(-d.y, d.x).normalize();
            }
        }
        if n.length_squared() > 1e-10 {
            n = n.normalize();
        }
        out.push(pts[i] + n * dist);
    }
    out
}

/// True when a mapped rail line already runs parallel to `p`, at a real
/// track spacing (not on top of it and not just crossing it).
fn parallel_neighbour_at(p: Vec2, lines: &[&[Vec2]], max_d: f32) -> bool {
    lines.iter().any(|line| {
        let d = dist_to_polyline(p, line);
        (SAME_CENTRELINE_M..=max_d).contains(&d)
    })
}

/// Add an offset companion only on the runs of `base` that have no mapped
/// parallel line alongside them. A mapped double track is therefore never
/// covered by a second synthetic line, and a line that is only double over
/// part of its length gets the missing companion only where it is missing.
fn add_companion_runs(
    out: &mut OwFeatures,
    route_index: &LocalSegmentIndex,
    base: &[Vec2],
    candidates: &[&[Vec2]],
    max_d: f32,
    way_id: i64,
    source: &'static str,
) {
    let mut i = 0usize;
    while i < base.len() {
        while i < base.len() && parallel_neighbour_at(base[i], candidates, max_d) {
            i += 1;
        }
        if i >= base.len() {
            break;
        }
        let start = i;
        while i < base.len() && !parallel_neighbour_at(base[i], candidates, max_d) {
            i += 1;
        }
        if i - start >= 2 {
            let pts = offset_polyline_right(&base[start..i], DEFAULT_TRACK_CENTRE_M);
            add_rail_feature(out, route_index, pts, false, way_id, source, 0);
        }
    }
}

/// Add the default companion track where the data says the line is double
/// (or more) but only one centre line is mapped.
#[allow(dead_code)]
fn add_default_companions(
    alignment: &Alignment,
    route_index: &LocalSegmentIndex,
    live_ways: &[RailWay],
    route_local: &[Vec2],
    raw_ways: &[(i64, Vec<Vec2>, bool, bool)],
    out: &mut OwFeatures,
) {
    let way_pts = |w: &RailWay| -> Vec<Vec2> {
        let local = |p: LatLon| to_local(alignment.origin, p);
        w.points.iter().map(|p| local(*p)).collect()
    };
    let all_pts: Vec<(i64, Vec<Vec2>)> = live_ways
        .iter()
        .filter(|w| w.points.len() >= 2)
        .map(|w| (w.tags.way_id, way_pts(w)))
        .collect();
    let max_d = DEFAULT_TRACK_CENTRE_M + 2.0;
    // The route itself: tagged multi-track on its own way, with no mapped
    // parallel way alongside each part.
    let route_way = all_pts.iter().find(|(_, pts)| {
        let near = pts
            .iter()
            .filter(|p| route_index.is_near(**p, SAME_CENTRELINE_M))
            .count();
        near * 2 > pts.len()
    });
    if let Some((route_id, _)) = route_way {
        let tagged = live_ways
            .iter()
            .find(|w| w.tags.way_id == *route_id)
            .and_then(|w| w.tags.tracks)
            .unwrap_or(1)
            >= 2;
        if tagged {
            let cand: Vec<&[Vec2]> = all_pts
                .iter()
                .filter(|(id, _)| id != route_id)
                .map(|(_, pts)| pts.as_slice())
                .collect();
            add_companion_runs(
                out,
                route_index,
                route_local,
                &cand,
                max_d,
                *route_id,
                track_source_label(*route_id),
            );
        }
    }
    // Other mapped ways tagged as multi-track without a mapped twin.
    for (way_id, pts, is_route, _) in raw_ways {
        if *is_route || way_id == &route_way.map(|(id, _)| *id).unwrap_or(i64::MIN) {
            continue;
        }
        let Some(w) = live_ways.iter().find(|w| w.tags.way_id == *way_id) else {
            continue;
        };
        if w.tags.tracks.unwrap_or(1) < 2 {
            continue;
        }
        let mut cand: Vec<&[Vec2]> = all_pts
            .iter()
            .filter(|(id, _)| id != way_id)
            .map(|(_, p)| p.as_slice())
            .collect();
        cand.push(route_local);
        add_companion_runs(
            out,
            route_index,
            pts,
            &cand,
            max_d,
            *way_id,
            track_source_label(*way_id),
        );
    }
}

/// Signed distance from a point to the route: (route s in metres, lateral
/// offset in metres, positive to the right of travel).
fn route_project(alignment: &Alignment, p: Vec2) -> (f32, f32) {
    let mut best = (f32::INFINITY, 0.0f32, 0.0f32);
    for w in alignment.samples.windows(2) {
        let a = w[0];
        let b = w[1];
        let seg = b.local - a.local;
        let len2 = seg.length_squared();
        let t = if len2 > 1e-8 {
            ((p - a.local).dot(seg) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = a.local + seg * t;
        let d2 = q.distance_squared(p);
        if d2 < best.0 {
            let tangent = if len2 > 1e-8 {
                seg.normalize()
            } else {
                Vec2::Y
            };
            let right = Vec2::new(tangent.y, -tangent.x);
            let s = a.s_m + (b.s_m - a.s_m) * t;
            best = (d2, s, (p - q).dot(right));
        }
    }
    (best.1, best.2)
}

/// Route local point and right vector at a distance along the alignment.
fn route_frame_at(alignment: &Alignment, s: f32) -> (Vec2, Vec2) {
    let sm = &alignment.samples;
    if sm.len() < 2 {
        return (sm.first().map_or(Vec2::ZERO, |x| x.local), Vec2::X);
    }
    let s = s.clamp(sm[0].s_m, sm[sm.len() - 1].s_m);
    let i = sm
        .partition_point(|x| x.s_m <= s)
        .saturating_sub(1)
        .min(sm.len() - 2);
    let a = sm[i];
    let b = sm[i + 1];
    let span = (b.s_m - a.s_m).max(1e-6);
    let t = ((s - a.s_m) / span).clamp(0.0, 1.0);
    let seg = b.local - a.local;
    let tangent = if seg.length_squared() > 1e-8 {
        seg.normalize()
    } else {
        Vec2::Y
    };
    (a.local.lerp(b.local, t), Vec2::new(tangent.y, -tangent.x))
}

/// One route-parallel NWR link: the real spacing from the NWR centre lines,
/// its covered route range and the link way IDs it replaces.
struct NwrCompanion {
    s0: f32,
    s1: f32,
    spacing: f32,
    way_ids: Vec<i64>,
    len: f32,
}

fn nwr_route_companions(
    corridor: &CorridorData,
    local: &impl Fn(LatLon) -> Vec2,
    route_index: &LocalSegmentIndex,
) -> Vec<NwrCompanion> {
    let routed = &corridor.nwr_routed_way_ids;
    let mut out: Vec<NwrCompanion> = Vec::new();
    for w in &corridor.rail.ways {
        if w.tags.way_id > -2_000_000 || w.points.len() < 2 || routed.contains(&w.tags.way_id) {
            continue;
        }
        let line: Vec<Vec2> = w.points.iter().map(|p| local(*p)).collect();
        let samples = sample_local_points(&line);
        if samples.len() < 3 {
            continue;
        }
        let mut projected = Vec::with_capacity(samples.len());
        let mut far = 0usize;
        for p in &samples {
            let result = route_index.project(*p, 9.0);
            if result.is_none() {
                far += 1;
            }
            projected.push(result);
            if far * 10 > samples.len() {
                break;
            }
        }
        if far * 10 > samples.len() {
            continue;
        }
        let sv: Vec<(f32, f32)> = samples
            .iter()
            .zip(projected)
            .map(|(point, projection)| {
                projection
                    .map(|(s, lat, _)| (s, lat))
                    .or_else(|| route_index.nearest(*point).map(|(s, lat, _)| (s, lat)))
                    .unwrap_or((0.0, f32::INFINITY))
            })
            .collect();
        // Parallel link: keeps to one side of the route with a near-constant
        // offset between 2.2 m and 6.5 m.
        let mut lats: Vec<f32> = sv
            .iter()
            .filter(|(_, l)| l.abs() <= 9.0)
            .map(|(_, l)| *l)
            .collect();
        if lats.len() < 3 {
            continue;
        }
        lats.sort_by(f32::total_cmp);
        let med = lats[lats.len() / 2];
        let sign = med.signum();
        if sign == 0.0 {
            continue;
        }
        let abs_med = med.abs();
        if !(2.2..=6.5).contains(&abs_med) {
            continue;
        }
        let same_side = lats
            .iter()
            .filter(|l| l.signum() == sign && (**l - med).abs() <= 1.0)
            .count();
        if same_side * 10 < lats.len() * 9 {
            continue;
        }
        // Route distance must advance along the link (not a crossing).
        let mut ds = Vec::with_capacity(sv.len());
        for w in sv.windows(2) {
            ds.push(w[1].0 - w[0].0);
        }
        let forward = ds.iter().filter(|d| **d > 0.0).count();
        let backward = ds.iter().filter(|d| **d < 0.0).count();
        if forward.min(backward) * 5 > ds.len() {
            continue;
        }
        let s0 = sv.iter().map(|(s, _)| *s).fold(f32::INFINITY, f32::min);
        let s1 = sv.iter().map(|(s, _)| *s).fold(f32::NEG_INFINITY, f32::max);
        if s1 - s0 < 12.0 {
            continue;
        }
        out.push(NwrCompanion {
            s0,
            s1,
            spacing: sign * abs_med.clamp(2.5, 6.0),
            way_ids: vec![w.tags.way_id],
            len: s1 - s0,
        });
    }
    // Join consecutive links on the same side with the same real spacing.
    out.sort_by(|a, b| {
        a.s0.total_cmp(&b.s0)
            .then_with(|| a.spacing.signum().total_cmp(&b.spacing.signum()))
    });
    let mut merged: Vec<NwrCompanion> = Vec::new();
    for c in out {
        if let Some(last) = merged.last_mut() {
            let same_side = last.spacing.signum() == c.spacing.signum();
            let gap = c.s0 - last.s1;
            if same_side && gap <= 6.0 && gap > -2.0 && (last.spacing - c.spacing).abs() <= 0.5 {
                let total = last.len + c.len;
                last.spacing = (last.spacing * last.len + c.spacing * c.len) / total.max(1e-3);
                last.s1 = last.s1.max(c.s1);
                last.way_ids.extend(c.way_ids);
                last.len = total;
                continue;
            }
        }
        merged.push(c);
    }
    merged
}

fn nwr_companion_points(alignment: &Alignment, s0: f32, s1: f32, spacing: f32) -> Vec<Vec2> {
    let len = (s1 - s0).max(0.0);
    let n = ((len / 2.5).ceil() as usize).max(1);
    let mut pts = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let s = s0 + len * k as f32 / n as f32;
        let (p, right) = route_frame_at(alignment, s);
        pts.push(p + right * spacing);
    }
    pts
}

/// Remove the parts of a raw NWR link that run on top of the driven route
/// centre line. Links that cross the route at an angle stay whole; only a
/// tangent overlap of the same centre line is cut out, so one real track
/// never draws two lines on top of each other.
fn trim_route_parallel_overlap(
    alignment: &Alignment,
    route_index: &LocalSegmentIndex,
    pts: &[Vec2],
) -> Vec<Vec<Vec2>> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let mut pieces: Vec<Vec<Vec2>> = Vec::new();
    let mut cur: Vec<Vec2> = Vec::new();
    for i in 0..pts.len() {
        let p = pts[i];
        let prev = if i > 0 { pts[i - 1] } else { p };
        let next = if i + 1 < pts.len() { pts[i + 1] } else { p };
        let dir = (next - prev).normalize_or_zero();
        let Some((s, lat, _)) = route_index.project(p, 2.2) else {
            cur.push(p);
            continue;
        };
        let (_, right) = route_frame_at(alignment, s);
        let tangent = Vec2::new(right.y, -right.x);
        let overlaps =
            lat.abs() < 2.2 && dir.length_squared() > 0.5 && dir.dot(tangent).abs() > 0.7;
        if overlaps {
            if cur.len() >= 2 {
                pieces.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        } else {
            cur.push(p);
        }
    }
    if cur.len() >= 2 {
        pieces.push(cur);
    }
    pieces.retain(|pc| local_polyline_length(pc) >= 2.0);
    pieces
}

/// Merge NWR links that meet end to end at an ordinary node into one
/// continuous run before smoothing. A switch or diamond node stays a break,
/// because its turnout geometry owns that junction.
fn merge_nwr_chains(
    corridor: &CorridorData,
    raw: Vec<(i64, Vec<Vec2>, bool, bool)>,
    replaced: &HashSet<i64>,
    origin: LatLon,
) -> Vec<(i64, Vec<Vec2>, bool, bool)> {
    const ENDPOINT_CELL_M: f32 = 1.0;
    const JUNCTION_CELL_M: f32 = 5.0;
    let cell = |point: Vec2, size: f32| {
        (
            (point.x / size).floor() as i32,
            (point.y / size).floor() as i32,
        )
    };
    let junctions: Vec<Vec2> = corridor
        .nwr_switches
        .iter()
        .chain(corridor.nwr_diamonds.iter())
        .map(|p| to_local(origin, *p))
        .collect();
    let mut nwr_idx: Vec<usize> = Vec::new();
    let mut chains: Vec<(i64, Vec<Vec2>, bool, bool)> = Vec::new();
    for (i, e) in raw.iter().enumerate() {
        if e.0 <= -2_000_000 && !e.2 && !e.3 && !replaced.contains(&e.0) && e.1.len() >= 2 {
            nwr_idx.push(i);
        } else {
            chains.push(e.clone());
        }
    }
    let mut endpoint_cells: HashMap<(i32, i32), Vec<(usize, Vec2, bool)>> = HashMap::new();
    for (k, &ri) in nwr_idx.iter().enumerate() {
        let points = &raw[ri].1;
        endpoint_cells
            .entry(cell(points[0], ENDPOINT_CELL_M))
            .or_default()
            .push((k, points[0], true));
        let last = points[points.len() - 1];
        endpoint_cells
            .entry(cell(last, ENDPOINT_CELL_M))
            .or_default()
            .push((k, last, false));
    }
    let mut junction_cells: HashMap<(i32, i32), Vec<Vec2>> = HashMap::new();
    for point in junctions {
        junction_cells
            .entry(cell(point, JUNCTION_CELL_M))
            .or_default()
            .push(point);
    }
    let endpoint_candidates = |p: Vec2| {
        let (cx, cy) = cell(p, ENDPOINT_CELL_M);
        let mut candidates = Vec::new();
        for y in cy - 1..=cy + 1 {
            for x in cx - 1..=cx + 1 {
                if let Some(endpoints) = endpoint_cells.get(&(x, y)) {
                    candidates.extend(endpoints.iter().copied());
                }
            }
        }
        candidates
    };
    let near_junction = |p: Vec2| {
        let (cx, cy) = cell(p, JUNCTION_CELL_M);
        (cy - 1..=cy + 1).any(|y| {
            (cx - 1..=cx + 1).any(|x| {
                junction_cells
                    .get(&(x, y))
                    .is_some_and(|points| points.iter().any(|n| n.distance(p) < 2.5))
            })
        })
    };
    let used = &mut vec![false; nwr_idx.len()];
    for si in 0..nwr_idx.len() {
        if used[si] {
            continue;
        }
        used[si] = true;
        let (way_id, pts, is_route, connector) = &raw[nwr_idx[si]];
        let mut start = pts.clone();
        let mut end = pts.clone();
        // Extend forward only through an ordinary degree-2 node, and only
        // when the next link carries on in the same direction (never a
        // reversal or a fan of yard links at one point).
        loop {
            let tail = *end.last().unwrap();
            let endpoints = endpoint_candidates(tail);
            if near_junction(tail)
                || endpoints
                    .iter()
                    .filter(|(_, point, _)| point.distance(tail) <= 0.5)
                    .count()
                    > 2
            {
                break;
            }
            let in_len = end.len().min(9);
            let in_dir = (end[end.len() - 1] - end[end.len() - in_len]).normalize_or_zero();
            let mut best: Option<(usize, Vec<Vec2>, f32)> = None;
            let mut candidate_links: Vec<usize> = endpoints
                .iter()
                .filter(|(_, endpoint, _)| endpoint.distance(tail) <= 0.5)
                .map(|(k, _, _)| *k)
                .collect();
            candidate_links.sort_unstable();
            candidate_links.dedup();
            for k in candidate_links {
                if used[k] {
                    continue;
                }
                let ri = nwr_idx[k];
                let q = &raw[ri].1;
                let (a, b) = (q[0], q[q.len() - 1]);
                let next = if a.distance(tail) <= 0.5 {
                    q.clone()
                } else if b.distance(tail) <= 0.5 {
                    q.iter().rev().copied().collect()
                } else {
                    continue;
                };
                let out_len = next.len().min(9);
                let out_dir = (next[out_len - 1] - next[0]).normalize_or_zero();
                let dot = if in_len >= 2 && out_len >= 2 {
                    in_dir.dot(out_dir)
                } else {
                    1.0
                };
                if dot > 0.98 && best.as_ref().map_or(true, |x| dot > x.2) {
                    best = Some((k, next, dot));
                }
            }
            let Some((k, next, _)) = best else {
                break;
            };
            used[k] = true;
            for p in next.into_iter().skip(1) {
                if end.last().map_or(true, |q: &Vec2| q.distance(p) > 0.05) {
                    end.push(p);
                }
            }
        }
        // Extend backward the same way.
        loop {
            let head = start[0];
            let endpoints = endpoint_candidates(head);
            if near_junction(head)
                || endpoints
                    .iter()
                    .filter(|(_, point, _)| point.distance(head) <= 0.5)
                    .count()
                    > 2
            {
                break;
            }
            let in_len = start.len().min(9);
            let in_dir = (start[in_len - 1] - start[0]).normalize_or_zero();
            let mut best: Option<(usize, Vec<Vec2>, f32)> = None;
            let mut candidate_links: Vec<usize> = endpoints
                .iter()
                .filter(|(_, endpoint, _)| endpoint.distance(head) <= 0.5)
                .map(|(k, _, _)| *k)
                .collect();
            candidate_links.sort_unstable();
            candidate_links.dedup();
            for k in candidate_links {
                if used[k] {
                    continue;
                }
                let ri = nwr_idx[k];
                let q = &raw[ri].1;
                let (a, b) = (q[0], q[q.len() - 1]);
                let prev = if b.distance(head) <= 0.5 {
                    q.clone()
                } else if a.distance(head) <= 0.5 {
                    q.iter().rev().copied().collect()
                } else {
                    continue;
                };
                let out_len = prev.len().min(9);
                let out_dir = (prev[out_len - 1] - prev[0]).normalize_or_zero();
                let dot = if in_len >= 2 && out_len >= 2 {
                    in_dir.dot(out_dir)
                } else {
                    1.0
                };
                if dot > 0.98 && best.as_ref().map_or(true, |x| dot > x.2) {
                    best = Some((k, prev, dot));
                }
            }
            let Some((k, prev, _)) = best else {
                break;
            };
            used[k] = true;
            let mut joined: Vec<Vec2> = Vec::new();
            for p in prev {
                if joined.last().map_or(true, |q: &Vec2| q.distance(p) > 0.05) {
                    joined.push(p);
                }
            }
            for p in start {
                if joined.last().map_or(true, |q: &Vec2| q.distance(p) > 0.05) {
                    joined.push(p);
                }
            }
            start = joined;
        }
        let start_len = start.len();
        let mut merged = start;
        for p in end.into_iter().skip(start_len) {
            if merged.last().map_or(true, |q: &Vec2| q.distance(p) > 0.05) {
                merged.push(p);
            }
        }
        chains.push((*way_id, merged, *is_route, *connector));
    }
    chains
}

fn link_tangent_at_node(points: &[Vec2]) -> Vec2 {
    if points.len() < 2 {
        return Vec2::Y;
    }
    let mut acc = 0.0f32;
    for w in points.windows(2) {
        let seg = w[0].distance(w[1]);
        if seg > 0.2 {
            let dir = (w[1] - w[0]).normalize_or_zero();
            if acc + seg >= 2.5 {
                return dir;
            }
            acc += seg;
        }
    }
    (points[points.len() - 1] - points[0]).normalize_or_zero()
}

/// Find every NWR VALANCY 3 switch node and build its three-link turnout
/// description. The node position and link endpoints come from the NWR
/// Track Model; no angle or turnout length is invented.
fn add_nwr_turnouts(
    alignment: &Alignment,
    route_index: &LocalSegmentIndex,
    corridor: &CorridorData,
    out: &mut OwFeatures,
) {
    if corridor.nwr_switches.is_empty() {
        return;
    }
    let nwr_ways: Vec<Vec<Vec2>> = corridor
        .rail
        .ways
        .iter()
        .filter(|w| w.tags.way_id <= -2_000_000 && w.points.len() >= 2)
        .map(|w| {
            w.points
                .iter()
                .map(|p| to_local(alignment.origin, *p))
                .collect()
        })
        .collect();
    for sw in &corridor.nwr_switches {
        let node = to_local(alignment.origin, *sw);
        // Gather the three links whose endpoint is at this node.
        let mut links: Vec<(f32, Vec<Vec2>)> = Vec::new();
        for line in &nwr_ways {
            let d0 = line[0].distance(node);
            let d1 = line[line.len() - 1].distance(node);
            let (d, mut pts) = if d0 <= d1 {
                (d0, line.clone())
            } else {
                (d1, line.iter().rev().copied().collect())
            };
            if d <= 3.0 {
                // Keep the exact node point as the link start.
                pts[0] = node;
                links.push((d, pts));
            }
        }
        if links.len() < 3 {
            continue;
        }
        links.sort_by(|a, b| a.0.total_cmp(&b.0));
        links.truncate(3);
        let tangents: Vec<Vec2> = links
            .iter()
            .map(|(_, pts)| link_tangent_at_node(pts))
            .collect();
        let mut pair = (0usize, 1usize);
        let mut best = f32::INFINITY;
        for i in 0..3 {
            for j in i + 1..3 {
                let dot = tangents[i].dot(tangents[j]);
                if dot < best {
                    best = dot;
                    pair = (i, j);
                }
            }
        }
        if best > -0.2 {
            continue;
        }
        let div_idx = (0..3).find(|&i| i != pair.0 && i != pair.1).unwrap();
        let div_t = tangents[div_idx];
        let fwd = if tangents[pair.0].dot(div_t) >= tangents[pair.1].dot(div_t) {
            pair.0
        } else {
            pair.1
        };
        let back = if fwd == pair.0 { pair.1 } else { pair.0 };
        let mut through: Vec<Vec2> = links[back].1.iter().rev().copied().collect();
        through.extend_from_slice(&links[fwd].1[1..]);
        let diverging = links[div_idx].1.clone();
        if through.len() < 2 || diverging.len() < 2 {
            continue;
        }
        let radius = through
            .iter()
            .chain(diverging.iter())
            .map(|p| p.distance(node))
            .fold(0.0f32, f32::max)
            + 10.0;
        out.turnouts.push(OwTurnout {
            node,
            through,
            diverging,
            links: vec![
                links[pair.0].1.clone(),
                links[pair.1].1.clone(),
                links[div_idx].1.clone(),
            ],
            s: nearest_s_index(route_index, node),
            radius,
        });
    }
}

fn dist_to_route_index(index: &LocalSegmentIndex, p: Vec2, max_distance: f32) -> f32 {
    index
        .project(p, max_distance)
        .map_or(f32::INFINITY, |(_, _, distance)| distance)
}

fn nearest_s_index(index: &LocalSegmentIndex, p: Vec2) -> f32 {
    index.nearest(p).map_or(0.0, |(s, _, _)| s)
}

/// True when a rail way is the route's own centre line. A way that follows
/// the route for most of its length counts, and so does a way that carries
/// most of the route (for example a long NWR link with the route ends inside
/// it). Parallel tracks and diamond crossings do not count.
fn way_is_route(way_pts: &[Vec2], route_local: &[Vec2], route_index: &LocalSegmentIndex) -> bool {
    if way_pts.len() < 2 || route_local.is_empty() {
        return false;
    }
    let mut total = 0.0f32;
    let mut near = 0.0f32;
    for w in way_pts.windows(2) {
        let len = w[0].distance(w[1]);
        if len < 1e-3 {
            continue;
        }
        let n = (len / 5.0).ceil().max(1.0) as usize;
        let piece = len / n as f32;
        for k in 0..n {
            let t = (k as f32 + 0.5) / n as f32;
            let p = w[0].lerp(w[1], t);
            total += piece;
            if route_index.is_near(p, SAME_CENTRELINE_M) {
                near += piece;
            }
        }
    }
    if total <= 0.0 {
        return false;
    }
    if near >= 15.0 && near * 2.0 >= total {
        return true;
    }
    if near <= 0.0 {
        return false;
    }
    // A long way that carries most of the route is still the route way.
    let stride = (route_local.len() / 64).max(1);
    let mut tested = 0usize;
    let mut covered = 0usize;
    let way_index = {
        let mut index = LocalSegmentIndex::default();
        index.insert_polyline(way_pts);
        index
    };
    let mut i = 0usize;
    while i < route_local.len() {
        tested += 1;
        if way_index.is_near(route_local[i], SAME_CENTRELINE_M) {
            covered += 1;
        }
        i += stride;
    }
    tested > 0 && covered * 2 >= tested
}

fn nearest_s(alignment: &Alignment, p: Vec2) -> f32 {
    let mut best = (f32::INFINITY, 0.0f32);
    for sm in &alignment.samples {
        let d = sm.local.distance_squared(p);
        if d < best.0 {
            best = (d, sm.s_m);
        }
    }
    best.1
}

fn centroid(points: &[Vec2]) -> Vec2 {
    if points.is_empty() {
        return Vec2::ZERO;
    }
    let mut c = Vec2::ZERO;
    for p in points {
        c += *p;
    }
    c / points.len() as f32
}

/// Add one track centre line (an OSM way piece or a turnout curve) to the
/// nearby-rail list when any of its points lies within the feature range.
/// Plain source label for a rail way id: NWR links are <= -2,000,000,
/// OS lines are other negative ids, OSM ways are non-negative.
pub fn track_source_label(way_id: i64) -> &'static str {
    if way_id <= -2_000_000 {
        "NWR"
    } else if way_id < 0 {
        "OS"
    } else {
        "OSM"
    }
}

fn add_rail_feature(
    out: &mut OwFeatures,
    route_index: &LocalSegmentIndex,
    points: Vec<Vec2>,
    keep_far: bool,
    way_id: i64,
    source: &'static str,
    look: u8,
) -> bool {
    if points.len() < 2 {
        return false;
    }
    let mut best = f32::INFINITY;
    let mut nearest = points[0];
    if !keep_far {
        for p in sample_local_points_at_step(&points, 50.0) {
            let d = dist_to_route_index(route_index, p, 170.0);
            if d < best {
                best = d;
                nearest = p;
            }
        }
    }
    // Every Network Rail link in the corridor box is built, even a link well
    // away from the driven route. Other mapped lines keep the near-route
    // range limit so distant scenery stays out of the chunk.
    if !keep_far && best > 170.0 {
        return false;
    }
    let c = centroid(&points);
    let radius = points.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
    let s = if keep_far {
        nearest_s_index(route_index, c)
    } else {
        nearest_s_index(route_index, nearest)
    };
    let len: f32 = points.windows(2).map(|w| w[0].distance(w[1])).sum();
    crate::content::info(
        "Track line",
        format!(
            "{source} way {way_id} drawn: {} point(s), {:.0} m, s={:.0} m",
            points.len(),
            len,
            s
        ),
    );
    out.rails.push(OwRail {
        points,
        s,
        radius,
        connector: false,
        source,
        look,
    });
    true
}

/// Canonicalise shared OSM way ends and merge two-way continuation chains
/// into one mesh polyline. A node with three or more arms is a real junction
/// and is left as separate ways, all ending at the same exact point.
pub(crate) fn join_osm_rail_ends(
    raw_rails: Vec<(i64, Vec<Vec2>, bool, bool)>,
    trims: &[super::turnout_world::WorldTrim],
) -> Vec<(i64, Vec<Vec2>, bool, bool)> {
    type EndKey = (u32, u32);
    let end_key = |p: Vec2| -> EndKey { (p.x.to_bits(), p.y.to_bits()) };
    // A shared node can be an interior vertex of one way and an end of
    // another (for example a branch leaving a through way). Split ways at
    // every such node first, so every branch reaches the exact node and the
    // builder resamples each piece with the node pinned.
    let mut node_rails: HashMap<EndKey, usize> = HashMap::new();
    for (_, pts, _, _) in &raw_rails {
        let mut seen: HashSet<EndKey> = HashSet::new();
        for p in pts {
            let key = end_key(*p);
            if seen.insert(key) {
                *node_rails.entry(key).or_insert(0) += 1;
            }
        }
    }
    let mut split_rails: Vec<(i64, Vec<Vec2>, bool, bool)> = Vec::with_capacity(raw_rails.len());
    for (id, pts, is_route, connector) in raw_rails {
        if pts.len() < 2 {
            continue;
        }
        let mut start = 0usize;
        for i in 1..pts.len().saturating_sub(1) {
            let key = end_key(pts[i]);
            if node_rails.get(&key).copied().unwrap_or(0) >= 2 {
                split_rails.push((id, pts[start..=i].to_vec(), is_route, connector));
                start = i;
            }
        }
        split_rails.push((id, pts[start..].to_vec(), is_route, connector));
    }
    let mut canonical: HashMap<EndKey, Vec2> = HashMap::new();
    for (_, pts, _, _) in &split_rails {
        if pts.len() < 2 {
            continue;
        }
        canonical.entry(end_key(pts[0])).or_insert(pts[0]);
        canonical
            .entry(end_key(*pts.last().unwrap()))
            .or_insert(*pts.last().unwrap());
    }
    let mut rails: Vec<(i64, Vec<Vec2>, bool, bool)> = split_rails
        .into_iter()
        .map(|(id, mut pts, is_route, connector)| {
            if pts.len() >= 2 {
                let first = end_key(pts[0]);
                let last = end_key(*pts.last().unwrap());
                pts[0] = canonical[&first];
                let n = pts.len() - 1;
                pts[n] = canonical[&last];
            }
            (id, pts, is_route, connector)
        })
        .collect();
    let mut degree: HashMap<EndKey, usize> = HashMap::new();
    for (_, pts, _, _) in &rails {
        if pts.len() < 2 {
            continue;
        }
        *degree.entry(end_key(pts[0])).or_insert(0) += 1;
        *degree.entry(end_key(*pts.last().unwrap())).or_insert(0) += 1;
    }
    let trimmed: HashSet<i64> = trims.iter().map(|t| t.way_id).collect();
    let mergeable: Vec<bool> = rails
        .iter()
        .map(|(id, pts, is_route, connector)| {
            pts.len() >= 2 && !is_route && !connector && !trimmed.contains(id)
        })
        .collect();
    let mut used = vec![false; rails.len()];
    let mut out = Vec::with_capacity(rails.len());
    for i in 0..rails.len() {
        if used[i] || !mergeable[i] {
            continue;
        }
        used[i] = true;
        let first_id = rails[i].0;
        let mut chain = rails[i].1.clone();
        // Attach continuation ways at the back of the chain while the node
        // has exactly two arms (one on each side). Never merge a junction.
        loop {
            let key = end_key(*chain.last().unwrap());
            if degree.get(&key).copied().unwrap_or(0) != 2 {
                break;
            }
            let next = (0..rails.len()).find(|&j| {
                if used[j] || !mergeable[j] || rails[j].1.len() < 2 {
                    return false;
                }
                let a = end_key(rails[j].1[0]);
                let b = end_key(*rails[j].1.last().unwrap());
                a == key || b == key
            });
            let Some(j) = next else { break };
            used[j] = true;
            let pts = &rails[j].1;
            if end_key(pts[0]) == key {
                chain.extend_from_slice(&pts[1..]);
            } else {
                chain.extend(pts[..pts.len() - 1].iter().rev().copied());
            }
        }
        // Also attach at the front so a chain is not split by scan order.
        loop {
            let key = end_key(chain[0]);
            if degree.get(&key).copied().unwrap_or(0) != 2 {
                break;
            }
            let next = (0..rails.len()).find(|&j| {
                if used[j] || !mergeable[j] || rails[j].1.len() < 2 {
                    return false;
                }
                let a = end_key(rails[j].1[0]);
                let b = end_key(*rails[j].1.last().unwrap());
                a == key || b == key
            });
            let Some(j) = next else { break };
            used[j] = true;
            let pts = &rails[j].1;
            let mut front = Vec::with_capacity(pts.len() + chain.len());
            if end_key(*pts.last().unwrap()) == key {
                front.extend_from_slice(pts);
            } else {
                front.extend(pts.iter().rev().copied());
            }
            front.pop();
            front.extend_from_slice(&chain);
            chain = front;
        }
        out.push((first_id, chain, false, false));
    }
    for (i, rail) in rails.into_iter().enumerate() {
        if !used[i] {
            out.push(rail);
        }
    }
    out
}

/// Project every corridor feature into local metres, keeping only what lies
/// within `FEATURE_RANGE_M` of the railway.
pub fn project_features(
    alignment: &Alignment,
    corridor: &CorridorData,
    dem: &mut DemCache,
) -> OwFeatures {
    let route_index = LocalSegmentIndex::from_alignment(alignment);
    project_features_indexed(alignment, corridor, dem, &route_index)
}

fn project_features_indexed(
    alignment: &Alignment,
    corridor: &CorridorData,
    dem: &mut DemCache,
    route_index: &LocalSegmentIndex,
) -> OwFeatures {
    let projection_started = std::time::Instant::now();
    let origin = alignment.origin;
    let local = |p: LatLon| to_local(origin, p);
    let route_bbox_pad = 0.02_f64;
    let mut out = OwFeatures::default();
    let mut r = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for sm in &alignment.samples {
        r.0 = r.0.min(sm.pos.lat);
        r.1 = r.1.max(sm.pos.lat);
        r.2 = r.2.min(sm.pos.lon);
        r.3 = r.3.max(sm.pos.lon);
    }
    let near = |p: LatLon| {
        p.lat > r.0 - route_bbox_pad
            && p.lat < r.1 + route_bbox_pad
            && p.lon > r.2 - route_bbox_pad
            && p.lon < r.3 + route_bbox_pad
    };

    // Platforms sit on the track: always kept.
    for pf in &corridor.platforms {
        let pts: Vec<Vec2> = pf.points.iter().map(|p| local(*p)).collect();
        if pts.len() < 2 {
            continue;
        }
        let c = centroid(&pts);
        let radius = pts.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
        out.platforms.push(OwPlatform {
            outline: pts,
            area: pf.area,
            source: "OpenStreetMap Overpass",
            layer: "railway=platform",
            s: nearest_s_index(route_index, c),
            radius,
        });
    }

    // Stations beside the route: every named station in the source is kept
    // whole, with its building, canopy and name board. A station without
    // mapped platform geometry gets a platform beside the track in the
    // chunk builder.
    for st in &corridor.rail.stations {
        let pos = local(st.pos);
        if !route_index.is_near(pos, 320.0) {
            continue;
        }
        let s = nearest_s_index(route_index, pos);
        if out
            .stations
            .iter()
            .any(|x| x.name == st.name && (x.s - s).abs() < 180.0 || x.pos.distance(pos) < 80.0)
        {
            continue;
        }
        let (mut min_s, mut max_s) = (f32::INFINITY, f32::NEG_INFINITY);
        for pf in &out.platforms {
            let nearest = pf
                .outline
                .iter()
                .map(|p| p.distance(pos))
                .fold(f32::INFINITY, f32::min);
            if nearest <= 110.0 {
                for p in &pf.outline {
                    let ps = nearest_s_index(route_index, *p);
                    min_s = min_s.min(ps);
                    max_s = max_s.max(ps);
                }
            }
        }
        let has_platform = min_s.is_finite();
        let platform_half_len = if has_platform {
            ((max_s - min_s) * 0.5).clamp(20.0, 130.0)
        } else {
            60.0
        };
        let radius = platform_half_len + 16.0;
        out.stations.push(OwStation {
            name: st.name.clone(),
            pos,
            kind: st.kind.clone(),
            s,
            radius,
            has_platform,
            platform_half_len,
        });
    }
    if !out.stations.is_empty() {
        info!(
            "Open World stations: {}",
            out.stations
                .iter()
                .map(|st| format!(
                    "{} at s={:.0} m (platform data {})",
                    st.name, st.s, st.has_platform
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    // Rail nodes: masts and signals next to the line.
    for n in &corridor.rail_nodes {
        let l = local(n.pos);
        if !route_index.is_near(l, 9.0) {
            continue;
        }
        match n.kind.as_str() {
            "catenary_mast" | "pole" => {
                out.masts.push(l);
                out.mast_s.push(nearest_s_index(route_index, l));
            }
            "signal" => {
                out.signals.push(l);
                out.signal_s.push(nearest_s_index(route_index, l));
            }
            _ => {}
        }
    }

    // Every other railway line near the train: sidings, yards, loops,
    // passing lines, branches and other main lines. The planned route itself
    // is skipped: it is the drivable track built by `build_track`. Turnouts
    // at detected junctions replace the raw OSM branch arms with real switch
    // curves, and add the missing main line where the driven route takes a
    // branch.
    let route_local: Vec<Vec2> = alignment.samples.iter().map(|s| s.local).collect();
    // Shared filter again: only lines in use reach the world. Dead lines
    // are already dropped at parse time; this keeps any other source of
    // rail ways safe too (no ballast, rails or sleepers for a dead line).
    let nwr_present = corridor
        .rail
        .ways
        .iter()
        .any(|w| w.tags.way_id <= -2_000_000);
    let os_present = corridor
        .rail
        .ways
        .iter()
        .any(|w| w.tags.way_id < 0 && w.tags.way_id > -2_000_000);
    out.route_source = if nwr_present {
        "NWR"
    } else if os_present {
        "OS"
    } else {
        "OSM"
    };
    crate::content::info(
        "Track line",
        format!(
            "route alignment {:.0} m drawn by {}",
            alignment.length_m, out.route_source
        ),
    );
    let nwr_lines_local: Vec<Vec<Vec2>> = if nwr_present {
        corridor
            .rail
            .ways
            .iter()
            .filter(|w| w.tags.way_id <= -2_000_000 && w.points.len() >= 2)
            .map(|w| w.points.iter().map(|p| local(*p)).collect())
            .collect()
    } else {
        Vec::new()
    };
    let mut nwr_centerlines = LocalSegmentIndex::default();
    for line in &nwr_lines_local {
        nwr_centerlines.insert_polyline(line);
    }
    let live_ways: Vec<RailWay> = corridor
        .rail
        .ways
        .iter()
        .filter(|w| w.tags.is_live())
        .filter(|w| {
            // No old rail geometry may be built under an NWR bed.
            if !nwr_present || w.tags.way_id <= -2_000_000 || w.points.len() < 2 {
                return true;
            }
            let pts: Vec<Vec2> = w.points.iter().map(|p| local(*p)).collect();
            // Drop only a way whose own centre line is mostly on an NWR
            // centre line. A parallel line of a double track is 2.9-4.3 m
            // away: it is its own track and must stay.
            let near = pts
                .iter()
                .filter(|p| nwr_centerlines.is_near(**p, SAME_CENTRELINE_M))
                .count();
            near * 5 < pts.len() * 4
        })
        .cloned()
        .collect();
    let nwr_diamonds_local: Vec<Vec2> = corridor.nwr_diamonds.iter().map(|p| local(*p)).collect();
    // Real NWR parallel links beside the route: build each as a parallel
    // offset of the route at the spacing measured from the NWR data, for the
    // whole range of the link. They replace the raw link geometry so the
    // two lines never drift together, drop out or overlap.
    let nwr_companions: Vec<NwrCompanion> = if nwr_present {
        nwr_route_companions(corridor, &|p| local(p), route_index)
    } else {
        Vec::new()
    };
    info!(
        "Open World projection: {} NWR companion(s), elapsed {:.2} s",
        nwr_companions.len(),
        projection_started.elapsed().as_secs_f32()
    );
    let replaced_nwr: HashSet<i64> = nwr_companions
        .iter()
        .flat_map(|c| c.way_ids.iter().copied())
        .collect();
    if nwr_present {
        for c in &nwr_companions {
            let n = nwr_companion_points(alignment, c.s0, c.s1, c.spacing);
            let id = c.way_ids.first().copied().unwrap_or(-2_000_000);
            add_rail_feature(&mut out, route_index, n, false, id, "NWR", 0);
        }
    }
    // NWR links already carry exact switch nodes and junctions. Do not run
    // the OSM junction/trimming planner on them: it would cut links and add
    // duplicate synthetic curves.
    let switch_nodes: Vec<Vec2> = corridor
        .rail_nodes
        .iter()
        .filter(|n| n.kind == "switch")
        .map(|n| local(n.pos))
        .collect();
    let plan = if nwr_present {
        super::turnout_world::WorldPlan {
            curves: Vec::new(),
            trims: Vec::new(),
            junctions: 0,
            branch_turnouts: 0,
            missing_main: 0,
        }
    } else {
        // Only a mapped switch node is turnout data. A plain shared node is
        // not a switch and gets no invented connector curve.
        super::turnout_world::plan_with_switches(
            &live_ways,
            origin,
            &route_local,
            &nwr_diamonds_local,
            &switch_nodes,
        )
    };
    let mut raw_rails: Vec<(i64, Vec<Vec2>, bool, bool)> = Vec::new();
    for w in &live_ways {
        if w.points.len() < 2 {
            continue;
        }
        if replaced_nwr.contains(&w.tags.way_id) {
            continue;
        }
        let pts: Vec<Vec2> = w.points.iter().map(|p| local(*p)).collect();
        // A way is the route's own way only when its centre line follows the
        // route centre line closely. Parallel tracks are 2.9-4.3 m away on
        // real double track: they must not be dropped as "on route". The
        // routed NWR links are also skipped by their exact way ID, so even a
        // very short routed link is never built twice at a second height.
        let routed_nwr = corridor.nwr_routed_way_ids.contains(&w.tags.way_id);
        if routed_nwr || way_is_route(&pts, &route_local, route_index) {
            raw_rails.push((w.tags.way_id, pts, true, false));
            continue;
        }
        let connector = w.tags.service == "crossover";
        raw_rails.push((w.tags.way_id, pts, false, connector));
    }
    let look_by_way: std::collections::HashMap<i64, u8> = live_ways
        .iter()
        .map(|w| (w.tags.way_id, super::turnout_world::look_for(&w.tags)))
        .collect();
    // Continuous NWR runs: smooth across ordinary link joins as one path.
    let chain_merge_started = std::time::Instant::now();
    let raw_rails = if nwr_present {
        merge_nwr_chains(corridor, raw_rails, &replaced_nwr, origin)
    } else {
        // Join two-way OSM continuations at their shared node before the
        // builder resamples each line, so ballast, sleepers and rails use
        // one joined polyline with no duplicate seam or gap.
        join_osm_rail_ends(raw_rails, &plan.trims)
    };
    if nwr_present {
        info!(
            "Open World projection: NWR chains merged in {:.2} s",
            chain_merge_started.elapsed().as_secs_f32()
        );
    }
    // One bed per track: when two sources describe the same rails (for
    // example an OS line and an OSM way, or a Network Rail link and an OSM
    // way), keep only the highest-priority source and drop the duplicate by
    // geometry. The route centre line counts as already accepted.
    let mut order: Vec<(usize, f32)> = raw_rails
        .iter()
        .enumerate()
        .map(|(index, rail)| (index, local_polyline_length(&rail.1)))
        .collect();
    order.sort_by(|(a, length_a), (b, length_b)| {
        rail_way_priority(raw_rails[*a].0)
            .cmp(&rail_way_priority(raw_rails[*b].0))
            .then_with(|| length_b.total_cmp(length_a))
    });
    let mut accepted = LocalSegmentIndex::default();
    accepted.insert_polyline(&route_local);
    for (idx, _) in order {
        let (way_id, pts, is_route, connector) = &raw_rails[idx];
        if *is_route {
            continue;
        }
        if local_covered_by(pts, &accepted) {
            continue;
        }
        let (way_id, pts, connector) = (*way_id, pts.clone(), *connector);
        let look = look_by_way.get(&way_id).copied().unwrap_or(0);
        let keep_far = way_id <= -2_000_000;
        let nwr_link = way_id <= -2_000_000;
        let base_pieces: Vec<Vec<Vec2>> = if nwr_present && nwr_link && !connector {
            trim_route_parallel_overlap(alignment, route_index, &pts)
        } else {
            vec![pts.clone()]
        };
        let trims: Vec<(Vec2, Vec2)> = plan
            .trims
            .iter()
            .filter(|t| t.way_id == way_id)
            .map(|t| (t.from, t.to))
            .collect();
        let mut draw_pieces: Vec<Vec<Vec2>> = Vec::new();
        for piece in base_pieces {
            let planned = if trims.is_empty() {
                vec![piece]
            } else {
                super::turnout_world::apply_trims(&piece, &trims)
            };
            for pc in planned {
                draw_pieces.extend(split_parallel_overlap(&pc, &accepted));
            }
        }
        if draw_pieces.is_empty() {
            continue;
        }
        accepted.insert_polyline(&pts);
        let before = out.rails.len();
        let source = track_source_label(way_id);
        for piece in draw_pieces {
            add_rail_feature(&mut out, route_index, piece, keep_far, way_id, source, look);
        }
        if connector {
            for r in &mut out.rails[before..] {
                r.connector = true;
            }
        }
    }
    let curve_count = plan.curves.len();
    let mut curve_s: Vec<i32> = plan
        .curves
        .iter()
        .map(|c| nearest_s_index(route_index, centroid(&c.points)) as i32)
        .collect();
    curve_s.sort();
    curve_s.dedup_by(|a, b| (*a - *b).abs() < 20);
    for curve in plan.curves {
        let before = out.rails.len();
        let curve_source = if nwr_present {
            "NWR"
        } else if os_present {
            "OS"
        } else {
            "OSM"
        };
        add_rail_feature(
            &mut out,
            route_index,
            curve.points,
            false,
            0,
            curve_source,
            curve.look,
        );
        for r in &mut out.rails[before..] {
            r.connector = true;
        }
    }
    // No synthetic companion track is invented from a "tracks" tag: every
    // other rail must come from a real mapped track line with its own source.
    add_nwr_turnouts(alignment, route_index, corridor, &mut out);
    // Every live track centre line beside the driven line shares the track
    // clearance zone. Snapshot the lines before scenery is filtered.
    let rails: Vec<super::world::OwRail> = out.rails.clone();
    let mut all_track_pts: Vec<Vec2> = route_local.clone();
    for r in &rails {
        all_track_pts.extend_from_slice(&r.points);
    }
    info!(
        "Open World turnouts: {} junction(s), {} branch turnout(s), {} curve(s), {} missing main line(s), {} raw trim(s), at s = {:?}",
        plan.junctions,
        plan.branch_turnouts,
        curve_count,
        plan.missing_main,
        plan.trims.len(),
        curve_s
    );

    for b in &corridor.buildings {
        if !near(b.outline[0]) {
            continue;
        }
        let outline: Vec<Vec2> = b.outline.iter().map(|p| local(*p)).collect();
        let holes: Vec<Vec<Vec2>> = b
            .inners
            .iter()
            .map(|h| h.iter().map(|p| local(*p)).collect::<Vec<Vec2>>())
            .filter(|h| h.len() >= 3)
            .collect();
        let c = centroid(&outline);
        if !route_index.is_near(c, FEATURE_RANGE_M) {
            continue;
        }
        let radius = outline
            .iter()
            .chain(holes.iter().flatten())
            .map(|p| p.distance(c))
            .fold(0.0f32, f32::max);
        // How the footprint meets the railway line:
        //  - it contains the line: an over-track shed (roof over the line,
        //    ends open toward the platforms);
        //  - it only comes within 2.5 m of the line: a shed wall or a wall
        //    mapped beside the track; skip it so it cannot hug the trains.
        let mut contains = false;
        let mut hugs = false;
        if outline.len() >= 3 && radius > 4.0 {
            let reach = radius + 3.0;
            for p in &all_track_pts {
                let p = *p;
                if (p.x - c.x).abs() > reach || (p.y - c.y).abs() > reach {
                    continue;
                }
                if point_in_outline(p, &outline) && !holes.iter().any(|h| point_in_outline(p, h)) {
                    contains = true;
                    break;
                }
                let mut j = outline.len() - 1;
                for i in 0..outline.len() {
                    if dist_point_segment(p, outline[j], outline[i])
                        < clearance::clearance_half_width() + 0.5
                    {
                        hugs = true;
                        break;
                    }
                    j = i;
                }
                'rings: for hole in &holes {
                    let mut j = hole.len() - 1;
                    for i in 0..hole.len() {
                        if dist_point_segment(p, hole[j], hole[i])
                            < clearance::clearance_half_width() + 0.5
                        {
                            hugs = true;
                            break 'rings;
                        }
                        j = i;
                    }
                }
                if hugs {
                    break;
                }
            }
        }
        // A building that enters the track clearance zone is left out.
        if hugs || contains {
            continue;
        }
        let kind = b.kind.clone();
        let shape_flat = matches!(b.roof_shape.as_str(), "flat");
        let shape_pitched = matches!(
            b.roof_shape.as_str(),
            "gabled" | "hipped" | "pyramidal" | "half-hipped" | "skillion" | "gambrel" | "mansard"
        );
        let roof = if shape_flat {
            0.0
        } else {
            b.roof_height_m
                .unwrap_or(if shape_pitched || is_pitched_roof_kind(&kind) {
                    2.4
                } else {
                    0.0
                })
                .clamp(0.0, 8.0)
        };
        let height = b.estimated_height_m();
        let levels = b
            .levels
            .unwrap_or_else(|| (((height - roof).max(2.6)) / 3.0).floor().max(1.0) as u32)
            .clamp(1, 20);
        out.buildings.push(OwBuilding {
            outline,
            holes,
            height,
            kind,
            roof,
            roof_shape: b.roof_shape.clone(),
            wall_colour: b.wall_colour,
            roof_colour: b.roof_colour,
            levels,
            name: b.name.clone(),
            source: if b.id < 0 {
                "OS Open Zoomstack"
            } else {
                "OpenStreetMap Overpass"
            },
            layer: if b.id < 0 { "Building" } else { "building" },
            shed: false,
            shop: b.shop,
            s: nearest_s_index(&route_index, c),
            radius,
        });
    }

    for road in &corridor.roads {
        let crossing = alignment
            .road_crossings
            .iter()
            .find(|c| c.road_id == road.id)
            .cloned();
        let raw_pts: Vec<Vec2> = road.points.iter().map(|p| local(*p)).collect();
        if raw_pts.len() < 2 {
            continue;
        }
        let hw = road.width_m() * 0.5;
        let pieces: Vec<Vec<Vec2>> = if crossing.is_some() {
            // Densify a crossing road so the ramp profile is smooth.
            let mut dense = vec![raw_pts[0]];
            for seg in raw_pts.windows(2) {
                let len = seg[0].distance(seg[1]);
                let n = ((len / 4.0).ceil() as usize).max(1);
                for k in 1..=n {
                    let p = seg[0].lerp(seg[1], k as f32 / n as f32);
                    if dense.last().map(|q| q.distance(p) > 1e-3).unwrap_or(true) {
                        dense.push(p);
                    }
                }
            }
            vec![dense]
        } else {
            // Any other road that enters the track clearance zone is clipped
            // out of it.
            clearance::clip_polyline_outside_tracks(alignment, &rails, &raw_pts, hw)
        };
        for pts in pieces {
            if pts.len() < 2 {
                continue;
            }
            let c = centroid(&pts);
            if !route_index.is_near(c, FEATURE_RANGE_M + road.width_m()) {
                continue;
            }
            let radius = pts.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
            out.roads.push(OwRoad {
                id: road.id,
                points: pts,
                width: road.width_m(),
                kind: road.kind,
                bridge: road.bridge,
                tunnel: road.tunnel,
                cutting: road.cutting,
                embankment: road.embankment,
                crossing: crossing.clone(),
                lanes: road.lanes,
                oneway: road.oneway,
                maxspeed_kmh: road.maxspeed_kmh,
                sidewalk: road.sidewalk,
                surface: road.surface.clone(),
                source: if road.id < 0 {
                    "OS Open Zoomstack"
                } else {
                    "OpenStreetMap Overpass"
                },
                layer: if road.id < 0 { "Roads" } else { "highway" },
                s: nearest_s_index(&route_index, c),
                radius,
            });
        }
    }

    let spot = |l: Vec2, dem: &mut DemCache| -> f32 {
        let ll = from_local(origin, l);
        super::mesh::dem_ground(dem, ll.lat, ll.lon).unwrap_or(alignment.base_elev_m)
            - alignment.base_elev_m
    };

    for w in &corridor.water {
        let pts: Vec<Vec2> = w.points.iter().map(|p| local(*p)).collect();
        let c = centroid(&pts);
        // Keep a water feature when any part of it is near the route. A long
        // river or lake can pass the line while its centroid is far away.
        if !pts
            .iter()
            .any(|p| route_index.is_near(*p, FEATURE_RANGE_M + 15.0))
        {
            continue;
        }
        let radius = pts.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
        let (mut s_lo, mut s_hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &pts {
            let ps = nearest_s_index(&route_index, *p);
            s_lo = s_lo.min(ps);
            s_hi = s_hi.max(ps);
        }
        let s = (s_lo + s_hi) * 0.5;
        let radius = radius.max((s_hi - s_lo) * 0.5);
        let under_rail_bridge = alignment
            .structure_at(s)
            .is_some_and(|st| st.kind == AlignStructureKind::Bridge);
        if w.area && pts.len() >= 3 {
            // Standing water lies at the water surface in the DEM. The DEM
            // pixels over a lake or pond are flat at the water level, while
            // the filtered ground around them can stand several metres
            // higher (tree canopy, buildings); the terrain is pulled down
            // to the shore in build_terrain. Sample inside the real outline,
            // not its bounding circle: a curved river strip has its centroid
            // and circle points on roofs or banks, which used to put the
            // water sheet at roof height over the town. Use the lowest tenth
            // of interior samples as the flat water surface. Water triangles
            // close to a track are left out in build_water, and each water
            // vertex is capped by the local bank DEM there.
            let (mut x0, mut z0, mut x1, mut z1) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            for p in &pts {
                x0 = x0.min(p.x);
                z0 = z0.min(p.y);
                x1 = x1.max(p.x);
                z1 = z1.max(p.y);
            }
            let mut heights: Vec<f32> = Vec::new();
            const N: usize = 16;
            for iy in 0..=N {
                for ix in 0..=N {
                    let q = Vec2::new(
                        x0 + (x1 - x0) * ix as f32 / N as f32,
                        z0 + (z1 - z0) * iy as f32 / N as f32,
                    );
                    if !super::mesh::point_in_poly(q, &pts) {
                        continue;
                    }
                    let ll = from_local(alignment.origin, q);
                    if let Ok(h) = dem.height(ll.lat, ll.lon) {
                        let rel = h - alignment.base_elev_m;
                        if rel.is_finite() {
                            heights.push(rel);
                        }
                    }
                }
            }
            if heights.len() < 3 {
                // A thin curved river strip can slip between grid samples.
                // Use its own outline DEM samples as a fallback.
                for p in &pts {
                    let ll = from_local(alignment.origin, *p);
                    if let Ok(h) = dem.height(ll.lat, ll.lon) {
                        let rel = h - alignment.base_elev_m;
                        if rel.is_finite() {
                            heights.push(rel);
                        }
                    }
                }
            }
            if heights.is_empty() {
                // No DEM yet: do not draw a sheet at a made-up default level.
                continue;
            }
            heights.sort_by(f32::total_cmp);
            let take = (heights.len() / 10).max(1);
            let level = heights[..take].iter().sum::<f32>() / take as f32;
            let level = level - 0.05;
            out.water_areas.push(OwWaterArea {
                outline: pts,
                kind: w.kind,
                source: if w.id < 0 {
                    "OS Open Zoomstack"
                } else {
                    "OpenStreetMap Overpass"
                },
                layer: if w.id < 0 {
                    "Surface Water"
                } else {
                    "water area"
                },
                // Sit the surface just below the banks so the shore stays dry.
                level: level - 0.12,
                s,
                radius,
            });
        } else if pts.len() >= 2 {
            let pieces = if under_rail_bridge {
                vec![pts]
            } else {
                clearance::clip_polyline_outside_tracks(alignment, &rails, &pts, 1.5)
            };
            for piece in pieces {
                if piece.len() < 2 {
                    continue;
                }
                let pc = centroid(&piece);
                let pr = piece.iter().map(|p| p.distance(pc)).fold(0.0f32, f32::max);
                out.water_lines.push(OwWaterLine {
                    points: piece,
                    kind: w.kind,
                    source: if w.id < 0 {
                        "OS Open Zoomstack"
                    } else {
                        "OpenStreetMap Overpass"
                    },
                    layer: if w.id < 0 {
                        "Surface Water"
                    } else {
                        "waterway"
                    },
                    s: nearest_s_index(&route_index, pc),
                    radius: pr,
                });
            }
        }
    }

    for a in &corridor.areas {
        let pts: Vec<Vec2> = a.outline.iter().map(|p| local(*p)).collect();
        let c = centroid(&pts);
        if !route_index.is_near(c, FEATURE_RANGE_M + 40.0) {
            continue;
        }
        let mut bbox = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for p in &pts {
            bbox.0 = bbox.0.min(p.x);
            bbox.1 = bbox.1.min(p.y);
            bbox.2 = bbox.2.max(p.x);
            bbox.3 = bbox.3.max(p.y);
        }
        let radius = pts.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
        out.areas.push(OwArea {
            outline: pts,
            kind: a.kind,
            bbox,
            leaf_type: a.leaf_type.clone(),
            source: if a.id < 0 {
                "OS Open Zoomstack"
            } else {
                "OpenStreetMap Overpass"
            },
            layer: if a.id < 0 { "Woodland" } else { "landuse" },
            s: nearest_s_index(&route_index, c),
            radius,
        });
    }

    for t in &corridor.trees {
        let l = local(t.pos);
        if !route_index.is_near(l, FEATURE_RANGE_M) {
            continue;
        }
        let height = t.height_m.unwrap_or(11.0).clamp(3.0, 30.0);
        // A tree whose crown would enter the track clearance zone is left
        // out: nothing stands in the track area or on the ballast.
        if clearance::track_lateral_distance(alignment, &rails, l)
            < clearance::clearance_half_width() + height * 0.35
        {
            continue;
        }
        out.trees.push(OwTree {
            pos: l,
            kind: t.kind,
            height,
            s: nearest_s_index(&route_index, l),
        });
    }
    // Tree rows: plant a tree every 6 m along each row.
    for row in &corridor.tree_rows {
        for pair in row.windows(2) {
            let a = local(pair[0]);
            let b = local(pair[1]);
            let len = a.distance(b);
            if len < 1.0 {
                continue;
            }
            let n = (len / 6.0).floor().max(1.0) as usize;
            for k in 0..=n {
                let p = a.lerp(b, k as f32 / n as f32);
                if !route_index.is_near(p, FEATURE_RANGE_M) {
                    continue;
                }
                if clearance::track_lateral_distance(alignment, &rails, p)
                    < clearance::clearance_half_width() + 3.2
                {
                    continue;
                }
                out.trees.push(OwTree {
                    pos: p,
                    kind: super::corridor::TreeKind::Broadleaf,
                    height: 9.0,
                    s: nearest_s_index(&route_index, p),
                });
            }
        }
    }
    // Hedges: keep the vertices near the route, as local polylines.
    for row in &corridor.hedges {
        let mut line: Vec<Vec2> = Vec::new();
        let mut flush = |line: &mut Vec<Vec2>, out: &mut OwFeatures| {
            if line.len() >= 2 {
                for hedge in clearance::clip_polyline_outside_tracks(alignment, &rails, line, 1.2) {
                    let centre = centroid(&hedge);
                    let radius = hedge
                        .iter()
                        .map(|point| point.distance(centre))
                        .fold(0.0, f32::max);
                    out.hedges.push(hedge);
                    out.hedge_ranges
                        .push((nearest_s_index(route_index, centre), radius));
                }
            }
            line.clear();
        };
        for p in row {
            let l = local(*p);
            if route_index.is_near(l, FEATURE_RANGE_M + 30.0) {
                line.push(l);
            } else {
                flush(&mut line, &mut out);
            }
        }
        flush(&mut line, &mut out);
    }
    // Walls, fences, guard rails, street lamps, furniture and gantries near
    // the line. Each is kept only when it is close to the route and is
    // streamed with the chunk it belongs to.
    let mut keep_line = |pts: &[LatLon]| -> Option<(Vec<Vec2>, f32, f32)> {
        let l: Vec<Vec2> = pts.iter().map(|p| local(*p)).collect();
        let c = centroid(&l);
        if !route_index.is_near(c, FEATURE_RANGE_M) {
            return None;
        }
        let radius = l.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
        Some((l, nearest_s_index(&route_index, c), radius))
    };
    for b in &corridor.barriers {
        let l: Vec<Vec2> = b.points.iter().map(|p| local(*p)).collect();
        for points in clearance::clip_polyline_outside_tracks(alignment, &rails, &l, 0.3) {
            if points.len() < 2 {
                continue;
            }
            let c = centroid(&points);
            if !route_index.is_near(c, FEATURE_RANGE_M) {
                continue;
            }
            let radius = points.iter().map(|p| p.distance(c)).fold(0.0f32, f32::max);
            out.barriers.push(OwBarrier {
                kind: b.kind,
                points,
                s: nearest_s_index(&route_index, c),
                radius,
            });
        }
    }
    for g in &corridor.gantries {
        if let Some((points, s, radius)) = keep_line(g) {
            out.gantries.push(OwGantry { points, s, radius });
        }
    }
    for l in &corridor.lamps {
        let p = local(*l);
        if route_index.is_near(p, 90.0)
            && clearance::track_lateral_distance(alignment, &rails, p)
                >= clearance::clearance_half_width() + 0.6
        {
            out.lamps.push(OwPoint {
                pos: p,
                s: nearest_s_index(&route_index, p),
            });
        }
    }
    for t in &corridor.traffic_signals {
        let p = local(*t);
        if route_index.is_near(p, 90.0)
            && clearance::track_lateral_distance(alignment, &rails, p)
                >= clearance::clearance_half_width() + 0.6
        {
            out.traffic_signals.push(OwPoint {
                pos: p,
                s: nearest_s_index(&route_index, p),
            });
        }
    }
    for f in &corridor.furniture {
        let p = local(f.pos);
        if route_index.is_near(p, 90.0)
            && clearance::track_lateral_distance(alignment, &rails, p)
                >= clearance::clearance_half_width() + 0.6
        {
            out.furniture.push(OwFurniture {
                kind: f.kind,
                pos: p,
                s: nearest_s_index(&route_index, p),
            });
        }
    }
    if !OPENWORLD_USE_OS {
        out.buildings.retain(|x| os_source_allowed(x.source));
        out.roads.retain(|x| os_source_allowed(x.source));
        out.water_areas.retain(|x| os_source_allowed(x.source));
        out.water_lines.retain(|x| os_source_allowed(x.source));
        out.areas.retain(|x| os_source_allowed(x.source));
        out.rails.retain(|x| os_source_allowed(x.source));
    }
    info!(
        "Open World projection: completed in {:.2} s",
        projection_started.elapsed().as_secs_f32()
    );
    out
}

/// True when any point or edge midpoint of a polyline lies within `limit`
/// metres of the track centreline.
fn pts_near_clearance(
    alignment: &Alignment,
    rails: &[super::world::OwRail],
    pts: &[Vec2],
    limit: f32,
) -> bool {
    if pts
        .iter()
        .any(|p| clearance::track_lateral_distance(alignment, rails, *p) < limit)
    {
        return true;
    }
    pts.windows(2)
        .any(|w| clearance::track_lateral_distance(alignment, rails, (w[0] + w[1]) * 0.5) < limit)
}

/// Distance from a point to a line segment.
fn dist_point_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 1e-9 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Point-in-polygon test (ray casting) for a building outline.
fn point_in_outline(p: Vec2, outline: &[Vec2]) -> bool {
    let mut inside = false;
    let n = outline.len();
    let mut j = n - 1;
    for i in 0..n {
        let a = outline[i];
        let b = outline[j];
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn is_pitched_roof_kind(kind: &str) -> bool {
    // Most OSM buildings, including the generic `yes`, are houses, halls and
    // farm buildings with a pitch. Only the modern flat-roofed kinds default
    // to a flat slab; an explicit `roof:shape=flat` still wins above.
    !matches!(
        kind,
        "industrial"
            | "warehouse"
            | "factory"
            | "hangar"
            | "commercial"
            | "retail"
            | "office"
            | "supermarket"
            | "garage"
            | "garages"
            | "shed"
            | "carport"
            | "greenhouse"
            | "glasshouse"
            | "roof"
            | "station"
            | "train_station"
            | "transportation"
            | "school"
            | "university"
            | "college"
            | "hospital"
    )
}

// --- World setup and chunk streaming ---------------------------------------

/// Create the Open World materials and build the first chunks around the
/// train. Runs on OnEnter(Preparing) after `world::setup_world`.
#[allow(clippy::too_many_arguments)]
pub fn setup_openworld(
    mut commands: Commands,
    mut data: ResMut<OwData>,
    kind: Res<SessionKind>,
    state: Res<crate::train::TrainState>,
    track: Res<TrackPath>,
    mut meshes: ResMut<Assets<Mesh>>,
    mats: Option<Res<OwMaterials>>,
    settings: Res<Settings>,
) {
    if *kind != SessionKind::OpenWorld {
        return;
    }
    let Some(mats) = mats else {
        warn!("Open World: materials are not ready");
        return;
    };
    let Some(prepared) = data.prepared.take() else {
        warn!("Open World: no prepared route data");
        return;
    };
    let OwPrepared {
        route_name,
        alignment,
        corridor,
        mut dem,
        summary,
        osm_timestamp,
        corridor_cached,
        bbox,
        nwr_path,
        continuation,
        has_nwr,
        has_os,
        startup_os_applied,
        corridor_ready_until_s,
        ..
    } = prepared;
    let nwr_routed_way_ids = corridor.nwr_routed_way_ids.clone();
    let index_started = std::time::Instant::now();
    let route_index = Arc::new(LocalSegmentIndex::from_alignment(&alignment));
    info!(
        "Open World route index: {} segment(s) built in {:.2} s",
        route_index.segments.len(),
        index_started.elapsed().as_secs_f32()
    );
    info!(
        "Open World: {} | corridor {} ({:.4}, {:.4}, {:.4}, {:.4}) {} | OSM {}",
        route_name,
        if corridor_cached { "cache" } else { "network" },
        bbox.south,
        bbox.west,
        bbox.north,
        bbox.east,
        summary,
        osm_timestamp
    );
    let features = project_features_indexed(&alignment, &corridor, &mut dem, route_index.as_ref());
    if super::builder::proof_sheets() {
        use std::collections::{BTreeMap, BTreeSet};
        let mut layers: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        let mut add = |layer: &'static str, source: &str| {
            if os_source_allowed(source) {
                layers.entry(layer).or_default().insert(source.to_string());
            }
        };
        for b in &features.buildings {
            add("building", b.source);
        }
        for r in &features.roads {
            add("road", r.source);
        }
        for w in &features.water_areas {
            add("water_area", w.source);
        }
        for w in &features.water_lines {
            add("water_line", w.source);
        }
        for a in &features.areas {
            add("land", a.source);
        }
        for r in &features.rails {
            add("rail", r.source);
        }
        let show = |layer: &str| {
            layers
                .get(layer)
                .map(|s| s.iter().cloned().collect::<Vec<_>>().join(" + "))
                .unwrap_or_else(|| "none".to_string())
        };
        info!(
            "OW_PROOF_SHEETS sources route=\"{}\" os=\"{}\" ground=\"Copernicus DEM + Open World\" rail=\"{}\" building=\"{}\" road=\"{}\" water_area=\"{}\" water_line=\"{}\" land=\"{}\"",
            route_name,
            if OPENWORLD_USE_OS { "on" } else { "off" },
            show("rail"),
            show("building"),
            show("road"),
            show("water_area"),
            show("water_line"),
            show("land")
        );
    }
    info!(
        "Open World local features: {} building(s), {} road(s), {} tree(s), {} platform(s), {} area(s), {} mast(s)",
        features.buildings.len(),
        features.roads.len(),
        features.trees.len(),
        features.platforms.len(),
        features.areas.len(),
        features.masts.len()
    );
    data.stream = None;
    data.corridor_specs.clear();
    data.os_specs.clear();
    data.corridor_fetched.clear();
    data.corridor_fetch = None;
    data.corridor_spec_next_idx = 0;
    data.os_specs.clear();
    data.os_fetched.clear();
    data.os_fetcher = None;
    data.nwr_specs.clear();
    data.nwr_fetched.clear();
    data.nwr_path = nwr_path;
    data.nwr_routed_way_ids = nwr_routed_way_ids;
    data.nwr_fetcher = None;
    data.has_nwr = has_nwr;
    data.has_os = OPENWORLD_USE_OS && has_os;
    data.use_osm = settings.use_osm_openworld;
    data.route_complete = continuation.complete;
    data.route_continuation = Some(continuation);
    data.align_extend = None;
    data.alignment_extension_started = None;
    data.route_name_track = route_name.clone();
    let startup_ready_s = corridor_ready_until_s.min(alignment.length_m);
    data.corridor_ready_until_s = startup_ready_s;
    data.corridor_data_complete = false;
    data.corridor_ready_chunks.clear();
    super::timing("startup: installing world data and queueing first chunks");
    let initial_alignment = Arc::new(alignment.clone());
    let features = Arc::new(features);
    let initial_features = features.clone();
    data.alignment = Some(alignment);
    data.route_index = Some(route_index.clone());
    data.features = features;
    data.corridors = None;
    data.dem = Some(dem);
    data.route_name = route_name;
    data.summary = summary;
    data.osm_timestamp = osm_timestamp;
    // Add chunk specs for the start stretch only. New specs are appended
    // when the alignment extends ahead of the train.
    append_alignment_specs(&mut data);
    let startup_indices: Vec<i32> = data
        .nwr_specs
        .iter()
        .chain(data.os_specs.iter())
        .map(|spec| spec.index)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if data.has_nwr {
        let ids: Vec<i32> = data
            .nwr_specs
            .iter()
            .filter(|spec| startup_indices.contains(&spec.index))
            .map(|spec| spec.index)
            .collect();
        data.nwr_fetched.extend(ids);
    }
    if data.has_os && startup_os_applied {
        // The startup OS read already applied every OS feature beside the
        // start stretch, so these chunks need no second OS read.
        let ids: Vec<i32> = data
            .os_specs
            .iter()
            .filter(|spec| startup_indices.contains(&spec.index))
            .map(|spec| spec.index)
            .collect();
        data.os_fetched.extend(ids);
    }
    // OSM start chunks were already fetched into the corridor features.
    // Mark them fetched so the streaming fetcher starts after them.
    if data.use_osm && startup_ready_s > 0.0 {
        let ids: Vec<i32> = data
            .corridor_specs
            .iter()
            .filter(|spec| spec.s1 <= startup_ready_s + 0.5)
            .map(|spec| spec.index)
            .collect();
        data.corridor_fetched.extend(ids);
    }
    refresh_corridor_ready_chunks(&mut data);
    let projection = ProjectionContext {
        alignment: initial_alignment.clone(),
        route_index: route_index.clone(),
        dem_root: super::data_dir(),
    };
    let startup_corridor_chunks: Vec<CorridorChunkSpec> = data
        .corridor_specs
        .iter()
        .filter(|spec| spec.s0 < AHEAD_M && !data.corridor_fetched.contains(&spec.index))
        .cloned()
        .collect();
    data.corridor_fetch = CorridorFetcher::spawn(startup_corridor_chunks, Some(projection.clone()));
    if !data.corridor_specs.is_empty() && data.corridor_fetch.is_none() {
        warn!("Open World: could not start the nearby OSM fetch worker");
    }
    data.chunks.clear();
    data.rt_tris.clear();
    data.cam_boxes.clear();
    data.receivers.clear();
    data.initial_indices.clear();
    data.initial_total = 0;
    data.startup_os_pending = false;
    data.initial_queued = false;
    data.initial_feature_revision = data.feature_revision;
    data.initial_scenery = (0, 0, 0, 0);
    data.stale_chunks.clear();
    data.pending_despawns.clear();
    data.orphan_despawns.clear();
    data.dem_partial_chunks.clear();
    data.dem_retry_at = None;
    data.chunk_wait.clear();
    data.loading_wait_started = None;
    data.startup_os_started = None;
    data.extension_failures = 0;
    data.extension_retry_at = None;
    data.feature_revision = data.feature_revision.wrapping_add(1);

    // Start a small worker pool and queue the initial chunks behind the
    // loading screen. The same pool code runs in the full-load test.
    data.projection = Some(projection.clone());
    let inputs = Arc::new(ChunkInputs {
        track: Arc::new(std::sync::RwLock::new(track.clone())),
        quality: settings.quality,
        dem_root: super::data_dir(),
    });
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(2, 4);
    let (lo, hi) = chunk_range(state.s_front);
    let max_idx = (initial_alignment.length_m / CHUNK_LEN_M).ceil() as i32;
    let initial: Vec<i32> = (lo.max(0)..=hi.min(max_idx))
        .filter(|idx| {
            let s0 = *idx as f32 * CHUNK_LEN_M;
            (s0 + CHUNK_LEN_M).min(initial_alignment.length_m) > s0
                && data.corridor_ready_chunks.contains(idx)
        })
        .collect();
    let mut stream = spawn_chunk_pool(inputs);
    if stream.workers.is_empty() {
        warn!("Open World: no chunk worker thread could start; chunks will not be built");
    } else {
        data.initial_indices = initial.iter().copied().collect();
        data.initial_total = initial.len();
        super::proof_load(
            "load.initial_queue",
            &data.route_name,
            &data.route_name,
            std::time::Instant::now(),
            if initial.is_empty() {
                Err(format!(
                    "no initial chunks ready: corridor_ready_chunks={} corridor_specs={} nwr_specs={} os_specs={}",
                    data.corridor_ready_chunks.len(),
                    data.corridor_specs.len(),
                    data.nwr_specs.len(),
                    data.os_specs.len()
                ))
            } else {
                Ok(format!(
                    "initial_chunks={} range={lo}..={hi}",
                    initial.len()
                ))
            },
        );
        for &idx in &initial {
            if !corridor_chunk_ready(&data, idx) {
                data.chunk_wait.entry(idx).or_insert_with(Instant::now);
            }
        }
        // If OS maps are installed but the startup OS read did not run, read
        // each first-window OS chunk before building the first frame. The
        // loading screen waits for the OS features so buildings, roads and
        // woodland are in the first frame, not added seconds later.
        if data.has_os && !startup_os_applied && !initial.is_empty() {
            let specs: Vec<CorridorChunkSpec> = data
                .os_specs
                .iter()
                .filter(|spec| initial.contains(&spec.index))
                .cloned()
                .collect();
            data.os_fetcher = OsFetcher::spawn(specs, Some(projection.clone()));
            if data.os_fetcher.is_some() {
                data.startup_os_pending = true;
                data.startup_os_started = Some(Instant::now());
                info!(
                    "Open World OS: waiting for {} first-window OS chunk(s) before queueing initial chunks",
                    initial.len()
                );
            } else {
                data.os_fetched.extend(initial.iter().copied());
            }
        }
        if !data.startup_os_pending {
            queue_initial_chunks(
                &mut data,
                &mut stream,
                &initial_alignment,
                &initial_features,
                &initial,
            );
            data.initial_feature_revision = data.feature_revision;
        }
    }
    data.stream = Some(stream);
    data.chunk_error = None;
    let _ = (&mut commands, &mut meshes, &mats);
}

fn hash_angle(seed: i32) -> f32 {
    ((seed as f32 * 0.618_034).fract()) * std::f32::consts::TAU
}

/// Distance kept built in front of and behind the train. Normal play scales
/// the lookahead with speed (60 s of travel, capped so memory stays bounded);
/// the proof harness can shorten it with `OW_AUTO_AHEAD`.
fn range_limits(speed_mps: f32) -> (f32, f32) {
    let near = std::env::var_os("OW_AUTO_DIR").is_some();
    let ahead_env = std::env::var("OW_AUTO_AHEAD")
        .ok()
        .and_then(|v| v.parse::<f32>().ok());
    if let Some(ahead) = ahead_env {
        let behind = if near { 20.0 } else { BEHIND_M };
        (ahead.max(0.0), behind)
    } else if near {
        (1100.0, 20.0)
    } else {
        let ahead = (AHEAD_M.max(speed_mps.abs() * PREFETCH_SECONDS)).min(PREFETCH_MAX_M);
        (ahead, BEHIND_M)
    }
}

/// Chunk index range for a train position and travel direction (`+1` forward,
/// `-1` reverse). The long lookahead always points in the travel direction.
fn chunk_range_dir(centre_s: f32, ahead_m: f32, behind_m: f32, dir: f32) -> (i32, i32) {
    let (plus, minus) = if dir >= 0.0 {
        (ahead_m, behind_m)
    } else {
        (behind_m, ahead_m)
    };
    let lo = ((centre_s - minus).max(0.0) / CHUNK_LEN_M).floor() as i32;
    // The chunk that contains the far edge of the lookahead, not one beyond
    // it: `ceil` at every non-boundary position built a whole extra chunk.
    let hi = ((centre_s + plus) / CHUNK_LEN_M).floor() as i32;
    (lo, hi)
}

fn chunk_range(centre_s: f32) -> (i32, i32) {
    let (ahead, behind) = range_limits(0.0);
    chunk_range_dir(centre_s, ahead, behind, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn build_chunks_around(
    commands: &mut Commands,
    data: &mut OwData,
    meshes: &mut Assets<Mesh>,
    mats: &OwMaterials,
    track: &TrackPath,
    centre_s: f32,
    quality: Quality,
) {
    let (lo, hi) = chunk_range(centre_s);
    let Some(alignment) = data.alignment.take() else {
        return;
    };
    let max_idx = (alignment.length_m / CHUNK_LEN_M).ceil() as i32;
    for idx in lo..=hi.min(max_idx) {
        if idx < 0 || data.chunks.contains(&idx) {
            continue;
        }
        spawn_chunk(
            commands, data, meshes, mats, track, &alignment, idx, quality,
        );
        data.chunks.insert(idx);
    }
    data.alignment = Some(alignment);
}

/// Spawn every textured batch of one chunk and tag it with `OwChunk(idx)`.
#[allow(clippy::too_many_arguments)]
fn spawn_chunk(
    commands: &mut Commands,
    data: &mut OwData,
    meshes: &mut Assets<Mesh>,
    mats: &OwMaterials,
    track: &TrackPath,
    alignment: &Alignment,
    idx: i32,
    quality: Quality,
) {
    let s0 = idx as f32 * CHUNK_LEN_M;
    let s1 = (s0 + CHUNK_LEN_M).min(alignment.length_m);
    if s1 <= s0 {
        return;
    }
    let Some(dem) = data.dem.as_mut() else {
        return;
    };
    let mut chunk = build_photo_chunk(alignment, &data.features, dem, track, s0, s1, quality);
    let proof_sources = std::mem::take(&mut chunk.proof_sources);
    // Triangles for the ray-tracing BVH (moved, not cloned, later).
    let mut rt_tris = Vec::new();
    super::rt::collect_chunk_tris(&chunk, &mut rt_tris);
    rt_tris.truncate(super::rt::MAX_RT_SOURCE_TRIS_PER_CHUNK);
    rt_tris.shrink_to_fit();
    if !rt_tris.is_empty() {
        data.rt_tris.insert(idx, rt_tris);
    }
    if !chunk.obstacles.is_empty() {
        data.cam_boxes
            .insert(idx, std::mem::take(&mut chunk.obstacles));
    }
    if !chunk.receivers.is_empty() {
        data.receivers
            .insert(idx, std::mem::take(&mut chunk.receivers));
    }
    let log_probe = |probe: Option<super::builder::SheetProbe>| {
        if let Some(p) = probe {
            super::builder::log_sheet_line(&p, true);
        }
    };
    if proof_sheets_hidden(&chunk.ground) {
        log_probe(photo_mesh_probe(
            &proof_sources,
            "ground",
            "ground",
            &[],
            alignment,
            dem,
            track,
            s0,
            s1,
            idx,
            true,
        ));
    }
    let ground_probe = photo_mesh_probe(
        &proof_sources,
        "ground",
        "ground",
        &chunk.ground.positions,
        alignment,
        dem,
        track,
        s0,
        s1,
        idx,
        chunk.dem_partial,
    );
    // Terrain: never a shadow caster.
    if let Some(mesh) = chunk.ground.into_mesh(false) {
        log_probe(ground_probe);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(mats.ground.clone()),
            Transform::IDENTITY,
            NotShadowCaster,
            OwChunk(idx),
            SessionEntity,
        ));
    }
    for (buf, side) in [
        (chunk.ground_edge_start, ChunkEdgeSide::Start),
        (chunk.ground_edge_end, ChunkEdgeSide::End),
    ] {
        if let Some(mesh) = buf.into_mesh(false) {
            let handle = meshes.add(mesh);
            spawn_chunk_edge(commands, mats, idx, side, handle);
        }
    }
    // Solid surfaces: one draw per material.
    for (surface, buf) in chunk.solid {
        let probe = if super::builder::proof_sheets() && !buf.is_empty() {
            let key = super::builder::surface_proof_key(surface);
            let kind = format!("surface:{surface:?}");
            photo_mesh_probe(
                &proof_sources,
                key,
                &kind,
                &buf.positions,
                alignment,
                dem,
                track,
                s0,
                s1,
                idx,
                false,
            )
        } else {
            None
        };
        // Surfaces with a normal map get tangents for normal mapping.
        let tangents = surface.spec().0.is_some() && surface != Surface::Glass;
        let Some(mesh) = buf.into_mesh(tangents) else {
            continue;
        };
        log_probe(probe);
        // Glass uses the water-style material so it gets ray-traced
        // reflection and refraction from the compute pass.
        if surface == Surface::Glass {
            commands.spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(mats.glass.clone()),
                Transform::IDENTITY,
                OwChunk(idx),
                SessionEntity,
            ));
            continue;
        }
        let mut entity = commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(mats.surface(surface)),
            Transform::IDENTITY,
            OwChunk(idx),
            SessionEntity,
        ));
        if matches!(
            surface,
            Surface::Glass | Surface::Wire | Surface::PlatformLine
        ) {
            entity.insert(NotShadowCaster);
        }
    }
    // Vegetation holds the wind sway in its vertex colour alpha.
    for (buf, material, name) in [
        (chunk.broad, mats.foliage_broad.clone(), "broad"),
        (chunk.conifer, mats.foliage_conifer.clone(), "conifer"),
        (chunk.bush, mats.bush.clone(), "bush"),
    ] {
        let probe = photo_mesh_probe(
            &proof_sources,
            "area",
            name,
            &buf.positions,
            alignment,
            dem,
            track,
            s0,
            s1,
            idx,
            false,
        );
        let Some(mesh) = buf.into_mesh(false) else {
            continue;
        };
        log_probe(probe);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            OwChunk(idx),
            SessionEntity,
        ));
    }
    let grass_probe = photo_mesh_probe(
        &proof_sources,
        "area",
        "grass",
        &chunk.grass.positions,
        alignment,
        dem,
        track,
        s0,
        s1,
        idx,
        false,
    );
    if let Some(mesh) = chunk.grass.into_mesh(false) {
        log_probe(grass_probe);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(mats.grass.clone()),
            Transform::IDENTITY,
            NotShadowCaster,
            OwChunk(idx),
            SessionEntity,
        ));
    }
    if proof_sheets_hidden(&chunk.water) {
        log_probe(photo_mesh_probe(
            &proof_sources,
            "water",
            "water",
            &[],
            alignment,
            dem,
            track,
            s0,
            s1,
            idx,
            true,
        ));
    }
    let water_probe = photo_mesh_probe(
        &proof_sources,
        "water",
        "water",
        &chunk.water.positions,
        alignment,
        dem,
        track,
        s0,
        s1,
        idx,
        false,
    );
    if let Some(mesh) = chunk.water.into_mesh(false) {
        log_probe(water_probe);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(mats.water.clone()),
            Transform::IDENTITY,
            NotShadowCaster,
            OwChunk(idx),
            SessionEntity,
        ));
    }
}

/// Merge one fetched corridor chunk into the live world: corridor data,
/// projected features and any new road crossings. The track profile stays
/// as built.
fn apply_nwr_outcome(data: &mut OwData, outcome: NwrFetchOutcome) {
    data.nwr_fetched
        .extend(outcome.specs.iter().map(|spec| spec.index));
    refresh_corridor_ready_chunks(data);
    if outcome.data.rail.ways.is_empty() {
        info!(
            "Open World source fill: NWR window {:.0}-{:.0} m has no track features",
            outcome.specs.first().map_or(0.0, |spec| spec.s0),
            outcome.specs.last().map_or(0.0, |spec| spec.s1)
        );
        return;
    }
    let precomputed_used = outcome.features.is_some();
    if let Some(features) = outcome.features {
        Arc::make_mut(&mut data.features).merge_from(features);
    } else {
        let route_index = data.route_index.clone();
        let Some(alignment) = data.alignment.as_ref() else {
            return;
        };
        let Some(dem) = data.dem.as_mut() else {
            return;
        };
        let new_features = if let Some(route_index) = route_index {
            project_features_indexed(alignment, &outcome.data, dem, &route_index)
        } else {
            project_features(alignment, &outcome.data, dem)
        };
        Arc::make_mut(&mut data.features).merge_from(new_features);
    }
    data.feature_revision = data.feature_revision.wrapping_add(1);
    info!(
        "Open World source fill: NWR window {:.0}-{:.0} m supplied {} link(s) ({} features applied)",
        outcome.specs.first().map_or(0.0, |spec| spec.s0),
        outcome.specs.last().map_or(0.0, |spec| spec.s1),
        outcome.data.rail.ways.len(),
        if precomputed_used {
            "precomputed"
        } else {
            "render"
        }
    );
}

fn apply_corridor_outcome(data: &mut OwData, outcome: ChunkFetchOutcome) {
    apply_corridor_outcome_full(data, outcome, None);
}

fn apply_corridor_outcome_full(
    data: &mut OwData,
    mut outcome: ChunkFetchOutcome,
    precomputed: Option<(OwFeatures, Vec<RoadCrossing>)>,
) {
    data.corridor_fetched.insert(outcome.spec.index);
    let osm_counts = (
        outcome.data.rail.ways.len(),
        outcome.data.roads.len(),
        outcome.data.buildings.len(),
    );
    let osm_fit_flagged = super::track_align::fit_corridor_osm_rail(&mut outcome.data);
    if osm_fit_flagged > 0 {
        info!("Open World corridor chunk OSM rail alignment fit: {osm_fit_flagged} way(s) flagged");
    }
    outcome.data.osm_live_ways = outcome
        .data
        .rail
        .ways
        .iter()
        .filter(|w| w.tags.is_live())
        .cloned()
        .collect();
    let route_index = data.route_index.clone();
    let Some(alignment) = data.alignment.as_mut() else {
        return;
    };
    if let Some((features, crossings)) = precomputed {
        let ids: HashSet<i64> = outcome.data.roads.iter().map(|r| r.id).collect();
        alignment
            .road_crossings
            .retain(|c| !ids.contains(&c.road_id));
        alignment.road_crossings.extend(crossings);
        Arc::make_mut(&mut data.features).merge_from(features);
    } else {
        let Some(dem) = data.dem.as_mut() else {
            return;
        };
        route_build::extend_road_crossings(alignment, &outcome.data, dem);
        let new_features = if let Some(route_index) = route_index {
            project_features_indexed(alignment, &outcome.data, dem, &route_index)
        } else {
            project_features(alignment, &outcome.data, dem)
        };
        Arc::make_mut(&mut data.features).merge_from(new_features);
    }
    if let Some(corridor) = data.corridors.as_mut() {
        corridor.merge_from(&outcome.data);
    }
    data.feature_revision = data.feature_revision.wrapping_add(1);
    info!(
        "Open World source fill: OSM chunk {} supplied {} rail way(s), {} road(s), {} building(s); NWR and OS retain higher priority",
        outcome.spec.index, osm_counts.0, osm_counts.1, osm_counts.2
    );
    data.corridor_ready_until_s = data.corridor_ready_until_s.max(outcome.spec.s1);
    refresh_corridor_ready_chunks(data);
    info!(
        "Open World corridor chunk {:.0}-{:.0} m ready ({}{})",
        outcome.spec.s0,
        outcome.spec.s1,
        if outcome.cached { "cache" } else { "network" },
        if outcome.cached {
            ""
        } else {
            ", cached on disk"
        }
    );
}

fn stable_os_feature_id(points: &[LatLon]) -> i64 {
    let mut hash = 0xcbf29ce484222325u64;
    for point in points {
        for byte in point
            .lat
            .to_bits()
            .to_le_bytes()
            .into_iter()
            .chain(point.lon.to_bits().to_le_bytes())
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    -((hash % 1_999_998 + 1) as i64)
}

fn apply_os_outcome(data: &mut OwData, outcome: OsFetchOutcome) {
    let mut local = CorridorData::default();
    local.bbox = outcome.spec.bbox;
    let summary = super::os::apply_os_to_corridor(&mut local, &outcome.data);
    for way in &mut local.rail.ways {
        way.tags.way_id = stable_os_feature_id(&way.points);
    }
    for road in &mut local.roads {
        road.id = stable_os_feature_id(&road.points);
    }
    for building in &mut local.buildings {
        building.id = stable_os_feature_id(&building.outline);
    }
    for area in &mut local.areas {
        area.id = stable_os_feature_id(&area.outline);
    }
    for water in &mut local.water {
        water.id = stable_os_feature_id(&water.points);
    }
    let route_index = data.route_index.clone();
    let Some(alignment) = data.alignment.as_mut() else {
        return;
    };
    let (summary_text, precomputed_used) = match outcome.precomputed {
        Some((features, crossings, summary)) => {
            let ids: HashSet<i64> = local.roads.iter().map(|r| r.id).collect();
            alignment
                .road_crossings
                .retain(|c| !ids.contains(&c.road_id));
            alignment.road_crossings.extend(crossings);
            Arc::make_mut(&mut data.features).merge_from(features);
            (summary, true)
        }
        None => {
            let Some(dem) = data.dem.as_mut() else {
                return;
            };
            route_build::extend_road_crossings(alignment, &local, dem);
            let new_features = if let Some(route_index) = route_index {
                project_features_indexed(alignment, &local, dem, &route_index)
            } else {
                project_features(alignment, &local, dem)
            };
            Arc::make_mut(&mut data.features).merge_from(new_features);
            (summary, false)
        }
    };
    if let Some(corridor) = data.corridors.as_mut() {
        corridor.merge_from(&local);
    }
    data.os_fetched.insert(outcome.spec.index);
    data.feature_revision = data.feature_revision.wrapping_add(1);
    info!(
        "Open World source fill: OS chunk {} ({}) {} ({})",
        outcome.spec.index,
        if outcome.cached {
            "cache"
        } else {
            "spatial read"
        },
        summary_text,
        if precomputed_used {
            "projection precomputed"
        } else {
            "render projection"
        }
    );
}

/// Queue the first-window chunks now that their data is ready.
fn queue_initial_chunks(
    data: &mut OwData,
    stream: &mut ChunkStreamer,
    alignment: &Arc<Alignment>,
    features: &Arc<OwFeatures>,
    initial: &[i32],
) {
    if data.initial_queued {
        return;
    }
    for &idx in initial {
        if !queue_chunk(stream, idx, alignment, features) {
            warn!("Open World: chunk worker stopped while queueing initial chunks");
            break;
        }
    }
    data.initial_queued = true;
    info!(
        "Open World initial chunks: {} queued on {} worker thread(s), {} of {} range",
        initial.len(),
        stream.workers.len(),
        stream.pending.len(),
        data.initial_total
    );
    super::timing(&format!("first chunks queued: {} initial", initial.len()));
}

/// Drain finished OS reads, apply them and return true when the fetcher is
/// done. Shared by the first-window wait and the driving loop.
fn poll_os_fetcher(data: &mut OwData) -> (bool, bool) {
    let mut got = Vec::new();
    let mut failed = Vec::new();
    let mut finished = false;
    let mut disconnected = false;
    if let Some(fetcher) = data.os_fetcher.as_ref() {
        if let Ok(rx) = fetcher.rx.lock() {
            loop {
                match rx.try_recv() {
                    Ok(Ok(outcome)) => got.push(outcome),
                    Ok(Err(error)) => failed.push(error),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
    }
    if got.is_empty() && failed.is_empty() && data.os_fetcher.is_none() {
        return (false, true);
    }
    let mut stopped_early = false;
    if let Some(fetcher) = data.os_fetcher.as_mut() {
        fetcher.remaining = fetcher
            .remaining
            .saturating_sub(got.len().saturating_add(failed.len()));
        finished = fetcher.remaining == 0 || disconnected;
        stopped_early = disconnected && fetcher.remaining > 0;
    }
    if stopped_early {
        if let Some(fetcher) = data.os_fetcher.as_ref() {
            data.os_fetched.extend(fetcher.indices.iter().copied());
            warn!("Open World OS read worker stopped early; using the map data known now");
        }
    }
    let mut applied = false;
    for outcome in got {
        let index = outcome.spec.index;
        let start = outcome.spec.s0;
        let end = outcome.spec.s1;
        let has_features = !outcome.data.rail.is_empty()
            || !outcome.data.stations.is_empty()
            || !outcome.data.roads.is_empty()
            || !outcome.data.contours.is_empty()
            || !outcome.data.buildings.is_empty()
            || !outcome.data.woodland.is_empty()
            || !outcome.data.surface_water.is_empty();
        if has_features {
            apply_os_outcome(data, outcome);
            info!(
                "Open World source fill: first-window OS chunk {} applied ({:.0}-{:.0} m)",
                index, start, end
            );
            applied = true;
        } else {
            data.os_fetched.insert(index);
            info!("Open World source fill: OS chunk {index} contains no mapped features");
        }
    }
    for (index, error) in failed {
        data.os_fetched.insert(index);
        warn!("Open World OS chunk {index} read failed: {error}; using NWR and cached data");
    }
    if finished {
        data.os_fetcher = None;
    }
    (applied, finished)
}

/// Queue one chunk on the worker pool, unless it is already pending.
fn queue_chunk(
    stream: &mut ChunkStreamer,
    idx: i32,
    alignment: &Arc<Alignment>,
    features: &Arc<OwFeatures>,
) -> bool {
    if stream.pending.contains(&idx) {
        return true;
    }
    if stream.workers.is_empty() {
        return false;
    }
    let Some(queue) = stream.queue.as_ref() else {
        return false;
    };
    if queue.is_closed() {
        return false;
    }
    {
        let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.push_back(ChunkJob {
            idx,
            alignment: alignment.clone(),
            features: features.clone(),
        });
    }
    queue.cv.notify_one();
    stream.pending.insert(idx);
    true
}

/// Re-anchor an extension window's rail profile to the end of the built
/// alignment. A window is solved from its own start, so its target profile
/// can sit at a different height or grade at the join than the line already
/// built. Start the extension at the old rail height and grade, then let the
/// normal grade and vertical-curve limits carry it onto the window profile.
/// This gives one continuous, smooth rail line across every join.
fn anchor_extension_profile(
    window: &mut Alignment,
    join_s: f32,
    anchor_elev_m: f32,
    anchor_grade: f32,
) {
    let n = window.samples.len();
    if n < 2 {
        return;
    }
    let idx = window
        .samples
        .partition_point(|sm| sm.s_m < join_s - 1e-3)
        .min(n - 2);
    let target: Vec<f64> = window.samples[idx..]
        .iter()
        .map(|sm| sm.elev_m as f64)
        .collect();
    let m = target.len();
    if m < 2 {
        return;
    }
    let max_g = crate::openworld::route_build::MAX_GRADE_PERCENT / 100.0;
    let max_dg = crate::openworld::route_build::MAX_GRADE_RATE_PERCENT_PER_M / 100.0
        * f64::from(window.samples[idx + 1].s_m - window.samples[idx].s_m).max(1e-4);
    let mut grades: Vec<f64> = (0..m - 1)
        .map(|i| {
            let ds =
                f64::from(window.samples[idx + i + 1].s_m - window.samples[idx + i].s_m).max(1e-4);
            ((target[i + 1] - target[i]) / ds).clamp(-max_g, max_g)
        })
        .collect();
    grades[0] = (anchor_grade as f64).clamp(-max_g, max_g);
    for _ in 0..8 {
        for i in 1..grades.len() {
            grades[i] = grades[i].clamp(grades[i - 1] - max_dg, grades[i - 1] + max_dg);
        }
        for i in (1..grades.len() - 1).rev() {
            grades[i] = grades[i].clamp(grades[i + 1] - max_dg, grades[i + 1] + max_dg);
        }
    }
    for g in &mut grades {
        *g = g.clamp(-max_g, max_g);
    }
    let mut elev = anchor_elev_m as f64;
    window.samples[idx].elev_m = elev as f32;
    for (i, g) in grades.iter().enumerate() {
        let k = idx + i;
        let ds = f64::from(window.samples[k + 1].s_m - window.samples[k].s_m).max(1e-4);
        elev += *g * ds;
        window.samples[k].grade_percent = (*g * 100.0) as f32;
        window.samples[k + 1].elev_m = elev as f32;
    }
    let last = window.samples.len() - 1;
    window.samples[last].grade_percent = 0.0;
}

/// Build one alignment window from the overlap points of the built alignment
/// and the next stretch of plan points. Runs on the background thread.
fn build_alignment_window(
    overlap_points: &[LatLon],
    stretch_points: &[LatLon],
    dem_root: &std::path::Path,
    fallback_elev_m: f32,
) -> Result<Alignment, String> {
    let mut combined = overlap_points.to_vec();
    for p in stretch_points {
        if combined
            .last()
            .map(|last| haversine_m(*last, *p) > 0.05)
            .unwrap_or(true)
        {
            combined.push(*p);
        }
    }
    if combined.len() < 2 {
        return Err("route extension has no new points".to_string());
    }
    let length_m = combined.windows(2).map(|w| haversine_m(w[0], w[1])).sum();
    let sub = RoutePlan {
        start: combined[0],
        end: *combined.last().unwrap(),
        length_m,
        points: combined.clone(),
        stations: Vec::new(),
        start_snap_m: 0.0,
        end_snap_m: 0.0,
        electrified: false,
        electrified_fraction: 0.0,
        gauge_assumed: false,
        maxspeed_kmh: None,
        tracks_max: 1,
        warnings: Vec::new(),
        way_count: 0,
    };
    let (mut south, mut north, mut west, mut east) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for p in &combined {
        south = south.min(p.lat);
        north = north.max(p.lat);
        west = west.min(p.lon);
        east = east.max(p.lon);
    }
    let mut corridor = CorridorData::default();
    corridor.bbox = Bbox::new(south - 0.01, west - 0.01, north + 0.01, east + 0.01);
    // Use the smoothing path for the window: NWR routes smooth their link
    // geometry, non-NWR routes have no corridor data for the new stretch yet.
    corridor.nwr_routed_way_ids = vec![-2_000_000];
    let mut dem = DemCache::with_root(dem_root.to_path_buf());
    let mut last_h = fallback_elev_m;
    route_build::build_alignment_with_os_progress(
        &sub,
        &corridor,
        None,
        |p| {
            // The extension must never fail for a missing or slow DEM tile.
            // Where ground is unknown, carry the last good height (seeded
            // from the built alignment end) so the line keeps its profile.
            if let Some(h) = super::mesh::dem_ground(&mut dem, p.lat, p.lon) {
                last_h = h;
            }
            Ok(last_h)
        },
        |_, _| {},
    )
}

/// Point on the great circle from `from` to `to` at fraction `t`, clamped.
fn slerp_latlon(from: LatLon, to: LatLon, t: f64) -> LatLon {
    let t = t.clamp(0.0, 1.0);
    let p1 = from.lat.to_radians();
    let l1 = from.lon.to_radians();
    let p2 = to.lat.to_radians();
    let l2 = to.lon.to_radians();
    let dp = p2 - p1;
    let dl = l2 - l1;
    let a = (dp * 0.5).sin().powi(2) + p1.cos() * p2.cos() * (dl * 0.5).sin().powi(2);
    let d = 2.0 * a.sqrt().clamp(-1.0, 1.0).asin();
    if d.abs() < 1e-9 {
        return to;
    }
    let h = d.sin();
    let wa = ((1.0 - t) * d).sin() / h;
    let wb = (t * d).sin() / h;
    let x = wa * p1.cos() * l1.cos() + wb * p2.cos() * l2.cos();
    let y = wa * p1.cos() * l1.sin() + wb * p2.cos() * l2.sin();
    let z = wa * p1.sin() + wb * p2.sin();
    LatLon::new(
        z.atan2((x * x + y * y).sqrt()).to_degrees(),
        y.atan2(x).to_degrees(),
    )
}

/// Direct fallback stretch toward the route destination, used only when the
/// normal planner keeps failing. It keeps track under the train instead of
/// ending the world at the last planned point.
fn fallback_stretch(from: LatLon, to: LatLon, max_len: f32) -> (Vec<LatLon>, bool) {
    let total = haversine_m(from, to);
    if total < 1.0 {
        return (Vec::new(), true);
    }
    let run = total.min(f64::from(max_len));
    let n = ((run / 50.0).ceil() as usize).max(1);
    let mut points = Vec::with_capacity(n);
    for i in 1..=n {
        let t = (i as f64 / n as f64) * run / total;
        let p = slerp_latlon(from, to, t);
        if points
            .last()
            .map(|last: &LatLon| haversine_m(*last, p) > 0.05)
            .unwrap_or(true)
        {
            points.push(p);
        }
    }
    let reached = run + 0.5 >= total;
    (points, reached)
}

fn finish_route_extension(data: &mut OwData) {
    data.route_complete = true;
    if let Some(cont) = data.route_continuation.as_mut() {
        cont.complete = true;
        cont.remaining_plan.clear();
    }
}

enum ExtendSource {
    Nwr {
        path: PathBuf,
        from: LatLon,
        destination: LatLon,
        route_name: String,
    },
    Plan {
        points: Vec<LatLon>,
        reached_end: bool,
    },
}

struct ExtendJob {
    overlap_points: Vec<LatLon>,
    overlap_len: f32,
    source: ExtendSource,
    dem_root: PathBuf,
    fallback_elev_m: f32,
    new_remaining_plan: Vec<LatLon>,
    plan_complete: bool,
}

struct ExtensionResult {
    window: Alignment,
    overlap_len: f32,
    way_ids: Vec<i64>,
    reached_end: bool,
    remaining_plan: Vec<LatLon>,
    complete: bool,
}

fn run_extension(job: ExtendJob) -> Result<ExtensionResult, String> {
    let (stretch_points, way_ids, reached_end) = match job.source {
        ExtendSource::Nwr {
            path,
            from,
            destination,
            route_name,
        } => {
            let indexed = super::nwr::plan_route_stretch_indexed(
                &path,
                from,
                destination,
                &route_name,
                &route_name,
                f64::from(EXTEND_M),
            )?;
            (indexed.plan.points, indexed.way_ids, indexed.reached_end)
        }
        ExtendSource::Plan {
            points,
            reached_end,
        } => (points, Vec::new(), reached_end),
    };
    let window = build_alignment_window(
        &job.overlap_points,
        &stretch_points,
        &job.dem_root,
        job.fallback_elev_m,
    )?;
    Ok(ExtensionResult {
        window,
        overlap_len: job.overlap_len,
        way_ids,
        reached_end,
        remaining_plan: job.new_remaining_plan,
        complete: job.plan_complete || reached_end,
    })
}

/// Start building the next stretch when the train is getting close to the
/// end of the built alignment.
fn maybe_spawn_extension(data: &mut OwData, centre_s: f32) {
    if data.align_extend.is_some() || data.route_complete {
        return;
    }
    if let Some(at) = data.extension_retry_at {
        if Instant::now() < at {
            return;
        }
    }
    let Some(alignment) = data.alignment.as_ref() else {
        return;
    };
    let old_len = alignment.length_m;
    if old_len - centre_s > EXTEND_TRIGGER_M {
        return;
    }
    let Some((destination, nwr_indexed, remaining_plan, cont_complete)) =
        data.route_continuation.as_ref().map(|cont| {
            (
                cont.destination,
                cont.nwr_indexed,
                cont.remaining_plan.clone(),
                cont.complete,
            )
        })
    else {
        finish_route_extension(data);
        return;
    };
    if cont_complete {
        finish_route_extension(data);
        return;
    }
    let start_s = (old_len - EXTEND_OVERLAP_M).max(0.0);
    let overlap_points: Vec<LatLon> = alignment
        .samples
        .iter()
        .filter(|sm| sm.s_m >= start_s - 0.01)
        .map(|sm| sm.pos)
        .collect();
    let overlap_first = alignment
        .samples
        .iter()
        .find(|sm| sm.s_m >= start_s - 0.01)
        .map(|sm| sm.s_m)
        .unwrap_or(old_len);
    let overlap_len = (old_len - overlap_first).max(0.0);
    let Some(&from) = overlap_points.last() else {
        return;
    };
    let (_, old_elev) = alignment.local_at(old_len);
    let fallback_elev_m = old_elev + alignment.base_elev_m;
    let use_fallback = data.extension_failures >= EXTENSION_FALLBACK_AFTER;
    let mut new_remaining_plan = Vec::new();
    let mut plan_complete = false;
    let source = if use_fallback {
        let (points, reached) = fallback_stretch(from, destination, EXTEND_M);
        if points.is_empty() {
            finish_route_extension(data);
            return;
        }
        plan_complete = reached;
        if !reached {
            new_remaining_plan = points.last().copied().into_iter().collect();
        }
        warn!(
            "Open World route extension: using direct fallback stretch toward the destination after {} failure(s)",
            data.extension_failures
        );
        ExtendSource::Plan {
            points,
            reached_end: reached,
        }
    } else if nwr_indexed {
        match data.nwr_path.clone() {
            Some(path) => ExtendSource::Nwr {
                path,
                from,
                destination,
                route_name: data.route_name_track.clone(),
            },
            None => {
                let (points, reached) = fallback_stretch(from, destination, EXTEND_M);
                if points.is_empty() {
                    finish_route_extension(data);
                    return;
                }
                plan_complete = reached;
                if !reached {
                    new_remaining_plan = points.last().copied().into_iter().collect();
                }
                ExtendSource::Plan {
                    points,
                    reached_end: reached,
                }
            }
        }
    } else {
        let remaining = remaining_plan;
        if remaining.len() < 2 {
            finish_route_extension(data);
            return;
        }
        let mut stretch = vec![remaining[0]];
        let mut acc = 0.0f64;
        let mut idx = 1usize;
        while idx < remaining.len() {
            acc += haversine_m(remaining[idx - 1], remaining[idx]);
            stretch.push(remaining[idx]);
            idx += 1;
            if acc >= f64::from(EXTEND_M) {
                break;
            }
        }
        let reached = idx >= remaining.len() || plan_tail_length(&remaining[idx - 1..]) < 2.0;
        new_remaining_plan = if reached {
            Vec::new()
        } else {
            remaining[idx - 1..].to_vec()
        };
        plan_complete = reached;
        ExtendSource::Plan {
            points: stretch,
            reached_end: reached,
        }
    };
    let retrying = data.extension_failures > 0;
    let job = ExtendJob {
        overlap_points,
        overlap_len,
        source,
        dem_root: super::data_dir(),
        fallback_elev_m,
        new_remaining_plan,
        plan_complete,
    };
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("ow-route-extend".to_string())
        .spawn(move || {
            let result = run_extension(job);
            let _ = tx.send(result);
        });
    if spawned.is_ok() {
        info!(
            "Open World route extension: building next {:.0} m from {:.0} m ({})",
            EXTEND_M,
            old_len,
            if nwr_indexed {
                "NWR index"
            } else {
                "plan tail"
            }
        );
        let _ = retrying;
        data.align_extend = Some(Mutex::new(rx));
        data.alignment_extension_started = Some(std::time::Instant::now());
        data.extension_retry_at = None;
    } else {
        error!("Open World: could not start route extension worker; retrying");
        data.extension_failures = data.extension_failures.saturating_add(1);
        data.extension_retry_at = Some(Instant::now() + EXTENSION_RETRY_DELAY);
    }
}

/// Merge a finished extension window into the built alignment, rebuild the
/// route index and game track, and add chunk specs for the new stretch.
fn poll_alignment_extension(data: &mut OwData, track: &mut TrackPath) {
    let result = match data.align_extend.as_ref() {
        None => return,
        Some(rx) => {
            let Ok(rx) = rx.lock() else {
                return;
            };
            match rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err("route extension worker stopped".to_string())
                }
            }
        }
    };
    data.align_extend = None;
    let elapsed = data
        .alignment_extension_started
        .take()
        .map(|t| t.elapsed().as_secs_f32())
        .unwrap_or(0.0);
    let mut ext = match result {
        Ok(ext) => ext,
        Err(error) => {
            warn!(
                "Open World route extension failed: {error}; keeping the built line and retrying"
            );
            data.extension_failures = data.extension_failures.saturating_add(1);
            data.extension_retry_at = Some(Instant::now() + EXTENSION_RETRY_DELAY);
            return;
        }
    };
    data.extension_failures = 0;
    data.extension_retry_at = None;
    let Some(mut alignment) = data.alignment.take() else {
        return;
    };
    let old_len = alignment.length_m;
    let window_start_s = (old_len - ext.overlap_len).max(0.0);
    let l0 = alignment.local_at(window_start_s).0;
    let old_elev_abs = alignment.local_at(old_len).1 + alignment.base_elev_m;
    let old_grade = {
        let n = alignment.samples.len();
        if n >= 2 {
            let a = &alignment.samples[n - 2];
            let b = &alignment.samples[n - 1];
            (b.elev_m - a.elev_m) / (b.s_m - a.s_m).max(1e-4)
        } else {
            0.0
        }
    };
    anchor_extension_profile(&mut ext.window, ext.overlap_len, old_elev_abs, old_grade);
    let first_new = ext
        .window
        .samples
        .iter()
        .position(|sm| sm.s_m > ext.overlap_len + 0.5)
        .unwrap_or(ext.window.samples.len());
    let mut added = 0usize;
    if alignment.ground_profile_m.len() < alignment.samples.len() {
        alignment
            .ground_profile_m
            .resize(alignment.samples.len(), 0.0);
    }
    for (k, sm) in ext.window.samples.iter().enumerate().skip(first_new) {
        let mut c = *sm;
        c.s_m = window_start_s + sm.s_m;
        c.local += l0;
        alignment.samples.push(c);
        let ground = ext.window.ground_profile_m.get(k).copied().unwrap_or(0.0);
        alignment
            .ground_profile_m
            .push(ground + ext.window.base_elev_m - alignment.base_elev_m);
        added += 1;
    }
    if added == 0 {
        data.alignment = Some(alignment);
        warn!("Open World route extension added no new points; retrying");
        data.extension_failures = data.extension_failures.saturating_add(1);
        data.extension_retry_at = Some(Instant::now() + EXTENSION_RETRY_DELAY);
        return;
    }
    alignment.length_m = alignment.samples.last().map(|s| s.s_m).unwrap_or(old_len);
    for mut st in ext.window.structures {
        st.s0 += window_start_s;
        st.s1 += window_start_s;
        if st.s1 > old_len + 0.5 {
            alignment.structures.push(st);
        }
    }
    for (name, s) in ext.window.stations {
        let ns = s + window_start_s;
        if ns > old_len + 0.5 && !alignment.stations.iter().any(|(n, _)| n == &name) {
            alignment.stations.push((name, ns));
        }
    }
    for mut c in ext.window.road_crossings {
        if c.s > ext.overlap_len + 0.1 {
            c.s += window_start_s;
            c.pos += l0;
            alignment.road_crossings.push(c);
        }
    }
    alignment.electrified = alignment.electrified || ext.window.electrified;
    alignment.maxspeed_kmh = alignment.maxspeed_kmh.or(ext.window.maxspeed_kmh);
    for id in ext.way_ids {
        if !data.nwr_routed_way_ids.contains(&id) {
            data.nwr_routed_way_ids.push(id);
        }
    }
    let new_len = alignment.length_m;
    if let Some(cont) = data.route_continuation.as_mut() {
        cont.remaining_plan = ext.remaining_plan.clone();
        if ext.complete {
            cont.complete = true;
            cont.remaining_plan.clear();
        }
    }
    if ext.complete || ext.reached_end {
        data.route_complete = true;
    }
    let new_index = Arc::new(LocalSegmentIndex::from_alignment(&alignment));
    let new_alignment_arc = Arc::new(alignment.clone());
    let total_m = data
        .route_continuation
        .as_ref()
        .map(|c| c.total_length_m)
        .unwrap_or(new_len as f64);
    let description = format!(
        "Open World corridor, {:.2} km, streamed in stretches",
        total_m / 1000.0
    );
    match route_build::track_from_alignment(&alignment, &data.route_name_track, &description) {
        Ok(new_track) => {
            *track = new_track;
            // Chunk workers must build the extension with the same track
            // path the train rides, not the pre-extension one.
            if let Some(stream) = data.stream.as_mut() {
                if let Ok(mut shared) = stream.shared_track.write() {
                    *shared = (*track).clone();
                }
            }
        }
        Err(error) => error!("Open World: could not rebuild track after extension: {error}"),
    }
    data.alignment = Some(alignment);
    data.route_index = Some(new_index.clone());
    data.projection = Some(ProjectionContext {
        alignment: new_alignment_arc,
        route_index: new_index,
        dem_root: super::data_dir(),
    });
    data.feature_revision = data.feature_revision.wrapping_add(1);
    append_alignment_specs(data);
    info!(
        "Open World route extension: alignment now {:.0} m of {:.0} m (built in {:.2} s, reached end: {})",
        new_len, total_m, elapsed, ext.reached_end
    );
}

/// Apply finished background OSM corridor chunks while the loading screen is
/// still up. Without this, a route whose only rail source is OpenStreetMap
/// waits for corridor data that is never polled, so the first chunks cannot
/// install.
fn poll_corridor_fetch_loading(data: &mut OwData, chunks: &Query<(Entity, &OwChunk)>) {
    let mut got: Vec<CorridorFetchOutcome> = Vec::new();
    let mut failed: Vec<(i32, String)> = Vec::new();
    let mut finished = false;
    let mut received = 0usize;
    let mut disconnected = false;
    if let Some(fetcher) = data.corridor_fetch.as_ref() {
        if let Ok(rx) = fetcher.rx.lock() {
            loop {
                match rx.try_recv() {
                    Ok(Ok(outcome)) => {
                        received += 1;
                        got.push(outcome);
                    }
                    Ok(Err(error)) => {
                        received += 1;
                        failed.push(error);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
    }
    let mut stopped_early = false;
    if let Some(fetcher) = data.corridor_fetch.as_mut() {
        fetcher.remaining = fetcher.remaining.saturating_sub(received);
        finished = fetcher.remaining == 0 || !failed.is_empty() || disconnected;
        stopped_early = disconnected && fetcher.remaining > 0;
    }
    if stopped_early {
        let indices = data
            .corridor_fetch
            .as_ref()
            .map(|fetcher| fetcher.indices.clone())
            .unwrap_or_default();
        data.corridor_fetched.extend(indices);
        warn!("Open World OSM read worker stopped early; using the map data known now");
    }
    let mut refreshed: Vec<(i32, i32)> = Vec::new();
    for outcome in got {
        let s0 = outcome.outcome.spec.s0;
        let s1 = outcome.outcome.spec.s1;
        apply_corridor_outcome_full(data, outcome.outcome, outcome.precomputed);
        let lo = (s0 / CHUNK_LEN_M).floor() as i32;
        let hi = (((s1 - 1e-3) / CHUNK_LEN_M).floor() as i32).max(lo);
        refreshed.push((lo, hi));
    }
    for (lo, hi) in refreshed {
        for idx in lo..=hi {
            for (entity, chunk) in chunks {
                if chunk.0 == idx {
                    data.stale_chunks.entry(idx).or_default().push(entity);
                }
            }
            invalidate_chunk(data, idx);
        }
    }
    for (index, error) in failed {
        data.corridor_fetched.insert(index);
        warn!(
            "Open World corridor chunk {index} failed: {error}; continuing with NWR, OS and cache"
        );
    }
    if finished {
        data.corridor_fetch = None;
        data.corridor_data_complete = data.corridor_fetched.len() >= data.corridor_specs.len();
        refresh_corridor_ready_chunks(data);
    }
}

/// Install the first chunks behind the loading screen. This runs in the
/// Preparing state, before `finish_preparing` checks `initial_indices`, so the
/// loading screen drains the worker results and adds the chunks without
/// waiting for the Playing state.
pub fn stream_initial_openworld(
    mut commands: Commands,
    mut data: ResMut<OwData>,
    mut meshes: ResMut<Assets<Mesh>>,
    mats: Option<Res<OwMaterials>>,
    chunks: Query<(Entity, &OwChunk)>,
) {
    if data.initial_indices.is_empty() && data.initial_total == 0 {
        return;
    }
    let Some(mats) = mats else {
        return;
    };
    let Some(mut stream) = data.stream.take() else {
        return;
    };
    for entity in data.orphan_despawns.drain(..) {
        commands.entity(entity).try_despawn();
    }
    poll_corridor_fetch_loading(&mut data, &chunks);
    let initial_waits: Vec<i32> = data.initial_indices.iter().copied().collect();
    for idx in initial_waits {
        if !corridor_chunk_ready(&data, idx) {
            data.chunk_wait.entry(idx).or_insert_with(Instant::now);
        }
    }
    if data.startup_os_pending {
        // Hold the first chunks until their OS data is applied, so buildings,
        // roads, woodland and stations are in the first frame the player sees.
        let (_applied, finished) = poll_os_fetcher(&mut data);
        let timed_out = data
            .startup_os_started
            .is_some_and(|started| started.elapsed() >= SOURCE_WAIT_LIMIT);
        if finished || timed_out {
            if timed_out && !finished {
                warn!(
                    "Open World OS startup data is slow; building the first window with the map data known now"
                );
            }
            data.startup_os_pending = false;
            data.startup_os_started = None;
            let initial: Vec<i32> = data.initial_indices.iter().copied().collect();
            if let Some(alignment) = data.alignment.as_ref().map(|a| Arc::new(a.clone())) {
                let features = data.features.clone();
                queue_initial_chunks(&mut data, &mut stream, &alignment, &features, &initial);
                data.initial_feature_revision = data.feature_revision;
            }
        }
        data.stream = Some(stream);
        return;
    }
    // OSM corridor outcomes can land after the first chunks are queued (pure
    // OpenStreetMap routes have no startup projection). Rebuild those first
    // chunks with the newly applied features so sidings and turnouts are in
    // the first frame, not only in chunks streamed in later.
    if data.initial_queued
        && data.initial_feature_revision != data.feature_revision
        && data.chunks.is_empty()
    {
        let initial: Vec<i32> = data.initial_indices.iter().copied().collect();
        if !initial.is_empty() {
            if let Some(alignment) = data.alignment.as_ref().map(|a| Arc::new(a.clone())) {
                for idx in &initial {
                    let was_pending = stream.pending.remove(idx);
                    stream.ready.remove(idx);
                    // Mark stale only a result that is really still in
                    // flight. A chunk already sitting in `ready` has no old
                    // result left to discard, so the rebuilt one must land.
                    if was_pending {
                        stream.stale.insert(*idx);
                    }
                }
                data.initial_queued = false;
                let features = data.features.clone();
                queue_initial_chunks(&mut data, &mut stream, &alignment, &features, &initial);
                data.initial_feature_revision = data.feature_revision;
            }
        }
    }
    for done in drain_chunk_results(&mut data, &mut stream) {
        if data.initial_indices.contains(&done.idx)
            && !data.chunks.contains(&done.idx)
            && !stream.ready.contains_key(&done.idx)
            && !stream
                .installing
                .as_ref()
                .is_some_and(|i| i.idx == done.idx)
        {
            stream.ready.insert(done.idx, done);
        }
    }
    step_install(
        &mut commands,
        &mut data,
        &mut stream,
        &mut meshes,
        &mats,
        0.0,
        Some((
            LOADING_INSTALL_MAX_PIECES,
            std::time::Duration::from_millis(LOADING_INSTALL_BUDGET_MS),
        )),
    );
    data.stream = Some(stream);
}

/// Stream chunks as the train moves, and free the chunks behind it.
#[allow(clippy::too_many_arguments)]
pub fn stream_openworld(
    mut commands: Commands,
    kind: Res<SessionKind>,
    mut data: ResMut<OwData>,
    mut meshes: ResMut<Assets<Mesh>>,
    mats: Option<Res<OwMaterials>>,
    mut track: ResMut<TrackPath>,
    mut state: ResMut<crate::train::TrainState>,
    settings: Res<Settings>,
    chunks: Query<(Entity, &OwChunk)>,
    mut edges: Query<(&OwChunkEdge, &mut Visibility)>,
) {
    if *kind != SessionKind::OpenWorld || data.alignment.is_none() {
        return;
    }
    let Some(mats) = mats else {
        return;
    };
    for entity in data.orphan_despawns.drain(..) {
        commands.entity(entity).try_despawn();
    }
    let stream_started = std::time::Instant::now();
    let mut pieces_added = 0usize;
    // Apply any finished route extension and start the next one before the
    // chunk/fetch passes use the alignment.
    poll_alignment_extension(&mut data, &mut track);
    maybe_spawn_extension(&mut data, state.s_front);
    {
        let mut got = Vec::new();
        let mut failed = Vec::new();
        let mut finished = false;
        let mut received = 0usize;
        let mut disconnected = false;
        if let Some(fetcher) = data.nwr_fetcher.as_ref() {
            if let Ok(rx) = fetcher.rx.lock() {
                loop {
                    match rx.try_recv() {
                        Ok(Ok(outcome)) => {
                            received += 1;
                            got.push(outcome);
                        }
                        Ok(Err(error)) => {
                            received += 1;
                            failed.push(error);
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
            }
        }
        let mut stopped_early = false;
        if let Some(fetcher) = data.nwr_fetcher.as_mut() {
            fetcher.remaining = fetcher.remaining.saturating_sub(received);
            finished = fetcher.remaining == 0 || disconnected;
            stopped_early = disconnected && fetcher.remaining > 0;
        }
        if stopped_early {
            let indices = data
                .nwr_fetcher
                .as_ref()
                .map(|fetcher| fetcher.indices.clone())
                .unwrap_or_default();
            data.nwr_fetched.extend(indices);
            warn!("Open World NWR read worker stopped early; using OS and cached rail");
        }
        for outcome in got {
            let refresh = outcome
                .specs
                .iter()
                .map(|spec| {
                    (
                        (spec.s0 / CHUNK_LEN_M).floor() as i32,
                        (((spec.s1 - 1e-3) / CHUNK_LEN_M).floor() as i32)
                            .max((spec.s0 / CHUNK_LEN_M).floor() as i32),
                    )
                })
                .collect::<Vec<_>>();
            apply_nwr_outcome(&mut data, outcome);
            for (lo, hi) in refresh {
                for idx in lo..=hi {
                    for (entity, chunk) in &chunks {
                        if chunk.0 == idx {
                            data.stale_chunks.entry(idx).or_default().push(entity);
                        }
                    }
                    invalidate_chunk(&mut data, idx);
                }
            }
        }
        let had_failed = !failed.is_empty();
        for (indices, error) in failed {
            data.nwr_fetched.extend(indices.iter().copied());
            warn!("Open World NWR window failed: {error}; using OS and cached rail");
        }
        if had_failed {
            refresh_corridor_ready_chunks(&mut data);
        }
        if finished {
            data.nwr_fetcher = None;
        }
    }
    // Pick up any corridor chunks fetched in the background and add their
    // features before new geometry chunks are queued.
    {
        let mut got: Vec<CorridorFetchOutcome> = Vec::new();
        let mut failed: Vec<(i32, String)> = Vec::new();
        let mut finished = false;
        let mut received = 0usize;
        let mut disconnected = false;
        if let Some(fetcher) = data.corridor_fetch.as_ref() {
            if let Ok(rx) = fetcher.rx.lock() {
                loop {
                    match rx.try_recv() {
                        Ok(Ok(outcome)) => {
                            received += 1;
                            got.push(outcome);
                        }
                        Ok(Err(error)) => {
                            received += 1;
                            failed.push(error);
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
            }
        }
        let mut stopped_early = false;
        if let Some(fetcher) = data.corridor_fetch.as_mut() {
            fetcher.remaining = fetcher.remaining.saturating_sub(received);
            finished = fetcher.remaining == 0 || !failed.is_empty() || disconnected;
            stopped_early = disconnected && fetcher.remaining > 0;
        }
        if stopped_early {
            let indices = data
                .corridor_fetch
                .as_ref()
                .map(|fetcher| fetcher.indices.clone())
                .unwrap_or_default();
            data.corridor_fetched.extend(indices);
            warn!("Open World OSM read worker stopped early; using the map data known now");
        }
        let mut refreshed: Vec<(i32, i32)> = Vec::new();
        for outcome in got {
            let s0 = outcome.outcome.spec.s0;
            let s1 = outcome.outcome.spec.s1;
            apply_corridor_outcome_full(&mut data, outcome.outcome, outcome.precomputed);
            let lo = (s0 / CHUNK_LEN_M).floor() as i32;
            let hi = (((s1 - 1e-3) / CHUNK_LEN_M).floor() as i32).max(lo);
            refreshed.push((lo, hi));
        }
        // New map data adds features to chunks already built or in flight:
        // drop those chunks so they are built again with the full features.
        // Waiting for corridor data holds chunk installation, not the train or
        // the render thread.
        for (lo, hi) in refreshed {
            for idx in lo..=hi {
                for (entity, chunk) in &chunks {
                    if chunk.0 == idx {
                        data.stale_chunks.entry(idx).or_default().push(entity);
                    }
                }
                invalidate_chunk(&mut data, idx);
            }
        }
        for (index, error) in failed {
            data.corridor_fetched.insert(index);
            warn!(
                "Open World corridor chunk {index} failed: {error}; continuing with NWR, OS and cache"
            );
        }
        if finished {
            data.corridor_fetch = None;
            data.corridor_data_complete = data.corridor_fetched.len() >= data.corridor_specs.len();
            refresh_corridor_ready_chunks(&mut data);
        }
    }
    {
        let mut got = Vec::new();
        let mut failed = Vec::new();
        let mut finished = false;
        let mut disconnected = false;
        if let Some(fetcher) = data.os_fetcher.as_ref() {
            if let Ok(rx) = fetcher.rx.lock() {
                loop {
                    match rx.try_recv() {
                        Ok(Ok(outcome)) => got.push(outcome),
                        Ok(Err(error)) => failed.push(error),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
            }
        }
        let mut stopped_early = false;
        if let Some(fetcher) = data.os_fetcher.as_mut() {
            fetcher.remaining = fetcher
                .remaining
                .saturating_sub(got.len().saturating_add(failed.len()));
            finished = fetcher.remaining == 0 || disconnected;
            stopped_early = disconnected && fetcher.remaining > 0;
        }
        if stopped_early {
            let indices = data
                .os_fetcher
                .as_ref()
                .map(|fetcher| fetcher.indices.clone())
                .unwrap_or_default();
            data.os_fetched.extend(indices);
            warn!("Open World OS read worker stopped early; using the map data known now");
        }
        let mut refreshed = Vec::new();
        for outcome in got {
            let index = outcome.spec.index;
            let start = outcome.spec.s0;
            let end = outcome.spec.s1;
            let has_features = !outcome.data.rail.is_empty()
                || !outcome.data.stations.is_empty()
                || !outcome.data.roads.is_empty()
                || !outcome.data.contours.is_empty()
                || !outcome.data.buildings.is_empty()
                || !outcome.data.woodland.is_empty()
                || !outcome.data.surface_water.is_empty();
            if has_features {
                apply_os_outcome(&mut data, outcome);
                refreshed.push((start, end));
            } else {
                data.os_fetched.insert(index);
                info!("Open World source fill: OS chunk {index} contains no mapped features");
            }
        }
        for (index, error) in failed {
            data.os_fetched.insert(index);
            warn!("Open World OS chunk {index} read failed: {error}; using NWR and cached data");
        }
        for (start, end) in refreshed {
            let lo = (start / CHUNK_LEN_M).floor() as i32;
            let hi = (((end - 1e-3) / CHUNK_LEN_M).floor() as i32).max(lo);
            for idx in lo..=hi {
                for (entity, chunk) in &chunks {
                    if chunk.0 == idx {
                        data.stale_chunks.entry(idx).or_default().push(entity);
                    }
                }
                invalidate_chunk(&mut data, idx);
            }
        }
        if finished {
            data.os_fetcher = None;
        }
    }
    let centre = state.s_front;
    let Some(mut stream) = data.stream.take() else {
        // No worker pool (thread spawn failed). Never build synchronously on
        // the render thread: that would freeze the window.
        data.stream_ms = stream_started.elapsed().as_secs_f32() * 1000.0;
        data.stream_pieces = 0;
        return;
    };
    let Some(alignment_len) = data.alignment.as_ref().map(|a| a.length_m) else {
        data.stream = Some(stream);
        return;
    };
    if stream
        .snapshot
        .as_ref()
        .is_none_or(|(revision, _, _)| *revision != data.feature_revision)
    {
        stream.snapshot = data.alignment.as_ref().map(|alignment| {
            (
                data.feature_revision,
                Arc::new(alignment.clone()),
                data.features.clone(),
            )
        });
    }
    let snapshot = stream
        .snapshot
        .as_ref()
        .map(|(_, alignment, features)| (alignment.clone(), features.clone()));
    let max_idx = (alignment_len / CHUNK_LEN_M).ceil() as i32;
    // Prefetch along the direction of travel; when stopped keep the last one.
    // Direction comes from the sign of the train's speed. Small noise while
    // stopped or rolling must not flip it and throw away prefetched chunks.
    let dir = if state.speed_mps > 1.0 {
        1.0
    } else if state.speed_mps < -1.0 {
        -1.0
    } else if stream.last_dir != 0.0 {
        stream.last_dir
    } else {
        1.0
    };
    let speed = state.speed_mps.abs();
    stream.last_dir = dir;
    let (ahead_m, behind_m) = range_limits(speed);
    let (lo, hi) = chunk_range_dir(centre, ahead_m, behind_m, dir);
    let wait_now = Instant::now();
    for idx in lo..=hi.min(max_idx) {
        if !corridor_chunk_ready(&data, idx) {
            data.chunk_wait.entry(idx).or_insert(wait_now);
        }
    }
    data.chunk_wait.retain(|idx, _| in_keep(*idx, lo, hi));
    prune_chunks(&mut commands, &mut data, &chunks, lo, hi);
    retain_features_for_window(&mut data, lo, hi);
    // Ground outside the loaded chunk window is not needed until a chunk
    // there is built again; release those decoded DEM sub-tiles.
    let mut dem_box: Option<(f64, f64, f64, f64)> = None;
    for spec in &data.corridor_specs {
        if spec.index >= lo - 1 && spec.index <= hi + 1 {
            let b = &spec.bbox;
            dem_box = Some(match dem_box {
                Some((s, w, n, e)) => {
                    (s.min(b.south), w.min(b.west), n.max(b.north), e.max(b.east))
                }
                None => (b.south, b.west, b.north, b.east),
            });
        }
    }
    if let (Some((s, w, n, e)), Some(dem)) = (dem_box, data.dem.as_mut()) {
        dem.retain_bbox(s - 0.01, w - 0.01, n + 0.01, e + 0.01);
    }

    if data.nwr_fetcher.is_none() && !data.nwr_specs.is_empty() {
        if let Some(path) = data.nwr_path.clone() {
            let mut requested: Vec<CorridorChunkSpec> = data
                .nwr_specs
                .iter()
                .filter(|spec| {
                    in_fetch_window(spec, centre, behind_m, ahead_m, dir)
                        && can_request_nwr_chunk(&data, spec)
                })
                .cloned()
                .collect();
            requested.sort_by(|a, b| {
                let da = ((a.s0 + a.s1) * 0.5 - centre).abs();
                let db = ((b.s0 + b.s1) * 0.5 - centre).abs();
                da.total_cmp(&db)
            });
            requested.truncate((ahead_m / CORRIDOR_CHUNK_LEN_M).ceil() as usize + 1);
            if !requested.is_empty() {
                let requested_ids: Vec<i32> = requested.iter().map(|spec| spec.index).collect();
                info!(
                    "Open World NWR: reading {} nearby chunk(s) around {:.0} m",
                    requested.len(),
                    centre
                );
                data.nwr_fetcher = NwrFetcher::spawn(
                    path,
                    requested,
                    data.nwr_routed_way_ids.clone(),
                    data.projection.clone(),
                );
                if data.nwr_fetcher.is_none() {
                    error!("Open World: could not start the nearby NWR read worker");
                    data.nwr_fetched.extend(requested_ids);
                    refresh_corridor_ready_chunks(&mut data);
                }
            }
        }
    }

    if OPENWORLD_USE_OS && data.os_fetcher.is_none() && !data.os_specs.is_empty() {
        let mut requested: Vec<CorridorChunkSpec> = data
            .os_specs
            .iter()
            .filter(|spec| {
                in_fetch_window(spec, centre, behind_m, ahead_m, dir)
                    && can_request_os_chunk(&data, spec)
            })
            .cloned()
            .collect();
        requested.sort_by(|a, b| {
            let da = ((a.s0 + a.s1) * 0.5 - centre).abs();
            let db = ((b.s0 + b.s1) * 0.5 - centre).abs();
            da.total_cmp(&db)
        });
        requested.truncate((ahead_m / CORRIDOR_CHUNK_LEN_M).ceil() as usize + 1);
        if !requested.is_empty() {
            info!(
                "Open World OS: reading {} nearby indexed chunk(s) around {:.0} m",
                requested.len(),
                centre
            );
            let requested_ids: Vec<i32> = requested.iter().map(|spec| spec.index).collect();
            data.os_fetcher = OsFetcher::spawn(requested, data.projection.clone());
            if data.os_fetcher.is_none() {
                error!("Open World: could not start the nearby OS read worker");
                data.os_fetched.extend(requested_ids);
            }
        }
    }

    if data.corridor_fetch.is_none() && !data.corridor_specs.is_empty() {
        let mut requested: Vec<CorridorChunkSpec> = data
            .corridor_specs
            .iter()
            .filter(|spec| {
                in_fetch_window(spec, centre, behind_m, ahead_m, dir)
                    && can_request_osm_chunk(&data, spec)
            })
            .cloned()
            .collect();
        requested.sort_by(|a, b| {
            let da = ((a.s0 + a.s1) * 0.5 - centre).abs();
            let db = ((b.s0 + b.s1) * 0.5 - centre).abs();
            da.total_cmp(&db)
        });
        requested.truncate((ahead_m / CORRIDOR_CHUNK_LEN_M).ceil() as usize + 1);
        if !requested.is_empty() {
            let requested_ids: Vec<i32> = requested.iter().map(|spec| spec.index).collect();
            info!(
                "Open World OSM: requesting {} nearby gap chunk(s) around {:.0} m",
                requested.len(),
                centre
            );
            data.corridor_fetch = CorridorFetcher::spawn(requested, data.projection.clone());
            if data.corridor_fetch.is_none() {
                warn!("Open World: could not start the nearby OSM fetch worker");
                data.corridor_fetched.extend(requested_ids);
            }
        }
    }

    // Collect finished chunks and drop anything the train has left behind.
    for done in drain_chunk_results(&mut data, &mut stream) {
        if !in_keep(done.idx, lo, hi)
            || data.chunks.contains(&done.idx)
            || stream.ready.contains_key(&done.idx)
            || stream
                .installing
                .as_ref()
                .is_some_and(|i| i.idx == done.idx)
        {
            continue;
        }
        stream.ready.insert(done.idx, done);
    }
    stream.ready.retain(|i, _| in_keep(*i, lo, hi));

    // Add a bounded slice of one finished chunk per frame.
    pieces_added += step_install(
        &mut commands,
        &mut data,
        &mut stream,
        &mut meshes,
        &mats,
        centre,
        Some((
            INSTALL_MAX_PIECES,
            std::time::Duration::from_millis(INSTALL_BUDGET_MS),
        )),
    );

    // A chunk whose ground had missing DEM heights was installed with its
    // ground hidden. Try it again after a short pause so the real heights
    // install when the DEM source is reachable again.
    if !data.dem_partial_chunks.is_empty() {
        let due = data.dem_retry_at.is_none_or(|t| Instant::now() >= t);
        if due {
            data.dem_retry_at = Some(Instant::now() + std::time::Duration::from_secs(4));
            let retry: Vec<i32> = data
                .dem_partial_chunks
                .iter()
                .copied()
                .filter(|idx| in_keep(*idx, lo, hi) && data.chunks.contains(idx))
                .collect();
            for idx in retry {
                data.dem_partial_chunks.remove(&idx);
                for (entity, chunk) in &chunks {
                    if chunk.0 == idx {
                        data.stale_chunks.entry(idx).or_default().push(entity);
                    }
                }
                invalidate_chunk(&mut data, idx);
            }
        }
    }

    // Safety fallback: a chunk already at the train must not be missing for
    // the frame. Normal play prefetches long before this can trigger.
    let urgent_lo = ((centre - URGENT_BEHIND_M).max(0.0) / CHUNK_LEN_M).floor() as i32;
    let urgent_hi = ((centre + URGENT_AHEAD_M) / CHUNK_LEN_M).ceil() as i32;
    for idx in urgent_lo..=urgent_hi.min(max_idx) {
        if idx < 0 || data.chunks.contains(&idx) || !chunk_buildable(&data, idx) {
            continue;
        }
        if stream.installing.as_ref().is_some_and(|i| i.idx == idx) {
            pieces_added += step_install(
                &mut commands,
                &mut data,
                &mut stream,
                &mut meshes,
                &mats,
                centre,
                None,
            );
        } else if stream.ready.contains_key(&idx) {
            if stream.installing.is_some() {
                pieces_added += step_install(
                    &mut commands,
                    &mut data,
                    &mut stream,
                    &mut meshes,
                    &mats,
                    centre,
                    None,
                );
            }
            if let Some(built) = stream.ready.remove(&idx) {
                stream.installing = Some(built.into_install());
            }
            pieces_added += step_install(
                &mut commands,
                &mut data,
                &mut stream,
                &mut meshes,
                &mats,
                centre,
                None,
            );
        }
        if data.chunks.contains(&idx) || stream.pending.contains(&idx) {
            continue;
        }
        // Queue the urgent chunk on the worker pool. Never build it on the
        // render thread, so driving never freezes waiting for a chunk.
        if let Some((alignment, features)) = snapshot.as_ref() {
            if queue_chunk(&mut stream, idx, alignment, features) {
                info!(
                    "Open World urgent chunk {:.0}-{:.0}: queued on worker pool",
                    idx as f32 * CHUNK_LEN_M,
                    ((idx + 1) as f32 * CHUNK_LEN_M).min(alignment_len)
                );
            }
        }
    }

    // Queue missing chunks that are inside the kept range, nearest in the
    // travel direction first. At most `MAX_OUTSTANDING_CHUNKS` exist at once.
    let outstanding =
        stream.pending.len() + stream.ready.len() + usize::from(stream.installing.is_some());
    if outstanding < MAX_OUTSTANDING_CHUNKS
        && !stream.workers.is_empty()
        && stream.queue.as_ref().is_some_and(|q| !q.is_closed())
    {
        let mut missing: Vec<i32> = Vec::new();
        for idx in lo..=hi.min(max_idx) {
            if idx < 0
                || data.chunks.contains(&idx)
                || !chunk_buildable(&data, idx)
                || stream.pending.contains(&idx)
                || stream.ready.contains_key(&idx)
                || stream.installing.as_ref().is_some_and(|i| i.idx == idx)
            {
                continue;
            }
            missing.push(idx);
        }
        missing.sort_by(|a, b| {
            let key = |idx: &i32| {
                let delta = (*idx as f32 * CHUNK_LEN_M - centre) * dir;
                if delta >= -CHUNK_LEN_M {
                    (0, delta.abs())
                } else {
                    (1, delta.abs())
                }
            };
            key(a)
                .partial_cmp(&key(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for idx in missing {
            if stream.pending.len() >= MAX_PENDING_JOBS {
                break;
            }
            let outstanding = stream.pending.len()
                + stream.ready.len()
                + usize::from(stream.installing.is_some());
            if outstanding >= MAX_OUTSTANDING_CHUNKS {
                break;
            }
            let Some((alignment_arc, features_arc)) = snapshot.as_ref() else {
                break;
            };
            if queue_chunk(&mut stream, idx, alignment_arc, features_arc) {
                // queued
            } else {
                warn!("Open World: chunk worker stopped; no new chunks queued");
                break;
            }
        }
    }

    if stream.workers.is_empty() || stream.queue.as_ref().is_none_or(|q| q.is_closed()) {
        // Worker pool is gone: keep drawing what is already built rather
        // than freezing the render thread with synchronous chunk builds.
        update_chunk_edge_visibility(&data, &mut edges);
        data.stream = Some(stream);
        data.stream_ms = stream_started.elapsed().as_secs_f32() * 1000.0;
        data.stream_pieces = pieces_added as u32;
        return;
    }
    update_chunk_edge_visibility(&data, &mut edges);
    data.stream = Some(stream);
    data.stream_ms = stream_started.elapsed().as_secs_f32() * 1000.0;
    data.stream_pieces = pieces_added as u32;
}

/// Clear the world state when a session ends.
pub fn cleanup_openworld(mut data: ResMut<OwData>) {
    // Stop and join the chunk worker before the session data goes away.
    data.stream = None;
    data.corridor_fetch = None;
    data.nwr_fetcher = None;
    data.nwr_specs.clear();
    data.nwr_fetched.clear();
    data.nwr_path = None;
    data.nwr_routed_way_ids.clear();
    data.os_fetcher = None;
    data.os_specs.clear();
    data.os_fetched.clear();
    data.corridor_specs.clear();
    data.corridor_fetched.clear();
    data.corridor_ready_until_s = 0.0;
    data.corridor_data_complete = true;
    data.corridor_ready_chunks.clear();
    data.prepared = None;
    data.alignment = None;
    data.projection = None;
    data.route_continuation = None;
    data.align_extend = None;
    data.route_complete = false;
    data.route_index = None;
    data.features = Arc::new(OwFeatures::default());
    data.corridors = None;
    data.chunks.clear();
    data.chunk_error = None;
    data.chunk_wait.clear();
    data.startup_os_started = None;
    data.extension_failures = 0;
    data.extension_retry_at = None;
    data.receivers.clear();
    data.rt_tris.clear();
    data.cam_boxes.clear();
    data.orphan_despawns.clear();
}

/// Hand the camera blocker boxes of the built chunks to the camera.
pub fn sync_eye_blockers(data: Res<OwData>, mut blockers: ResMut<crate::camera::EyeBlockers>) {
    let count: usize = data.cam_boxes.values().map(|v| v.len()).sum();
    if blockers.signature() == (data.cam_boxes.len(), count) {
        return;
    }
    let all: Vec<(Vec3, Vec3)> = data.cam_boxes.values().flatten().copied().collect();
    blockers.set(all, (data.cam_boxes.len(), count));
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn features_behind_the_train_are_dropped() {
        let mut features = OwFeatures::default();
        features.trees.extend([
            OwTree {
                pos: Vec2::ZERO,
                kind: TreeKind::Broadleaf,
                height: 8.0,
                s: 100.0,
            },
            OwTree {
                pos: Vec2::X,
                kind: TreeKind::Broadleaf,
                height: 8.0,
                s: 1_500.0,
            },
        ]);
        features.masts.extend([Vec2::ZERO, Vec2::X]);
        features.mast_s.extend([100.0, 1_500.0]);

        assert!(features.retain_s_window(1_000.0, 2_000.0));
        assert_eq!(features.trees.len(), 1);
        assert_eq!(features.trees[0].s, 1_500.0);
        assert_eq!(features.masts.len(), 1);
        assert_eq!(features.mast_s, [1_500.0]);
    }

    #[test]
    fn unloaded_chunk_buildings_are_rebuilt_when_the_train_returns() {
        use super::super::corridor::{Building, CorridorData};
        use super::super::graph::RoutePlan;
        use super::super::map_data::Bbox;
        use super::super::route_build::{
            build_alignment_with_os, from_local, track_from_alignment,
        };
        use super::Surface as SF;

        let start = LatLon::new(56.001, -4.0);
        let end = LatLon::new(start.lat + 1550.0 / 111_320.0, start.lon);
        let plan = RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let empty = CorridorData::default();
        let alignment =
            build_alignment_with_os(&plan, &empty, None, |_| Ok(30.0)).expect("alignment");
        let track = track_from_alignment(&alignment, "Reload", "test").expect("track");
        let dem_root = std::env::temp_dir().join(format!(
            "lts-scenery-reload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        write_fake_dem_cache_at(&dem_root, 56, -4);
        let smp = track.sample(700.0);
        let centre = Vec2::new(smp.position.x, smp.position.z);
        let right3 = smp.right();
        let right = Vec2::new(right3.x, right3.z);
        let to_latlon = |p: Vec2| from_local(alignment.origin, p);
        let building = Building {
            id: 1,
            outline: [
                Vec2::new(-6.0, -6.0),
                Vec2::new(6.0, -6.0),
                Vec2::new(6.0, 6.0),
                Vec2::new(-6.0, 6.0),
            ]
            .into_iter()
            .map(|p| to_latlon(centre + right * 35.0 + p))
            .collect(),
            inners: Vec::new(),
            kind: "house".into(),
            name: String::new(),
            height_m: Some(8.0),
            levels: Some(2),
            roof_levels: None,
            roof_shape: "gabled".into(),
            roof_height_m: Some(2.5),
            min_height_m: None,
            wall_colour: None,
            roof_colour: None,
            shop: false,
        };
        let bbox = Bbox::new(56.0, -4.1, 56.1, -3.9);
        let corridor_data = CorridorData {
            bbox,
            buildings: vec![building],
            ..Default::default()
        };
        let spec = CorridorChunkSpec {
            index: 1,
            s0: 500.0,
            s1: 1000.0,
            bbox,
        };
        let mut data = OwData::default();
        data.alignment = Some(alignment.clone());
        data.route_index = Some(Arc::new(LocalSegmentIndex::from_alignment(&alignment)));
        let mut dem = DemCache::with_root(dem_root.clone());
        data.features = Arc::new(project_features(&alignment, &empty, &mut dem));
        data.dem = Some(dem);
        data.corridor_specs = vec![spec.clone()];
        refresh_corridor_ready_chunks(&mut data);
        let inputs = Arc::new(ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track)),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        });
        let alignment = Arc::new(alignment);
        let build_has_building = |features: Arc<OwFeatures>| -> bool {
            let mut worker_dem = DemCache::with_root(dem_root.clone());
            let built = build_chunk_off_thread(
                &inputs,
                &mut worker_dem,
                &ChunkJob {
                    idx: 1,
                    alignment: alignment.clone(),
                    features,
                },
            );
            built
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PieceKind::Surface(SF::TileRoof | SF::SlateRoof)))
        };

        // Drive past chunk 1: its building is fetched and built.
        apply_corridor_outcome(
            &mut data,
            ChunkFetchOutcome {
                spec: spec.clone(),
                data: corridor_data.clone(),
                cached: true,
            },
        );
        assert_eq!(data.features.buildings.len(), 1);
        assert!(
            build_has_building(data.features.clone()),
            "chunk 1 must have its building on the first pass"
        );

        // The train leaves chunk 1 behind: its scenery unloads.
        retain_features_for_window(&mut data, 2, 3);
        assert!(data.features.buildings.is_empty(), "scenery unloads");
        assert!(
            can_request_osm_chunk(&data, &spec),
            "an unloaded chunk must be allowed to fetch its map data again"
        );
        assert!(!corridor_chunk_ready(&data, 1));

        // The train reverses back: the source data returns and the chunk is
        // built again with its buildings.
        apply_corridor_outcome(
            &mut data,
            ChunkFetchOutcome {
                spec,
                data: corridor_data,
                cached: true,
            },
        );
        retain_features_for_window(&mut data, 0, 1);
        assert_eq!(data.features.buildings.len(), 1, "building returns");
        assert!(corridor_chunk_ready(&data, 1));
        assert!(
            build_has_building(data.features.clone()),
            "returning chunk must rebuild its building"
        );
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn streamed_rail_merge_keeps_the_highest_priority_source() {
        let rail = |source| OwRail {
            points: vec![Vec2::ZERO, Vec2::new(100.0, 0.0)],
            s: 50.0,
            radius: 50.0,
            connector: false,
            source,
            look: 0,
        };
        let mut features = OwFeatures::default();
        features.rails.push(rail("OSM"));
        features.merge_from(OwFeatures {
            rails: vec![rail("NWR"), rail("OS")],
            ..Default::default()
        });

        assert_eq!(features.rails.len(), 1);
        assert_eq!(features.rails[0].source, "NWR");
    }

    #[test]
    fn startup_os_query_covers_only_the_initial_route_area() {
        let points: Vec<LatLon> = (0..60)
            .map(|i| LatLon::new(56.0 + f64::from(i) * 0.001, -4.0))
            .collect();
        let startup = startup_os_bbox(&points).expect("startup area");
        let full = Bbox::new(
            points.first().unwrap().lat - 0.012,
            points.first().unwrap().lon - 0.012,
            points.last().unwrap().lat + 0.012,
            points.last().unwrap().lon + 0.012,
        );
        assert!(
            startup.north - startup.south < full.north - full.south,
            "startup reads must not span the full route: {startup:?} vs {full:?}"
        );
        assert!(
            startup.north < full.north,
            "startup query should stop near the train"
        );
    }

    #[test]
    fn british_rail_source_priority_is_nwr_then_os_then_osm() {
        assert!(rail_way_priority(-2_000_001) < rail_way_priority(-1));
        assert!(rail_way_priority(-1) < rail_way_priority(1));
    }

    #[test]
    fn local_route_index_matches_linear_projection_near_and_far() {
        let origin = LatLon::new(56.0, -4.0);
        let samples: Vec<route_build::AlignSample> = (0..=200)
            .map(|i| {
                let x = i as f32 * 10.0;
                let y = (x / 300.0).sin() * 80.0;
                route_build::AlignSample {
                    s_m: x,
                    pos: origin,
                    local: Vec2::new(x, y),
                    elev_m: 0.0,
                    heading: 0.0,
                    curvature: 0.0,
                    grade_percent: 0.0,
                }
            })
            .collect();
        let alignment = Alignment {
            origin,
            base_elev_m: 0.0,
            ground_profile_m: Vec::new(),
            samples,
            length_m: 2000.0,
            stations: Vec::new(),
            electrified: false,
            maxspeed_kmh: None,
            structures: Vec::new(),
            road_crossings: Vec::new(),
            profile_warnings: Vec::new(),
        };
        let index = LocalSegmentIndex::from_alignment(&alignment);
        let route: Vec<Vec2> = alignment
            .samples
            .iter()
            .map(|sample| sample.local)
            .collect();
        for point in [
            Vec2::new(525.0, 70.0),
            Vec2::new(1150.0, -95.0),
            Vec2::new(2050.0, 360.0),
        ] {
            let (s, lateral) = route_project(&alignment, point);
            let indexed = index
                .nearest(point)
                .expect("indexed nearest route projection");
            let exact_distance = dist_to_polyline(point, &route);
            assert!((indexed.0 - s).abs() < 1e-3);
            assert!((indexed.1 - lateral).abs() < 1e-3);
            assert!((indexed.2 - exact_distance).abs() < 1e-3);
            let tolerance = indexed.2 + 0.01;
            assert!(index.project(point, tolerance).is_some());
            if indexed.2 > 0.1 {
                assert!(index.project(point, indexed.2 - 0.1).is_none());
            }
        }
    }

    #[test]
    fn ground_profile_progress_reports_completed_route_samples() {
        use super::super::graph::RoutePlan;
        use super::super::route_build::build_alignment_with_os_progress;

        let start = LatLon::new(56.0, -4.0);
        let end = LatLon::new(56.03, -4.0);
        let plan = RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let mut progress = Vec::new();
        let alignment = build_alignment_with_os_progress(
            &plan,
            &CorridorData::default(),
            None,
            |_| Ok(0.0),
            |done, total| progress.push((done, total)),
        )
        .expect("build profile");

        assert!(progress.len() > 2, "long profiles report incremental work");
        assert_eq!(progress.first().map(|sample| sample.0), Some(0));
        let ground_sample_count = progress.first().map(|sample| sample.1).unwrap_or(0);
        assert!(
            ground_sample_count < alignment.samples.len(),
            "ground sampling is coarser than the track geometry"
        );
        assert!(
            progress
                .iter()
                .all(|sample| sample.1 == ground_sample_count)
        );
        assert_eq!(
            progress.last(),
            Some(&(ground_sample_count, ground_sample_count))
        );
        assert!(
            progress
                .windows(2)
                .all(|pair| { pair[0].0 < pair[1].0 && pair[0].1 == pair[1].1 })
        );
    }

    #[test]
    fn lookahead_points_in_the_travel_direction() {
        // Forward: long range ahead (larger s), short tail behind.
        let (lo, hi) = chunk_range_dir(1000.0, 2600.0, 300.0, 1.0);
        assert_eq!((lo, hi), (1, 7));
        // Reverse: long range toward smaller s, short tail toward larger s.
        let (lo, hi) = chunk_range_dir(1000.0, 2600.0, 300.0, -1.0);
        assert_eq!((lo, hi), (0, 2));
        // Chunks outside the kept range are freed; there is no extra slack
        // chunk beyond either end.
        assert!(in_keep(1, 1, 8));
        assert!(in_keep(8, 1, 8));
        assert!(!in_keep(0, 1, 8));
        assert!(!in_keep(9, 1, 8));
        assert!(!in_keep(-1, 0, 3));
        assert!(!in_keep(4, 0, 3));
    }

    #[test]
    fn concurrent_nwr_os_fetch_order_keeps_osm_after_both() {
        let mut data = OwData::default();
        let spec = CorridorChunkSpec {
            index: 2,
            s0: 1000.0,
            s1: 1500.0,
            bbox: super::super::map_data::Bbox::new(0.0, 0.0, 1.0, 1.0),
        };
        data.nwr_specs = vec![spec.clone()];
        data.os_specs = vec![spec.clone()];
        data.corridor_specs = vec![spec.clone()];
        // NWR and OS are requested in the same window, at the same time.
        assert!(in_fetch_window(&spec, 900.0, 20.0, 1100.0, 1.0));
        // In reverse the window points to the other side of the train.
        assert!(!in_fetch_window(&spec, 900.0, 20.0, 1100.0, -1.0));
        assert!(!in_fetch_window(&spec, 2200.0, 20.0, 1100.0, 1.0));
        assert!(in_fetch_window(&spec, 2200.0, 20.0, 1100.0, -1.0));
        assert!(can_request_nwr_chunk(&data, &spec));
        assert!(
            can_request_os_chunk(&data, &spec),
            "OS must not wait for NWR to be fetched"
        );
        // OSM still waits for both.
        assert!(!can_request_osm_chunk(&data, &spec));
        data.nwr_fetched.insert(2);
        assert!(!can_request_osm_chunk(&data, &spec));
        assert!(!corridor_chunk_ready(&data, 2));
        data.os_fetched.insert(2);
        assert!(can_request_osm_chunk(&data, &spec));
        assert!(!corridor_chunk_ready(&data, 2));
        data.corridor_ready_chunks.insert(2);
        assert!(corridor_chunk_ready(&data, 2));
        // If OS arrives first, OSM stays locked and the chunk is not ready.
        data.nwr_fetched.remove(&2);
        data.os_fetched.insert(2);
        assert!(!can_request_osm_chunk(&data, &spec));
        assert!(!corridor_chunk_ready(&data, 2));
        // OSM outcomes never make a chunk ready ahead of NWR/OS data.
        data.corridor_fetched.insert(2);
        data.corridor_ready_chunks.insert(2);
        assert!(!corridor_chunk_ready(&data, 2));
    }

    #[test]
    fn start_plan_keeps_only_the_start_stretch_and_plan_tail() {
        let start = LatLon::new(56.0, -3.0);
        let dx = 1000.0 / (111_320.0 * start.lat.to_radians().cos());
        let points: Vec<LatLon> = (0..20)
            .map(|i| LatLon::new(start.lat, start.lon + dx * i as f64))
            .collect();
        let full_len = plan_tail_length(&points);
        let plan = RoutePlan {
            start: points[0],
            end: *points.last().unwrap(),
            length_m: full_len,
            points: points.clone(),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let start_plan = clip_plan_prefix(&plan, 4500.0);
        assert!((start_plan.length_m - 4500.0).abs() < 2.0);
        assert!(start_plan.points.len() < plan.points.len() / 2);
        let tail = plan_tail_after(&plan.points, start_plan.length_m as f32);
        assert!((plan_tail_length(&tail) - (full_len - start_plan.length_m)).abs() < 1.0);
        assert!(tail.len() < plan.points.len());
    }

    #[test]
    fn first_window_does_not_draw_os_buildings_when_os_layer_is_off() {
        use super::super::corridor::CorridorData;
        use super::super::graph::RoutePlan;
        use super::super::os::{OsCorridor, OsLine};
        use super::super::route_build::{build_alignment_with_os, from_local};
        let origin = LatLon::new(56.0, -3.0);
        let end = from_local(origin, Vec2::new(0.0, 500.0));
        let plan = RoutePlan {
            start: origin,
            end,
            points: vec![origin, end],
            length_m: haversine_m(origin, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let alignment =
            build_alignment_with_os(&plan, &CorridorData::default(), None, |_| Ok(30.0))
                .expect("alignment");
        let spec = CorridorChunkSpec {
            index: 0,
            s0: 0.0,
            s1: 500.0,
            bbox: super::super::map_data::Bbox::around(origin, end, 0.02),
        };
        let mut data = OwData::default();
        data.alignment = Some(alignment.clone());
        data.dem = Some(DemCache::new());
        data.has_os = true;
        data.os_specs = vec![spec.clone()];
        data.corridor_specs = vec![spec.clone()];
        data.corridor_ready_chunks.insert(0);
        data.initial_indices.insert(0);
        data.initial_total = 1;
        data.startup_os_pending = true;
        data.initial_queued = false;
        assert!(
            !corridor_chunk_ready(&data, 0),
            "the first window must wait for its OS data before a chunk can build"
        );
        assert!(!data.initial_queued);
        // Synthetic OS outcome: one building 30 m from the track.
        let ll = |p: Vec2| from_local(origin, p);
        let centre = Vec2::new(28.0, 250.0);
        let building = OsLine {
            points: [
                centre + Vec2::new(-5.0, -4.0),
                centre + Vec2::new(5.0, -4.0),
                centre + Vec2::new(5.0, 4.0),
                centre + Vec2::new(-5.0, 4.0),
            ]
            .into_iter()
            .map(ll)
            .collect(),
            name: "First Frame Building".into(),
            class: "building".into(),
        };
        apply_os_outcome(
            &mut data,
            OsFetchOutcome {
                spec: spec.clone(),
                data: OsCorridor {
                    buildings: vec![building],
                    ..Default::default()
                },
                cached: false,
                precomputed: None,
            },
        );
        assert!(
            corridor_chunk_ready(&data, 0),
            "OS applied makes the first-window chunk ready"
        );
        let (buildings, _, _, _) = scenery_counts_for_chunk(&data.features, 0.0, 500.0);
        assert_eq!(
            buildings, 0,
            "the OS building must not draw when the OS layer is off"
        );
    }

    #[test]
    fn chunk_rebuild_leaves_one_ground_surface_and_cancels_partial_install() {
        use super::super::corridor::CorridorData;
        use super::super::graph::RoutePlan;
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        let start = LatLon::new(56.0, -4.0);
        let end = LatLon::new(56.01, -4.0);
        let plan = RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let alignment =
            build_alignment_with_os(&plan, &CorridorData::default(), None, |_| Ok(30.0))
                .expect("alignment");
        let track = track_from_alignment(&alignment, "test", "test").expect("track");
        let dem_root = std::env::temp_dir().join(format!(
            "lts-job13-rebuild-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        write_fake_dem_cache(&dem_root);
        let inputs = ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track.clone())),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        };
        let alignment = Arc::new(alignment);
        let features = Arc::new(OwFeatures::default());
        let job = ChunkJob {
            idx: 0,
            alignment: alignment.clone(),
            features: features.clone(),
        };
        let mut worker_dem = DemCache::with_root(dem_root.clone());
        let old = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        let ground_pieces = |built: &BuiltChunk| {
            built
                .pieces
                .iter()
                .filter(|p| matches!(p.kind, PieceKind::Ground))
                .count()
        };
        assert_eq!(ground_pieces(&old), 1, "old chunk has one ground surface");
        let mut data = OwData::default();
        data.chunks.insert(0);
        let old_entity = Entity::PLACEHOLDER;
        data.stale_chunks.entry(0).or_default().push(old_entity);

        // A rebuild starts while the old chunk is on screen and a partial
        // new install has already spawned its ground piece.
        let partial = build_chunk_off_thread(&inputs, &mut worker_dem, &job).into_install();
        let (_tx, rx) = mpsc::channel();
        let mut stream = ChunkStreamer {
            queue: None,
            shared_track: Arc::new(std::sync::RwLock::new(track)),
            rx: Mutex::new(rx),
            workers: Vec::new(),
            pending: HashSet::new(),
            ready: BTreeMap::new(),
            installing: Some(partial),
            stale: HashSet::new(),
            last_dir: 1.0,
            snapshot: None,
        };
        let partial_entity = Entity::PLACEHOLDER;
        stream
            .installing
            .as_mut()
            .expect("partial install")
            .spawned
            .push(partial_entity);
        data.stream = Some(stream);
        invalidate_chunk(&mut data, 0);
        assert!(!data.chunks.contains(&0), "old chunk data is invalidated");
        assert!(
            data.orphan_despawns.contains(&partial_entity),
            "cancelled partial install must despawn its spawned ground piece"
        );
        assert_eq!(
            data.stale_chunks.get(&0).map_or(0, Vec::len),
            1,
            "old ground stays until the rebuilt chunk commits"
        );

        let rebuilt = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        assert_eq!(
            ground_pieces(&rebuilt),
            1,
            "rebuilt chunk has one ground surface"
        );
        commit_install(&mut data, rebuilt.into_install());
        assert!(data.chunks.contains(&0));
        assert!(
            data.stale_chunks.get(&0).map_or(0, Vec::len) == 0,
            "old ground is replaced, not kept beside the new ground"
        );
        assert_eq!(
            data.pending_despawns
                .iter()
                .filter(|e| **e == old_entity)
                .count(),
            1,
            "old ground is despawned once when the rebuilt chunk commits"
        );
        drop(data);
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn chunk_rebuild_despawns_every_old_piece_and_keeps_one_ground() {
        use super::super::corridor::CorridorData;
        use super::super::graph::RoutePlan;
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        let start = LatLon::new(56.0, -4.0);
        let end = LatLon::new(56.01, -4.0);
        let plan = RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let alignment =
            build_alignment_with_os(&plan, &CorridorData::default(), None, |_| Ok(30.0))
                .expect("alignment");
        let track = track_from_alignment(&alignment, "test", "test").expect("track");
        let dem_root = std::env::temp_dir().join(format!(
            "lts-rebuild-pieces-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        write_fake_dem_cache(&dem_root);
        let inputs = ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track.clone())),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        };
        let alignment = Arc::new(alignment);
        let features = Arc::new(OwFeatures::default());
        let job = ChunkJob {
            idx: 0,
            alignment: alignment.clone(),
            features: features.clone(),
        };
        let mut worker_dem = DemCache::with_root(dem_root.clone());
        let old = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        let old_pieces = old.pieces.len();
        assert!(old_pieces >= 2, "old chunk has ground and track pieces");
        let ground_pieces = |built: &BuiltChunk| {
            built
                .pieces
                .iter()
                .filter(|p| matches!(p.kind, PieceKind::Ground))
                .count()
        };
        assert_eq!(ground_pieces(&old), 1);
        let mut data = OwData::default();
        data.chunks.insert(0);
        // Every old piece (ground, track, surfaces) is on screen and listed.
        for _ in 0..old_pieces {
            data.stale_chunks
                .entry(0)
                .or_default()
                .push(Entity::PLACEHOLDER);
        }
        let mut partial = build_chunk_off_thread(&inputs, &mut worker_dem, &job).into_install();
        for _ in 0..2 {
            partial.spawned.push(Entity::PLACEHOLDER);
        }
        let (_tx, rx) = mpsc::channel();
        data.stream = Some(ChunkStreamer {
            queue: None,
            shared_track: Arc::new(std::sync::RwLock::new(track)),
            rx: Mutex::new(rx),
            workers: Vec::new(),
            pending: HashSet::new(),
            ready: BTreeMap::new(),
            installing: Some(partial),
            stale: HashSet::new(),
            last_dir: 1.0,
            snapshot: None,
        });
        invalidate_chunk(&mut data, 0);
        assert_eq!(
            data.orphan_despawns.len(),
            2,
            "every spawned piece of the cancelled install is despawned"
        );
        let rebuilt = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        assert_eq!(
            ground_pieces(&rebuilt),
            1,
            "one ground surface after rebuild"
        );
        commit_install(&mut data, rebuilt.into_install());
        assert!(data.chunks.contains(&0));
        assert!(
            data.stale_chunks.get(&0).is_none_or(Vec::is_empty),
            "no old chunk piece stays listed after the rebuild"
        );
        assert_eq!(
            data.pending_despawns.len(),
            old_pieces,
            "every old piece, not only the first ground, is despawned"
        );
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn late_corridor_data_rebuilds_a_chunk_with_scenery() {
        use super::super::corridor::{Building, CorridorData, Road, RoadKind, Sidewalk, Tree};
        use super::super::map_data::Bbox;
        use super::super::nwr::read_zip_near_with_progress;
        use super::super::route_build::{
            build_alignment_with_os, from_local, track_from_alignment,
        };

        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let mut nwr_progress = Vec::new();
        let model = read_zip_near_with_progress(&zip, bbox, |done, total| {
            nwr_progress.push((done, total));
        })
        .expect("read committed NWR zip");
        assert!(nwr_progress.len() > 2);
        assert!(nwr_progress.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(
            nwr_progress.last(),
            Some(&(model.links_scanned, Some(model.links_scanned)))
        );
        let nearest = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest(stirling);
        let end = nearest(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("NWR route plan");
        let mut route_corridor = CorridorData::default();
        route_corridor.bbox = bbox;
        model.apply_to_corridor(&mut route_corridor);
        route_corridor.nwr_routed_way_ids = model.routed_way_ids(&plan.points);
        let alignment = build_alignment_with_os(&plan, &route_corridor, None, |_| Ok(30.0))
            .expect("build NWR alignment");
        let track =
            track_from_alignment(&alignment, "Stirling to Dunblane", "test").expect("track path");
        let idx = 1;
        let s0 = idx as f32 * CHUNK_LEN_M;
        let s1 = (s0 + CHUNK_LEN_M).min(alignment.length_m);
        assert!(
            s1 >= 1000.0,
            "test chunk must cover its whole corridor span"
        );
        let feature_s = (s0 + s1) * 0.5;
        let sample = track.sample(feature_s);
        let centre = Vec2::new(sample.position.x, sample.position.z);
        let right3 = sample.right();
        let right = Vec2::new(right3.x, right3.z);
        let to_latlon = |p: Vec2| from_local(alignment.origin, p);

        let building_centre = centre + right * 40.0;
        let building = Building {
            id: 1,
            outline: [
                Vec2::new(-6.0, -6.0),
                Vec2::new(6.0, -6.0),
                Vec2::new(6.0, 6.0),
                Vec2::new(-6.0, 6.0),
            ]
            .into_iter()
            .map(|p| to_latlon(building_centre + p))
            .collect(),
            inners: Vec::new(),
            kind: "house".into(),
            name: String::new(),
            height_m: Some(8.0),
            levels: Some(2),
            roof_levels: None,
            roof_shape: "gabled".into(),
            roof_height_m: Some(2.5),
            min_height_m: None,
            wall_colour: None,
            roof_colour: None,
            shop: false,
        };
        let road = Road {
            id: 2,
            points: vec![
                to_latlon(centre - right * 35.0),
                to_latlon(centre + right * 35.0),
            ],
            kind: RoadKind::Residential,
            name: "Test Road".into(),
            bridge: false,
            tunnel: false,
            cutting: false,
            embankment: false,
            layer: 0,
            height_m: None,
            width_m: Some(6.0),
            lanes: Some(2),
            oneway: false,
            oneway_reverse: false,
            maxspeed_kmh: None,
            sidewalk: Sidewalk::None,
            surface: "asphalt".into(),
        };
        let trees = (0..20)
            .map(|i| {
                let s = feature_s - 45.0 + i as f32 * 5.0;
                let sample = track.sample(s);
                let right = sample.right();
                Tree {
                    pos: to_latlon(
                        Vec2::new(sample.position.x, sample.position.z)
                            + Vec2::new(right.x, right.z) * 18.0,
                    ),
                    kind: super::super::corridor::TreeKind::Broadleaf,
                    height_m: Some(12.0),
                }
            })
            .collect();
        let corridor_data = CorridorData {
            bbox,
            buildings: vec![building],
            roads: vec![road],
            trees,
            ..Default::default()
        };

        let dem_root = std::env::temp_dir().join(format!(
            "lts-late-corridor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        write_fake_dem_cache(&dem_root);
        let inputs = ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track.clone())),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        };
        let alignment = Arc::new(alignment);
        let original_features = {
            let mut dem = DemCache::with_root(dem_root.clone());
            project_features(&alignment, &route_corridor, &mut dem)
        };
        let mut data = OwData::default();
        data.alignment = Some((*alignment).clone());
        data.features = Arc::new(original_features);
        data.corridors = Some(route_corridor);
        data.dem = Some(DemCache::with_root(dem_root.clone()));
        data.corridor_ready_until_s = s0;
        data.corridor_data_complete = false;
        let (_tx, rx) = mpsc::channel();
        data.corridor_fetch = Some(CorridorFetcher {
            rx: Mutex::new(rx),
            join: None,
            remaining: 1,
            indices: vec![idx],
        });
        refresh_corridor_ready_chunks(&mut data);
        assert!(!corridor_chunk_ready(&data, idx));

        let original_job = ChunkJob {
            idx,
            alignment: alignment.clone(),
            features: data.features.clone(),
        };
        let mut worker_dem = DemCache::with_root(dem_root.clone());
        let old_chunk = build_chunk_off_thread(&inputs, &mut worker_dem, &original_job);
        assert!(
            !old_chunk.pieces.iter().any(|p| {
                matches!(
                    p.kind,
                    PieceKind::Surface(Surface::Asphalt | Surface::TileRoof | Surface::SlateRoof)
                        | PieceKind::Broad
                        | PieceKind::Conifer
                )
            }),
            "chunk built before corridor data must not contain the late scenery"
        );
        commit_install(&mut data, old_chunk.into_install());
        assert!(data.chunks.contains(&idx));

        apply_corridor_outcome(
            &mut data,
            ChunkFetchOutcome {
                spec: CorridorChunkSpec {
                    index: idx,
                    s0,
                    s1,
                    bbox,
                },
                data: corridor_data,
                cached: true,
            },
        );
        assert!(corridor_chunk_ready(&data, idx));
        data.rt_tris.insert(idx, Vec::new());
        data.cam_boxes.insert(idx, Vec::new());
        data.receivers.insert(idx, Vec::new());
        invalidate_chunk(&mut data, idx);
        assert!(!data.chunks.contains(&idx));
        assert!(!data.rt_tris.contains_key(&idx));
        assert!(!data.cam_boxes.contains_key(&idx));
        assert!(!data.receivers.contains_key(&idx));

        let updated_job = ChunkJob {
            idx,
            alignment,
            features: data.features.clone(),
        };
        let rebuilt = build_chunk_off_thread(&inputs, &mut worker_dem, &updated_job);
        assert!(
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PieceKind::Surface(Surface::Asphalt))),
            "rebuilt chunk must contain the road"
        );
        assert!(
            rebuilt.pieces.iter().any(|p| {
                matches!(
                    p.kind,
                    PieceKind::Surface(Surface::TileRoof | Surface::SlateRoof)
                )
            }),
            "rebuilt chunk must contain the building"
        );
        assert!(
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PieceKind::Broad | PieceKind::Conifer)),
            "rebuilt chunk must contain trees"
        );
        commit_install(&mut data, rebuilt.into_install());
        assert!(data.chunks.contains(&idx), "rebuilt chunk is installed");
        drop(data);
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn os_features_do_not_land_in_extension_chunk_and_keep_scenery() {
        use super::super::corridor::{CorridorData, Platform};
        use super::super::graph::RoutePlan;
        use super::super::map_data::haversine_m;
        use super::super::os::{OsCorridor, OsLine};
        use super::super::route_build::{
            build_alignment_with_os, from_local, track_from_alignment,
        };
        use PieceKind as PK;
        use Surface as SF;

        let start = LatLon::new(56.0, -4.0);
        let dx = 3000.0 / (111_320.0 * start.lat.to_radians().cos());
        let init_end = LatLon::new(start.lat, start.lon + dx * (2000.0 / 3000.0));
        let full_end = LatLon::new(start.lat, start.lon + dx);
        let make_plan = |end: LatLon| RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let empty = CorridorData::default();
        let alignment = build_alignment_with_os(&make_plan(init_end), &empty, None, |_| Ok(30.0))
            .expect("initial alignment");
        let mut track = track_from_alignment(&alignment, "Fixture", "test").expect("track path");
        let old_len = alignment.length_m;
        let dem_root = std::env::temp_dir().join(format!(
            "lts-os-extension-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        write_fake_dem_cache(&dem_root);
        let mut data = OwData::default();
        data.alignment = Some(alignment.clone());
        data.route_name_track = "Fixture".into();
        data.route_name = "Fixture".into();
        data.route_continuation = Some(RouteContinuation {
            destination: full_end,
            nwr_indexed: false,
            remaining_plan: vec![full_end],
            total_length_m: 3000.0,
            complete: false,
        });
        data.route_index = Some(Arc::new(LocalSegmentIndex::from_alignment(&alignment)));
        let mut dem = DemCache::with_root(dem_root.clone());
        data.features = Arc::new(project_features(&alignment, &empty, &mut dem));
        data.dem = Some(DemCache::with_root(dem_root.clone()));
        data.corridors = Some(CorridorData::default());
        append_alignment_specs(&mut data);

        // Drive the real extension merge with a 4 km-style window fixture.
        let start_s = (old_len - EXTEND_OVERLAP_M).max(0.0);
        let overlap: Vec<LatLon> = alignment
            .samples
            .iter()
            .filter(|sm| sm.s_m >= start_s - 0.01)
            .map(|sm| sm.pos)
            .collect();
        let overlap_first = alignment
            .samples
            .iter()
            .find(|sm| sm.s_m >= start_s - 0.01)
            .map(|sm| sm.s_m)
            .unwrap_or(old_len);
        let overlap_len = (old_len - overlap_first).max(0.0);
        let stretch: Vec<LatLon> = (1..=20)
            .map(|k| {
                let f = k as f64 / 20.0;
                LatLon::new(start.lat, init_end.lon + (full_end.lon - init_end.lon) * f)
            })
            .collect();
        let window = build_alignment_window(&overlap, &stretch, &dem_root, 100.0).expect("window");
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(ExtensionResult {
            window,
            overlap_len,
            way_ids: Vec::new(),
            reached_end: false,
            remaining_plan: Vec::new(),
            complete: false,
        }))
        .expect("send extension");
        data.align_extend = Some(Mutex::new(rx));
        poll_alignment_extension(&mut data, &mut track);
        let extended = data.alignment.clone().expect("extended alignment");
        assert!(
            extended.length_m > old_len + 300.0,
            "extension grows the alignment: {} -> {}",
            old_len,
            extended.length_m
        );
        let (s0, s1) = (4.0 * CHUNK_LEN_M, 5.0 * CHUNK_LEN_M);
        let spec = data
            .corridor_specs
            .iter()
            .find(|spec| spec.index == 4)
            .expect("extension chunk spec")
            .clone();
        assert!(spec.s0 == s0 && spec.s1.min(extended.length_m) > s0);
        let alignment_arc = Arc::new(extended.clone());
        let ll = |p: Vec2| from_local(extended.origin, p);
        let at = |s: f32| {
            let smp = track.sample(s);
            let c = Vec2::new(smp.position.x, smp.position.z);
            let r3 = smp.right();
            let r = Vec2::new(r3.x, r3.z);
            (c, r)
        };

        // Existing OSM scenery in the extension chunk: one platform.
        let (c, r) = at(2230.0);
        let a = r.perp();
        let platform = Platform {
            id: 77,
            name: "Fixture Platform".into(),
            reference: "1".into(),
            area: true,
            points: [
                c + r * 3.0 - a * 15.0,
                c + r * 7.0 - a * 15.0,
                c + r * 7.0 + a * 15.0,
                c + r * 3.0 + a * 15.0,
            ]
            .into_iter()
            .map(ll)
            .collect(),
        };
        let osm = CorridorData {
            bbox: spec.bbox,
            platforms: vec![platform],
            ..Default::default()
        };
        apply_corridor_outcome(
            &mut data,
            ChunkFetchOutcome {
                spec: spec.clone(),
                data: osm,
                cached: true,
            },
        );
        let before = scenery_counts_for_chunk(&data.features, s0, s1);
        let inputs = ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track.clone())),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        };
        let mut worker_dem = DemCache::with_root(dem_root.clone());
        let pre_job = ChunkJob {
            idx: 4,
            alignment: alignment_arc.clone(),
            features: data.features.clone(),
        };
        let before_chunk = build_chunk_off_thread(&inputs, &mut worker_dem, &pre_job);
        assert!(
            before_chunk
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Surface(SF::PlatformTop | SF::PlatformEdge))),
            "platform from earlier corridor data is built"
        );
        assert!(
            !before_chunk.pieces.iter().any(|p| matches!(
                p.kind,
                PK::Surface(SF::Asphalt | SF::TileRoof | SF::SlateRoof)
            )),
            "no OS building or road before the OS outcome"
        );

        // OS outcome for the extension chunk: building, road, woodland and a
        // siding. Woodland produces scattered trees in the rebuilt chunk.
        let (c, r) = at(2280.0);
        let a = r.perp();
        let bcentre = c + r * 30.0;
        let building = OsLine {
            points: [
                bcentre - a * 7.0 - r * 5.0,
                bcentre + a * 7.0 - r * 5.0,
                bcentre + a * 7.0 + r * 5.0,
                bcentre - a * 7.0 + r * 5.0,
            ]
            .into_iter()
            .map(ll)
            .collect(),
            name: "OS Building".into(),
            class: "building".into(),
        };
        let (c, r) = at(2240.0);
        let road = OsLine {
            points: vec![ll(c - r * 35.0), ll(c + r * 35.0)],
            name: "OS Road".into(),
            class: "local street".into(),
        };
        let (c, r) = at(2340.0);
        let a = r.perp();
        let woodland = OsLine {
            points: [
                c + r * 18.0 - a * 40.0,
                c + r * 60.0 - a * 40.0,
                c + r * 60.0 + a * 40.0,
                c + r * 18.0 + a * 40.0,
            ]
            .into_iter()
            .map(ll)
            .collect(),
            name: "OS Wood".into(),
            class: "woodland".into(),
        };
        let (c1, r1) = at(2050.0);
        let (c2, r2) = at(2450.0);
        let siding = OsLine {
            points: vec![ll(c1 + r1 * 12.0), ll(c2 + r2 * 12.0)],
            name: "OS Siding".into(),
            class: "rail".into(),
        };
        let os = OsCorridor {
            rail: vec![siding],
            stations: Vec::new(),
            roads: vec![road],
            contours: Vec::new(),
            buildings: vec![building],
            woodland: vec![woodland],
            surface_water: Vec::new(),
        };
        apply_os_outcome(
            &mut data,
            OsFetchOutcome {
                spec: spec.clone(),
                data: os,
                precomputed: None,
                cached: true,
            },
        );
        let after = scenery_counts_for_chunk(&data.features, s0, s1);
        println!(
            "FIXTURE scenery chunk 4 before OS: {} building(s), {} road(s), {} tree(s), {} platform(s); after OS: {} building(s), {} road(s), {} mapped tree(s), {} platform(s)",
            before.0, before.1, before.2, before.3, after.0, after.1, after.2, after.3
        );
        assert_eq!(before.0, 0, "no OS building before the outcome");
        assert_eq!(before.1, 0, "no OS road before the outcome");
        assert_eq!(before.2, 0, "no tree before the outcome");
        assert!(before.3 >= 1, "platform scenery exists before the outcome");
        assert_eq!(after.0, 0, "OS building must not enter the extension chunk");
        assert_eq!(after.1, 0, "OS road must not enter the extension chunk");
        assert_eq!(after.2, 0, "OS woodland must not enter the extension chunk");
        assert!(
            after.3 >= 1,
            "platform scenery is kept after the OS outcome"
        );

        let job = ChunkJob {
            idx: 4,
            alignment: alignment_arc.clone(),
            features: data.features.clone(),
        };
        let rebuilt = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        let has = |surface: SF| {
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Surface(s) if s == surface))
        };
        assert!(
            !has(SF::Asphalt),
            "OS road mesh must not be in the rebuilt chunk"
        );
        assert!(
            !has(SF::TileRoof) && !has(SF::SlateRoof),
            "OS building roof mesh must not be in the rebuilt chunk"
        );
        assert!(
            !rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Broad | PK::Conifer)),
            "OS woodland trees must not be in the rebuilt chunk"
        );
        assert_eq!(rebuilt.tree_count, 0, "OS woodland must not scatter trees");
        let pre_tree_count = before_chunk
            .pieces
            .iter()
            .filter(|p| matches!(p.kind, PK::Broad | PK::Conifer))
            .count();
        assert!(
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Surface(SF::PlatformTop | SF::PlatformEdge))),
            "platform is kept in the rebuilt chunk"
        );
        assert!(has(SF::Ballast), "ballast is present in the rebuilt chunk");
        assert!(
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Surface(SF::Sleeper))),
            "sleepers are present in the rebuilt chunk"
        );
        assert!(
            rebuilt
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PK::Surface(SF::RailSteel))),
            "track line is present in the rebuilt chunk"
        );
        println!(
            "FIXTURE rebuilt chunk 4: trees placed {} (before OS {}), pieces {} (tree piece buffers before OS {}), {} platform surface(s)",
            rebuilt.tree_count,
            before_chunk.tree_count,
            rebuilt.pieces.len(),
            pre_tree_count,
            rebuilt
                .pieces
                .iter()
                .filter(|p| matches!(p.kind, PK::Surface(SF::PlatformTop | SF::PlatformEdge)))
                .count()
        );
        drop(data);
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    fn write_fake_dem_cache(root: &std::path::Path) {
        write_fake_dem_cache_at(root, 56, -4);
    }

    pub(super) fn write_fake_dem_cache_at(root: &std::path::Path, tile_lat: i32, tile_lon: i32) {
        use super::super::dem::tile_name;
        use std::io::Write;
        let tile_dir = root.join("dem").join(tile_name(tile_lat, tile_lon));
        std::fs::create_dir_all(&tile_dir).expect("fake DEM folder");
        let n = 10u32;
        let vals = vec![30.0f32; (n * n) as usize];
        let raw: Vec<u8> = vals.iter().flat_map(|v| v.to_be_bytes()).collect();
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&raw).expect("zlib");
        let comp = enc.finish().expect("zlib finish");
        std::fs::write(tile_dir.join("tile_0.bin"), comp).expect("fake DEM sub-tile");
        let entries: [(u16, u16, u32, u32); 10] = [
            (256, 4, 1, n),
            (257, 4, 1, n),
            (259, 3, 1, 8),
            (317, 3, 1, 1),
            (322, 4, 1, n),
            (323, 4, 1, n),
            (324, 4, 1, 0),
            (325, 4, 1, 1),
            (33550, 12, 3, 0),
            (33922, 12, 6, 0),
        ];
        let ifd = 8usize;
        let data_start = ifd + 2 + entries.len() * 12;
        let scale_at = data_start;
        let tie_at = scale_at + 24;
        let mut head = vec![0u8; tie_at + 48];
        head[0..2].copy_from_slice(b"II");
        head[2..4].copy_from_slice(&42u16.to_le_bytes());
        head[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
        head[ifd..ifd + 2].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        for (i, (tag, typ, cnt, val)) in entries.iter().enumerate() {
            let e = ifd + 2 + i * 12;
            head[e..e + 2].copy_from_slice(&tag.to_le_bytes());
            head[e + 2..e + 4].copy_from_slice(&typ.to_le_bytes());
            head[e + 4..e + 8].copy_from_slice(&cnt.to_le_bytes());
            let at = if *tag == 33550 {
                scale_at as u32
            } else if *tag == 33922 {
                tie_at as u32
            } else {
                *val
            };
            head[e + 8..e + 12].copy_from_slice(&at.to_le_bytes());
        }
        let scale = 1.0f64 / 9.0;
        for (i, v) in [scale, scale, 0.0].iter().enumerate() {
            let at = scale_at + i * 8;
            head[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        let tie = [
            0.0f64,
            0.0,
            0.0,
            f64::from(tile_lon),
            f64::from(tile_lat) + 1.0,
            0.0,
        ];
        for (i, v) in tie.iter().enumerate() {
            let at = tie_at + i * 8;
            head[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        std::fs::write(tile_dir.join("head.bin"), head).expect("fake DEM header");
    }

    #[test]
    fn real_stirling_dunblane_full_load_queues_workers_and_readies_every_initial_chunk() {
        use super::super::corridor::CorridorData;
        use super::super::map_data::{Bbox, RailTags};
        use super::super::nwr::read_zip_near;
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        use std::time::{Duration, Instant};
        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&zip, bbox).expect("read committed NWR zip");
        let nearest = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest(stirling);
        let end = nearest(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("NWR route plan");
        let mut corridor = CorridorData::default();
        corridor.bbox = bbox;
        // Same competing OSM/OS input as the real load: NWR must win.
        let competing = plan.points.clone();
        corridor.rail.ways.push(RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                gauge_mm: Some(1435.0),
                way_id: 123456,
                ..Default::default()
            },
            points: competing.clone(),
        });
        corridor.rail.ways.push(RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                gauge_mm: Some(1435.0),
                way_id: -500,
                ..Default::default()
            },
            points: competing,
        });
        model.apply_to_corridor(&mut corridor);
        let dem_root = std::env::temp_dir().join(format!(
            "lts-job45-full-load-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        write_fake_dem_cache(&dem_root);
        let mut dem = DemCache::with_root(dem_root.clone());
        let alignment = build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0))
            .expect("build NWR alignment");
        let track =
            track_from_alignment(&alignment, "Stirling to Dunblane", "test").expect("track path");
        let features = project_features(&alignment, &corridor, &mut dem);
        assert_eq!(features.route_source, "NWR");
        let alignment = Arc::new(alignment);
        let features = Arc::new(features);
        let (lo, hi) = chunk_range(0.0);
        let max_idx = (alignment.length_m / CHUNK_LEN_M).ceil() as i32;
        let initial: Vec<i32> = (lo.max(0)..=hi.min(max_idx))
            .filter(|idx| {
                let s0 = *idx as f32 * CHUNK_LEN_M;
                (s0 + CHUNK_LEN_M).min(alignment.length_m) > s0
            })
            .collect();
        assert_eq!(
            initial.len(),
            3,
            "the real load has 3 initial chunks: the current 500 m chunk and the 1100 m lookahead window"
        );
        let inputs = Arc::new(ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track.clone())),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        });
        let mut stream = spawn_chunk_pool(inputs);
        assert!(
            !stream.workers.is_empty(),
            "the real worker pool must start at least one thread"
        );
        let mut data = OwData::default();
        data.initial_indices = initial.iter().copied().collect();
        data.initial_total = initial.len();
        for &idx in &initial {
            assert!(
                queue_chunk(&mut stream, idx, &alignment, &features),
                "initial chunk {idx} queued"
            );
        }
        assert_eq!(stream.pending.len(), initial.len());
        let started = Instant::now();
        let limit = Duration::from_secs(120);
        while !data.initial_indices.is_empty() {
            for done in drain_chunk_results(&mut data, &mut stream) {
                data.initial_indices.remove(&done.idx);
                data.chunks.insert(done.idx);
            }
            if started.elapsed() > limit {
                panic!(
                    "full Stirling-Dunblane load timed out after {:?}: {} of {} initial chunks ready, {} pending, {} ready, error {:?}",
                    started.elapsed(),
                    data.initial_total - data.initial_indices.len(),
                    data.initial_total,
                    stream.pending.len(),
                    stream.ready.len(),
                    data.chunk_error
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            data.chunk_error.is_none(),
            "chunk error: {:?}",
            data.chunk_error
        );
        assert_eq!(data.chunks.len(), initial.len());
        assert!(stream.pending.is_empty(), "all queued chunks returned");
        eprintln!(
            "REAL NWR full load: {} of {} initial chunks ready in {:.2} s on {} worker threads",
            data.chunks.len(),
            data.initial_total,
            started.elapsed().as_secs_f64(),
            stream.workers.len()
        );
        drop(stream);
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn stirling_dunblane_osm_off_draws_nwr_only_and_no_close_lines() {
        use super::super::corridor::CorridorData;
        use super::super::map_data::Bbox;
        use super::super::nwr::read_zip_near;
        use super::super::route_build::build_alignment_with_os;
        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&zip, bbox).expect("read committed NWR zip");
        let nearest = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest(stirling);
        let end = nearest(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("NWR route plan");
        // OSM off: no OSM or OS line is in the corridor at all.
        let mut corridor = CorridorData::default();
        corridor.bbox = bbox;
        model.apply_to_corridor(&mut corridor);
        let mut dem = DemCache::new();
        let alignment = build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0))
            .expect("build NWR alignment");
        let features = project_features(&alignment, &corridor, &mut dem);
        assert_eq!(features.route_source, "NWR");
        assert!(!features.rails.is_empty(), "NWR links drawn beside route");
        for r in &features.rails {
            assert_eq!(r.source, "NWR", "OSM off must draw no non-NWR track source");
        }
        // No two drawn track lines closer than 2.5 m centre to centre,
        // except where they meet at a real NWR switch or diamond.
        let route: Vec<Vec2> = alignment.samples.iter().map(|s| s.local).collect();
        let mut lines: Vec<&[Vec2]> = vec![&route];
        for r in &features.rails {
            if r.points.len() >= 2 {
                lines.push(&r.points);
            }
        }
        let mut nodes: Vec<Vec2> = corridor
            .nwr_switches
            .iter()
            .chain(corridor.nwr_diamonds.iter())
            .map(|p| to_local(alignment.origin, *p))
            .collect();
        // Every NWR link endpoint is a real track node (a switch or a
        // crossover throat). Lines may come closer than 2.5 m there.
        for w in &corridor.rail.ways {
            if w.tags.way_id <= -2_000_000 && w.points.len() >= 2 {
                nodes.push(to_local(alignment.origin, w.points[0]));
                nodes.push(to_local(alignment.origin, w.points[w.points.len() - 1]));
            }
        }
        let near_switch =
            |p: Vec2, radius: f32| -> bool { nodes.iter().any(|n| n.distance(p) <= radius) };
        let mut violations: Vec<(usize, usize, f32, Vec2)> = Vec::new();
        let mut companions = 0usize;
        let mut companion_len = 0.0f32;
        for (i, line) in lines.iter().enumerate() {
            if i == 0 {
                continue;
            }
            let len = local_polyline_length(line);
            let offs: Vec<f32> = line
                .iter()
                .map(|p| route_project(&alignment, *p).1.abs())
                .collect();
            if len > 200.0 && offs.iter().all(|o| (2.45..=6.2).contains(o)) {
                companions += 1;
                companion_len += len;
            }
        }
        for i in 0..lines.len() {
            for j in (i + 1)..lines.len() {
                let a = lines[i];
                let b = lines[j];
                if a.len() < 2 || b.len() < 2 {
                    continue;
                }
                let samples_a = sample_local_points(a);
                for p in samples_a {
                    // Skip the joined end of a link: two consecutive links
                    // of the same track meet there at one point.
                    if p.distance(a[0]) < 5.0 || p.distance(a[a.len() - 1]) < 5.0 {
                        continue;
                    }
                    if p.distance(b[0]) < 1.0 || p.distance(b[b.len() - 1]) < 1.0 {
                        continue;
                    }
                    let d = dist_to_polyline(p, b);
                    if d < 2.45 && !near_switch(p, 100.0) {
                        violations.push((i, j, d, p));
                    }
                }
            }
        }
        if !violations.is_empty() {
            for (i, r) in features.rails.iter().enumerate() {
                eprintln!(
                    "rail {i} (line {}): {} pts, {:.0} m, s={:.0}, first {:?}",
                    i + 1,
                    r.points.len(),
                    local_polyline_length(&r.points),
                    r.s,
                    r.points.first()
                );
            }
            let mut pairs: Vec<(usize, usize)> = violations.iter().map(|v| (v.0, v.1)).collect();
            pairs.sort_unstable();
            pairs.dedup();
            eprintln!("route first {:?} last {:?}", route.first(), route.last());
            for (a, b) in &pairs {
                let mut best = (f32::INFINITY, Vec2::ZERO, 0.0f32);
                let mut count = 0;
                for p in sample_local_points(lines[*a]) {
                    let d = dist_to_polyline(p, lines[*b]);
                    if d < 2.45 && !near_switch(p, 100.0) {
                        count += 1;
                        if d < best.0 {
                            let s = route_project(&alignment, p).0;
                            best = (d, p, s);
                        }
                    }
                }
                let la = local_polyline_length(lines[*a]);
                let lb = local_polyline_length(lines[*b]);
                eprintln!(
                    "pair ({a},{b}): count {count}, closest {:.3} at {:?} s={:.0}; lens {:.0} / {:.0}",
                    best.0, best.1, best.2, la, lb
                );
            }
        }
        if !violations.is_empty() {
            let mut pairs: Vec<(usize, usize)> = violations.iter().map(|v| (v.0, v.1)).collect();
            pairs.sort_unstable();
            pairs.dedup();
            eprintln!("route first {:?} last {:?}", route.first(), route.last());
            for (a, b) in &pairs {
                let mut best = (f32::INFINITY, Vec2::ZERO, 0.0f32);
                let mut count = 0;
                for p in sample_local_points(lines[*a]) {
                    let d = dist_to_polyline(p, lines[*b]);
                    if d < 2.45 && !near_switch(p, 100.0) {
                        count += 1;
                        if d < best.0 {
                            let s = route_project(&alignment, p).0;
                            best = (d, p, s);
                        }
                    }
                }
                let la = local_polyline_length(lines[*a]);
                let lb = local_polyline_length(lines[*b]);
                eprintln!(
                    "pair ({a},{b}): count {count}, closest {:.3} at {:?} s={:.0}; lens {:.0} / {:.0}",
                    best.0, best.1, best.2, la, lb
                );
            }
            for (i, r) in features.rails.iter().enumerate() {
                if pairs.iter().any(|(a, b)| *a == i + 1 || *b == i + 1) {
                    eprintln!(
                        "rail {i} (line {}): {} pts, {:.0} m, s={:.0}, first {:?}, last {:?}",
                        i + 1,
                        r.points.len(),
                        local_polyline_length(&r.points),
                        r.s,
                        r.points.first(),
                        r.points.last()
                    );
                }
            }
        }
        eprintln!(
            "NWR-only lines: route + {} rail line(s), {} long companion(s) totalling {:.0} m; close pairs: {}",
            features.rails.len(),
            companions,
            companion_len,
            violations.len()
        );
        assert!(
            companions >= 1 && companion_len > 1000.0,
            "NWR double track companion lines missing: {companions} line(s), {companion_len:.0} m"
        );
        assert!(
            violations.is_empty(),
            "drawn track lines closer than 2.5 m away from a switch: {:?}",
            &violations[..violations.len().min(8)]
        );
    }

    #[test]
    fn stirling_to_dunblane_train_drives_full_route_without_stopping() {
        use super::super::corridor::CorridorData;
        use super::super::map_data::Bbox;
        use super::super::nwr::read_zip_near;
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&zip, bbox).expect("read committed NWR zip");
        let nearest = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest(stirling);
        let end = nearest(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("NWR route plan");
        let mut corridor = CorridorData::default();
        corridor.bbox = bbox;
        model.apply_to_corridor(&mut corridor);
        corridor.nwr_routed_way_ids = model.routed_way_ids(&plan.points);
        let mut dem = DemCache::new();
        let alignment = build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0))
            .expect("build NWR alignment");
        let track =
            track_from_alignment(&alignment, "Stirling to Dunblane", "test").expect("track path");
        let _ = project_features(&alignment, &corridor, &mut dem);
        let catalog = crate::trains::TrainCatalog::builtin();
        let spec = catalog.trains[0].spec.clone();
        let mut state = crate::train::TrainState::new(track.length, spec);
        use crate::train::Reverser;
        state.s_front = state.lower_bound().min(track.length);
        state
            .runtime
            .set_positions(state.s_front - state.loco_center_offset);
        state.throttle = crate::train::MAX_THROTTLE;
        state.reverser = Reverser::Forward;
        state.brake = 0;
        let mut t = 0.0f32;
        let mut moving = false;
        while t < 700.0 && state.s_front < track.length - 2.0 {
            crate::train::step_physics_on_track(&mut state, &track, 0.05);
            t += 0.05;
            if state.speed_mps > 0.5 {
                moving = true;
            }
            assert!(
                !moving || state.speed_mps > 0.0,
                "train stopped at s={:.1} m after {:.1} s; full route is {:.1} m",
                state.s_front,
                t,
                track.length
            );
        }
        assert!(
            state.s_front >= track.length - 2.0,
            "train was held short at s={:.1} m of {:.1} m",
            state.s_front,
            track.length
        );
    }

    #[test]
    fn nwr_route_and_link_joins_have_smooth_curvature() {
        use super::super::corridor::CorridorData;
        use super::super::map_data::Bbox;
        use super::super::nwr::read_zip_near;
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&zip, bbox).expect("read committed NWR zip");
        let nearest = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest(stirling);
        let end = nearest(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("NWR route plan");
        let mut corridor = CorridorData::default();
        corridor.bbox = bbox;
        model.apply_to_corridor(&mut corridor);
        corridor.nwr_routed_way_ids = model.routed_way_ids(&plan.points);
        let mut dem = DemCache::new();
        let alignment = build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0))
            .expect("build NWR alignment");
        let track =
            track_from_alignment(&alignment, "Stirling to Dunblane", "test").expect("track path");
        let features = project_features(&alignment, &corridor, &mut dem);
        let wrap = |mut a: f32| -> f32 {
            while a > std::f32::consts::PI {
                a -= std::f32::consts::TAU;
            }
            while a < -std::f32::consts::PI {
                a += std::f32::consts::TAU;
            }
            a
        };
        // Heading change per metre along the whole driven route, sampled at
        // 1 m. Skip the physical switch zones where a route changes road.
        let step = 1.0f32;
        let n = (alignment.length_m / step).floor() as usize;
        let h: Vec<f32> = (0..=n)
            .map(|i| track.sample(i as f32 * step).heading)
            .collect();
        let node_s: Vec<f32> = corridor
            .nwr_switches
            .iter()
            .chain(corridor.nwr_diamonds.iter())
            .map(|p| nearest_s(&alignment, to_local(alignment.origin, *p)))
            .collect();
        let near_node = |s: f32| node_s.iter().any(|ns| (s - *ns).abs() < 25.0);
        let mut max_route_jump = 0.0f32;
        let mut max_route_at = 0.0f32;
        let mut max_k = 0.0f32;
        for i in 1..n.saturating_sub(1) {
            let s = i as f32 * step;
            if near_node(s) || s < 10.0 || s > alignment.length_m - 10.0 {
                continue;
            }
            let k0 = wrap(h[i] - h[i - 1]) / step;
            let k1 = wrap(h[i + 1] - h[i]) / step;
            let jump = ((k1 - k0) / step).abs();
            if jump > max_route_jump {
                max_route_jump = jump;
                max_route_at = s;
            }
            max_k = max_k.max(k0.abs());
        }
        // The same check at routed NWR link joins: the route plan is built
        // from several NWR links and the smoothing spans every join.
        let routed: Vec<&RailWay> = corridor
            .rail
            .ways
            .iter()
            .filter(|w| corridor.nwr_routed_way_ids.contains(&w.tags.way_id))
            .collect();
        let mut join_s: Vec<f32> = Vec::new();
        for w in &routed {
            for p in [w.points[0], w.points[w.points.len() - 1]] {
                let s = nearest_s(&alignment, to_local(alignment.origin, p));
                if s > 10.0 && s < alignment.length_m - 10.0 {
                    join_s.push(s);
                }
            }
        }
        let mut max_join_jump = 0.0f32;
        for js in &join_s {
            let i = (*js / step).round() as usize;
            for j in i.saturating_sub(4)..=(i + 4).min(n.saturating_sub(2)) {
                if j == 0 || j + 1 >= h.len() {
                    continue;
                }
                let k0 = wrap(h[j] - h[j - 1]) / step;
                let k1 = wrap(h[j + 1] - h[j]) / step;
                max_join_jump = max_join_jump.max(((k1 - k0) / step).abs());
            }
        }
        // Train path and the drawn centre line use the same alignment.
        let mut max_path_gap = 0.0f32;
        for k in 1..20 {
            let s = alignment.length_m * k as f32 / 20.0;
            let (local, elev) = alignment.local_at(s);
            let smp = track.sample(s);
            let gap = (Vec2::new(smp.position.x, smp.position.z) - local).length()
                + (smp.position.y - elev).abs();
            max_path_gap = max_path_gap.max(gap);
        }
        eprintln!(
            "NWR smoothness: route max curvature {:.5} 1/m, max jump {:.5} rad/m^2 at s={:.0} m; {} routed link join(s), max join jump {:.5}; path gap {:.4} m",
            max_k,
            max_route_jump,
            max_route_at,
            join_s.len(),
            max_join_jump,
            max_path_gap
        );
        assert!(
            routed.len() >= 2 && !join_s.is_empty(),
            "the committed NWR route must span link joins"
        );
        assert!(
            max_route_jump < 0.002,
            "route curvature jumps by {max_route_jump:.5} rad/m^2 at s={max_route_at:.0} m; a real transition curve stays below 0.002"
        );
        assert!(
            max_join_jump < 0.002,
            "curvature jumps at a routed NWR link join by {max_join_jump:.5} rad/m^2"
        );
        assert!(
            max_path_gap < 0.02,
            "train path differs from the drawn centre line by {max_path_gap:.3} m"
        );
        assert!(
            max_k < 0.05,
            "unexpectedly tight route curve {max_k:.4} 1/m"
        );
    }

    #[test]
    fn shared_parallel_rail_is_cut_and_one_pair_has_one_owner() {
        let route = vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 200.0)];
        let mut accepted = LocalSegmentIndex::default();
        accepted.insert_polyline(&route);
        // A duplicate line slightly offset is removed whole.
        let dup = vec![Vec2::new(0.7, 0.0), Vec2::new(0.7, 200.0)];
        assert!(
            split_parallel_overlap(&dup, &accepted).is_empty(),
            "a second strip on the same track must not be drawn"
        );
        // A real branch keeps its own part and loses only the shared stretch.
        let branch = vec![
            Vec2::new(0.1, 0.0),
            Vec2::new(0.1, 100.0),
            Vec2::new(20.0, 160.0),
        ];
        let pieces = split_parallel_overlap(&branch, &accepted);
        assert!(!pieces.is_empty(), "the real branch must stay");
        assert!(
            pieces
                .iter()
                .flatten()
                .all(|p| p.distance(Vec2::new(0.0, p.y)) > 2.0 || p.y < 95.0),
            "no piece remains on the shared route stretch"
        );
        // A real parallel track at proper spacing is kept whole.
        let parallel = vec![Vec2::new(3.4, 0.0), Vec2::new(3.4, 200.0)];
        let kept = split_parallel_overlap(&parallel, &accepted);
        assert_eq!(kept.len(), 1);
        assert!(local_polyline_length(&kept[0]) > 190.0);
    }

    #[test]
    fn no_rail_exists_without_a_real_mapped_track_source() {
        use super::super::corridor::{CorridorData, RailNode};
        use super::super::graph::RoutePlan;
        use super::super::map_data::{Bbox, RailTags, RailWay};
        use super::super::route_build::{build_alignment_with_os, from_local};
        let origin = LatLon::new(56.0, -3.0);
        let end = from_local(origin, Vec2::new(0.0, 500.0));
        let plan = RoutePlan {
            start: origin,
            end,
            points: vec![origin, end],
            length_m: haversine_m(origin, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 2,
            warnings: Vec::new(),
            way_count: 1,
        };
        let mut corridor = CorridorData::default();
        corridor.bbox = Bbox::around(origin, end, 0.02);
        let tags = |id: i64, tracks: u32| RailTags {
            railway: "rail".into(),
            usage: "main".into(),
            tracks: Some(tracks),
            way_id: id,
            ..Default::default()
        };
        corridor.rail.ways.push(RailWay {
            tags: tags(1, 2),
            points: vec![origin, end],
        });
        // One real mapped siding leaves the route at a plain shared node.
        let mut siding = Vec::new();
        for k in 0..=8 {
            siding.push(from_local(
                origin,
                Vec2::new(5.0 * k as f32, 250.0 + 20.0 * k as f32),
            ));
        }
        corridor.rail.ways.push(RailWay {
            tags: tags(2, 1),
            points: siding,
        });
        // A signal mapped on the centre line must be built beside it.
        let sig_pos = from_local(origin, Vec2::new(0.0, 300.0));
        corridor.rail_nodes.push(RailNode {
            pos: sig_pos,
            kind: "signal".into(),
            name: String::new(),
            direction: String::new(),
        });
        let mut dem = DemCache::new();
        let alignment =
            build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0)).expect("alignment");
        let features = project_features(&alignment, &corridor, &mut dem);
        assert_eq!(
            features.rails.len(),
            1,
            "only the real mapped siding is drawn"
        );
        assert_eq!(features.rails[0].source, "OSM");
        assert!(
            local_polyline_length(&features.rails[0].points) < 180.0,
            "the siding's shared start is cut, not drawn on the route"
        );
        assert_eq!(features.signals.len(), 1);
        let (_, placed) =
            super::super::builder::signal_beside_track(&alignment, &features, features.signals[0])
                .expect("signal placement");
        let request = super::super::clearance::clearance_half_width();
        assert!(
            super::super::clearance::lateral_distance(&alignment, placed) >= request,
            "a signal mapped on the track must stand outside its loading gauge"
        );
    }

    #[test]
    fn own_way_and_parallel_way_are_told_apart_by_centre_distance() {
        let route = vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 200.0)];
        let own = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(0.0, 100.0),
            Vec2::new(0.0, 200.0),
        ];
        let parallel = vec![Vec2::new(3.4, 0.0), Vec2::new(3.4, 200.0)];
        let own_near = own
            .iter()
            .filter(|p| dist_to_polyline(**p, &route) < SAME_CENTRELINE_M)
            .count();
        assert!(own_near * 2 > own.len(), "own way skipped");
        let par_near = parallel
            .iter()
            .filter(|p| dist_to_polyline(**p, &route) < SAME_CENTRELINE_M)
            .count();
        assert_eq!(par_near, 0, "3.4 m parallel way is kept");
        assert!(has_parallel_line(
            &parallel,
            &route,
            DEFAULT_TRACK_CENTRE_M + 2.0
        ));
        assert!(!has_parallel_line(
            &own,
            &route,
            DEFAULT_TRACK_CENTRE_M + 2.0
        ));
        let off = offset_polyline_right(&route, DEFAULT_TRACK_CENTRE_M);
        for p in off {
            assert!((dist_to_polyline(p, &route) - DEFAULT_TRACK_CENTRE_M).abs() < 1e-3);
        }
    }

    #[test]
    fn route_extension_with_missing_dem_still_builds_and_never_ends_the_line() {
        use super::super::route_build::{
            build_alignment_with_os, from_local, track_from_alignment,
        };
        let bad_root = std::env::temp_dir().join(format!(
            "lts-job11-missing-dem-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&bad_root, b"not a folder").expect("blocking file");
        let start = LatLon::new(56.01, -3.5);
        let end = from_local(start, Vec2::new(0.0, 3000.0));
        let mut overlap = Vec::new();
        for k in 0..=5 {
            let t = k as f64 / 5.0;
            overlap.push(LatLon::new(
                start.lat + (end.lat - start.lat) * t * 0.05,
                start.lon + (end.lon - start.lon) * t * 0.05,
            ));
        }
        let stretch: Vec<LatLon> = (1..=20)
            .map(|k| {
                let f = k as f64 / 20.0;
                LatLon::new(
                    start.lat + (end.lat - start.lat) * (0.05 + 0.95 * f),
                    start.lon + (end.lon - start.lon) * (0.05 + 0.95 * f),
                )
            })
            .collect();
        let stretch_len = stretch.len();
        let window = build_alignment_window(&overlap, &stretch, &bad_root, 42.0)
            .expect("missing DEM must still build the extension window");
        assert!(window.length_m > 1500.0);
        assert!(window.samples.iter().all(|sm| sm.elev_m.is_finite()));
        assert!((window.base_elev_m - 42.0).abs() < 2.0);
        let _ = std::fs::remove_file(&bad_root);

        // A failed extension attempt must keep the route alive and retry
        // instead of hiding the rest of the line forever.
        let mut data = OwData::default();
        let (tx, rx) = mpsc::channel();
        tx.send(Err("DEM missing".to_string()))
            .expect("send failure");
        data.align_extend = Some(Mutex::new(rx));
        let plan = super::super::graph::RoutePlan {
            start,
            end,
            points: vec![start, end],
            length_m: haversine_m(start, end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let alignment = build_alignment_with_os(
            &plan,
            &super::super::corridor::CorridorData::default(),
            None,
            |_| Ok(42.0),
        )
        .expect("start alignment");
        let mut track = track_from_alignment(&alignment, "test", "test").expect("track");
        data.alignment = Some(alignment);
        data.route_continuation = Some(RouteContinuation {
            destination: end,
            nwr_indexed: false,
            remaining_plan: stretch,
            total_length_m: haversine_m(start, end),
            complete: false,
        });
        poll_alignment_extension(&mut data, &mut track);
        assert!(
            !data.route_complete,
            "a failed extension must not mark the route complete"
        );
        assert_eq!(data.extension_failures, 1);
        assert!(data.extension_retry_at.is_some());
        assert!(!data.route_continuation.as_ref().unwrap().complete);
        assert_eq!(
            data.route_continuation
                .as_ref()
                .unwrap()
                .remaining_plan
                .len(),
            stretch_len,
            "a failed attempt must keep the remaining plan intact"
        );
    }

    #[test]
    fn drive_past_old_alignment_end_keeps_installing_chunks_with_track_and_ground() {
        use super::super::corridor::CorridorData;
        use super::super::graph::RoutePlan;
        use super::super::route_build::{
            build_alignment_with_os, from_local, track_from_alignment,
        };
        use PieceKind as PK;
        use Surface as SF;
        use std::collections::BTreeMap;
        use std::time::{Duration, Instant};
        let start = LatLon::new(56.01, -3.5);
        let initial_end = from_local(start, Vec2::new(0.0, 1000.0));
        let destination = from_local(start, Vec2::new(0.0, 7500.0));
        let points: Vec<LatLon> = (0..=75)
            .map(|k| from_local(start, Vec2::new(0.0, k as f32 * 100.0)))
            .collect();
        let plan = RoutePlan {
            start,
            end: initial_end,
            points: vec![start, initial_end],
            length_m: haversine_m(start, initial_end),
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let dem_root = std::env::temp_dir().join(format!(
            "lts-job11-drive-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        write_fake_dem_cache(&dem_root);
        let alignment =
            build_alignment_with_os(&plan, &CorridorData::default(), None, |_| Ok(30.0))
                .expect("start alignment");
        let old_len = alignment.length_m;
        assert!(old_len >= 950.0 && old_len <= 1050.0);
        let mut track = track_from_alignment(&alignment, "test", "test").expect("track");
        let mut data = OwData::default();
        data.alignment = Some(alignment.clone());
        data.route_continuation = Some(RouteContinuation {
            destination,
            nwr_indexed: false,
            remaining_plan: points.iter().copied().skip(10).collect(),
            total_length_m: haversine_m(start, destination),
            complete: false,
        });
        let features = Arc::new(OwFeatures::default());
        let new_pool = |track: &TrackPath| {
            spawn_chunk_pool(Arc::new(ChunkInputs {
                track: Arc::new(std::sync::RwLock::new(track.clone())),
                quality: Quality::Low,
                dem_root: dem_root.clone(),
            }))
        };
        let mut stream = new_pool(&track);
        let mut installed: BTreeMap<i32, ()> = BTreeMap::new();
        let mut centre = 0.0f32;
        let mut extensions = 0usize;
        while centre <= 5400.0 {
            let alignment = data.alignment.clone().expect("alignment");
            let max_idx = (alignment.length_m / CHUNK_LEN_M).ceil() as i32;
            let (lo, hi) = chunk_range(centre);
            for idx in lo.max(0)..=hi.min(max_idx) {
                let s0 = idx as f32 * CHUNK_LEN_M;
                if installed.contains_key(&idx) || (s0 + CHUNK_LEN_M).min(alignment.length_m) <= s0
                {
                    continue;
                }
                if stream.pending.contains(&idx) {
                    continue;
                }
                let alignment_arc = Arc::new(alignment.clone());
                assert!(
                    queue_chunk(&mut stream, idx, &alignment_arc, &features),
                    "chunk {idx} queued at centre {centre:.0}"
                );
            }
            let started = Instant::now();
            while !stream.pending.is_empty() {
                for done in drain_chunk_results(&mut data, &mut stream) {
                    let has = |surface: SF| {
                        done.pieces
                            .iter()
                            .any(|p| matches!(p.kind, PK::Surface(s) if s == surface))
                    };
                    assert!(
                        has(SF::Ballast),
                        "chunk {} at centre {centre:.0} has ballast",
                        done.idx
                    );
                    assert!(
                        done.pieces
                            .iter()
                            .any(|p| matches!(p.kind, PK::Surface(SF::Sleeper))),
                        "chunk {} at centre {centre:.0} has sleepers",
                        done.idx
                    );
                    assert!(
                        has(SF::RailSteel),
                        "chunk {} at centre {centre:.0} has rail",
                        done.idx
                    );
                    assert!(
                        done.pieces.iter().any(|p| matches!(p.kind, PK::Ground)),
                        "chunk {} at centre {centre:.0} has ground surface",
                        done.idx
                    );
                    installed.insert(done.idx, ());
                }
                assert!(
                    started.elapsed() < Duration::from_secs(30),
                    "chunk build timed out at centre {centre:.0}: pending {:?}, error {:?}",
                    stream.pending,
                    data.chunk_error
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let alignment_len = data.alignment.as_ref().unwrap().length_m;
            if alignment_len - centre <= EXTEND_TRIGGER_M && alignment_len < 7000.0 {
                let alignment = data.alignment.clone().unwrap();
                let old_len = alignment.length_m;
                let start_s = (old_len - EXTEND_OVERLAP_M).max(0.0);
                let overlap: Vec<LatLon> = alignment
                    .samples
                    .iter()
                    .filter(|sm| sm.s_m >= start_s - 0.01)
                    .map(|sm| sm.pos)
                    .collect();
                let overlap_first = alignment
                    .samples
                    .iter()
                    .find(|sm| sm.s_m >= start_s - 0.01)
                    .map(|sm| sm.s_m)
                    .unwrap_or(old_len);
                let overlap_len = (old_len - overlap_first).max(0.0);
                let from = *overlap.last().unwrap();
                let remaining = data
                    .route_continuation
                    .as_ref()
                    .unwrap()
                    .remaining_plan
                    .clone();
                let mut stretch = Vec::new();
                let mut acc = 0.0;
                let mut last = from;
                let mut cut = 0usize;
                for (i, p) in remaining.iter().enumerate() {
                    if haversine_m(last, *p) < 0.05 {
                        continue;
                    }
                    acc += haversine_m(last, *p);
                    stretch.push(*p);
                    last = *p;
                    cut = i + 1;
                    if acc >= f64::from(EXTEND_M) {
                        break;
                    }
                }
                let window = build_alignment_window(&overlap, &stretch, &dem_root, 30.0)
                    .expect("extension window with fake DEM");
                let tail: Vec<LatLon> = remaining
                    .iter()
                    .copied()
                    .skip(cut.saturating_sub(1))
                    .collect();
                let (tx, rx) = mpsc::channel();
                tx.send(Ok(ExtensionResult {
                    window,
                    overlap_len,
                    way_ids: Vec::new(),
                    reached_end: false,
                    complete: false,
                    remaining_plan: tail,
                }))
                .expect("send extension");
                data.align_extend = Some(Mutex::new(rx));
                data.stream = Some(stream);
                poll_alignment_extension(&mut data, &mut track);
                stream = data.stream.take().expect("stream back");
                let shared_len = stream.shared_track.read().expect("shared track").length;
                assert!(
                    shared_len > old_len + 500.0,
                    "worker track path extends with the alignment: {shared_len:.0} vs old {old_len:.0}"
                );
                let grown = data.alignment.as_ref().unwrap().length_m;
                assert!(
                    grown > old_len + 500.0,
                    "extension grows past old end {old_len:.0} -> {grown:.0}"
                );
                extensions += 1;
            }
            centre += 50.0;
        }
        assert!(extensions >= 2, "drive crosses at least two extensions");
        let final_len = data.alignment.as_ref().unwrap().length_m;
        assert!(
            final_len > old_len + 3500.0,
            "line extended well past old end"
        );
        let old_last = (old_len / CHUNK_LEN_M).floor() as i32;
        assert!(
            installed.keys().any(|idx| *idx >= old_last + 4),
            "chunks install past the old alignment end: {:?}",
            installed.keys().collect::<Vec<_>>()
        );
        for idx in 0..=old_last + 3 {
            assert!(installed.contains_key(&idx), "chunk {idx} installed");
        }
        drop(data);
        let _ = std::fs::remove_dir_all(&dem_root);
    }

    #[test]
    fn slow_or_disconnected_sources_do_not_block_chunk_installs() {
        let mut data = OwData::default();
        let spec = CorridorChunkSpec {
            index: 0,
            s0: 0.0,
            s1: 500.0,
            bbox: super::super::map_data::Bbox::around(
                LatLon::new(56.0, -3.0),
                LatLon::new(56.01, -3.0),
                0.02,
            ),
        };
        data.nwr_specs = vec![spec.clone()];
        data.os_specs = vec![spec.clone()];
        data.corridor_specs = vec![spec];
        data.chunk_wait.insert(0, Instant::now());
        assert!(
            !chunk_buildable(&data, 0),
            "chunk waits while sources are within the wait limit"
        );
        data.chunk_wait.insert(
            0,
            Instant::now() - SOURCE_WAIT_LIMIT - Duration::from_millis(50),
        );
        assert!(
            chunk_buildable(&data, 0),
            "chunk builds after the source wait limit with the data known now"
        );
        assert!(
            !corridor_chunk_ready(&data, 0),
            "slow data still triggers a rebuild when it arrives"
        );
        data.nwr_fetched.insert(0);
        data.os_fetched.insert(0);
        assert!(
            chunk_buildable(&data, 0),
            "a buildable chunk stays buildable when source data arrives"
        );
        assert!(
            !corridor_chunk_ready(&data, 0),
            "corridor data still needs its ready mark before a rebuild"
        );
        data.corridor_ready_chunks.insert(0);
        assert!(corridor_chunk_ready(&data, 0));

        // Disconnected OS worker marks its chunks fetched instead of waiting
        // forever for results that will never come.
        let (tx, rx) = mpsc::channel::<Result<OsFetchOutcome, (i32, String)>>();
        drop(tx);
        data.os_fetcher = Some(OsFetcher {
            rx: Mutex::new(rx),
            join: None,
            remaining: 1,
            indices: vec![7],
        });
        let (_applied, finished) = poll_os_fetcher(&mut data);
        assert!(finished, "a stopped OS worker finishes its fetch");
        assert!(data.os_fetched.contains(&7));
    }

    #[test]
    fn chunk_end_wall_hides_under_a_neighbour_and_shows_at_an_open_edge() {
        let mut chunks = HashSet::new();
        chunks.insert(4);
        assert!(
            chunk_edge_visible(&chunks, 4, ChunkEdgeSide::Start),
            "no chunk covers the start edge, so its wall shows"
        );
        assert!(
            chunk_edge_visible(&chunks, 4, ChunkEdgeSide::End),
            "no chunk covers the end edge, so its wall shows"
        );
        chunks.insert(5);
        assert!(
            !chunk_edge_visible(&chunks, 4, ChunkEdgeSide::End),
            "chunk 5 covers the end edge, so the wall hides"
        );
        assert!(
            chunk_edge_visible(&chunks, 4, ChunkEdgeSide::Start),
            "the other end stays open"
        );
        chunks.insert(3);
        assert!(
            !chunk_edge_visible(&chunks, 4, ChunkEdgeSide::Start),
            "chunk 3 covers the start edge, so the wall hides"
        );
        chunks.remove(&5);
        assert!(
            chunk_edge_visible(&chunks, 4, ChunkEdgeSide::End),
            "with no neighbour on the end edge, the wall shows again"
        );
    }
}

#[cfg(test)]
mod proof_corridor_tests {
    use super::*;

    #[test]
    fn proof_corridor_window_cuts_to_site_and_keeps_site() {
        let pts: Vec<LatLon> = (0..=20)
            .map(|i| LatLon {
                lat: 56.0 + i as f64 * 0.001,
                lon: -4.0,
            })
            .collect();
        let win = proof_corridor_window(&pts, 56.010, -4.0, 500.0).expect("window");
        assert!(win.len() < pts.len());
        assert!(win.iter().any(|p| (p.lat - 56.010).abs() < 1e-9));
        assert!(win.first().unwrap().lat >= 56.005);
        assert!(win.last().unwrap().lat <= 56.015);
        assert!(
            proof_corridor_params().is_none(),
            "limit is off unless env is set"
        );
    }

    #[test]
    fn outside_britain_osm_pair_gets_a_plan_and_builds_first_chunk() {
        use super::super::corridor::CorridorData;
        use super::super::map_data::{RailData, RailTags, Station};
        use super::super::route_build::{build_alignment_with_os, track_from_alignment};
        use super::Surface as SF;
        let from = LatLon::new(48.8804, 2.3549);
        let to = LatLon::new(48.9100, 2.3780);
        let mut rail = RailData::default();
        rail.ways.push(RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                gauge_mm: Some(1435.0),
                electrified: "contact_line".to_string(),
                usage: "main".to_string(),
                way_id: 9001,
                ..Default::default()
            },
            points: vec![
                from,
                LatLon::new(48.8900, 2.3620),
                LatLon::new(48.9000, 2.3700),
                to,
            ],
        });
        rail.stations.push(Station {
            name: "Paris Test".to_string(),
            pos: from,
            kind: "station".to_string(),
        });
        rail.stations.push(Station {
            name: "Creil Test".to_string(),
            pos: to,
            kind: "station".to_string(),
        });
        let plan =
            super::super::nwr::plan_route_from_osm(&rail, from, to, "Paris Test", "Creil Test")
                .expect("OSM-only plan outside Britain");
        assert!(plan.length_m > 3000.0, "{} m", plan.length_m);
        let mut corridor = CorridorData::default();
        corridor.rail.ways = rail.ways.clone();
        let alignment =
            build_alignment_with_os(&plan, &corridor, None, |_| Ok(30.0)).expect("alignment");
        let track =
            track_from_alignment(&alignment, "Paris Test to Creil Test", "test").expect("track");
        let dem_root = std::env::temp_dir().join(format!(
            "lts-france-chunk-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        super::stream_tests::write_fake_dem_cache_at(
            &dem_root,
            from.lat.floor() as i32,
            from.lon.floor() as i32,
        );
        let inputs = ChunkInputs {
            track: Arc::new(std::sync::RwLock::new(track)),
            quality: Quality::Low,
            dem_root: dem_root.clone(),
        };
        let job = ChunkJob {
            idx: 0,
            alignment: Arc::new(alignment),
            features: Arc::new(OwFeatures::default()),
        };
        let mut worker_dem = DemCache::with_root(dem_root.clone());
        let built = build_chunk_off_thread(&inputs, &mut worker_dem, &job);
        assert!(!built.pieces.is_empty(), "first chunk must build geometry");
        assert!(
            built
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PieceKind::Surface(SF::RailSteel))),
            "first chunk must draw the rail track"
        );
        assert!(
            built
                .pieces
                .iter()
                .any(|p| matches!(p.kind, PieceKind::Ground)),
            "first chunk must build ground from the DEM tile"
        );
        let _ = std::fs::remove_dir_all(&dem_root);
    }
    #[test]
    fn route_extension_join_keeps_rail_profile_continuous() {
        use super::super::corridor::CorridorData;
        use super::super::graph::RoutePlan;
        use super::super::route_build::{
            MAX_GRADE_PERCENT, build_alignment_with_os, from_local, track_from_alignment,
        };
        let start = LatLon::new(56.01, -3.5);
        let old_end = from_local(start, Vec2::new(0.0, 1000.0));
        let full_end = from_local(start, Vec2::new(0.0, 6000.0));
        let points_to = |n: usize, length: f32| -> Vec<LatLon> {
            (0..=n)
                .map(|k| from_local(start, Vec2::new(0.0, length * k as f32 / n as f32)))
                .collect()
        };
        let old_points = points_to(100, 1000.0);
        let old_plan = RoutePlan {
            start,
            end: old_end,
            length_m: haversine_m(start, old_end),
            points: old_points,
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        // Flat ground along the first built stretch, then the ground climbs
        // ahead of it. A separately solved extension window sees that climb
        // and wants a higher rail profile at the join.
        let ground = |p: LatLon| -> Result<f32, String> {
            let d = haversine_m(start, p) as f32;
            let rise = ((d - 1000.0).max(0.0).min(300.0)) * 0.05;
            Ok(30.0 + rise)
        };
        let alignment = build_alignment_with_os(&old_plan, &CorridorData::default(), None, ground)
            .expect("start alignment");
        let old_len = alignment.length_m;
        let old_end_elev = alignment
            .samples
            .last()
            .map(|sm| sm.elev_m)
            .expect("last sample");
        let mut track = track_from_alignment(&alignment, "test", "test").expect("track");
        let start_s = (old_len - EXTEND_OVERLAP_M).max(0.0);
        let overlap: Vec<LatLon> = alignment
            .samples
            .iter()
            .filter(|sm| sm.s_m >= start_s - 0.01)
            .map(|sm| sm.pos)
            .collect();
        let overlap_first = alignment
            .samples
            .iter()
            .find(|sm| sm.s_m >= start_s - 0.01)
            .map(|sm| sm.s_m)
            .unwrap_or(old_len);
        let overlap_len = (old_len - overlap_first).max(0.0);
        let mut combined = overlap.clone();
        for p in points_to(100, 6000.0).into_iter().skip(20) {
            if combined
                .last()
                .map(|last| haversine_m(*last, p) > 0.05)
                .unwrap_or(true)
            {
                combined.push(p);
            }
        }
        let window_plan = RoutePlan {
            start: combined[0],
            end: *combined.last().unwrap(),
            length_m: combined.windows(2).map(|w| haversine_m(w[0], w[1])).sum(),
            points: combined,
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 0,
        };
        let window = build_alignment_with_os(&window_plan, &CorridorData::default(), None, ground)
            .expect("extension window");
        let window_end_elev = window
            .samples
            .iter()
            .min_by(|a, b| {
                (a.s_m - overlap_len)
                    .abs()
                    .partial_cmp(&(b.s_m - overlap_len).abs())
                    .unwrap()
            })
            .map(|sm| sm.elev_m)
            .expect("window join");
        assert!(
            (window_end_elev - old_end_elev).abs() > 0.3,
            "fixture must produce a different window profile: old {old_end_elev:.2} window {window_end_elev:.2}"
        );
        let mut data = OwData::default();
        data.alignment = Some(alignment);
        data.route_continuation = Some(RouteContinuation {
            destination: full_end,
            nwr_indexed: false,
            remaining_plan: points_to(100, 6000.0).into_iter().skip(20).collect(),
            total_length_m: haversine_m(start, full_end),
            complete: false,
        });
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(ExtensionResult {
            window,
            overlap_len,
            way_ids: Vec::new(),
            reached_end: false,
            complete: false,
            remaining_plan: Vec::new(),
        }))
        .expect("send extension");
        data.align_extend = Some(Mutex::new(rx));
        poll_alignment_extension(&mut data, &mut track);
        let grown = data.alignment.as_ref().expect("grown alignment");
        assert!(
            grown.length_m > old_len + 500.0,
            "extension must grow the line: {old_len:.0} -> {:.0}",
            grown.length_m
        );
        // No vertical step or cliff at the join: the rail height stays
        // continuous and every segment near the join is inside the grade
        // limit (a jump shows up as a far steeper segment).
        let mut worst_grade = (0.0f32, 0.0f32);
        for w in grown.samples.windows(2) {
            if w[0].s_m < old_len - 5.0 || w[0].s_m > old_len + 600.0 {
                continue;
            }
            let ds = (w[1].s_m - w[0].s_m).max(1e-4);
            let grade = (w[1].elev_m - w[0].elev_m).abs() / ds * 100.0;
            if grade > worst_grade.0 {
                worst_grade = (grade, w[0].s_m);
            }
        }
        assert!(
            worst_grade.0 <= MAX_GRADE_PERCENT as f32 + 0.05,
            "rail grade {:.2}% at s {:.1} exceeds the limit near the join",
            worst_grade.0,
            worst_grade.1
        );
        // The driven track path stays continuous in height at the join.
        let mut prev = track.sample((old_len - 2.0).max(0.0));
        let mut s = (old_len - 2.0).max(0.0);
        while s < old_len + 3.0 {
            s += 0.25;
            let smp = track.sample(s.min(track.length));
            assert!(
                (smp.position.y - prev.position.y).abs() <= 0.10,
                "track path height jumps {:.2} m at s {:.2}",
                (smp.position.y - prev.position.y).abs(),
                s
            );
            prev = smp;
        }
    }
}
