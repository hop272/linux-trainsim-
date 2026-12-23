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
        let step = ALIGN_STEP_M as f32;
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
    let route_points: Vec<LatLon> = if live.is_empty() {
        plan.points.clone()
    } else {
        let detection = super::junction::detect(&live);
        super::turnout::apply_detection_to_route(&plan.points, &detection)
    };
    let (points, _, total) = resample_polyline(&route_points, ALIGN_STEP_M)?;
    let step = total / (points.len() - 1) as f64;
    let n = points.len();

    // Ground height at each sample.
    let mut elev: Vec<f64> = Vec::with_capacity(n);
    for p in &points {
        elev.push(ground_height(*p)? as f64);
    }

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
    })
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
