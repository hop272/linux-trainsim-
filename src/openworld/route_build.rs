//! Turns a planned Open World route into a railway alignment and a game
//! `TrackPath`: real OSM geometry, ground height from the Copernicus DEM,
//! smoothed into a drivable rail profile with a safe gradient.

use bevy::math::{Vec2, Vec3};
use bevy::prelude::Resource;
use std::collections::HashMap;

use super::LatLon;
use super::corridor::CorridorData;
use super::dem::DemCache;
use super::graph::RoutePlan;
use super::map_data::haversine_m;
use crate::route::{SpeedLimit, Station as RouteStation, TrackPath};

/// Spacing of the alignment samples in metres.
pub const ALIGN_STEP_M: f64 = 20.0;
/// Highest gradient allowed in the built rail profile, in percent (1 in 40).
pub const MAX_GRADE_PERCENT: f64 = 2.5;
/// Largest allowed change of gradient along the route, percent per metre.
/// At 0.01 %/m the vertical curve radius is about 10,000 m, so a full 2.5%
/// change of gradient is spread over 250 m and is not visible as a bump.
pub const MAX_GRADE_RATE_PERCENT_PER_M: f64 = 0.01;
/// Offsets across the track bed used to sample the DEM for the profile, m.
/// A median over these points rejects tree and building spikes in the DEM.
pub const DEM_CORRIDOR_OFFSETS_M: [f64; 9] = [-10.0, -7.5, -5.0, -2.5, 0.0, 2.5, 5.0, 7.5, 10.0];
/// Spacing of ground cross-sections used to shape the route profile, m.
const PROFILE_GROUND_SAMPLE_STEP_M: f64 = 100.0;
/// A cross-section whose median is this much above its lower quartile is
/// treated as a tree canopy or building spike and the lower value is used.
const DEM_SPIKE_SKEW_M: f64 = 4.0;
/// Half window of the along-route median filter for the profile target, m.
/// A wood or village patch shorter than this window does not lift the line.
pub const PROFILE_ROBUST_HALF_WINDOW_M: f64 = 400.0;
/// Half window of the light straightening smooth after the median filter, m.
pub const PROFILE_SMOOTH_HALF_WINDOW_M: f64 = 100.0;
/// Log when the DEM and the solved rail profile disagree by more than this
/// over a short distance, instead of bending the rail to the DEM, m.
pub const PROFILE_DEM_DISAGREEMENT_M: f64 = 6.0;
/// Minimum run length of a DEM/profile disagreement before it is logged, m.
pub const PROFILE_DEM_DISAGREEMENT_RUN_M: f64 = 40.0;

/// Metres per degree of longitude and latitude at a latitude.
pub fn metres_per_deg(lat_deg: f64) -> (f64, f64) {
    let phi = lat_deg.to_radians();
    (111_320.0 * phi.cos(), 110_574.0)
}

/// Local world metres (x east, z north) from a latitude and longitude,
/// relative to an origin. Matches the track frame: heading 0 looks to +Z.
pub fn to_local(origin: LatLon, p: LatLon) -> Vec2 {
    let (mx, mz) = metres_per_deg(origin.lat);
    Vec2::new(
        ((p.lon - origin.lon) * mx) as f32,
        ((p.lat - origin.lat) * mz) as f32,
    )
}

/// Latitude and longitude from local world metres.
pub fn from_local(origin: LatLon, xy: Vec2) -> LatLon {
    let (mx, mz) = metres_per_deg(origin.lat);
    LatLon::new(origin.lat + xy.y as f64 / mz, origin.lon + xy.x as f64 / mx)
}

/// One sample of the built rail alignment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignSample {
    /// Distance from the start of the route in metres.
    pub s_m: f32,
    pub pos: LatLon,
    /// Local world position: x east, y rail top height, z north.
    pub local: Vec2,
    pub elev_m: f32,
    /// Heading from +Z towards +X in radians.
    pub heading: f32,
    /// Signed curvature in radians per metre, positive turning left.
    pub curvature: f32,
    pub grade_percent: f32,
}

/// Tunnel bore cross-section: half width at the feet, floor drop below the
/// rail top, height of the arch centre above the rail and arch radius. The
/// arch apex is `TUNNEL_ARCH_C + TUNNEL_ARCH_R` above the rail top.
pub const TUNNEL_BORE_HALF_W: f32 = 3.2;
pub const TUNNEL_BORE_FLOOR_DROP: f32 = 1.25;
pub const TUNNEL_ARCH_C: f32 = 3.7;
pub const TUNNEL_ARCH_R: f32 = 3.2;
/// Apex of the bore arch above the rail top, metres.
pub const TUNNEL_BORE_APEX: f32 = TUNNEL_ARCH_C + TUNNEL_ARCH_R;
/// Soil cover kept over the bore roof, metres.
pub const TUNNEL_ROOF_COVER_M: f32 = 0.9;
/// Minimum natural hill height over the rail where a tunnel starts: the rail
/// top plus the bore clearance. The terrain over the bore is raised to the
/// full apex and roof cover even where the natural hill is a little lower,
/// so the bore roof never shows through the ground.
pub const TUNNEL_PORTAL_COVER_M: f64 = 5.8;
/// A route sample within this distance of a tagged way counts as on it.
const STRUCTURE_MATCH_M: f32 = 14.0;

/// Kind of line structure along the built route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignStructureKind {
    Bridge,
    Tunnel,
    Cutting,
    Embankment,
}

/// A bridge, tunnel, cutting or embankment on the built route, taken from
/// the OSM tags of the ways the route runs on.
#[derive(Debug, Clone, PartialEq)]
pub struct AlignStructure {
    pub kind: AlignStructureKind,
    /// Start and end distance along the route in metres.
    pub s0: f32,
    pub s1: f32,
    /// Bridge deck clearance above the lowest ground under the span, metres.
    pub height_m: f32,
    /// OSM name of the structure, or empty.
    pub name: String,
}

/// Which level is on top where a road meets the railway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadCrossingKind {
    /// The road crosses over the railway on a bridge.
    Over,
    /// The road passes under the railway in a tunnel or underpass.
    Under,
    /// Road and rail meet at the same level (a level crossing).
    AtGrade,
}

/// A road crossing the route, resolved from the OSM tags of the road and the
/// rail and the ground shape where the tags do not say which is on top.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadCrossing {
    pub road_id: i64,
    pub kind: RoadCrossingKind,
    /// Distance along the route of the crossing, metres.
    pub s: f32,
    /// Crossing point in the alignment local frame.
    pub pos: Vec2,
    /// Road direction at the crossing (unit vector in the local frame).
    pub dir: Vec2,
    /// Rail top height relative to the route base at the crossing.
    pub rail_y: f32,
    /// Bridge deck underside above the rail top, metres (Over).
    pub clearance_m: f32,
    /// Road surface level for an underpass, relative to the route base.
    pub floor_y: f32,
    /// Half length of the bridge span or underpass along the road, metres.
    pub half_span_m: f32,
    /// Half width of the road, metres.
    pub road_half_width: f32,
}

/// The built rail alignment of a route.
#[derive(Debug, Clone, Resource)]
pub struct Alignment {
    pub origin: LatLon,
    /// World origin height: the rail level at the start of the route, the
    /// vertical datum of the track path.
    pub base_elev_m: f32,
    /// Natural ground height from the DEM along the route, relative to
    /// `base_elev_m`, one per sample. Used only where a DEM lookup is missing
    /// or failed, so fallback ground follows real terrain and never the rail
    /// height.
    pub ground_profile_m: Vec<f32>,
    pub samples: Vec<AlignSample>,
    pub length_m: f32,
    /// Stations on the corridor that lie within 250 m of the path, in
    /// travel order: (name, distance from the start in metres).
    pub stations: Vec<(String, f32)>,
    /// True when the OSM ways on the whole path are tagged electrified.
    pub electrified: bool,
    /// Highest tagged line speed on the path in km/h.
    pub maxspeed_kmh: Option<f64>,
    /// Bridges, tunnels, cuttings and embankments on the route, in route order.
    pub structures: Vec<AlignStructure>,
    /// Road crossings along the route, resolved from the OSM tags and ground.
    pub road_crossings: Vec<RoadCrossing>,
    /// Logged cases where the DEM and the solved rail profile disagree by
    /// more than the allowed amount over a short distance.
    pub profile_warnings: Vec<String>,
}

impl Alignment {
    /// Bytes allocated by the alignment samples and their side lists.
    pub fn memory_bytes(&self) -> usize {
        let mut bytes = self.samples.capacity() * std::mem::size_of::<AlignSample>();
        bytes += self.stations.capacity() * std::mem::size_of::<(String, f32)>();
        for (name, _) in &self.stations {
            bytes += name.capacity();
        }
        bytes += self.structures.capacity() * std::mem::size_of::<AlignStructure>();
        for st in &self.structures {
            bytes += st.name.capacity();
        }
        bytes += self.road_crossings.capacity() * std::mem::size_of::<RoadCrossing>();
        bytes += self.profile_warnings.capacity() * std::mem::size_of::<String>();
        for warning in &self.profile_warnings {
            bytes += warning.capacity();
        }
        bytes
    }

    /// Distance along the route of the closest alignment sample to a point.
    pub fn nearest_s(&self, p: LatLon) -> f32 {
        let mut best = (f64::INFINITY, 0.0f32);
        for sm in &self.samples {
            let d = haversine_m(p, sm.pos);
            if d < best.0 {
                best = (d, sm.s_m);
            }
        }
        best.1
    }

    /// Sample index and fraction for a distance along the route.
    pub fn at(&self, s: f32) -> (usize, f32) {
        if self.samples.len() < 2 {
            return (0, 0.0);
        }
        let total = self.samples.last().map(|sm| sm.s_m).unwrap_or(0.0);
        if !s.is_finite() || s <= 0.0 {
            return (0, 0.0);
        }
        if s >= total {
            return (self.samples.len() - 2, 1.0);
        }
        let idx = self
            .samples
            .partition_point(|sm| sm.s_m <= s)
            .clamp(1, self.samples.len() - 1);
        let a = &self.samples[idx - 1];
        let b = &self.samples[idx];
        let span = (b.s_m - a.s_m).max(1e-6);
        (idx - 1, ((s - a.s_m) / span).clamp(0.0, 1.0))
    }

    /// Interpolated local position (x, rail level relative to the base, z)
    /// and elevation in metres at a distance along the route.
    pub fn local_at(&self, s: f32) -> (Vec2, f32) {
        let (i, f) = self.at(s);
        let n = self.samples.len();
        let (a, b) = (&self.samples[i], &self.samples[i + 1]);
        let span = (b.s_m - a.s_m).max(1e-6);
        let vec_tangent = |j: usize| -> Vec2 {
            if n < 2 {
                return Vec2::ZERO;
            } else if j == 0 {
                (self.samples[1].local - self.samples[0].local)
                    / (self.samples[1].s_m - self.samples[0].s_m).max(1e-6)
            } else if j + 1 == n {
                (self.samples[n - 1].local - self.samples[n - 2].local)
                    / (self.samples[n - 1].s_m - self.samples[n - 2].s_m).max(1e-6)
            } else {
                (self.samples[j + 1].local - self.samples[j - 1].local)
                    / (self.samples[j + 1].s_m - self.samples[j - 1].s_m).max(1e-6)
            }
        };
        let elev_tangent = |j: usize| -> f32 {
            if n < 2 {
                return 0.0;
            } else if j == 0 {
                ((self.samples[1].elev_m - self.samples[0].elev_m)
                    / (self.samples[1].s_m - self.samples[0].s_m).max(1e-6)) as f32
            } else if j + 1 == n {
                ((self.samples[n - 1].elev_m - self.samples[n - 2].elev_m)
                    / (self.samples[n - 1].s_m - self.samples[n - 2].s_m).max(1e-6))
                    as f32
            } else {
                ((self.samples[j + 1].elev_m - self.samples[j - 1].elev_m)
                    / (self.samples[j + 1].s_m - self.samples[j - 1].s_m).max(1e-6))
                    as f32
            }
        };
        let (u2, u3) = (f * f, f * f * f);
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + f;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let h11 = u3 - u2;
        let local = a.local * h00
            + vec_tangent(i) * (span * h10)
            + b.local * h01
            + vec_tangent(i + 1) * (span * h11);
        let elev = a.elev_m * h00
            + elev_tangent(i) * (span * h10)
            + b.elev_m * h01
            + elev_tangent(i + 1) * (span * h11);
        (local, elev - self.base_elev_m)
    }

    /// The structure (bridge, tunnel, cutting, embankment) at a distance
    /// along the route, if any.
    pub fn structure_at(&self, s: f32) -> Option<&AlignStructure> {
        self.structures.iter().find(|st| s >= st.s0 && s <= st.s1)
    }
}

fn wrap_angle(a: f32) -> f32 {
    let mut x = a;
    while x > std::f32::consts::PI {
        x -= std::f32::consts::TAU;
    }
    while x < -std::f32::consts::PI {
        x += std::f32::consts::TAU;
    }
    x
}

/// Resample a latitude/longitude polyline at an even spacing in metres.
pub fn resample_polyline(
    points: &[LatLon],
    step_m: f64,
) -> Result<(Vec<LatLon>, Vec<f64>, f64), String> {
    if points.len() < 2 {
        return Err("route has no geometry".to_string());
    }
    let mut cum = vec![0.0f64];
    for pair in points.windows(2) {
        cum.push(cum.last().unwrap() + haversine_m(pair[0], pair[1]));
    }
    let total = *cum.last().unwrap();
    if total < 1.0 {
        return Err("route is too short".to_string());
    }
    let count = (total / step_m).ceil().max(1.0) as usize;
    let mut out = Vec::with_capacity(count + 1);
    let mut s_out = Vec::with_capacity(count + 1);
    let mut seg = 0usize;
    for k in 0..=count {
        let s = (k as f64 * total / count as f64).min(total);
        while seg + 2 < points.len() && cum[seg + 1] < s {
            seg += 1;
        }
        let span = (cum[seg + 1] - cum[seg]).max(1e-9);
        let t = ((s - cum[seg]) / span).clamp(0.0, 1.0);
        let (a, b) = (points[seg], points[seg + 1]);
        out.push(LatLon::new(
            a.lat + (b.lat - a.lat) * t,
            a.lon + (b.lon - a.lon) * t,
        ));
        s_out.push(s);
    }
    Ok((out, s_out, total))
}

/// Median of a slice of heights, copying to keep the caller's order.
fn median_height(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) * 0.5
    }
}

/// Robust ground height from the DEM samples across the track bed. The
/// median rejects spikes from trees and buildings; when the median sits well
/// above the lower quartile, the lower quartile is used instead so a canopy
/// or roofs over more than half the samples do not lift the railway.
fn robust_cross_section(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let med = median_height(&values);
    if values.len() >= 4 {
        let q25 = values[(values.len() - 1) / 4];
        if med - q25 > DEM_SPIKE_SKEW_M {
            return q25;
        }
    }
    med
}

/// Build the profile target from the robust ground: a long along-route
/// median filter rejects a wood or village patch, then two light passes
/// straighten the small steps of the median without lifting a flat line.
fn vertical_profile_target(raw: &[f64], step: f64) -> Vec<f64> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    let half = ((PROFILE_ROBUST_HALF_WINDOW_M / step.max(1.0)).round() as usize).max(1);
    let mut target = Vec::with_capacity(n);
    for i in 0..n {
        let lo = i.saturating_sub(half);
        let hi = (i + half).min(n - 1);
        target.push(median_height(&raw[lo..=hi]));
    }
    let sh = ((PROFILE_SMOOTH_HALF_WINDOW_M / step.max(1.0)).round() as usize).max(1);
    for _ in 0..2 {
        let src = target.clone();
        for (i, t) in target.iter_mut().enumerate() {
            let lo = i.saturating_sub(sh);
            let hi = (i + sh).min(n - 1);
            let sum: f64 = src[lo..=hi].iter().sum();
            *t = sum / (hi - lo + 1) as f64;
        }
    }
    target
}

fn interpolate_profile(source_s: &[f64], source: &[f64], target_s: &[f32]) -> Vec<f64> {
    if source.len() < 2 || source_s.len() != source.len() {
        return vec![source.first().copied().unwrap_or(0.0); target_s.len()];
    }
    let mut source_index = 0usize;
    target_s
        .iter()
        .map(|&s| {
            let s = f64::from(s);
            while source_index + 1 < source_s.len() - 1 && source_s[source_index + 1] < s {
                source_index += 1;
            }
            let span = (source_s[source_index + 1] - source_s[source_index]).max(1e-6);
            let t = ((s - source_s[source_index]) / span).clamp(0.0, 1.0);
            source[source_index] + (source[source_index + 1] - source[source_index]) * t
        })
        .collect()
}

/// Solve the rail vertical profile: clamp the gradient to the hard limit and
/// smooth every change of gradient into a vertical curve. The result is a
/// smooth line: no step in gradient at any sample, link join or chunk edge.
fn solve_vertical_profile(target: &[f64], step: f64, max_grade_percent: f64) -> Vec<f64> {
    let n = target.len();
    if n < 2 {
        return target.to_vec();
    }
    let max_g = max_grade_percent / 100.0;
    let max_dg = MAX_GRADE_RATE_PERCENT_PER_M / 100.0 * step;
    let mut grades: Vec<f64> = (0..n - 1)
        .map(|i| (target[i + 1] - target[i]) / step)
        .collect();
    for _ in 0..64 {
        for g in &mut grades {
            *g = g.clamp(-max_g, max_g);
        }
        for i in 1..grades.len() {
            grades[i] = grades[i].clamp(grades[i - 1] - max_dg, grades[i - 1] + max_dg);
        }
        for i in (0..grades.len() - 1).rev() {
            grades[i] = grades[i].clamp(grades[i + 1] - max_dg, grades[i + 1] + max_dg);
        }
    }
    let mut elev = Vec::with_capacity(n);
    // Anchor the profile to the ground at the start of the route. Centring
    // the whole profile on the mean target lifts the start of the line high
    // above the valley floor whenever a later hill cannot be climbed at the
    // allowed gradient, which leaves the track on a high embankment for the
    // first kilometres. A fixed start datum keeps the rail on the ground there
    // and lets the gradient limit cut through the later hill instead.
    elev.push(target[0]);
    for g in &grades {
        elev.push(elev[elev.len() - 1] + g * step);
    }
    elev
}

/// Find runs where the robust DEM and the solved profile disagree by more
/// than the allowed amount. The rail is not bent to fit the DEM; the
/// disagreement is logged for the plan.
fn profile_disagreement_warnings(raw: &[f64], elev: &[f64], step: f64) -> Vec<String> {
    let n = raw.len().min(elev.len());
    let min_samples = ((PROFILE_DEM_DISAGREEMENT_RUN_M / step.max(1.0)).ceil() as usize).max(2);
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if (raw[i] - elev[i]).abs() <= PROFILE_DEM_DISAGREEMENT_M {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut worst = 0.0f64;
        let mut high_ground = false;
        while j < n && (raw[j] - elev[j]).abs() > PROFILE_DEM_DISAGREEMENT_M {
            let d = raw[j] - elev[j];
            if d.abs() > worst {
                worst = d.abs();
                high_ground = d > 0.0;
            }
            j += 1;
        }
        let count = j - i;
        if count >= min_samples || worst > PROFILE_DEM_DISAGREEMENT_M * 2.5 {
            out.push(format!(
                "DEM and rail profile disagree by {:.1} m (ground {} rail) from {:.0} to {:.0} m; kept the solved rail profile",
                worst,
                if high_ground { "above" } else { "below" },
                i as f64 * step,
                j as f64 * step
            ));
        }
        i = j;
    }
    out
}

/// Build the alignment of a route from its polyline and a ground height
/// function. The rail level follows the ground, smoothed and clamped to a
/// safe gradient so trains never see a cliff in the profile.
pub fn build_alignment(
    plan: &RoutePlan,
    corridor: &CorridorData,
    ground_height: impl FnMut(LatLon) -> Result<f32, String>,
) -> Result<Alignment, String> {
    build_alignment_with_os(plan, corridor, None, ground_height)
}

/// Build the alignment with optional OS rail lines. When OS rail data is
/// present the route follows the real OS rail line and its station
/// positions come from the OS Railway Stations layer.
pub fn build_alignment_with_os(
    plan: &RoutePlan,
    corridor: &CorridorData,
    os_rail: Option<&[super::os::OsLine]>,
    ground_height: impl FnMut(LatLon) -> Result<f32, String>,
) -> Result<Alignment, String> {
    build_alignment_with_os_progress(plan, corridor, os_rail, ground_height, |_, _| {})
}

pub fn build_alignment_with_os_progress(
    plan: &RoutePlan,
    corridor: &CorridorData,
    os_rail: Option<&[super::os::OsLine]>,
    mut ground_height: impl FnMut(LatLon) -> Result<f32, String>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Alignment, String> {
    // Automatic junction detection on the corridor rail ways, then turnout
    // geometry on the driven route. Without rail ways (tests) the plan is
    // used as-is.
    // Only lines in use take part in junction detection.
    let live: Vec<super::map_data::RailWay> = corridor
        .rail
        .ways
        .iter()
        .filter(|w| w.tags.is_live())
        .cloned()
        .collect();
    // OSM ways keep the bridge and tunnel tags even when OS or the Network
    // Rail Track Model supplies the track geometry.
    let structure_sources: Vec<super::map_data::RailWay> = if corridor.osm_live_ways.is_empty() {
        live.clone()
    } else {
        corridor.osm_live_ways.clone()
    };
    let base_points: Vec<LatLon> =
        match os_rail.and_then(|lines| super::os::snap_route_to_rail(&plan.points, lines)) {
            Some(points) => points,
            None => plan.points.clone(),
        };
    // Network Rail route geometry is already the fitted centreline of its
    // links. Do not rewrite it with OSM junction/turnout heuristics and do not
    // resample it coarser: every fitted route vertex is kept as an alignment
    // vertex, so track, ballast, rails, train and camera share one line.
    let nwr_route = !corridor.nwr_routed_way_ids.is_empty()
        || !corridor.nwr_switches.is_empty()
        || corridor
            .rail
            .ways
            .iter()
            .any(|w| w.tags.way_id <= -2_000_000);
    let route_points: Vec<LatLon> = if nwr_route || live.is_empty() {
        base_points
    } else {
        let mut detection = super::junction::detect(&live);
        // A 4-link NWR node is a diamond crossing: the links join there
        // without a switch curve.
        if !corridor.nwr_diamonds.is_empty() {
            detection.junctions.retain(|j| {
                corridor
                    .nwr_diamonds
                    .iter()
                    .all(|d| haversine_m(j.node, *d) > 2.0)
            });
        }
        super::turnout::apply_detection_to_route(&base_points, &detection)
    };
    let (points, s_vals, total) = if nwr_route {
        let origin = route_points[0];
        let locals: Vec<Vec2> = route_points.iter().map(|p| to_local(origin, *p)).collect();
        // Smooth the whole continuous NWR route as one run, across ordinary
        // link joins and switch nodes alike. Resampling with the shared
        // spline gives one tangent-continuous centre line for the rails,
        // the train path, terrain and features.
        let smooth = super::builder::resample_rail_line(&locals, 2.0);
        let mut smooth_points: Vec<LatLon> = Vec::new();
        if smooth.len() >= 2 {
            for (p, _, _) in &smooth {
                smooth_points.push(from_local(origin, *p));
            }
        } else {
            smooth_points = route_points.clone();
        }
        let out_locals: Vec<Vec2> = smooth_points.iter().map(|p| to_local(origin, *p)).collect();
        let mut s_vals = Vec::with_capacity(smooth_points.len());
        let mut acc = 0.0f32;
        s_vals.push(0.0);
        for w in out_locals.windows(2) {
            acc += w[0].distance(w[1]);
            s_vals.push(acc);
        }
        let total = acc as f64;
        (smooth_points, s_vals, total)
    } else {
        let (points, _, total) = resample_polyline(&route_points, ALIGN_STEP_M)?;
        let n = points.len();
        let step = total / (n - 1) as f64;
        let s_vals: Vec<f32> = (0..n).map(|i| (i as f64 * step) as f32).collect();
        (points, s_vals, total)
    };
    let step = total / (points.len() - 1) as f64;
    let n = points.len();
    let origin = points[0];
    let locals: Vec<Vec2> = points.iter().map(|p| to_local(origin, *p)).collect();

    // The rail profile needs ground data along the full route, but track
    // geometry can be much denser than the DEM. Sample robust cross-sections
    // at 100 m intervals, then interpolate before solving the full-resolution
    // profile so the track remains smooth without millions of DEM lookups.
    let mut ground_indices = vec![0usize];
    let mut next_ground_s = PROFILE_GROUND_SAMPLE_STEP_M;
    for (i, &s) in s_vals.iter().enumerate().take(n.saturating_sub(1)).skip(1) {
        if f64::from(s) >= next_ground_s {
            ground_indices.push(i);
            next_ground_s += PROFILE_GROUND_SAMPLE_STEP_M;
        }
    }
    if ground_indices.last().copied() != Some(n - 1) {
        ground_indices.push(n - 1);
    }
    let ground_s: Vec<f64> = ground_indices
        .iter()
        .map(|&i| f64::from(s_vals[i]))
        .collect();
    let ground_total = ground_indices.len();
    let mut sampled_ground = Vec::with_capacity(ground_total);
    progress(0, ground_total);
    for (sample_index, &i) in ground_indices.iter().enumerate() {
        let a = locals[i.saturating_sub(1)];
        let b = locals[(i + 1).min(n - 1)];
        let mut tangent = b - a;
        if tangent.length_squared() < 1e-6 {
            tangent = Vec2::Y;
        }
        let tangent = tangent.normalize();
        let right = Vec2::new(tangent.y, -tangent.x);
        let mut samples = Vec::with_capacity(DEM_CORRIDOR_OFFSETS_M.len());
        for off in DEM_CORRIDOR_OFFSETS_M {
            let q = from_local(origin, locals[i] + right * off as f32);
            samples.push(ground_height(q)? as f64);
        }
        sampled_ground.push(robust_cross_section(samples));
        let done = sample_index + 1;
        if done % 16 == 0 || done == ground_total {
            progress(done, ground_total);
        }
    }
    let raw_g = interpolate_profile(&ground_s, &sampled_ground, &s_vals);
    let ground_step = total / (ground_total - 1) as f64;
    let sampled_target = vertical_profile_target(&sampled_ground, ground_step);
    let ground_target = interpolate_profile(&ground_s, &sampled_target, &s_vals);
    let mut max_grade_percent = MAX_GRADE_PERCENT;
    let mut elevation_source = "a robust Copernicus DEM sample only".to_string();
    let target = if let Some(vp) = corridor
        .nwr_vertical
        .as_ref()
        .filter(|v| v.has_railway_data())
    {
        let out_len = vp.total_length_m.max(1e-6);
        let sample_at = |s: f32| -> (f64, bool) {
            let target_s = (s as f64 / total.max(1e-6) * out_len).clamp(0.0, out_len);
            let samples = &vp.samples;
            if samples.is_empty() {
                return (0.0, false);
            }
            if target_s <= samples[0].s_m {
                return (samples[0].rel_m, samples[0].from_railway);
            }
            for w in samples.windows(2) {
                if target_s <= w[1].s_m {
                    let span = (w[1].s_m - w[0].s_m).max(1e-9);
                    let t = ((target_s - w[0].s_m) / span).clamp(0.0, 1.0);
                    let rel = w[0].rel_m + (w[1].rel_m - w[0].rel_m) * t;
                    let rail = if t < 0.5 {
                        w[0].from_railway
                    } else {
                        w[1].from_railway
                    };
                    return (rel, rail);
                }
            }
            let last = samples.last().unwrap();
            (last.rel_m, last.from_railway)
        };
        let prof: Vec<(f64, bool)> = s_vals.iter().map(|&s| sample_at(s)).collect();
        let anchor = prof
            .iter()
            .enumerate()
            .find(|(_, (_, rail))| *rail)
            .map(|(i, (rel, _))| raw_g[i] - *rel)
            .unwrap_or(0.0);
        max_grade_percent = MAX_GRADE_PERCENT.max(vp.max_grade_percent * 1.05).min(10.0);
        elevation_source = format!(
            "Network Rail Track Gradient table ({}) with DEM ground fallback where a link has no gradient data",
            if vp.source.is_empty() {
                "gradient rows"
            } else {
                &vp.source
            }
        );
        prof.iter()
            .enumerate()
            .map(
                |(i, (rel, rail))| {
                    if *rail { anchor + *rel } else { raw_g[i] }
                },
            )
            .collect()
    } else {
        ground_target
    };
    let mut elev = solve_vertical_profile(&target, step, max_grade_percent);
    // Bridges and tunnels from the OSM tags of the ways on the route: the
    // rail runs straight from end to end of the structure instead of
    // following the valley or the hill, and a tagged bridge height lifts the
    // deck to at least that height above the lowest ground under it, with a
    // ramp at the safe gradient on each approach.
    let max_dy = max_grade_percent / 100.0 * step;
    let structures = apply_structures(&points, &structure_sources, &raw_g, &mut elev, step, max_dy);
    let mut profile_warnings = profile_disagreement_warnings(&raw_g, &elev, step);
    if let Some(vp) = corridor.nwr_vertical.as_ref() {
        let fallback = vp.fallback_length_m();
        if !vp.has_railway_data() {
            profile_warnings.push(format!(
                "no Network Rail gradient rows matched this route ({}); fell back to DEM ground height for all {:.0} m",
                if vp.source.is_empty() {
                    "no gradient table in the Track Model zip"
                } else {
                    &vp.source
                },
                vp.total_length_m
            ));
        } else if fallback > 1.0 || vp.fallback_links > 0 {
            profile_warnings.push(format!(
                "{} NWR link(s) have no gradient data; {} m ({:.0}%) of the rail profile fell back to DEM ground height",
                vp.fallback_links,
                fallback,
                if vp.total_length_m > 0.0 {
                    100.0 * fallback / vp.total_length_m
                } else {
                    0.0
                }
            ));
        }
    }
    for w in &profile_warnings {
        bevy::log::warn!("Open World rail profile: {w}");
    }
    bevy::log::info!(
        "Open World rail profile: {n} samples, gradient limit {:.1}% (1 in {:.0}), grade change limit {:.2}%/m (vertical curves at every change), elevation from {}; {} DEM/profile warning(s)",
        max_grade_percent,
        100.0 / max_grade_percent,
        MAX_GRADE_RATE_PERCENT_PER_M,
        elevation_source,
        profile_warnings.len()
    );
    // The track path starts at height zero and integrates the grade, so
    // the alignment height origin is the rail level at the start of the
    // route. Everything that asks for a world height (terrain, pads, water,
    // features) is then in the same frame as the track the train drives on.
    let base_elev_m = elev[0] as f32;

    // Heading from the local tangent.
    let mut heading = vec![0.0f32; n];
    for i in 0..n {
        let a = locals[i.saturating_sub(1)];
        let b = locals[(i + 1).min(n - 1)];
        let d = b - a;
        heading[i] = if d.length_squared() > 1e-6 {
            d.x.atan2(d.y)
        } else if i > 0 {
            heading[i - 1]
        } else {
            0.0
        };
    }
    // Curvature from the heading change, lightly smoothed.
    let mut curvature = vec![0.0f32; n];
    for i in 0..n {
        let a = i.saturating_sub(1);
        let b = (i + 1).min(n - 1);
        let ds = (s_vals[b] - s_vals[a]).abs().max(1e-6);
        curvature[i] = wrap_angle(heading[b] - heading[a]) / ds;
    }
    let cs = curvature.clone();
    for i in 0..n {
        let lo = i.saturating_sub(1);
        let hi = (i + 1).min(n - 1);
        curvature[i] = (cs[lo] + cs[i] * 2.0 + cs[hi]) / 4.0;
    }

    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        // The segment grade from this sample to the next one; the track path
        // uses the same segment grades so its rail top matches the profile.
        let grade_percent = if n >= 2 {
            let a = i.min(n - 2);
            let ds = (s_vals[a + 1] - s_vals[a]).abs().max(1e-4) as f64;
            ((elev[a + 1] - elev[a]) / ds * 100.0) as f32
        } else {
            0.0
        };
        samples.push(AlignSample {
            s_m: s_vals[i],
            pos: points[i],
            local: locals[i],
            elev_m: elev[i] as f32,
            heading: heading[i],
            curvature: curvature[i],
            grade_percent: grade_percent.clamp(-10.0, 10.0),
        });
    }

    // Stations on the corridor that sit next to the path, in travel order.
    let mut stations: Vec<(String, f32)> = Vec::new();
    for station in &corridor.rail.stations {
        let mut best = (f64::INFINITY, 0.0f32);
        for sm in &samples {
            let d = haversine_m(station.pos, sm.pos);
            if d < best.0 {
                best = (d, sm.s_m);
            }
        }
        if best.0 <= 300.0 {
            let dup = stations
                .iter()
                .any(|(n, s)| n == &station.name && (s - best.1).abs() < 400.0);
            if !dup {
                stations.push((station.name.clone(), best.1));
            }
        }
    }
    stations.sort_by(|a, b| a.1.total_cmp(&b.1));
    stations.dedup_by(|a, b| (a.1 - b.1).abs() < 250.0);

    let road_crossings = resolve_road_crossings(corridor, &samples, &raw_g, &mut ground_height);
    let ground_profile_m: Vec<f32> = raw_g
        .iter()
        .map(|h| (*h - base_elev_m as f64) as f32)
        .collect();

    Ok(Alignment {
        origin,
        base_elev_m,
        ground_profile_m,
        length_m: total as f32,
        samples,
        stations,
        electrified: plan.electrified,
        maxspeed_kmh: plan.maxspeed_kmh,
        structures,
        road_crossings,
        profile_warnings,
    })
}

/// Find every place where a road crosses the built route and decide which
/// level is on top: from the road and rail OSM tags when they say so, else
/// from the ground shape (rail on an embankment puts the road under it, rail
/// in a cutting puts the road over it).
fn resolve_road_crossings(
    corridor: &CorridorData,
    samples: &[AlignSample],
    raw_g: &[f64],
    ground_height: &mut impl FnMut(LatLon) -> Result<f32, String>,
) -> Vec<RoadCrossing> {
    use super::clearance;
    let mut out = Vec::new();
    if samples.len() < 2 || corridor.roads.is_empty() {
        return out;
    }
    let origin = samples[0].pos;
    let base = samples[0].elev_m;
    const CROSSING_CELL_M: f32 = 100.0;
    let cell = |p: Vec2| {
        (
            (p.x / CROSSING_CELL_M).floor() as i32,
            (p.y / CROSSING_CELL_M).floor() as i32,
        )
    };
    let mut rail_segments: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (index, pair) in samples.windows(2).enumerate() {
        let (a, b) = (pair[0].local, pair[1].local);
        let (min_x, max_x) = (a.x.min(b.x), a.x.max(b.x));
        let (min_y, max_y) = (a.y.min(b.y), a.y.max(b.y));
        let (min_cell_x, min_cell_y) = cell(Vec2::new(min_x, min_y));
        let (max_cell_x, max_cell_y) = cell(Vec2::new(max_x, max_y));
        for x in min_cell_x..=max_cell_x {
            for y in min_cell_y..=max_cell_y {
                rail_segments.entry((x, y)).or_default().push(index);
            }
        }
    }
    for road in &corridor.roads {
        if road.points.len() < 2 {
            continue;
        }
        let pts: Vec<Vec2> = road.points.iter().map(|p| to_local(origin, *p)).collect();
        let hw = road.width_m() * 0.5;
        let mut hits: Vec<(f32, Vec2, Vec2)> = Vec::new();
        for seg in pts.windows(2) {
            let (a, b) = (seg[0], seg[1]);
            let r = b - a;
            let rl = r.length();
            if rl < 1e-3 {
                continue;
            }
            let dir = r / rl;
            let (min_x, max_x) = (a.x.min(b.x), a.x.max(b.x));
            let (min_y, max_y) = (a.y.min(b.y), a.y.max(b.y));
            let (min_cell_x, min_cell_y) = cell(Vec2::new(min_x, min_y));
            let (max_cell_x, max_cell_y) = cell(Vec2::new(max_x, max_y));
            let mut candidates = Vec::new();
            for x in min_cell_x..=max_cell_x {
                for y in min_cell_y..=max_cell_y {
                    if let Some(indices) = rail_segments.get(&(x, y)) {
                        candidates.extend_from_slice(indices);
                    }
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
            for wi in candidates {
                let (p0, p1) = (&samples[wi], &samples[wi + 1]);
                let t = p1.local - p0.local;
                let denom = r.perp_dot(t);
                if denom.abs() < 1e-9 {
                    continue;
                }
                let diff = p0.local - a;
                let u = diff.perp_dot(t) / denom;
                let v = diff.perp_dot(r) / denom;
                if (-0.001..=1.001).contains(&u) && (-0.001..=1.001).contains(&v) {
                    let pos = a + r * u;
                    let s = p0.s_m + (p1.s_m - p0.s_m) * v.clamp(0.0, 1.0);
                    hits.push((s, pos, dir));
                }
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut dedup: Vec<(f32, Vec2, Vec2)> = Vec::new();
        for h in hits {
            if let Some(last) = dedup.last() {
                if (last.0 - h.0).abs() < 2.0 && last.1.distance(h.1) < 8.0 {
                    continue;
                }
            }
            dedup.push(h);
        }
        for (s, pos, dir) in dedup {
            // Nearest alignment sample for the rail level and raw ground.
            let mut bi = 0usize;
            let mut bd = f32::INFINITY;
            for (i, sm) in samples.iter().enumerate() {
                let d = (sm.s_m - s).abs();
                if d < bd {
                    bd = d;
                    bi = i;
                }
            }
            let sm = &samples[bi];
            let rail_abs = sm.elev_m;
            let raw = raw_g.get(bi).copied().unwrap_or(rail_abs as f64) as f32;
            let rail_y = rail_abs - base;
            // Ground beside the track at the crossing: this tells an
            // embankment (ground below the rail) from a cutting (ground
            // above the rail) even where the DEM at the track itself sits at
            // the embankment or cutting level.
            let tangent = Vec2::new(sm.heading.sin(), sm.heading.cos());
            let right = Vec2::new(tangent.y, -tangent.x);
            let side_dist = clearance::clearance_half_width() + 10.0;
            let mut side_sum = 0.0f32;
            let mut side_n = 0u32;
            for off in [-side_dist, side_dist] {
                let ll = from_local(origin, pos + right * off);
                if let Ok(h) = ground_height(ll) {
                    side_sum += h;
                    side_n += 1;
                }
            }
            let side = if side_n > 0 {
                side_sum / side_n as f32
            } else {
                raw
            };
            let ground_rel = side - base;
            let diff = rail_abs - side;
            let kind = if road.bridge || road.layer > 0 {
                RoadCrossingKind::Over
            } else if road.tunnel || road.layer < 0 {
                RoadCrossingKind::Under
            } else if diff > 1.2 {
                // Rail on an embankment: the road goes under it.
                RoadCrossingKind::Under
            } else if diff < -1.2 {
                // Rail in a cutting: the road goes over it.
                RoadCrossingKind::Over
            } else {
                RoadCrossingKind::AtGrade
            };
            let side_speed = dir.dot(right).abs().max(0.1);
            // On a skew the deck and its abutments are wider than the road
            // centre line, so the span must reach past the clearance zone by
            // the projected deck half-width as well as the road margin.
            let skew_extra = (hw + clearance::ROAD_PARAPET_THICK_M + 0.4) * dir.dot(tangent).abs();
            let mut half_span_m = ((clearance::clearance_half_width() + 2.0 + skew_extra)
                / side_speed)
                .clamp(4.0, 80.0);
            // The span must clear every live track centre line beside the
            // driven line too: parallel tracks, loops and sidings at the
            // crossing keep their ballast and their clearance under it. A
            // track point q is inside the span when the road point over it
            // (at the same distance along the road) lies inside the track
            // clearance zone: |along(q)| + sqrt(r^2 - perp(q)^2), where r is
            // the clearance half width plus a margin.
            let r = clearance::clearance_half_width() + 1.0;
            for w in &corridor.rail.ways {
                if !w.tags.is_live() || w.points.len() < 2 {
                    continue;
                }
                let wp: Vec<Vec2> = w.points.iter().map(|p| to_local(origin, *p)).collect();
                // Skip the way the route itself follows: it is not a second
                // track, so it must not stretch the span along a skew road.
                let own = wp.iter().any(|q| {
                    pos.distance(*q) < 15.0
                        && samples.windows(2).any(|sw| {
                            let a = sw[0].local;
                            let b = sw[1].local;
                            let ab = b - a;
                            let l2 = ab.length_squared();
                            let t = if l2 > 1e-9 {
                                ((*q - a).dot(ab) / l2).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            q.distance(a + ab * t) < 1.0
                        })
                });
                if own {
                    continue;
                }
                for seg in wp.windows(2) {
                    let (a, b) = (seg[0], seg[1]);
                    let len = a.distance(b);
                    if len < 1e-3 {
                        continue;
                    }
                    let n = ((len / 1.0).ceil() as usize).max(1);
                    for k in 0..=n {
                        let q = a.lerp(b, k as f32 / n as f32);
                        let rel = q - pos;
                        let along = rel.dot(dir).abs();
                        if along > 80.0 {
                            continue;
                        }
                        let perp = (rel - dir * rel.dot(dir)).length();
                        if perp >= r {
                            continue;
                        }
                        let ext = (r * r - perp * perp).sqrt();
                        half_span_m = half_span_m.max(along + ext);
                    }
                }
                half_span_m = half_span_m.min(120.0);
            }
            let clearance_m = road
                .height_m
                .map(|h| h.clamp(clearance::ROAD_BRIDGE_MIN_CLEARANCE_M, 60.0))
                .unwrap_or(clearance::ROAD_BRIDGE_MIN_CLEARANCE_M);
            let under_depth = clearance::TRACK_BED_DEPTH_M
                + clearance::UNDERPASS_SLAB_M
                + clearance::UNDERPASS_HEADROOM_M;
            let floor_y = (rail_y - under_depth).min(ground_rel);
            out.push(RoadCrossing {
                road_id: road.id,
                kind,
                s,
                pos,
                dir,
                rail_y,
                clearance_m,
                floor_y,
                half_span_m,
                road_half_width: hw,
            });
        }
    }
    out
}

/// Add the road crossings from a newly fetched corridor chunk to an
/// existing alignment. The track profile stays as built; only the crossing
/// records for the new roads are added.
#[allow(dead_code)]
pub(crate) fn extend_road_crossings(
    alignment: &mut Alignment,
    corridor: &CorridorData,
    dem: &mut super::dem::DemCache,
) {
    if corridor.roads.is_empty() || alignment.samples.len() < 2 {
        return;
    }
    let raw_g: Vec<f64> = alignment.samples.iter().map(|s| s.elev_m as f64).collect();
    let base = alignment.base_elev_m;
    let mut ground = |p: LatLon| -> Result<f32, String> {
        let h = super::mesh::dem_ground(dem, p.lat, p.lon)
            .ok_or_else(|| "no DEM ground".to_string())?;
        Ok(h + base)
    };
    let found = resolve_road_crossings(corridor, &alignment.samples, &raw_g, &mut ground);
    let ids: std::collections::HashSet<i64> = corridor.roads.iter().map(|r| r.id).collect();
    alignment
        .road_crossings
        .retain(|c| !ids.contains(&c.road_id));
    alignment.road_crossings.extend(found);
}

fn dist_point_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_squared();
    let t = if l2 > 1e-9 {
        ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Find the bridges, tunnels, cuttings and embankments along the route from
/// the OSM tags of the live drivable ways, then set the rail level across a
/// bridge or tunnel to a straight line between the two ends. Open ends of a
/// tunnel way become a cutting into the hill: the tunnel itself runs from
/// portal to portal where the ground covers the bore.
fn apply_structures(
    points: &[LatLon],
    ways: &[super::map_data::RailWay],
    raw_g: &[f64],
    elev: &mut Vec<f64>,
    step: f64,
    max_dy: f64,
) -> Vec<AlignStructure> {
    let n = points.len();
    let mut out = Vec::new();
    if n < 3 {
        return out;
    }
    let origin = points[0];
    let tagged: Vec<(usize, Vec<Vec2>)> = ways
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            let t = &w.tags;
            w.points.len() >= 2
                && t.is_drivable()
                && (t.is_bridge() || t.is_tunnel() || t.cutting || t.embankment)
        })
        .map(|(i, w)| {
            (
                i,
                w.points
                    .iter()
                    .map(|p| to_local(origin, *p))
                    .collect::<Vec<Vec2>>(),
            )
        })
        .collect();
    if tagged.is_empty() {
        return out;
    }
    // Which tagged way each sample lies on (nearest within reach; a tunnel
    // or bridge wins a tie with a plain cutting or embankment).
    let mut hit: Vec<Option<usize>> = vec![None; n];
    for (i, p) in points.iter().enumerate() {
        let p = to_local(origin, *p);
        let mut best: Option<(f32, usize)> = None;
        for (wi, pts) in &tagged {
            let mut d = f32::INFINITY;
            for seg in pts.windows(2) {
                d = d.min(dist_point_segment(p, seg[0], seg[1]));
            }
            if d > STRUCTURE_MATCH_M {
                continue;
            }
            let t = &ways[*wi].tags;
            let rank = if t.is_tunnel() {
                0.0
            } else if t.is_bridge() {
                1.0
            } else {
                2.0
            };
            let score = d + rank;
            if best.map(|(bd, _)| score < bd).unwrap_or(true) {
                best = Some((score, *wi));
            }
        }
        hit[i] = best.map(|(_, wi)| wi);
    }
    // Runs of samples on one tagged way.
    struct Run {
        i: usize,
        j: usize,
        way: usize,
        kind: AlignStructureKind,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut i = 0usize;
    while i < n {
        let Some(wi) = hit[i] else {
            i += 1;
            continue;
        };
        let mut j = i;
        while j + 1 < n && hit[j + 1] == Some(wi) {
            j += 1;
        }
        let t = &ways[wi].tags;
        let kind = if t.is_tunnel() {
            AlignStructureKind::Tunnel
        } else if t.is_bridge() {
            AlignStructureKind::Bridge
        } else if t.cutting {
            AlignStructureKind::Cutting
        } else {
            AlignStructureKind::Embankment
        };
        runs.push(Run {
            i,
            j,
            way: wi,
            kind,
        });
        i = j + 1;
    }
    // Pass 1: rail level straight from end to end across every bridge and
    // tunnel; mark those samples so a ramp cannot change them later.
    let mut on_structure = vec![false; n];
    for r in &runs {
        if r.j > r.i
            && matches!(
                r.kind,
                AlignStructureKind::Bridge | AlignStructureKind::Tunnel
            )
        {
            let (a, b) = (elev[r.i], elev[r.j]);
            for k in r.i..=r.j {
                let f = (k - r.i) as f64 / (r.j - r.i) as f64;
                elev[k] = a + (b - a) * f;
                on_structure[k] = true;
            }
        }
    }
    // Pass 2: build the structure list. A tagged bridge height lifts its
    // deck to at least that far above the lowest ground under the span, and
    // a ramp at the safe gradient carries the line up to it on both sides
    // (the ramp never changes a bridge or tunnel span).
    for r in &runs {
        let t = &ways[r.way].tags;
        let (i, j) = (r.i, r.j);
        // A run of one sample is a structure shorter than the sample step:
        // it gets half a step on each side.
        let (s0, s1) = if j > i {
            (i as f64 * step, j as f64 * step)
        } else {
            ((i as f64 - 0.5) * step, (i as f64 + 0.5) * step)
        };
        match r.kind {
            AlignStructureKind::Bridge => {
                let mut height_m = 0.0f32;
                if j > i {
                    let valley_low = (i..=j).map(|k| raw_g[k]).fold(f64::INFINITY, f64::min);
                    let mut lift = 0.0f64;
                    if let Some(h) = t.height_m {
                        // Clamped to a sane range: 2.5 to 60 m.
                        let target = valley_low + h.clamp(2.5, 60.0) as f64 + 0.4;
                        let cur = (i..=j).map(|k| elev[k]).fold(f64::INFINITY, f64::min);
                        if cur < target {
                            lift = (target - cur).min(45.0);
                        }
                    }
                    if lift > 0.0 {
                        for k in i..=j {
                            elev[k] += lift;
                        }
                        for (end, dir) in [(i, -1isize), (j, 1isize)] {
                            let e = elev[end];
                            let mut k = 1isize;
                            while k <= 400 {
                                let Some(idx) = end.checked_add_signed(dir * k) else {
                                    break;
                                };
                                if idx >= n || on_structure[idx] {
                                    break;
                                }
                                let want = e - k as f64 * max_dy;
                                if want <= elev[idx] {
                                    break;
                                }
                                elev[idx] = want;
                                k += 1;
                            }
                        }
                    }
                    height_m = (i..=j)
                        .map(|k| (elev[k] - raw_g[k]) as f32)
                        .fold(0.0f32, f32::max)
                        .clamp(0.0, 80.0);
                    if let Some(h) = t.height_m {
                        height_m = height_m.max(h.clamp(2.5, 60.0));
                    }
                }
                out.push(AlignStructure {
                    kind: r.kind,
                    s0: s0 as f32,
                    s1: s1 as f32,
                    height_m,
                    name: t.name.clone(),
                });
            }
            AlignStructureKind::Tunnel => {
                // Portal to portal where the hill covers the bore: rail level
                // plus the bore apex and roof cover. The open ends of the way
                // are a cutting into the hill.
                if j > i {
                    let covered = |k: usize| raw_g[k] >= elev[k] + TUNNEL_PORTAL_COVER_M;
                    let first = (i..=j).find(|&k| covered(k));
                    let last = (i..=j).rev().find(|&k| covered(k));
                    if let (Some(a), Some(b)) = (first, last) {
                        if b > a {
                            let ts0 = (a as f64 * step) as f32;
                            let ts1 = (b as f64 * step) as f32;
                            out.push(AlignStructure {
                                kind: r.kind,
                                s0: ts0,
                                s1: ts1,
                                height_m: 0.0,
                                name: t.name.clone(),
                            });
                            if a > i {
                                out.push(AlignStructure {
                                    kind: AlignStructureKind::Cutting,
                                    s0: (i as f64 * step) as f32,
                                    s1: ts0,
                                    height_m: 0.0,
                                    name: String::new(),
                                });
                            }
                            if b < j {
                                out.push(AlignStructure {
                                    kind: AlignStructureKind::Cutting,
                                    s0: ts1,
                                    s1: (j as f64 * step) as f32,
                                    height_m: 0.0,
                                    name: String::new(),
                                });
                            }
                        }
                    }
                }
            }
            _ => out.push(AlignStructure {
                kind: r.kind,
                s0: s0 as f32,
                s1: s1 as f32,
                height_m: 0.0,
                name: String::new(),
            }),
        }
    }
    out.sort_by(|a, b| a.s0.total_cmp(&b.s0));
    out
}

/// Build the game `TrackPath` of an alignment. The route line limit comes
/// from the OSM maxspeed tag when present, else 120 km/h.
pub fn track_from_alignment(
    alignment: &Alignment,
    name: &str,
    description: &str,
) -> Result<TrackPath, String> {
    let n = alignment.samples.len();
    if n < 2 {
        return Err("alignment is too short".to_string());
    }
    let mut segments: Vec<(String, f32, f32, f32)> = Vec::with_capacity(n - 1);
    let mut stations: Vec<RouteStation> = Vec::new();
    for i in 0..n - 1 {
        let a = &alignment.samples[i];
        let b = &alignment.samples[i + 1];
        let len = (b.s_m - a.s_m).max(0.05);
        let curvature = (a.curvature + b.curvature) * 0.5;
        // Exact segment grade from the solved profile, so the rail top on the
        // game track matches the alignment and the terrain conforms to it.
        let grade = ((b.elev_m - a.elev_m) / len * 100.0).clamp(-20.0, 20.0);
        segments.push((format!("OpenWorld {}", i + 1), len, curvature, grade));
    }
    let line_kmh = alignment
        .maxspeed_kmh
        .map(|v| v.clamp(20.0, 200.0) as f32)
        .unwrap_or(120.0);
    for (station_name, s) in &alignment.stations {
        stations.push(RouteStation {
            name: station_name.clone(),
            at_m: *s,
        });
    }
    let limits: Vec<SpeedLimit> = Vec::new();
    // Start the track at the true heading of the line: the alignment, the
    // terrain heights and the map features all live in that frame, and the
    // track path starts at heading 0 unless it is told otherwise.
    let start_heading = alignment.samples.first().map(|s| s.heading).unwrap_or(0.0);
    let mut track = TrackPath::from_parts_profile_heading(
        name.to_string(),
        description.to_string(),
        segments,
        line_kmh,
        limits,
        stations,
        start_heading,
    )?;
    let verts: Vec<(f32, Vec3, f32, f32, f32)> = alignment
        .samples
        .iter()
        .map(|sm| {
            (
                sm.s_m,
                Vec3::new(sm.local.x, sm.elev_m - alignment.base_elev_m, sm.local.y),
                sm.heading,
                sm.curvature,
                sm.grade_percent,
            )
        })
        .collect();
    track.use_alignment_polyline(&verts);
    track.electrified = alignment.electrified;
    track.max_line_voltage = if alignment.electrified { 25_000.0 } else { 0.0 };
    Ok(track)
}

/// Ground height from the DEM cache with a clear error message.
pub fn dem_height(dem: &mut DemCache, p: LatLon) -> Result<f32, String> {
    dem.height(p.lat, p.lon)
        .map_err(|e| format!("DEM height at {:.5}, {:.5}: {e}", p.lat, p.lon))
}
