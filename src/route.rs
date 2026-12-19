//! Route data and the track centre line.
//!
//! Built-in routes are read from `assets/route.ron` and `assets/routes/` at
//! compile time, so the binary always contains exactly the routes that are in
//! the repository. OpenRails route folders are loaded from disk.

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
        Self { routes }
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteFile {
    name: String,
    #[serde(default)]
    description: String,
    segments: Vec<SegmentFile>,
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

        // Start state of every segment: position, heading, elevation, curvature.
        let mut starts: Vec<(Vec3, f32, f32, f32)> = Vec::with_capacity(file.segments.len());
        let mut segment_ends = Vec::with_capacity(file.segments.len());
        let mut segment_names = Vec::with_capacity(file.segments.len());
        let mut position = Vec3::ZERO;
        let mut heading = 0.0;
        let mut elevation = 0.0;
        let mut total = 0.0;

        for (index, segment) in file.segments.iter().enumerate() {
            if !segment.length_m.is_finite() || segment.length_m <= 0.0 {
                return Err(format!(
                    "segment '{0}': length_m must be > 0, got {1}",
                    segment.name, segment.length_m
                ));
            }
            if !segment.grade_percent.is_finite() || segment.grade_percent.abs() > 20.0 {
                return Err(format!(
                    "segment '{0}': grade_percent must be between -20 and 20, got {1}",
                    segment.name, segment.grade_percent
                ));
            }
            let curvature = segment
                .curve
                .curvature()
                .map_err(|e| format!("segment '{}': {e}", segment.name))?;

            starts.push((position, heading, elevation, curvature));
            let (next_position, next_heading, next_elevation) = advance(
                position,
                heading,
                elevation,
                curvature,
                segment.grade_percent,
                segment.length_m,
            );
            position = next_position;
            heading = next_heading;
            elevation = next_elevation;
            total += segment.length_m;
            segment_ends.push(total);
            segment_names.push(segment.name.clone());
            let _ = index;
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
            while segment_index + 1 < file.segments.len() && s >= segment_ends[segment_index] - 1e-4
            {
                segment_index += 1;
            }
            let segment_start_s = if segment_index == 0 {
                0.0
            } else {
                segment_ends[segment_index - 1]
            };
            let segment = &file.segments[segment_index];
            let (start_position, start_heading, start_elevation, curvature) = starts[segment_index];
            let distance_in_segment = (s - segment_start_s).clamp(0.0, segment.length_m);
            let (p, h, y) = advance(
                start_position,
                start_heading,
                start_elevation,
                curvature,
                segment.grade_percent,
                distance_in_segment,
            );
            steps.push(TrackSample {
                position: Vec3::new(p.x, y, p.z),
                heading: h,
                grade_percent: segment.grade_percent,
                curvature,
            });
        }

        Ok(Self {
            name: file.name,
            description: file.description,
            length: total,
            step_len,
            steps,
            segment_ends,
            segment_names,
        })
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
    fn rejects_bad_data() {
        let bad = r#"(name: "x", segments: [(name: "a", length_m: 10.0, curve: Left(radius_m: 0.0), grade_percent: 0.0)])"#;
        assert!(TrackPath::from_ron(bad).is_err());
        let empty = r#"(name: "x", segments: [])"#;
        assert!(TrackPath::from_ron(empty).is_err());
    }
}
