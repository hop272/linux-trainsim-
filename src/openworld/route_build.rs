//! Turns a planned Open World route into a railway alignment and a game
//! `TrackPath`: real OSM geometry, ground height from the Copernicus DEM,
//! smoothed into a drivable rail profile with a safe gradient.

use bevy::math::Vec2;
use bevy::prelude::Resource;

use super::LatLon;
use super::corridor::CorridorData;
use super::dem::DemCache;
use super::graph::RoutePlan;
use super::map_data::haversine_m;
use crate::route::{SpeedLimit, Station as RouteStation, TrackPath};

/// Spacing of the alignment samples in metres.
pub const ALIGN_STEP_M: f64 = 20.0;
/// Highest gradient allowed in the built rail profile, in percent.
pub const MAX_GRADE_PERCENT: f64 = 2.5;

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

/// The built rail alignment of a route.
#[derive(Debug, Clone, Resource)]
pub struct Alignment {
    pub origin: LatLon,
    /// World origin height: the rail level at the start of the route, the
    /// vertical datum of the track path.
    pub base_elev_m: f32,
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
}

impl Alignment {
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
        // Samples are evenly spaced along the route; the last interval can
        // be a little shorter than the rest.
        let step = (self.samples[1].s_m - self.samples[0].s_m).max(1e-3);
        let t = (s.max(0.0) / step).min((self.samples.len() - 1) as f32);
        let i = (t.floor() as usize).min(self.samples.len() - 2);
        (i, t - i as f32)
    }

    /// Interpolated local position (x, rail level relative to the base, z)
    /// and elevation in metres at a distance along the route.
    pub fn local_at(&self, s: f32) -> (Vec2, f32) {
        let (i, f) = self.at(s);
        let (a, b) = (&self.samples[i], &self.samples[i + 1]);
        let local = a.local.lerp(b.local, f);
        let elev = a.elev_m + (b.elev_m - a.elev_m) * f;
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
    mut ground_height: impl FnMut(LatLon) -> Result<f32, String>,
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
    let route_points: Vec<LatLon> = if live.is_empty() {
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
    let (points, _, total) = resample_polyline(&route_points, ALIGN_STEP_M)?;
    let step = total / (points.len() - 1) as f64;
    let n = points.len();

    // Ground height at each sample.
    let mut raw_g: Vec<f64> = Vec::with_capacity(n);
    for p in &points {
        raw_g.push(ground_height(*p)? as f64);
    }
    let mut elev = raw_g.clone();

    // Smooth the profile (moving average, three passes, window about 400 m):
    // a real line bridges a river or a small valley instead of dipping into
    // it, and a rail profile is gentle over hundreds of metres.
    let half = (130.0 / step.max(1.0)).round() as isize;
    let half = half.clamp(1, 40) as usize;
    for _ in 0..3 {
        let src = elev.clone();
        for i in 0..n {
            let lo = i.saturating_sub(half);
            let hi = (i + half).min(n - 1);
            let sum: f64 = src[lo..=hi].iter().sum();
            elev[i] = sum / (hi - lo + 1) as f64;
        }
    }
    // Bridges and tunnels from the OSM tags of the ways on the route: the
    // rail runs straight from end to end of the structure instead of
    // following the valley or the hill, and a tagged bridge height lifts the
    // deck to at least that height above the lowest ground under it.
    // Clamp the gradient: forward pass limits climbs, backward limits drops.
    let max_dy = MAX_GRADE_PERCENT / 100.0 * step;
    for i in 1..n {
        let hi = elev[i - 1] + max_dy;
        let lo = elev[i - 1] - max_dy;
        elev[i] = elev[i].clamp(lo, hi);
    }
    for i in (0..n - 1).rev() {
        let hi = elev[i + 1] + max_dy;
        let lo = elev[i + 1] - max_dy;
        elev[i] = elev[i].clamp(lo, hi);
    }
    // Bridges and tunnels from the OSM tags of the ways on the route: the
    // rail runs straight from end to end of the structure instead of
    // following the valley or the hill, and a tagged bridge height lifts the
    // deck to at least that height above the lowest ground under it, with a
    // ramp at the safe gradient on each approach.
    let structures = apply_structures(&points, &structure_sources, &raw_g, &mut elev, step, max_dy);

    let origin = points[0];
    // The track path starts at height zero and integrates the grade, so
    // the alignment height origin is the rail level at the start of the
    // route. Everything that asks for a world height (terrain, pads, water,
    // features) is then in the same frame as the track the train drives on.
    let base_elev_m = elev[0] as f32;
    let locals: Vec<Vec2> = points.iter().map(|p| to_local(origin, *p)).collect();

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
        let ds = ((b - a) as f64 * step).max(1e-6) as f32;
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
        let a = i.saturating_sub(1);
        let b = (i + 1).min(n - 1);
        let ds = ((b - a) as f64 * step).max(1e-6);
        let grade_percent = ((elev[b] - elev[a]) / ds * 100.0) as f32;
        samples.push(AlignSample {
            s_m: (i as f64 * step) as f32,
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

    Ok(Alignment {
        origin,
        base_elev_m,
        length_m: total as f32,
        samples,
        stations,
        electrified: plan.electrified,
        maxspeed_kmh: plan.maxspeed_kmh,
        structures,
    })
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
        let grade = (a.grade_percent + b.grade_percent) * 0.5;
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
    track.electrified = alignment.electrified;
    track.max_line_voltage = if alignment.electrified { 25_000.0 } else { 0.0 };
    Ok(track)
}

/// Ground height from the DEM cache with a clear error message.
pub fn dem_height(dem: &mut DemCache, p: LatLon) -> Result<f32, String> {
    dem.height(p.lat, p.lon)
        .map_err(|e| format!("DEM height at {:.5}, {:.5}: {e}", p.lat, p.lon))
}
