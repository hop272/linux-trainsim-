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

/// Rail top height above the OpenRails track pin point, in metres.
pub const RAIL_TOP_ABOVE_PIN_M: f32 = 0.325;

pub const ROUTE_RON: &str = include_str!("../assets/route.ron");

/// Minimal straight line used only when the default route data cannot be
/// loaded, so the game still starts and reports the bad resource.
pub const FALLBACK_ROUTE_RON: &str = r#"(
    name: "Fallback test line",
    description: "Short straight fallback used when the route data could not be loaded.",
    speed_limit_kmh: 40.0,
    speed_limits: [],
    stations: [],
    segments: [
        (name: "Fallback", length_m: 500.0, curve: Straight, grade_percent: 0.0),
    ],
)"#;
pub const PENNINE_RON: &str = include_str!("../assets/routes/pennine.ron");
pub const NORTHLINE_RON: &str = include_str!("../assets/routes/northline.ron");

/// Where a route comes from.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum RouteSource {
    /// RON route data compiled into the binary.
    Builtin(&'static str),
    /// An OpenRails / MSTS route folder on disk.
    OpenRails(PathBuf),
}

/// One OpenRails activity found in a route's ACTIVITIES folder.
#[derive(Debug, Clone, Default)]
pub struct ActivityInfo {
    pub name: String,
    pub description: String,
    /// Start time in hours (0.0 to 24.0).
    pub start_hours: f32,
    /// OpenRails weather number: 0 clear, 1 partly cloudy, 2 overcast,
    /// 3 rain, 4 snow.
    pub weather_index: u8,
    /// Consist name from the activity's player service, when it can be read.
    pub consist_name: Option<String>,
}

impl ActivityInfo {
    pub fn weather(&self) -> crate::settings::Weather {
        match self.weather_index {
            2 => crate::settings::Weather::Fog,
            3 | 4 => crate::settings::Weather::Rain,
            _ => crate::settings::Weather::Clear,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RouteInfo {
    pub name: String,
    pub description: String,
    pub source: RouteSource,
    /// Activities on this route. Empty for built-in routes and routes with
    /// no ACTIVITIES folder.
    pub activities: Vec<ActivityInfo>,
}

/// All routes the player can pick in the menu.
#[derive(Resource, Debug, Clone)]
pub struct RouteCatalog {
    pub routes: Vec<RouteInfo>,
}

impl RouteCatalog {
    pub fn builtin() -> Self {
        let mut routes = Vec::new();
        for ron in [ROUTE_RON, PENNINE_RON, NORTHLINE_RON] {
            match TrackPath::from_ron(ron) {
                Ok(track) => routes.push(RouteInfo {
                    name: track.name,
                    description: track.description,
                    source: RouteSource::Builtin(ron),
                    activities: Vec::new(),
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
                        activities: info.activities,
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

    /// Build the track for a route chosen by index, with every switch normal.
    pub fn load_track(&self, index: usize) -> Result<TrackPath, String> {
        self.load_track_with(index, &[])
    }

    /// Build the track for a route chosen by index. Switch names in
    /// `branches` are set to their branch; all other switches are normal.
    pub fn load_track_with(&self, index: usize, branches: &[String]) -> Result<TrackPath, String> {
        let info = self
            .routes
            .get(index)
            .or_else(|| self.routes.first())
            .ok_or_else(|| "no routes are available".to_string())?;
        match &info.source {
            RouteSource::Builtin(ron) => TrackPath::from_ron_with(ron, branches),
            RouteSource::OpenRails(folder) => {
                crate::openrails::load_route_track_with(folder, branches)
            }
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
    /// Signals along the route. When empty, a default set is placed before
    /// each speed-limit change and each station.
    #[serde(default)]
    signals: Vec<SignalFile>,
    /// Switches: a branch that leaves the main line at `at_m`. With
    /// `rejoin_m` > 0 the branch is a loop that rejoins the main line there;
    /// with `rejoin_m` 0 the branch is a dead-end siding and ends the path.
    #[serde(default)]
    switches: Vec<SwitchFile>,
    /// Other trains standing on the line, used by the signal aspect logic.
    #[serde(default)]
    trains_ahead: Vec<AheadFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignalFile {
    name: String,
    at_m: f32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchFile {
    name: String,
    at_m: f32,
    #[serde(default = "default_branch_label")]
    branch_label: String,
    #[serde(default)]
    rejoin_m: f32,
    segments: Vec<SegmentFile>,
}

fn default_branch_label() -> String {
    "Branch".to_string()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AheadFile {
    at_m: f32,
    length_m: f32,
}

/// A switch on a built-in route. Its branch is baked into the track when the
/// switch is set to Branch.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteSwitch {
    pub name: String,
    pub at_m: f32,
    pub branch_label: String,
    /// 0.0 for a dead-end siding, else the metre where the loop rejoins.
    pub rejoin_m: f32,
}

/// A signal placed at `at_m` metres along the route.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalSite {
    pub name: String,
    pub at_m: f32,
}

/// Another train standing on the line; it blocks signals in its block.
#[derive(Debug, Clone, PartialEq)]
pub struct AheadTrain {
    pub at_m: f32,
    pub length_m: f32,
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

/// Internal route piece used while planning switches.
#[derive(Debug, Clone)]
struct Part {
    name: String,
    len: f32,
    curv: f32,
    grade: f32,
}

fn parse_parts(segments: &[SegmentFile], prefix: &str) -> Result<Vec<Part>, String> {
    let mut parts = Vec::with_capacity(segments.len());
    for segment in segments {
        let curvature = segment
            .curve
            .curvature()
            .map_err(|e| format!("{prefix}segment '{}': {e}", segment.name))?;
        if !segment.length_m.is_finite() || segment.length_m <= 0.0 {
            return Err(format!(
                "{prefix}segment '{}': length_m must be > 0, got {}",
                segment.name, segment.length_m
            ));
        }
        if !segment.grade_percent.is_finite() || segment.grade_percent.abs() > 20.0 {
            return Err(format!(
                "{prefix}segment '{}': grade_percent must be between -20 and 20, got {}",
                segment.name, segment.grade_percent
            ));
        }
        parts.push(Part {
            name: segment.name.clone(),
            len: segment.length_m,
            curv: curvature,
            grade: segment.grade_percent,
        });
    }
    Ok(parts)
}

/// Cut the part `[from, to]` out of a list of parts, keeping curves and grades.
fn slice_parts(parts: &[Part], from: f32, to: f32) -> Vec<Part> {
    let mut out = Vec::new();
    let mut start = 0.0f32;
    for part in parts {
        let end = start + part.len;
        let lo = start.max(from);
        let hi = end.min(to);
        if hi > lo + 1e-3 {
            out.push(Part {
                name: part.name.clone(),
                len: hi - lo,
                curv: part.curv,
                grade: part.grade,
            });
        }
        start = end;
        if start >= to {
            break;
        }
    }
    out
}

/// A speed limit zone that starts at `at_m` metres along the route.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedLimit {
    pub at_m: f32,
    pub limit_kmh: f32,
    pub label: String,
    /// Which travel direction the sign applies to: 0 both, 1 forward,
    /// -1 reverse. OpenRails speed posts face one direction of travel.
    pub direction: i8,
    /// A resume sign restores the route line limit; `limit_kmh` is unused.
    pub resume: bool,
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
    /// Superelevation (cant) of the rails in metres. Positive = the outer
    /// (left) rail is higher on a left curve.
    pub cant_m: f32,
}

impl TrackSample {
    /// Unit vector to the right of the direction of travel.
    pub fn right(&self) -> Vec3 {
        Vec3::new(-self.heading.cos(), 0.0, self.heading.sin())
    }

    /// Top of the rails at the centre of this track, in world metres.
    /// This is the one shared definition of rail top for track meshes,
    /// scenery and the train. It is never the ballast top or the ground.
    pub fn rail_top(&self) -> Vec3 {
        self.position
    }
}

/// One exact OpenRails track piece in travel order, in world metres.
/// The path starts at `start` on the `.tdb` row pin with `heading`, then
/// follows an exact circular arc (or straight line) of `length`.
#[derive(Debug, Clone)]
pub struct ExactPiece {
    pub name: String,
    pub length: f32,
    pub curvature: f32,
    pub grade_percent: f32,
    /// Start point in the local route frame, kept in f64 so long routes do
    /// not lose millimetres at every joint.
    pub start_x: f64,
    pub start_y: f64,
    pub start_z: f64,
    pub heading: f32,
    /// Superelevation (cant) of the rails in metres, positive = left rail high.
    pub cant_m: f32,
}

/// The baked track centre line of the route.
#[derive(Debug, Resource, Clone)]
pub struct TrackPath {
    pub name: String,
    pub description: String,
    pub length: f32,
    pub step_len: f32,
    /// Line speed limit from the route file, in km/h.
    pub default_limit_kmh: f32,
    /// Speed limit zones sorted by `at_m`. The first one starts at 0 m.
    pub speed_limits: Vec<SpeedLimit>,
    /// True when the OpenRails route file says the line is electrified
    /// (`Electrified` is not zero or `MaxLineVoltage` is above zero).
    pub electrified: bool,
    /// Route line voltage from the `.trk` file, in volts. 0 when none.
    pub max_line_voltage: f32,
    /// Named stations sorted by `at_m`.
    pub stations: Vec<Station>,
    /// Switches sorted by `at_m`.
    pub switches: Vec<RouteSwitch>,
    /// Signals sorted by `at_m`.
    pub signals: Vec<SignalSite>,
    /// Other trains on the line, for the signal aspect logic.
    pub trains_ahead: Vec<AheadTrain>,
    /// Real world X/Z of the first two section starts when the route came
    /// from an OpenRails .tdb, so world file scenery can be lined up.
    pub world_anchor: Option<([f32; 2], [f32; 2])>,
    /// Real world X/Z and distance along the track of each planned section
    /// start, in local route coordinates (real minus `world_origin`).
    pub world_path: Vec<([f32; 2], f32)>,
    /// Real world X/Z of the local origin, so local X/Z plus this value is a
    /// real world coordinate for terrain tile and height lookups.
    pub world_origin: [f32; 2],
    /// The same origin in f64, used to keep track-piece placement precise
    /// before converting local coordinates to f32.
    pub world_origin_precise: [f64; 2],
    steps: Vec<TrackSample>,
    /// Explicit alignment vertices `(s, TrackSample)` in travel order. When
    /// present, `sample` interpolates these vertices directly, so the train,
    /// camera, ballast and rails all share the one fitted alignment line.
    polyline: Vec<(f32, TrackSample)>,
    /// Exact straight/arc pieces in travel order, used to evaluate the path
    /// analytically at any distance like the OpenRails `Traveller`.
    pub(crate) pieces: Vec<ExactPiece>,
    segment_ends: Vec<f32>,
    segment_names: Vec<String>,
}

impl TrackPath {
    /// Build the track from the route file in the repository.
    pub fn load_default() -> Result<Self, String> {
        Self::from_ron(ROUTE_RON)
    }

    /// Load route data from a file path, naming the path in the error.
    pub fn load_from_path(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_ron(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Load from a file, warning with its path and returning the short built-in
    /// straight fallback when the file is missing or invalid.
    pub fn load_or_fallback(path: &std::path::Path) -> Self {
        match Self::load_from_path(path) {
            Ok(track) => track,
            Err(error) => {
                crate::content::missing_resource(
                    "Routes",
                    path,
                    &format!(
                        "cannot load route ({error}); using the built-in straight fallback line"
                    ),
                );
                Self::fallback()
            }
        }
    }

    /// Short built-in straight line, used when route data cannot be loaded.
    pub fn fallback() -> Self {
        Self::from_ron(FALLBACK_ROUTE_RON).unwrap_or_else(|_| Self::empty_fallback())
    }

    fn empty_fallback() -> Self {
        // The fallback RON above is a compile-time constant and always parses;
        // this guard keeps the loader panic-free even if that ever changes.
        Self {
            name: "Fallback".to_string(),
            description: String::new(),
            length: 1.0,
            step_len: 1.0,
            default_limit_kmh: 40.0,
            speed_limits: Vec::new(),
            electrified: false,
            max_line_voltage: 0.0,
            stations: Vec::new(),
            switches: Vec::new(),
            signals: Vec::new(),
            trains_ahead: Vec::new(),
            world_anchor: None,
            world_path: Vec::new(),
            world_origin: [0.0, 0.0],
            world_origin_precise: [0.0, 0.0],
            steps: Vec::new(),
            polyline: Vec::new(),
            pieces: Vec::new(),
            segment_ends: Vec::new(),
            segment_names: Vec::new(),
        }
    }

    /// Parse RON route data and bake it into evenly spaced samples, with
    /// every switch normal.
    pub fn from_ron(source: &str) -> Result<Self, String> {
        Self::from_ron_with(source, &[])
    }

    /// Like `from_ron`, but switch names in `branches` are set to their
    /// branch. A loop replaces the main line from `at_m` to `rejoin_m`; a
    /// dead-end siding ends the line.
    pub fn from_ron_with(source: &str, branches: &[String]) -> Result<Self, String> {
        let file: RouteFile =
            ron::from_str(source).map_err(|e| format!("route data is not valid RON: {e}"))?;
        if file.segments.is_empty() {
            return Err("route has no segments".to_string());
        }
        let main_parts = parse_parts(&file.segments, "")?;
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
                direction: 0,
                resume: false,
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

        // Switches: validate and build the branch segments.
        let mut switches: Vec<(RouteSwitch, Vec<Part>)> = Vec::new();
        let total_main: f32 = main_parts.iter().map(|p| p.len).sum();
        for sw in &file.switches {
            if sw.name.trim().is_empty() {
                return Err("switch name must not be empty".to_string());
            }
            if !sw.at_m.is_finite() || sw.at_m <= 1.0 || sw.at_m >= total_main - 1.0 {
                return Err(format!(
                    "switch '{}': at_m must be inside the line, got {}",
                    sw.name, sw.at_m
                ));
            }
            if !sw.rejoin_m.is_finite() || sw.rejoin_m < 0.0 {
                return Err(format!(
                    "switch '{}': rejoin_m must be >= 0, got {}",
                    sw.name, sw.rejoin_m
                ));
            }
            if sw.rejoin_m > 0.0 && (sw.rejoin_m <= sw.at_m + 1.0 || sw.rejoin_m > total_main) {
                return Err(format!(
                    "switch '{}': rejoin_m {} must be after at_m {} and on the line",
                    sw.name, sw.rejoin_m, sw.at_m
                ));
            }
            if sw.segments.is_empty() {
                return Err(format!("switch '{}': branch has no segments", sw.name));
            }
            let branch = parse_parts(&sw.segments, &format!("switch '{}' ", sw.name))?;
            switches.push((
                RouteSwitch {
                    name: sw.name.clone(),
                    at_m: sw.at_m,
                    branch_label: sw.branch_label.clone(),
                    rejoin_m: sw.rejoin_m,
                },
                branch,
            ));
        }
        switches.sort_by(|a, b| a.0.at_m.total_cmp(&b.0.at_m));

        // Plan the path: cut the main line at each switch and add either the
        // main line piece or the branch.
        let mut planned: Vec<Part> = Vec::new();
        let mut pos = 0.0f32;
        for (switch, branch_parts) in &switches {
            let at = switch.at_m;
            if at <= pos + 0.5 || at >= total_main - 0.5 {
                continue;
            }
            planned.extend(slice_parts(&main_parts, pos, at));
            let taken = branches.iter().any(|b| *b == switch.name);
            let has_rejoin = switch.rejoin_m > at + 0.5;
            if taken {
                planned.extend(branch_parts.clone());
                pos = if has_rejoin {
                    switch.rejoin_m
                } else {
                    total_main
                };
            } else if has_rejoin {
                planned.extend(slice_parts(&main_parts, at, switch.rejoin_m));
                pos = switch.rejoin_m;
            } else {
                planned.extend(slice_parts(&main_parts, at, total_main));
                pos = total_main;
            }
        }
        if pos < total_main {
            planned.extend(slice_parts(&main_parts, pos, total_main));
        }
        let parts: Vec<(String, f32, f32, f32)> = planned
            .into_iter()
            .map(|p| (p.name, p.len, p.curv, p.grade))
            .collect();

        let mut track = Self::from_parts_profile(
            file.name,
            file.description,
            parts,
            default_limit,
            limits,
            stations,
        )?;
        let total = track.length;
        track.switches = switches
            .into_iter()
            .map(|(s, _)| RouteSwitch {
                at_m: s.at_m.min(total),
                rejoin_m: if s.rejoin_m > 0.0 {
                    s.rejoin_m.min(total)
                } else {
                    0.0
                },
                ..s
            })
            .collect();
        if !file.signals.is_empty() {
            let mut signals = Vec::new();
            for signal in &file.signals {
                if !signal.at_m.is_finite() || signal.at_m < 0.0 {
                    return Err(format!(
                        "signal '{}': at_m must be >= 0, got {}",
                        signal.name, signal.at_m
                    ));
                }
                signals.push(SignalSite {
                    name: signal.name.clone(),
                    at_m: signal.at_m.min(total),
                });
            }
            signals.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
            signals.dedup_by(|a, b| (a.at_m - b.at_m).abs() < 20.0);
            track.signals = signals;
        }
        for ahead in &file.trains_ahead {
            if !ahead.at_m.is_finite() || ahead.at_m < 0.0 || !ahead.length_m.is_finite() {
                return Err("train ahead has an invalid position".to_string());
            }
            track.trains_ahead.push(AheadTrain {
                at_m: ahead.at_m.min(total),
                length_m: ahead.length_m.max(0.0),
            });
        }
        Ok(track)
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
        speed_limits: Vec<SpeedLimit>,
        stations: Vec<Station>,
    ) -> Result<Self, String> {
        Self::from_parts_profile_heading(
            name,
            description,
            segments,
            default_limit_kmh,
            speed_limits,
            stations,
            0.0,
        )
    }

    /// Like `from_parts_profile`, with a start heading in radians (0 looks
    /// to +Z, positive turns toward +X). Open World uses it so the track
    /// frame keeps the true compass heading of the line start, and stays in
    /// the same frame as the alignment, terrain and map data.
    pub fn from_parts_profile_heading(
        name: String,
        description: String,
        segments: Vec<(String, f32, f32, f32)>,
        default_limit_kmh: f32,
        mut speed_limits: Vec<SpeedLimit>,
        mut stations: Vec<Station>,
        start_heading: f32,
    ) -> Result<Self, String> {
        if segments.is_empty() {
            return Err("route has no segments".to_string());
        }
        let start_heading = if start_heading.is_finite() {
            start_heading
        } else {
            0.0
        };

        // Start state of every segment: position, heading, elevation, curvature.
        let mut starts: Vec<(Vec3, f32, f32, f32)> = Vec::with_capacity(segments.len());
        let mut pieces: Vec<ExactPiece> = Vec::with_capacity(segments.len());
        let mut segment_ends = Vec::with_capacity(segments.len());
        let mut segment_names = Vec::with_capacity(segments.len());
        let mut position = Vec3::ZERO;
        let mut heading = start_heading;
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
            pieces.push(ExactPiece {
                name: segment_name.clone(),
                length: length_m,
                curvature,
                grade_percent,
                start_x: position.x as f64,
                start_y: elevation as f64,
                start_z: position.z as f64,
                heading,
                cant_m: 0.0,
            });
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
                cant_m: 0.0,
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
                    direction: 0,
                    resume: false,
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

        // Default signals: before each speed-limit change and each station.
        // Routes with their own signal list replace these later.
        let mut signal_points: Vec<f32> = Vec::new();
        for limit in merged.iter().skip(1) {
            if limit.at_m > 180.0 {
                signal_points.push(limit.at_m - 100.0);
            }
        }
        for station in &stations {
            if station.at_m > 90.0 {
                signal_points.push(station.at_m - 60.0);
            }
        }
        if signal_points.is_empty() {
            signal_points.push((total * 0.25).min(total));
        }
        signal_points.sort_by(f32::total_cmp);
        let mut signals: Vec<SignalSite> = Vec::new();
        for at_m in signal_points {
            if let Some(last) = signals.last() {
                if (at_m - last.at_m).abs() < 40.0 {
                    continue;
                }
            }
            signals.push(SignalSite {
                name: format!("Signal {}", signals.len() + 1),
                at_m,
            });
        }

        Ok(Self {
            name,
            description,
            length: total,
            step_len,
            default_limit_kmh,
            speed_limits: merged,
            electrified: false,
            max_line_voltage: 0.0,
            stations,
            switches: Vec::new(),
            signals,
            trains_ahead: Vec::new(),
            steps,
            polyline: Vec::new(),
            pieces,
            world_anchor: None,
            world_path: Vec::new(),
            world_origin: [0.0, 0.0],
            world_origin_precise: [0.0, 0.0],
            segment_ends,
            segment_names,
        })
    }

    /// Make the train/camera path follow an explicit alignment polyline
    /// exactly: `(s_m, position, heading, curvature, grade_percent)` at each
    /// fitted alignment vertex. This is the one source of truth for Open World
    /// track geometry; no curvature integration or uniform resampling is used
    /// between vertices.
    pub fn use_alignment_polyline(&mut self, verts: &[(f32, Vec3, f32, f32, f32)]) {
        if verts.len() < 2 {
            return;
        }
        let mut line: Vec<(f32, TrackSample)> = Vec::with_capacity(verts.len());
        for &(s, position, heading, curvature, grade_percent) in verts {
            line.push((
                s,
                TrackSample {
                    position,
                    heading,
                    grade_percent,
                    curvature,
                    cant_m: 0.0,
                },
            ));
        }
        line.sort_by(|a, b| a.0.total_cmp(&b.0));
        let total = line.last().map(|v| v.0).unwrap_or(0.0).max(0.0);
        self.length = total;
        self.polyline = line;
        let sample_count = ((total / SAMPLE_SPACING_M).ceil() as usize).max(1);
        self.step_len = total / sample_count as f32;
        let mut steps = Vec::with_capacity(sample_count + 1);
        for i in 0..=sample_count {
            let s = (i as f32 * self.step_len).min(total);
            steps.push(Self::sample_polyline(&self.polyline, s));
        }
        self.steps = steps;
        // Exact arc pieces are intentionally empty: the alignment polyline is
        // the authoritative path.
        self.pieces.clear();
    }

    fn sample_polyline(line: &[(f32, TrackSample)], s: f32) -> TrackSample {
        let last = line.len() - 1;
        let total = line[last].0;
        if !s.is_finite() || s <= line[0].0 {
            return line[0].1;
        }
        if s >= total {
            return line[last].1;
        }
        let n = line.len();
        let idx = line.partition_point(|v| v.0 <= s).clamp(1, n - 1);
        let (sa, a) = line[idx - 1];
        let (sb, b) = line[idx];
        let span = (sb - sa).max(1e-6);
        let f = ((s - sa) / span).clamp(0.0, 1.0);
        let tangent = |j: usize| -> Vec3 {
            if n < 2 {
                Vec3::ZERO
            } else if j == 0 {
                (line[1].1.position - line[0].1.position) / (line[1].0 - line[0].0).max(1e-6)
            } else if j + 1 == n {
                (line[n - 1].1.position - line[n - 2].1.position)
                    / (line[n - 1].0 - line[n - 2].0).max(1e-6)
            } else {
                (line[j + 1].1.position - line[j - 1].1.position)
                    / (line[j + 1].0 - line[j - 1].0).max(1e-6)
            }
        };
        let (u2, u3) = (f * f, f * f * f);
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + f;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let h11 = u3 - u2;
        let position = a.position * h00
            + tangent(idx - 1) * (span * h10)
            + b.position * h01
            + tangent(idx) * (span * h11);
        let dh00 = 6.0 * u2 - 6.0 * f;
        let dh10 = 3.0 * u2 - 4.0 * f + 1.0;
        let dh01 = -6.0 * u2 + 6.0 * f;
        let dh11 = 3.0 * u2 - 2.0 * f;
        let dp = (a.position * dh00
            + tangent(idx - 1) * (span * dh10)
            + b.position * dh01
            + tangent(idx) * (span * dh11))
            / span;
        let horizontal = (dp.x * dp.x + dp.z * dp.z).sqrt().max(1e-6);
        // Heading comes from the smoothed alignment heading field, linear
        // between its short samples. This avoids small curvature spikes that
        // a derivative of a C1 position spline has at every control point.
        let mut dh = b.heading - a.heading;
        while dh > std::f32::consts::PI {
            dh -= std::f32::consts::TAU;
        }
        while dh < -std::f32::consts::PI {
            dh += std::f32::consts::TAU;
        }
        let heading = a.heading + dh * f;
        let grade_percent = (dp.y / horizontal * 100.0).clamp(-20.0, 20.0);
        TrackSample {
            position,
            heading,
            grade_percent,
            curvature: a.curvature + (b.curvature - a.curvature) * f,
            cant_m: a.cant_m + (b.cant_m - a.cant_m) * f,
        }
    }

    /// Rebuild the baked centre line from exact OpenRails track pieces.
    ///
    /// Each piece starts at the position and heading stored on its `.tdb`
    /// row and follows the exact TrackSection straight or circular arc, like
    /// OpenRails Traveller does. Positions are moved into the local route
    /// frame (real minus the first piece start), with the rail top offset on
    /// Y. `segment_ends` and `segment_names` follow the exact pieces.
    pub fn bake_exact_path(&mut self, pieces: &[ExactPiece], world_origin: [f64; 2]) {
        if pieces.is_empty() || self.steps.is_empty() {
            return;
        }
        let mut pieces = pieces.to_vec();
        // Keep headings continuous from one piece to the next so linear
        // interpolation of nearby samples never crosses a +/-PI seam.
        let mut prev_end = pieces[0].heading;
        for (k, piece) in pieces.iter_mut().enumerate() {
            let mut raw = piece.heading;
            if raw > std::f32::consts::PI || raw < -std::f32::consts::PI {
                raw = wrap_angle(raw);
            }
            if k == 0 {
                piece.heading = raw;
            } else {
                piece.heading = prev_end + wrap_angle(raw - prev_end);
            }
            prev_end = piece.heading + piece.curvature * piece.length;
        }
        // Put the rail running surface at the real rail top once, so the
        // analytic sampler and the baked cache use the same height.
        for piece in &mut pieces {
            piece.start_y += RAIL_TOP_ABOVE_PIN_M as f64;
        }
        self.world_origin = [world_origin[0] as f32, world_origin[1] as f32];
        self.world_origin_precise = world_origin;
        self.length = pieces.iter().map(|p| p.length.max(0.0)).sum();
        self.segment_ends.clear();
        self.segment_names.clear();
        let mut ends = Vec::with_capacity(pieces.len());
        let mut names = Vec::with_capacity(pieces.len());
        let mut total = 0.0_f32;
        for piece in &pieces {
            total += piece.length.max(0.0);
            ends.push(total);
            names.push(piece.name.clone());
        }
        self.length = total;
        self.segment_ends = ends;
        self.segment_names = names;
        let sample_count = ((total / SAMPLE_SPACING_M).ceil() as usize).max(1);
        self.step_len = total / sample_count as f32;
        let mut steps = Vec::with_capacity(sample_count + 1);
        let mut piece_index = 0usize;
        let mut piece_start_s = 0.0_f32;
        for sample_index in 0..=sample_count {
            let s = sample_index as f32 * self.step_len;
            while piece_index + 1 < pieces.len() && s >= self.segment_ends[piece_index] - 1e-4 {
                piece_start_s = self.segment_ends[piece_index];
                piece_index += 1;
            }
            let piece = &pieces[piece_index];
            let u = (s - piece_start_s).clamp(0.0, piece.length.max(0.0));
            let (position, h) = piece_pose(piece, u as f64);
            steps.push(TrackSample {
                position,
                heading: h,
                grade_percent: piece.grade_percent,
                curvature: piece.curvature,
                cant_m: 0.0,
            });
        }
        self.steps = steps;
        self.pieces = pieces;
    }

    /// Move the baked track onto the real OpenRails world frame. `marks`
    /// holds `(s, [x, z], y, heading)` at the start of every section. The
    /// rail top follows the real track height and the heading follows the
    /// real `.tdb` heading, so terrain and scenery use real world positions.
    pub fn apply_real_world(&mut self, marks: &[(f32, [f32; 2], f32, f32)]) {
        if marks.len() < 2 || self.steps.is_empty() || self.step_len <= 0.0 {
            return;
        }
        let origin = marks[0].1;
        self.world_origin = origin;
        let wrap = |mut a: f32| {
            while a > std::f32::consts::PI {
                a -= std::f32::consts::TAU;
            }
            while a < -std::f32::consts::PI {
                a += std::f32::consts::TAU;
            }
            a
        };
        for sample_index in 0..self.steps.len() {
            let s = (sample_index as f32 * self.step_len).min(self.length);
            let k = marks.partition_point(|m| m.0 <= s + 1e-4).saturating_sub(1);
            let k = k.min(marks.len() - 1);
            let (s0, p0, y0, h0) = marks[k];
            let seg_start = if k == 0 {
                0.0
            } else {
                self.segment_ends[k - 1]
            };
            let seg_end = self.segment_ends[k.min(self.segment_ends.len() - 1)];
            let seg_len = (seg_end - seg_start).max(1e-3);
            let t = ((s - s0) / seg_len).clamp(0.0, 1.0);
            let (end_p, end_y, end_h) = if let Some(next) = marks.get(k + 1) {
                (next.1, next.2, next.3)
            } else {
                let h = h0;
                (
                    [p0[0] + h.sin() * seg_len, p0[1] + h.cos() * seg_len],
                    y0,
                    h0,
                )
            };
            let x = p0[0] + (end_p[0] - p0[0]) * t - origin[0];
            let z = p0[1] + (end_p[1] - p0[1]) * t - origin[1];
            let y = y0 + (end_y - y0) * t;
            let heading = h0 + wrap(end_h - h0) * t;
            let step = &mut self.steps[sample_index];
            // Real OpenRails track shapes sit with the rail top about
            // 0.325 m above the track pin point. Put the running surface
            // (used by wheels) at the real rail top.
            step.position = Vec3::new(x, y + RAIL_TOP_ABOVE_PIN_M, z);
            step.heading = heading;
        }
        for step in &mut self.steps {
            if step.curvature.abs() < 1e-7 {
                step.grade_percent = 0.0;
            }
        }
        // The exact arcs no longer match the re-centred polyline cache.
        self.pieces.clear();
    }

    /// Replace the speed limits with OpenRails `.tdb` speed posts. The list
    /// must already be sorted by `at_m`; a base line limit at 0 m is added.
    pub fn set_openrails_speed_limits(
        &mut self,
        default_limit_kmh: f32,
        mut limits: Vec<SpeedLimit>,
        electrified: bool,
        max_line_voltage: f32,
    ) {
        self.default_limit_kmh = default_limit_kmh.max(1.0);
        self.electrified = electrified;
        self.max_line_voltage = max_line_voltage.max(0.0);
        limits.retain(|l| {
            l.at_m.is_finite() && l.at_m >= 0.0 && l.limit_kmh.is_finite() && l.limit_kmh > 0.0
        });
        limits.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
        let mut merged: Vec<SpeedLimit> = Vec::new();
        for limit in limits {
            if let Some(last) = merged.last_mut() {
                if (last.at_m - limit.at_m).abs() < 0.5 && last.direction == limit.direction {
                    *last = limit;
                    continue;
                }
            }
            merged.push(limit);
        }
        merged.insert(
            0,
            SpeedLimit {
                at_m: 0.0,
                limit_kmh: self.default_limit_kmh,
                label: "Line limit".to_string(),
                direction: 0,
                resume: false,
            },
        );
        self.speed_limits = merged;
    }

    /// Speed limit for the whole train at its current place. `s_front` is the
    /// front of the locomotive; `consist_len` is the full train length.
    /// OpenRails rules: a lower limit applies as soon as the leading end
    /// passes the sign; a higher limit (or a resume sign) waits until the
    /// whole train has cleared the sign. Signs that face the other travel
    /// direction are ignored.
    pub fn speed_limit_for(&self, s_front: f32, consist_len: f32, forward: bool) -> f32 {
        let base = self.default_limit_kmh;
        let rear = s_front - consist_len.max(0.0);
        let leading = if forward { s_front } else { rear };
        let mut limit = base;
        if forward {
            for sign in self.speed_limits.iter().skip(1) {
                if sign.direction != 0 && sign.direction != 1 {
                    continue;
                }
                if sign.at_m > s_front + 1e-3 {
                    break;
                }
                let next_limit = if sign.resume { base } else { sign.limit_kmh };
                let raising = sign.resume || next_limit > limit + 0.01;
                if raising && rear < sign.at_m - 1e-3 {
                    continue;
                }
                limit = next_limit;
            }
        } else {
            for sign in self.speed_limits.iter().skip(1).rev() {
                if sign.direction != 0 && sign.direction != -1 {
                    continue;
                }
                if sign.at_m < leading - 1e-3 {
                    break;
                }
                let next_limit = if sign.resume { base } else { sign.limit_kmh };
                let raising = sign.resume || next_limit > limit + 0.01;
                if raising && s_front > sign.at_m + 1e-3 {
                    continue;
                }
                limit = next_limit;
            }
        }
        limit.max(1.0)
    }

    /// Next speed sign ahead in the travel direction, as
    /// `(distance_m_from_leading_end, limit_kmh, label)`.
    pub fn next_limit_for(
        &self,
        s_front: f32,
        consist_len: f32,
        forward: bool,
    ) -> Option<(f32, f32, String)> {
        let rear = s_front - consist_len.max(0.0);
        let leading = if forward { s_front } else { rear };
        if forward {
            self.speed_limits
                .iter()
                .skip(1)
                .filter(|l| l.direction == 0 || l.direction == 1)
                .filter(|l| l.at_m > s_front + 0.5)
                .min_by(|a, b| a.at_m.total_cmp(&b.at_m))
                .map(|l| {
                    (
                        l.at_m - s_front,
                        if l.resume {
                            self.default_limit_kmh
                        } else {
                            l.limit_kmh
                        },
                        l.label.clone(),
                    )
                })
        } else {
            self.speed_limits
                .iter()
                .skip(1)
                .filter(|l| l.direction == 0 || l.direction == -1)
                .filter(|l| l.at_m < leading - 0.5)
                .max_by(|a, b| a.at_m.total_cmp(&b.at_m))
                .map(|l| {
                    (
                        leading - l.at_m,
                        if l.resume {
                            self.default_limit_kmh
                        } else {
                            l.limit_kmh
                        },
                        l.label.clone(),
                    )
                })
        }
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
        // Project onto the nearest 2 m segment so the result does not jump
        // in whole step lengths (the old value quantised camera ground
        // height to 2 m steps on gradients).
        let mut best_s = best as f32 * self.step_len;
        let mut best_proj = best_distance;
        let mut segment = |a: usize, b: usize| {
            let p0 = self.steps[a].position;
            let p1 = self.steps[b].position;
            let dx = p1.x - p0.x;
            let dz = p1.z - p0.z;
            let len2 = dx * dx + dz * dz;
            if len2 <= 1e-9 {
                return;
            }
            let t = (((position.x - p0.x) * dx + (position.z - p0.z) * dz) / len2).clamp(0.0, 1.0);
            let qx = p0.x + dx * t;
            let qz = p0.z + dz * t;
            let d = (qx - position.x).powi(2) + (qz - position.z).powi(2);
            if d < best_proj {
                best_proj = d;
                best_s = (a as f32 + t) * self.step_len;
            }
        };
        if self.steps.len() > 1 {
            if best > 0 {
                segment(best - 1, best);
            }
            if best + 1 < self.steps.len() {
                segment(best, best + 1);
            }
        }
        best_s.clamp(0.0, self.length)
    }

    /// Sample the track at a distance `s` from the start. Values outside the
    /// route are clamped to the two ends.
    ///
    /// With exact pieces available, the point is evaluated analytically on
    /// the straight or circular arc that contains `s`, like OpenRails
    /// `Traveller.SetLocation`: position and heading change smoothly with
    /// distance instead of following a 2 m chord polyline.
    pub fn sample(&self, s: f32) -> TrackSample {
        if !self.polyline.is_empty() {
            return Self::sample_polyline(&self.polyline, s);
        }
        if !self.pieces.is_empty() {
            return self.sample_exact(s as f64);
        }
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
            cant_m: a.cant_m + (b.cant_m - a.cant_m) * fraction,
        }
    }

    /// Top of the rails at chainage `s` on this track, in world metres.
    /// The track mesh and the train both call this same definition.
    pub fn rail_top(&self, s: f32) -> Vec3 {
        self.sample(s).rail_top()
    }

    /// Set the same cant on every baked sample of this path, metres
    /// (positive = the left rail is higher). Used where the rail data has a
    /// constant superelevation, including offline tests.
    pub fn set_constant_cant(&mut self, cant_m: f32) {
        let cant = if cant_m.is_finite() { cant_m } else { 0.0 };
        for step in &mut self.steps {
            step.cant_m = cant;
        }
        for (_, sample) in &mut self.polyline {
            sample.cant_m = cant;
        }
        for piece in &mut self.pieces {
            piece.cant_m = cant;
        }
    }

    /// Evaluate the exact piece at distance `s` in double precision.
    fn sample_exact(&self, s: f64) -> TrackSample {
        let length = self.length as f64;
        let s = if !s.is_finite() || s <= 0.0 {
            0.0
        } else if s >= length {
            length
        } else {
            s
        };
        let index = self
            .segment_ends
            .partition_point(|end| (*end as f64) <= s)
            .min(self.pieces.len() - 1);
        let piece_start_s = if index == 0 {
            0.0_f64
        } else {
            self.segment_ends[index - 1] as f64
        };
        let piece = &self.pieces[index];
        let u = (s - piece_start_s).clamp(0.0, piece.length.max(0.0) as f64);
        let (position, heading) = piece_pose(piece, u);
        TrackSample {
            position,
            heading,
            grade_percent: piece.grade_percent,
            curvature: piece.curvature,
            cant_m: piece.cant_m,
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

/// Evaluate an exact piece at distance `u` from its start, in double
/// precision. `piece.start_y` already includes the rail top offset for
/// OpenRails pieces, and the base elevation for RON pieces.
fn piece_pose(piece: &ExactPiece, u: f64) -> (Vec3, f32) {
    let heading = piece.heading as f64;
    let curvature = piece.curvature as f64;
    let (dx, dz) = if curvature.abs() < 1e-9 {
        (heading.sin() * u, heading.cos() * u)
    } else {
        let forward_x = heading.sin();
        let forward_z = heading.cos();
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
    let x = piece.start_x + dx;
    let z = piece.start_z + dz;
    let y = piece.start_y + u * piece.grade_percent as f64 / 100.0;
    (
        Vec3::new(x as f32, y as f32, z as f32),
        (heading + curvature * u) as f32,
    )
}

/// Wrap an angle to `[-PI, PI]`.
fn wrap_angle(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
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
    fn missing_route_file_warns_and_uses_fallback() {
        let dir = std::env::temp_dir().join(format!("lts_route_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("absent-route.ron");
        let track = TrackPath::load_or_fallback(&missing);
        assert!(track.length > 0.0, "fallback route has a length");
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&missing.display().to_string())
                    && line.contains("built-in straight fallback line")
            }),
            "missing route warning: {lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn present_route_file_and_fallback_route_load() {
        let dir = std::env::temp_dir().join(format!("lts_route_present_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("present-route.ron");
        std::fs::write(&path, FALLBACK_ROUTE_RON).unwrap();
        let track = TrackPath::load_from_path(&path).expect("present route loads");
        assert!(track.length > 0.0);
        let fallback = TrackPath::fallback();
        assert!(fallback.length > 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn northline_has_stations_switches_limits_and_signals() {
        let track = TrackPath::from_ron(NORTHLINE_RON).unwrap();
        assert!(track.length > 15_000.0, "length {}", track.length);
        assert!(track.stations.len() >= 2);
        assert_eq!(track.switches.len(), 2);
        assert!(
            track
                .speed_limits
                .iter()
                .any(|l| (l.limit_kmh - 201.0).abs() < 0.5)
        );
        assert!(
            track
                .speed_limits
                .iter()
                .any(|l| (l.limit_kmh - 64.0).abs() < 0.5)
        );
        assert!(!track.signals.is_empty());
        assert_eq!(track.trains_ahead.len(), 1);
    }

    #[test]
    fn switch_branch_replaces_loop_and_siding_ends_the_line() {
        let main = TrackPath::from_ron(NORTHLINE_RON).unwrap();
        let looped =
            TrackPath::from_ron_with(NORTHLINE_RON, &["Ribble Bridge Loop".to_string()]).unwrap();
        // The passing loop is the same length as the main piece it replaces.
        assert!((looped.length - main.length).abs() < 1.0);
        // The loop road swings away from the main line.
        assert!(
            looped
                .sample(4500.0)
                .position
                .distance(main.sample(4500.0).position)
                > 50.0
        );
        // The dead-end siding ends the line at 11000 + 800 m.
        let siding =
            TrackPath::from_ron_with(NORTHLINE_RON, &["Highside Junction".to_string()]).unwrap();
        assert!((siding.length - 11_800.0).abs() < 1.0, "{}", siding.length);
        // Unknown switch names change nothing.
        let unknown =
            TrackPath::from_ron_with(NORTHLINE_RON, &["No Such Switch".to_string()]).unwrap();
        assert!((unknown.length - main.length).abs() < 0.01);
    }

    /// Check that consecutive track samples join without gaps and that each
    /// step heading points along the line between its neighbours.
    fn assert_track_is_continuous(track: &TrackPath, label: &str) {
        assert!(track.steps.len() > 10, "{label}: too few samples");
        let mut worst_gap = 0.0_f32;
        let mut worst_tangent = 0.0_f32;
        let mut worst_turn = 0.0_f32;
        for i in 1..track.steps.len() {
            let a = track.steps[i - 1];
            let b = track.steps[i];
            let d = b.position - a.position;
            let flat = Vec3::new(d.x, 0.0, d.z);
            let step = flat.length();
            if step > 0.05 {
                // No gaps or jumps: each step is the uniform 2 m sample step
                // (curves shorten the horizontal chord only slightly).
                worst_gap = worst_gap.max((step - track.step_len).abs());
                let tangent = Vec3::new(b.heading.sin(), 0.0, b.heading.cos());
                let cos = (flat / step).dot(tangent);
                worst_tangent = worst_tangent.max(1.0 - cos);
            }
            // Curves are smooth: a 2 m step never turns sharply.
            let mut dh = b.heading - a.heading;
            while dh > std::f32::consts::PI {
                dh -= std::f32::consts::TAU;
            }
            while dh < -std::f32::consts::PI {
                dh += std::f32::consts::TAU;
            }
            worst_turn = worst_turn.max(dh.abs());
        }
        assert!(
            worst_gap < 0.6,
            "{label}: track gap or jump of {worst_gap:.2} m between samples"
        );
        assert!(
            worst_tangent < 0.02,
            "{label}: heading leaves the tangent (1-cos {worst_tangent:.4})"
        );
        assert!(
            worst_turn < 0.05,
            "{label}: sharp heading change of {worst_turn:.3} rad in one step"
        );
    }

    #[test]
    fn builtin_tracks_are_continuous_and_headings_follow_tangent() {
        let first = TrackPath::load_default().unwrap();
        assert_track_is_continuous(&first, "Cedar Valley Line");
        let second = RouteCatalog::builtin().load_track(1).unwrap();
        assert_track_is_continuous(&second, "Pennine Moors Line");
    }

    #[test]
    fn openrails_sample_track_is_continuous_and_headings_follow_tangent() {
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/SampleLine");
        let track = crate::openrails::load_route_track(&folder).unwrap();
        assert_track_is_continuous(&track, "Sample OpenRails Line");
    }

    #[test]
    fn track_obj_quaternion_points_along_the_track_tangent() {
        // A TrackObj quaternion for forward heading h stores the opposite
        // Y rotation (OpenRails Z-flipped convention). The converted Bevy
        // rotation must send local +Z along the raw world tangent.
        for h in [-1.2_f32, -0.4, 0.0, 0.35, 1.7, 2.6] {
            let q = crate::openrails::track_piece_rotation([
                0.0,
                -(h * 0.5).sin(),
                0.0,
                (h * 0.5).cos(),
            ]);
            let forward = q * Vec3::Z;
            let tangent = Vec3::new(h.sin(), 0.0, h.cos());
            assert!(
                forward.distance(tangent) < 1e-3,
                "heading {h}: forward {forward:?} != tangent {tangent:?}"
            );
        }
    }

    #[test]
    fn speed_posts_follow_direction_and_rear_clear_rule() {
        let mut track = TrackPath::from_ron(
            "(name: \"Limits\", description: \"\", speed_limit_kmh: 100.0, segments: [(name: \"Line\", length_m: 1200.0, curve: Straight, grade_percent: 0.0)])",
        )
        .unwrap();
        let post = |at_m: f32, limit_kmh: f32, direction: i8, resume: bool| SpeedLimit {
            at_m,
            limit_kmh,
            label: "post".to_string(),
            direction,
            resume,
        };
        track.set_openrails_speed_limits(
            100.0,
            vec![
                post(200.0, 50.0, 1, false),  // forward lower limit
                post(500.0, 80.0, 1, false),  // forward higher limit
                post(700.0, 40.0, -1, false), // reverse only: ignored forward
                post(900.0, 100.0, 1, true),  // forward resume to line limit
            ],
            false,
            0.0,
        );
        // Forward, 100 m train. Lower applies at the head; higher waits for
        // the whole train to clear the sign.
        assert!((track.speed_limit_for(199.0, 100.0, true) - 100.0).abs() < 0.01);
        assert!((track.speed_limit_for(200.5, 100.0, true) - 50.0).abs() < 0.01);
        assert!((track.speed_limit_for(599.0, 100.0, true) - 50.0).abs() < 0.01);
        assert!((track.speed_limit_for(600.5, 100.0, true) - 80.0).abs() < 0.01);
        assert!((track.speed_limit_for(701.0, 100.0, true) - 80.0).abs() < 0.01);
        assert!((track.speed_limit_for(999.5, 100.0, true) - 80.0).abs() < 0.01);
        assert!((track.speed_limit_for(1000.5, 100.0, true) - 100.0).abs() < 0.01);
        // Reverse reads the reverse-facing 40 limit; the forward signs do not apply.
        assert!((track.speed_limit_for(800.0, 100.0, false) - 40.0).abs() < 0.01);
        assert!((track.speed_limit_for(650.0, 100.0, false) - 40.0).abs() < 0.01);
        assert!((track.speed_limit_for(850.0, 100.0, false) - 100.0).abs() < 0.01);
        // Next sign ahead follows the direction too.
        let next = track.next_limit_for(450.0, 100.0, true).unwrap();
        assert!((next.0 - 50.0).abs() < 0.01 && (next.1 - 80.0).abs() < 0.01);
        let back = track.next_limit_for(850.0, 100.0, false).unwrap();
        assert!((back.0 - 50.0).abs() < 0.01 && (back.1 - 40.0).abs() < 0.01);
    }
}

#[cfg(test)]
mod smooth_path_tests {
    use super::*;

    fn test_track() -> TrackPath {
        TrackPath::from_parts(
            "smooth-test".to_string(),
            "synthetic".to_string(),
            vec![
                ("straight".to_string(), 100.0, 0.0, 0.0),
                ("climb".to_string(), 120.0, 0.0, 1.5),
                ("curve".to_string(), 200.0, 1.0 / 300.0, 0.0),
                ("descent".to_string(), 100.0, -1.0 / 450.0, -1.2),
                ("exit".to_string(), 280.0, 0.0, 0.0),
            ],
        )
        .unwrap()
    }

    #[test]
    fn exact_piece_sampling_follows_the_arc_not_a_chord() {
        let track = test_track();
        // Straight: 10 m along +Z.
        let p = track.sample(10.0).position;
        assert!((p.x).abs() < 1e-5 && (p.z - 10.0).abs() < 1e-4, "{p:?}");
        // On the left curve the sample must stay on the circle of radius 300,
        // not cut a straight chord between 2 m samples.
        let curve_start = 220.0_f32;
        let start = track.sample(curve_start);
        let center =
            start.position + Vec3::new(start.heading.cos(), 0.0, -start.heading.sin()) * 300.0;
        for u in [0.37_f32, 1.1, 37.4, 99.9, 173.2] {
            let sample = track.sample(curve_start + u);
            let radius = ((sample.position.x - center.x).powi(2)
                + (sample.position.z - center.z).powi(2))
            .sqrt();
            assert!((radius - 300.0).abs() < 0.01, "u {u}: radius {radius}");
            let expected_heading = start.heading + u / 300.0;
            assert!(
                (sample.heading - expected_heading).abs() < 2e-5,
                "u {u}: heading {} != {expected_heading}",
                sample.heading
            );
        }
        // Across a section joint the sample must not jump.
        for joint in [100.0_f32, 220.0, 420.0, 520.0] {
            let before = track.sample(joint - 1e-3).position;
            let after = track.sample(joint + 1e-3).position;
            let gap = before.distance(after);
            assert!(gap < 0.01, "joint {joint}: gap {gap}");
        }
    }

    #[test]
    fn unwrapped_heading_crosses_the_pi_seam_without_a_jump() {
        // R = 20 m over 100 m turns 5 rad, well past +/-PI.
        let track = TrackPath::from_parts(
            "seam".to_string(),
            String::new(),
            vec![("turn".to_string(), 100.0, 1.0 / 20.0, 0.0)],
        )
        .unwrap();
        let mut previous = track.sample(0.0).position;
        let mut previous_heading = track.sample(0.0).heading;
        let mut s = 0.25_f32;
        while s <= 100.0 {
            let sample = track.sample(s);
            let dh = sample.heading - previous_heading;
            assert!(dh.abs() < 0.05, "heading jump {dh} at s {s}");
            assert!(
                sample.position.distance(previous) < 1.0,
                "position jump at s {s}"
            );
            previous = sample.position;
            previous_heading = sample.heading;
            s += 0.25;
        }
        assert!(
            previous_heading - track.sample(0.0).heading > std::f32::consts::PI,
            "heading was wrapped: {previous_heading}"
        );
    }

    #[test]
    fn nearest_s_is_continuous_between_steps() {
        let track = test_track();
        // Points halfway between 2 m step samples must return a halfway s,
        // not a value quantised to the 2 m step grid.
        let a = track.sample(400.5).position;
        let b = track.sample(401.5).position;
        let mid = a.lerp(b, 0.5);
        let nearest = track.nearest_s(mid);
        assert!((nearest - 401.0).abs() < 0.05, "nearest_s {nearest}");
    }
}
