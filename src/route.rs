//! Route data and the track centre line.
//!
//! The route is read from `assets/route.ron` at compile time, so the binary
//! always contains exactly the route that is in the repository.

use bevy::{
    log::error,
    prelude::{Resource, Vec3},
};
use serde::Deserialize;
use std::path::PathBuf;

pub const ROUTE_RON: &str = include_str!("../assets/route.ron");
pub const PENNINE_RON: &str = include_str!("../assets/routes/pennine.ron");

/// Where a route comes from.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum RouteSource {
    /// RON route data compiled into the binary.
    Builtin(&'static str),
    /// An OpenRails / MSTS route folder on disk.
    OpenRails(PathBuf),
}

#[derive(Debug, Clone)]
pub struct RouteInfo {
    pub name: String,
    pub description: String,
    pub source: RouteSource,
}

/// All routes the player can pick in the menu.
#[derive(Resource, Debug, Clone)]
pub struct RouteCatalog {
    pub routes: Vec<RouteInfo>,
}

impl RouteCatalog {
    pub fn builtin() -> Self {
        let mut routes = Vec::new();
        for ron in [ROUTE_RON, PENNINE_RON] {
            match TrackPath::from_ron(ron) {
                Ok(track) => routes.push(RouteInfo {
                    name: track.name,
                    description: track.description,
                    source: RouteSource::Builtin(ron),
                }),
                Err(error) => error!("Built-in route is invalid: {error}"),
            }
        }
        let mut catalog = Self { routes };
        // Ship a small self-made OpenRails sample route when the game is run
        // from the repository (or next to its assets folder).
        catalog.add_openrails(std::path::Path::new("assets/openrails/SampleLine"));
        catalog
    }

    /// Add OpenRails routes from a route folder or a folder of routes.
    /// Returns how many routes were added.
    pub fn add_openrails(&mut self, folder: &std::path::Path) -> usize {
        let mut added = 0;
        for path in crate::openrails::scan_routes(folder) {
            if self.routes.iter().any(|route| {
                matches!(&route.source, RouteSource::OpenRails(existing) if *existing == path)
            }) {
                continue;
            }
            match crate::openrails::route_info(&path) {
                Ok(info) => {
                    self.routes.push(RouteInfo {
                        name: info.name,
                        description: info.description,
                        source: RouteSource::OpenRails(path),
                    });
                    added += 1;
                }
                Err(error) => {
                    bevy::log::warn!("Skipping OpenRails folder {}: {error}", path.display());
                }
            }
        }
        added
    }

    /// Build the track for a route chosen by index.
    pub fn load_track(&self, index: usize) -> Result<TrackPath, String> {
        let info = self
            .routes
            .get(index)
            .or_else(|| self.routes.first())
            .ok_or_else(|| "no routes are available".to_string())?;
        match &info.source {
            RouteSource::Builtin(ron) => TrackPath::from_ron(ron),
            RouteSource::OpenRails(folder) => crate::openrails::load_route_track(folder),
        }
    }
}

/// Distance between baked centre-line samples. The real step is rounded down
/// a little so that the samples cover the whole route evenly.
const SAMPLE_SPACING_M: f32 = 2.0;

/// Speed limit used when a route file does not give one, in km/h.
pub const DEFAULT_LIMIT_KMH: f32 = 100.0;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteFile {
    name: String,
    #[serde(default)]
    description: String,
    segments: Vec<SegmentFile>,
    /// Line speed limit for the whole route, in km/h.
    #[serde(default = "default_limit_kmh")]
    speed_limit_kmh: f32,
    /// Speed limit changes along the route (lineside speed signs).
    #[serde(default)]
    speed_limits: Vec<SpeedLimitFile>,
    /// Named places along the route, used for the free camera jump key.
    #[serde(default)]
    stations: Vec<StationFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpeedLimitFile {
    at_m: f32,
    limit_kmh: f32,
    #[serde(default)]
    label: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationFile {
    name: String,
    at_m: f32,
}

fn default_limit_kmh() -> f32 {
    DEFAULT_LIMIT_KMH
}

/// A speed limit zone that starts at `at_m` metres along the route.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedLimit {
    pub at_m: f32,
    pub limit_kmh: f32,
    pub label: String,
}

/// A named place along the route.
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub name: String,
    pub at_m: f32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SegmentFile {
    name: String,
    length_m: f32,
    curve: Curve,
    grade_percent: f32,
}

/// Horizontal alignment of a segment.
#[derive(Debug, Clone, Copy, Deserialize)]
pub enum Curve {
    Straight,
    Left { radius_m: f32 },
    Right { radius_m: f32 },
}

impl Curve {
    /// Signed curvature in radians per metre. Positive turns left.
    fn curvature(self) -> Result<f32, String> {
        match self {
            Curve::Straight => Ok(0.0),
            Curve::Left { radius_m } => {
                if radius_m.is_finite() && radius_m > 0.0 {
                    Ok(1.0 / radius_m)
                } else {
                    Err(format!("left curve radius must be > 0, got {radius_m}"))
                }
            }
            Curve::Right { radius_m } => {
                if radius_m.is_finite() && radius_m > 0.0 {
                    Ok(-1.0 / radius_m)
                } else {
                    Err(format!("right curve radius must be > 0, got {radius_m}"))
                }
            }
        }
    }
}

/// One point on the track centre line.
///
/// `position.y` is the top of the rails at this point. `heading` is the angle
/// of the forward direction from +Z towards +X (positive is a left turn).
#[derive(Debug, Clone, Copy)]
pub struct TrackSample {
    pub position: Vec3,
    pub heading: f32,
    pub grade_percent: f32,
    pub curvature: f32,
}

impl TrackSample {
    /// Unit vector to the right of the direction of travel.
    pub fn right(&self) -> Vec3 {
        Vec3::new(-self.heading.cos(), 0.0, self.heading.sin())
    }
}

/// The baked track centre line of the route.
#[derive(Debug, Resource)]
pub struct TrackPath {
    pub name: String,
    pub description: String,
    pub length: f32,
    pub step_len: f32,
    /// Line speed limit from the route file, in km/h.
    pub default_limit_kmh: f32,
    /// Speed limit zones sorted by `at_m`. The first one starts at 0 m.
    pub speed_limits: Vec<SpeedLimit>,
    /// Named stations sorted by `at_m`.
    pub stations: Vec<Station>,
    steps: Vec<TrackSample>,
    segment_ends: Vec<f32>,
    segment_names: Vec<String>,
}

impl TrackPath {
    /// Build the track from the route file in the repository.
    pub fn load_default() -> Result<Self, String> {
        Self::from_ron(ROUTE_RON)
    }

    /// Parse RON route data and bake it into evenly spaced samples.
    pub fn from_ron(source: &str) -> Result<Self, String> {
        let file: RouteFile =
            ron::from_str(source).map_err(|e| format!("route data is not valid RON: {e}"))?;
        if file.segments.is_empty() {
            return Err("route has no segments".to_string());
        }
        let mut parts = Vec::with_capacity(file.segments.len());
        for segment in &file.segments {
            let curvature = segment
                .curve
                .curvature()
                .map_err(|e| format!("segment '{}': {e}", segment.name))?;
            parts.push((
                segment.name.clone(),
                segment.length_m,
                curvature,
                segment.grade_percent,
            ));
        }
        let default_limit = file.speed_limit_kmh;
        if !default_limit.is_finite() || default_limit <= 0.0 {
            return Err(format!("speed_limit_kmh must be > 0, got {default_limit}"));
        }
        let mut limits = Vec::with_capacity(file.speed_limits.len());
        for limit in &file.speed_limits {
            if !limit.at_m.is_finite() || limit.at_m < 0.0 {
                return Err(format!("speed limit at_m must be >= 0, got {}", limit.at_m));
            }
            if !limit.limit_kmh.is_finite() || limit.limit_kmh <= 0.0 {
                return Err(format!("speed limit must be > 0, got {}", limit.limit_kmh));
            }
            limits.push(SpeedLimit {
                at_m: limit.at_m,
                limit_kmh: limit.limit_kmh,
                label: limit.label.clone(),
            });
        }
        let mut stations = Vec::with_capacity(file.stations.len());
        for station in &file.stations {
            if !station.at_m.is_finite() || station.at_m < 0.0 {
                return Err(format!(
                    "station '{}': at_m must be >= 0, got {}",
                    station.name, station.at_m
                ));
            }
            stations.push(Station {
                name: station.name.clone(),
                at_m: station.at_m,
            });
        }
        Self::from_parts_profile(
            file.name,
            file.description,
            parts,
            default_limit,
            limits,
            stations,
        )
    }

    /// Build a track from plain pieces: `(name, length_m, curvature, grade_percent)`.
    /// Positive curvature turns left. Uses the default line limit and no
    /// stations.
    pub fn from_parts(
        name: String,
        description: String,
        segments: Vec<(String, f32, f32, f32)>,
    ) -> Result<Self, String> {
        Self::from_parts_profile(
            name,
            description,
            segments,
            DEFAULT_LIMIT_KMH,
            Vec::new(),
            Vec::new(),
        )
    }

    /// Like `from_parts`, with speed limit zones and stations.
    pub fn from_parts_profile(
        name: String,
        description: String,
        segments: Vec<(String, f32, f32, f32)>,
        default_limit_kmh: f32,
        mut speed_limits: Vec<SpeedLimit>,
        mut stations: Vec<Station>,
    ) -> Result<Self, String> {
        if segments.is_empty() {
            return Err("route has no segments".to_string());
        }

        // Start state of every segment: position, heading, elevation, curvature.
        let mut starts: Vec<(Vec3, f32, f32, f32)> = Vec::with_capacity(segments.len());
        let mut segment_ends = Vec::with_capacity(segments.len());
        let mut segment_names = Vec::with_capacity(segments.len());
        let mut position = Vec3::ZERO;
        let mut heading = 0.0;
        let mut elevation = 0.0;
        let mut total = 0.0;

        for (segment_name, length_m, curvature, grade_percent) in &segments {
            let (length_m, curvature, grade_percent) = (*length_m, *curvature, *grade_percent);
            if !length_m.is_finite() || length_m <= 0.0 {
                return Err(format!(
                    "segment '{segment_name}': length_m must be > 0, got {length_m}"
                ));
            }
            if !grade_percent.is_finite() || grade_percent.abs() > 20.0 {
                return Err(format!(
                    "segment '{segment_name}': grade_percent must be between -20 and 20, got {grade_percent}"
                ));
            }
            if !curvature.is_finite() {
                return Err(format!("segment '{segment_name}': curvature is not valid"));
            }
            starts.push((position, heading, elevation, curvature));
            let (next_position, next_heading, next_elevation) = advance(
                position,
                heading,
                elevation,
                curvature,
                grade_percent,
                length_m,
            );
            position = next_position;
            heading = next_heading;
            elevation = next_elevation;
            total += length_m;
            segment_ends.push(total);
            segment_names.push(segment_name.clone());
        }

        if !total.is_finite() || total <= 0.0 {
            return Err("route length is not valid".to_string());
        }

        let sample_count = ((total / SAMPLE_SPACING_M).ceil() as usize).max(1);
        let step_len = total / sample_count as f32;
        let mut steps = Vec::with_capacity(sample_count + 1);
        let mut segment_index = 0;

        for sample_index in 0..=sample_count {
            let s = sample_index as f32 * step_len;
            while segment_index + 1 < segments.len() && s >= segment_ends[segment_index] - 1e-4 {
                segment_index += 1;
            }
            let segment_start_s = if segment_index == 0 {
                0.0
            } else {
                segment_ends[segment_index - 1]
            };
            let (segment_name, length_m, curvature, grade_percent) = &segments[segment_index];
            let (length_m, curvature, grade_percent) = (*length_m, *curvature, *grade_percent);
            let _ = segment_name;
            let (start_position, start_heading, start_elevation, _) = starts[segment_index];
            let distance_in_segment = (s - segment_start_s).clamp(0.0, length_m);
            let (p, h, y) = advance(
                start_position,
                start_heading,
                start_elevation,
                curvature,
                grade_percent,
                distance_in_segment,
            );
            steps.push(TrackSample {
                position: Vec3::new(p.x, y, p.z),
                heading: h,
                grade_percent,
                curvature,
            });
        }

        // Speed limit zones: sorted, clamped to the line, starting at 0 m.
        speed_limits.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
        for limit in &mut speed_limits {
            limit.at_m = limit.at_m.clamp(0.0, total);
        }
        let mut merged: Vec<SpeedLimit> = Vec::new();
        for limit in speed_limits {
            if let Some(last) = merged.last_mut() {
                if (last.at_m - limit.at_m).abs() < 0.5 {
                    *last = limit;
                    continue;
                }
            }
            merged.push(limit);
        }
        if merged.first().is_none_or(|first| first.at_m > 0.5) {
            merged.insert(
                0,
                SpeedLimit {
                    at_m: 0.0,
                    limit_kmh: default_limit_kmh,
                    label: "Line limit".to_string(),
                },
            );
        } else {
            merged[0].at_m = 0.0;
        }
        stations.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
        for station in &mut stations {
            station.at_m = station.at_m.clamp(0.0, total);
        }
        stations.dedup_by(|a, b| (a.at_m - b.at_m).abs() < 1.0);

        Ok(Self {
            name,
            description,
            length: total,
            step_len,
            default_limit_kmh,
            speed_limits: merged,
            stations,
            steps,
            segment_ends,
            segment_names,
        })
    }

    /// Speed limit zone that applies at distance `s` along the route.
    pub fn speed_limit_at(&self, s: f32) -> &SpeedLimit {
        let mut current = &self.speed_limits[0];
        for limit in &self.speed_limits {
            if limit.at_m <= s + 0.01 {
                current = limit;
            } else {
                break;
            }
        }
        current
    }

    /// Next speed limit change ahead of `s`: `(at_m, limit_kmh, label)`.
    /// `None` when there is no further change before the end of the line.
    pub fn next_speed_limit(&self, s: f32) -> Option<&SpeedLimit> {
        self.speed_limits.iter().find(|l| l.at_m > s + 0.5)
    }

    /// Next station ahead of `s`.
    pub fn next_station(&self, s: f32) -> Option<&Station> {
        self.stations
            .iter()
            .find(|station| station.at_m > s + 5.0)
            .or_else(|| self.stations.first())
    }

    /// Next speed limit sign ahead of `s`.
    pub fn next_limit_sign(&self, s: f32) -> Option<&SpeedLimit> {
        self.speed_limits
            .iter()
            .find(|limit| limit.at_m > s + 5.0)
            .or_else(|| self.speed_limits.iter().find(|limit| limit.at_m > 1.0))
    }

    /// Distance along the route that is nearest to a world position.
    pub fn nearest_s(&self, position: Vec3) -> f32 {
        let mut best = 0usize;
        let mut best_distance = f32::INFINITY;
        for (index, step) in self.steps.iter().enumerate() {
            let dx = step.position.x - position.x;
            let dz = step.position.z - position.z;
            let d = dx * dx + dz * dz;
            if d < best_distance {
                best_distance = d;
                best = index;
            }
        }
        best as f32 * self.step_len
    }

    /// Sample the track at a distance `s` from the start. Values outside the
    /// route are clamped to the two ends.
    pub fn sample(&self, s: f32) -> TrackSample {
        let last = self.steps.len() - 1;
        if !s.is_finite() || s <= 0.0 {
            return self.steps[0];
        }
        if s >= self.length {
            return self.steps[last];
        }
        let scaled = s / self.step_len;
        let index = (scaled.floor() as usize).min(last - 1);
        let fraction = (scaled - index as f32).clamp(0.0, 1.0);
        let a = self.steps[index];
        let b = self.steps[index + 1];
        TrackSample {
            position: a.position.lerp(b.position, fraction),
            heading: a.heading + (b.heading - a.heading) * fraction,
            grade_percent: a.grade_percent + (b.grade_percent - a.grade_percent) * fraction,
            curvature: a.curvature + (b.curvature - a.curvature) * fraction,
        }
    }

    /// Name of the route segment that contains `s`. Used for HUD or debug text.
    #[allow(dead_code)]
    pub fn segment_name_at(&self, s: f32) -> &str {
        let s = s.clamp(0.0, self.length);
        let index = self
            .segment_ends
            .iter()
            .position(|end| s < *end)
            .unwrap_or(self.segment_ends.len() - 1);
        &self.segment_names[index]
    }
}

/// Move along a constant-curvature, constant-grade segment.
///
/// `u` is the distance from the start of the segment. The horizontal path is
/// an exact circular arc (or a straight line), so segment joints line up.
fn advance(
    start: Vec3,
    heading: f32,
    elevation: f32,
    curvature: f32,
    grade_percent: f32,
    u: f32,
) -> (Vec3, f32, f32) {
    let (dx, dz) = if curvature.abs() < 1e-7 {
        (heading.sin() * u, heading.cos() * u)
    } else {
        let forward_x = heading.sin();
        let forward_z = heading.cos();
        // Unit vector to the left of the current heading.
        let left_x = heading.cos();
        let left_z = -heading.sin();
        let turn = curvature * u;
        let along = turn.sin() / curvature;
        let sideways = (1.0 - turn.cos()) / curvature;
        (
            forward_x * along + left_x * sideways,
            forward_z * along + left_z * sideways,
        )
    };
    (
        Vec3::new(start.x + dx, start.y, start.z + dz),
        heading + curvature * u,
        elevation + u * grade_percent / 100.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_route_is_valid() {
        let track = TrackPath::load_default().expect("route.ron must parse");
        assert_eq!(track.name, "Cedar Valley Line");
        assert!((track.length - 4500.0).abs() < 0.01);
        assert!((track.step_len - 2.0).abs() < 0.01);
        assert!(track.sample(0.0).position.is_finite());
        assert!(track.sample(track.length).position.is_finite());
        assert!(
            track
                .sample(track.length)
                .position
                .distance(track.sample(0.0).position)
                > 100.0
        );
        assert_eq!(track.segment_name_at(10.0), "Depot Straight");
        assert_eq!(track.segment_name_at(1000.0), "Cedar Bank");
        assert_eq!(track.segment_name_at(4450.0), "Terminus Approach");
    }

    #[test]
    fn curve_is_signed_and_continuous() {
        let track = TrackPath::load_default().unwrap();
        // 520 m left curve: one radian of turn takes 520 m.
        let start = track.sample(420.0);
        let end = track.sample(1180.0);
        assert!((end.heading - start.heading - 760.0 / 520.0).abs() < 0.01);
        // Right curve afterwards must turn the other way.
        let after = track.sample(2620.0);
        assert!(after.heading < end.heading);
    }

    #[test]
    fn both_builtin_routes_are_valid() {
        let catalog = RouteCatalog::builtin();
        assert!(catalog.routes.len() >= 2);
        let second = catalog.load_track(1).expect("second route must load");
        assert_eq!(second.name, "Pennine Moors Line");
        assert!(second.length > 5800.0);
    }

    #[test]
    fn speed_limits_and_stations_follow_the_route_data() {
        let track = TrackPath::load_default().unwrap();
        assert!((track.default_limit_kmh - 100.0).abs() < 0.01);
        assert!((track.speed_limit_at(0.0).limit_kmh - 40.0).abs() < 0.01);
        assert!((track.speed_limit_at(300.0).limit_kmh - 100.0).abs() < 0.01);
        assert!((track.speed_limit_at(1700.0).limit_kmh - 60.0).abs() < 0.01);
        let next = track.next_speed_limit(300.0).unwrap();
        assert!((next.at_m - 1600.0).abs() < 0.01);
        assert!((next.limit_kmh - 60.0).abs() < 0.01);
        assert!(track.next_speed_limit(track.length).is_none());
        assert_eq!(track.stations.len(), 3);
        assert_eq!(track.next_station(0.0).unwrap().name, "Cedar Vale");
        assert_eq!(track.next_station(1000.0).unwrap().name, "Mill Halt");
        // A route with no limit data keeps the line limit for the whole route.
        let plain = r#"(name: "x", segments: [(name: "a", length_m: 10.0, curve: Straight, grade_percent: 0.0)])"#;
        let plain = TrackPath::from_ron(plain).unwrap();
        assert_eq!(plain.speed_limits.len(), 1);
        assert!((plain.speed_limits[0].limit_kmh - DEFAULT_LIMIT_KMH).abs() < 0.01);
        // Second built-in route has its own limits.
        let second = RouteCatalog::builtin().load_track(1).unwrap();
        assert!((second.speed_limit_at(100.0).limit_kmh - 50.0).abs() < 0.01);
        assert!((second.speed_limit_at(3000.0).limit_kmh - 65.0).abs() < 0.01);
    }

    #[test]
    fn rejects_bad_data() {
        let bad = r#"(name: "x", segments: [(name: "a", length_m: 10.0, curve: Left(radius_m: 0.0), grade_percent: 0.0)])"#;
        assert!(TrackPath::from_ron(bad).is_err());
        let empty = r#"(name: "x", segments: [])"#;
        assert!(TrackPath::from_ron(empty).is_err());
    }
}
