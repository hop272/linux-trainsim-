//! Shared map data types for Open World Mode. One set of types is used for
//! the map rail overlay, the route preview and (later) the corridor build,
//! whether the data came from the Overpass API or the local cache.

use crate::openworld::LatLon;

/// Edge of a rail data tile in degrees of latitude and longitude. One tile
/// is about 28 km east-west and 17 km north-south at mid latitudes: small
/// enough for a fast Overpass reply, and the same place always maps to the
/// same tile, so the disk cache hits on the next launch.
pub const TILE_DEG: f64 = 0.25;

/// Bounding box in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bbox {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl Bbox {
    pub fn new(south: f64, west: f64, north: f64, east: f64) -> Self {
        Self {
            south: south.min(north),
            west: west.min(east),
            north: south.max(north),
            east: west.max(east),
        }
    }

    pub fn around(a: LatLon, b: LatLon, margin_deg: f64) -> Self {
        Self {
            south: a.lat.min(b.lat) - margin_deg,
            west: a.lon.min(b.lon) - margin_deg,
            north: a.lat.max(b.lat) + margin_deg,
            east: a.lon.max(b.lon) + margin_deg,
        }
    }

    pub fn expand(self, margin_deg: f64) -> Self {
        Self {
            south: self.south - margin_deg,
            west: self.west - margin_deg,
            north: self.north + margin_deg,
            east: self.east + margin_deg,
        }
    }

    /// The tile of `step` degrees that holds the point.
    pub fn tile_at(lat: f64, lon: f64, step: f64) -> Self {
        let south = (lat / step).floor() * step;
        let west = (lon / step).floor() * step;
        Self {
            south,
            west,
            north: south + step,
            east: west + step,
        }
    }

    /// Snap the edges outward to the tile grid of `step` degrees.
    pub fn snap_out(self, step: f64) -> Self {
        Self {
            south: (self.south / step).floor() * step,
            west: (self.west / step).floor() * step,
            north: (self.north / step).ceil() * step,
            east: (self.east / step).ceil() * step,
        }
    }

    /// Tiles of `step` degrees that cover this box, south to north and west
    /// to east. A box that needs more than nine tiles comes back as one
    /// snapped box instead, so a long route never sends a burst of requests.
    pub fn tiles(self, step: f64) -> Vec<Bbox> {
        let snapped = self.snap_out(step);
        let nx = ((snapped.east - snapped.west) / step).round().max(1.0) as i32;
        let ny = ((snapped.north - snapped.south) / step).round().max(1.0) as i32;
        if nx * ny > 9 {
            return vec![snapped];
        }
        let mut out = Vec::with_capacity((nx * ny) as usize);
        for iy in 0..ny {
            for ix in 0..nx {
                let south = snapped.south + iy as f64 * step;
                let west = snapped.west + ix as f64 * step;
                out.push(Bbox {
                    south,
                    west,
                    north: south + step,
                    east: west + step,
                });
            }
        }
        out
    }

    pub fn contains(&self, p: LatLon) -> bool {
        p.lat >= self.south && p.lat <= self.north && p.lon >= self.west && p.lon <= self.east
    }

    pub fn contains_box(&self, other: &Bbox) -> bool {
        other.south >= self.south
            && other.north <= self.north
            && other.west >= self.west
            && other.east <= self.east
    }

    pub fn intersects(&self, other: &Bbox) -> bool {
        !(other.south > self.north
            || other.north < self.south
            || other.west > self.east
            || other.east < self.west)
    }

    /// Quantised key used for caching and requests: a 0.01 degree grid.
    pub fn key(&self) -> (i64, i64, i64, i64) {
        let q = |v: f64| (v * 100.0).round() as i64;
        (q(self.south), q(self.west), q(self.north), q(self.east))
    }
}

/// How near a dead line a station label, a platform or a rail node may sit
/// before it belongs to that dead line. A feature that also has a live
/// track within this reach stays.
pub const STATION_ON_DEAD_LINE_M: f64 = 250.0;
pub const PLATFORM_ON_DEAD_LINE_M: f64 = 15.0;
pub const RAIL_NODE_ON_DEAD_LINE_M: f64 = 12.0;

/// OSM keys that turn a railway feature into a dead one: a line that is
/// abandoned, disused, dismantled, razed, planned or under construction.
pub const DEAD_RAIL_KEYS: [&str; 7] = [
    "abandoned:railway",
    "disused:railway",
    "razed:railway",
    "construction:railway",
    "proposed:railway",
    "dismantled:railway",
    "removed:railway",
];

/// OSM `railway=*` values for lines that are not in use or not built yet.
/// A line with one of these values must not load.
pub fn is_dead_rail_kind(kind: &str) -> bool {
    matches!(
        kind.trim(),
        "abandoned"
            | "disused"
            | "dismantled"
            | "razed"
            | "removed"
            | "lifted"
            | "proposed"
            | "construction"
    )
}

/// True when a `railway=*` value names a line (a way that is drawn as
/// track on the map or built as track in the world), not a station,
/// platform, signal or other rail node.
pub fn is_rail_line_kind(kind: &str) -> bool {
    matches!(
        kind.trim(),
        "rail"
            | "light_rail"
            | "narrow_gauge"
            | "preserved"
            | "tram"
            | "subway"
            | "funicular"
            | "miniature"
            | "monorail"
    )
}

/// True when the tags carry a dead railway key (`abandoned:railway=*`,
/// `disused:railway=*`, ...) with a real value.
pub fn has_dead_rail_key<'a>(get: impl Fn(&str) -> Option<&'a str>) -> bool {
    for key in DEAD_RAIL_KEYS {
        if let Some(v) = get(key) {
            let v = v.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("no") {
                return true;
            }
        }
    }
    for key in [
        "abandoned",
        "disused",
        "razed",
        "dismantled",
        "removed",
        "proposed",
        "construction",
    ] {
        if let Some(v) = get(key) {
            if matches!(v.trim(), "yes" | "rail" | "true" | "1") {
                return true;
            }
        }
    }
    false
}

/// The one shared filter for every OSM railway feature (way, node, station,
/// platform, signal): `get` returns a raw tag value. True only when the
/// feature is in use:
/// - no dead key (`abandoned:railway=*`, `disused:railway=*`, ...) and no
///   `abandoned=yes` / `disused=yes` tag;
/// - the `railway` tag is present and not a dead kind.
/// Kept kinds: rail, light_rail, narrow_gauge, preserved, tram, subway,
/// sidings, loops, yards and depots with a live `railway` tag, tunnels,
/// bridges, stations, halts, platforms, signals and switches.
pub fn rail_feature_is_live<'a>(get: impl Fn(&str) -> Option<&'a str>) -> bool {
    if has_dead_rail_key(&get) {
        return false;
    }
    match get("railway") {
        Some(kind) => !is_dead_rail_kind(kind),
        None => false,
    }
}

/// All fetched rail data (for one box or several merged boxes).
#[derive(Debug, Clone, Default)]
pub struct RailData {
    pub ways: Vec<RailWay>,
    pub stations: Vec<Station>,
    /// Towns, villages and suburbs shown as labels on the map.
    pub places: Vec<Place>,
    /// The boxes this data covers, so a new box can be served from memory.
    pub boxes: Vec<Bbox>,
}

impl RailData {
    pub fn is_empty(&self) -> bool {
        self.ways.is_empty() && self.stations.is_empty()
    }

    pub fn covers(&self, bbox: &Bbox) -> bool {
        self.boxes.iter().any(|b| b.contains_box(bbox))
    }

    /// Add a new box of data. Ways already present (same OSM way id) are
    /// replaced, stations are deduplicated by name and position.
    pub fn merge(&mut self, other: RailData) {
        for way in other.ways {
            if let Some(existing) = self
                .ways
                .iter_mut()
                .find(|w| w.tags.way_id == way.tags.way_id)
            {
                *existing = way;
            } else {
                self.ways.push(way);
            }
        }
        for station in other.stations {
            let dup = self.stations.iter().any(|s| {
                s.name == station.name
                    && (s.pos.lat - station.pos.lat).abs() < 1e-6
                    && (s.pos.lon - station.pos.lon).abs() < 1e-6
            });
            if !dup {
                self.stations.push(station);
            }
        }
        for b in other.boxes {
            self.boxes.push(b);
        }
        for place in other.places {
            let dup = self.places.iter().any(|p| {
                p.name == place.name
                    && (p.pos.lat - place.pos.lat).abs() < 1e-6
                    && (p.pos.lon - place.pos.lon).abs() < 1e-6
            });
            if !dup {
                self.places.push(place);
            }
        }
    }
}

/// True when an OSM `bridge` tag value marks a bridge structure on a way:
/// `yes`, `viaduct`, `aqueduct`, `true` or `1`.
pub fn is_bridge_tag(value: Option<&str>) -> bool {
    matches!(value, Some(v) if matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "viaduct" | "aqueduct" | "true" | "1"))
}

/// True when an OSM `tunnel` tag value marks a tunnel structure on a way:
/// `yes`, `building_passage`, `covered`, `true` or `1`.
pub fn is_tunnel_tag(value: Option<&str>) -> bool {
    matches!(value, Some(v) if matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "building_passage" | "covered" | "true" | "1"))
}

/// Parse an OSM length in metres (`height`, `bridge:height`): a plain number,
/// a number with `m`, or feet with `ft` or a single quote. Values that are
/// not a positive number give `None`.
pub fn parse_height_m(text: Option<&str>) -> Option<f32> {
    let t = text?.trim().to_ascii_lowercase();
    let mut num = String::new();
    let mut rest = String::new();
    for (i, ch) in t.char_indices() {
        if ch.is_ascii_digit() || (ch == '.' && !num.is_empty()) {
            if rest.is_empty() {
                num.push(ch);
            }
        } else if !ch.is_whitespace() {
            rest = t[i..].trim().to_string();
            break;
        }
    }
    let v: f32 = num.parse().ok()?;
    if !(v.is_finite() && v > 0.0) {
        return None;
    }
    let feet = rest.starts_with("ft") || rest.starts_with('\'');
    Some(if feet { v * 0.3048 } else { v })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RailTags {
    /// `rail`, `light_rail`, `disused`, `tram`, ...
    pub railway: String,
    pub name: String,
    /// Gauge in millimetres when tagged and parseable.
    pub gauge_mm: Option<f64>,
    /// True when a gauge tag exists but is not a plain millimetre value.
    pub gauge_odd: bool,
    /// `contact_line`, `rail`, `yes`, `no`, or empty.
    pub electrified: String,
    pub tracks: Option<u32>,
    /// Speed limit in km/h when tagged.
    pub maxspeed_kmh: Option<f64>,
    pub usage: String,
    pub service: String,
    /// A bridge tag form is present (`bridge=yes|viaduct|aqueduct` or
    /// `man_made=bridge`). Use `is_bridge()` for the full rule.
    pub bridge: bool,
    /// A tunnel tag form is present (`tunnel=yes|building_passage|covered` or
    /// `covered=yes`). Use `is_tunnel()` for the full rule.
    pub tunnel: bool,
    /// True when the way is tagged `cutting=yes`.
    pub cutting: bool,
    /// True when the way is tagged `embankment=yes`.
    pub embankment: bool,
    /// Tagged structure height in metres (`height` or `bridge:height`).
    pub height_m: Option<f32>,
    pub layer: i32,
    pub way_id: i64,
}

impl RailTags {
    /// A way that can be driven on in the standard gauge version.
    pub fn is_drivable(&self) -> bool {
        let kind_ok = matches!(self.railway.as_str(), "rail" | "light_rail");
        let gauge_ok = !self.gauge_odd
            && self
                .gauge_mm
                .map(|g| (g - 1435.0).abs() <= 15.0)
                .unwrap_or(true);
        kind_ok && gauge_ok
    }

    /// True when this way is a railway line in use (the same rule as the
    /// shared OSM filter: a dead kind never loads, a live kind does).
    pub fn is_live(&self) -> bool {
        !is_dead_rail_kind(&self.railway)
            && !matches!(self.railway.as_str(), "platform" | "station" | "halt")
    }

    /// A bridge in use: a bridge tag form on a way whose layer is not below
    /// ground. The layer must be above 0 when it is tagged; a way with no
    /// layer tag counts as on the surface.
    pub fn is_bridge(&self) -> bool {
        self.bridge && self.layer >= 0
    }

    /// A tunnel in use: a tunnel (or covered) tag form on a way whose layer is
    /// not above ground. The layer must be below 0 when it is tagged; a way
    /// with no layer tag counts as on the surface.
    pub fn is_tunnel(&self) -> bool {
        self.tunnel && self.layer <= 0
    }

    pub fn is_electrified(&self) -> bool {
        !matches!(
            self.electrified.as_str(),
            "" | "no" | "none" | "false" | "0"
        )
    }

    /// True when the gauge was not tagged at all, so 1435 mm was assumed.
    pub fn gauge_assumed(&self) -> bool {
        self.gauge_mm.is_none() && !self.gauge_odd
    }

    /// Route cost penalty for routing: main lines preferred, yards and
    /// sidings last, light rail slightly worse than heavy rail.
    pub fn cost_penalty(&self) -> f64 {
        let service = match self.service.as_str() {
            "" | "main" | "branch" | "passenger" | "freight" => 1.0,
            "spur" | "siding" | "yard" | "crossover" => 4.0,
            _ => 2.0,
        };
        let kind = if self.railway == "light_rail" {
            1.3
        } else {
            1.0
        };
        service * kind
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RailWay {
    pub tags: RailTags,
    pub points: Vec<LatLon>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub name: String,
    pub pos: LatLon,
    /// `station` or `halt` when from a railway node, `platform` when from a
    /// platform way.
    pub kind: String,
}

/// A named settlement for the map labels. `rank`: 0 city, 1 town,
/// 2 village or suburb, 3 hamlet.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub pos: LatLon,
    pub rank: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    pub name: String,
    pub display_name: String,
    pub pos: LatLon,
    pub kind: String,
}

/// Parse a gauge tag into millimetres. Plain numbers and `1435 mm` work;
/// feet-and-inches values are flagged as odd so they are not drivable.
pub fn parse_gauge_mm(text: &str) -> (Option<f64>, bool) {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return (None, false);
    }
    if t.contains("ft") || t.contains('\'') || t.contains("in") && t.contains('"') {
        return (None, true);
    }
    let cleaned = t.replace(',', "").replace("mm", " ");
    let first = cleaned.split_whitespace().next().unwrap_or("");
    match first.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 100.0 => (Some(v), false),
        _ => (None, true),
    }
}

/// Parse a maxspeed tag into km/h. `60 mph` becomes about 96.6; a bare
/// number is km/h. Words like `signals` give `None`.
pub fn parse_maxspeed_kmh(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    let mph = t.contains("mph");
    let number: String = t
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v: f64 = number.parse().ok()?;
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    Some(if mph { v * 1.609344 } else { v })
}

/// Great-circle distance in metres.
pub fn haversine_m(a: LatLon, b: LatLon) -> f64 {
    let r = 6_371_008.8_f64;
    let (p1, p2) = (a.lat.to_radians(), b.lat.to_radians());
    let dp = p2 - p1;
    let dl = (b.lon - a.lon).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

/// Shortest distance in metres from a point to a polyline.
pub fn distance_to_polyline_m(p: LatLon, line: &[LatLon]) -> f64 {
    nearest_point_on_polyline_m(p, line).1
}

/// Nearest point on a polyline to `p`: returns the point itself, the
/// distance in metres, the segment index and the position along that
/// segment (0 at its first point, 1 at its second point). Each segment is
/// projected on a local flat grid in metres around `p`, the projection is
/// clamped to the segment, and the result is converted back to lat/lon.
pub fn nearest_point_on_polyline_m(p: LatLon, line: &[LatLon]) -> (LatLon, f64, usize, f64) {
    if line.is_empty() {
        return (p, f64::INFINITY, 0, 0.0);
    }
    if line.len() == 1 {
        return (line[0], haversine_m(p, line[0]), 0, 0.0);
    }
    let lat0 = p.lat.to_radians();
    let mx = 111_320.0 * lat0.cos();
    let my = 110_574.0;
    let mut best = (p, f64::INFINITY, 0usize, 0.0f64);
    for (i, pair) in line.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let (ax, ay) = ((a.lon - p.lon) * mx, (a.lat - p.lat) * my);
        let (bx, by) = ((b.lon - p.lon) * mx, (b.lat - p.lat) * my);
        let dx = bx - ax;
        let dy = by - ay;
        let den = dx * dx + dy * dy;
        let t = if den <= 0.0 {
            0.0
        } else {
            (-(ax * dx + ay * dy) / den).clamp(0.0, 1.0)
        };
        let q = LatLon::new(a.lat + t * (b.lat - a.lat), a.lon + t * (b.lon - a.lon));
        let d = haversine_m(p, q);
        if d < best.1 {
            best = (q, d, i, t);
        }
    }
    best
}

/// True when `p` is within `within_m` of any of the lines (ways).
pub fn near_lines_m(p: LatLon, lines: &[Vec<LatLon>], within_m: f64) -> bool {
    lines
        .iter()
        .any(|line| distance_to_polyline_m(p, line) <= within_m)
}

/// True when `p` is within `within_m` of any rail way's track.
pub fn near_rail_ways_m(p: LatLon, ways: &[RailWay], within_m: f64) -> bool {
    ways.iter()
        .any(|w| distance_to_polyline_m(p, &w.points) <= within_m)
}

/// Shared rule for the features that hang off a track: a platform, signal,
/// mast, buffer stop or station label is dropped when it sits on a dead
/// line, and kept when it is not near a dead line or when a live track is
/// within reach too. `near_m` is the reach for this feature kind.
pub fn hangs_only_on_dead_line(
    p: LatLon,
    dead_lines: &[Vec<LatLon>],
    live_ways: &[RailWay],
    near_m: f64,
) -> bool {
    if dead_lines.is_empty() || !near_lines_m(p, dead_lines, near_m) {
        return false;
    }
    !near_rail_ways_m(p, live_ways, near_m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_are_stable_and_cover_the_box() {
        // A point maps to the same tile every time, and the tile holds it.
        let (lat, lon) = (56.1180, -3.9360);
        let t = Bbox::tile_at(lat, lon, TILE_DEG);
        assert!((t.north - t.south - TILE_DEG).abs() < 1e-9);
        assert!((t.east - t.west - TILE_DEG).abs() < 1e-9);
        assert!(t.contains(LatLon::new(lat, lon)));
        assert_eq!(
            t.key(),
            Bbox::tile_at(lat + 0.01, lon + 0.05, TILE_DEG).key()
        );
        // A small route box inside one tile asks for that one tile.
        let box1 = Bbox::around(
            LatLon::new(56.1180, -3.9360),
            LatLon::new(56.1880, -3.9650),
            0.02,
        );
        let tiles = box1.tiles(TILE_DEG);
        assert_eq!(tiles.len(), 1);
        assert!(tiles[0].contains_box(&box1));
        // A route across a tile edge asks for both tiles, each a full tile.
        let box2 = Bbox::around(LatLon::new(56.24, -3.9), LatLon::new(56.27, -3.8), 0.0);
        let tiles2 = box2.tiles(TILE_DEG);
        assert_eq!(tiles2.len(), 2);
        for tile in &tiles2 {
            assert!(tile.contains_box(&box2) || box2.intersects(tile));
            assert!((tile.north - tile.south - TILE_DEG).abs() < 1e-9);
        }
        // A very long route comes back as one snapped box, not a burst.
        let box3 = Bbox::around(LatLon::new(47.0, 8.0), LatLon::new(48.0, 9.0), 0.0);
        let tiles3 = box3.tiles(TILE_DEG);
        assert_eq!(tiles3.len(), 1);
        assert!(tiles3[0].contains_box(&box3));
    }
}
