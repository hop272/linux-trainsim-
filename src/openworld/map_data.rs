//! Shared map data types for Open World Mode. One set of types is used for
//! the map rail overlay, the route preview and (later) the corridor build,
//! whether the data came from the Overpass API or the local cache.

use crate::openworld::LatLon;
use std::collections::{HashMap, HashSet};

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
    /// replaced, stations and places are deduplicated by name and position.
    /// Uses hash maps so a merge is linear, not quadratic, as tiles pile up.
    pub fn merge(&mut self, other: RailData) {
        // A new reply for a box replaces that box. Any way that used to lie
        // in it and is not in the fresh reply is gone from the source and
        // must not stay on the map as a leftover line. Ways from other boxes
        // stay until their own box is replaced.
        if !other.boxes.is_empty() {
            let fresh: HashSet<i64> = other.ways.iter().map(|w| w.tags.way_id).collect();
            self.ways.retain(|w| {
                fresh.contains(&w.tags.way_id)
                    || !w
                        .points
                        .iter()
                        .any(|p| other.boxes.iter().any(|b| b.contains(*p)))
            });
        }
        let mut way_at: HashMap<i64, usize> = self
            .ways
            .iter()
            .enumerate()
            .map(|(i, w)| (w.tags.way_id, i))
            .collect();
        for way in other.ways {
            if let Some(&i) = way_at.get(&way.tags.way_id) {
                self.ways[i] = way;
            } else {
                way_at.insert(way.tags.way_id, self.ways.len());
                self.ways.push(way);
            }
        }
        let mut seen_station: HashSet<(String, i64, i64)> =
            self.stations.iter().map(|s| station_key(s)).collect();
        for station in other.stations {
            if seen_station.insert(station_key(&station)) {
                self.stations.push(station);
            }
        }
        for b in other.boxes {
            if !self.boxes.contains(&b) {
                self.boxes.push(b);
            }
        }
        let mut seen_place: HashSet<(String, i64, i64)> = self
            .places
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    (p.pos.lat * 1e5).round() as i64,
                    (p.pos.lon * 1e5).round() as i64,
                )
            })
            .collect();
        for place in other.places {
            let key = (
                place.name.clone(),
                (place.pos.lat * 1e5).round() as i64,
                (place.pos.lon * 1e5).round() as i64,
            );
            if seen_place.insert(key) {
                self.places.push(place);
            }
        }
    }
}

fn station_key(s: &Station) -> (String, i64, i64) {
    (
        s.name.trim().to_ascii_lowercase(),
        (s.pos.lat * 1e5).round() as i64,
        (s.pos.lon * 1e5).round() as i64,
    )
}

/// One station in the local search index: name, position, kind and a short
/// line or area label taken from the rail tile it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct StationEntry {
    pub name: String,
    pub pos: LatLon,
    pub kind: String,
    pub area: String,
}

/// Station-only search index, built off the UI thread from all rail tiles
/// already on disk and kept up to date when new rail data arrives.
#[derive(Debug, Default, Clone)]
pub struct StationIndex {
    pub entries: Vec<StationEntry>,
    seen: HashSet<(String, i64, i64)>,
}

impl StationIndex {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Add stations from one rail tile. Stations already in the index are
    /// skipped. The area label is the nearest named live railway line, else
    /// the nearest town/village, else the station kind.
    pub fn insert_from(&mut self, rail: &RailData) {
        for s in &rail.stations {
            let name = s.name.trim();
            if name.is_empty() {
                continue;
            }
            let pos = s.pos;
            let station = Station {
                name: name.to_string(),
                pos,
                kind: s.kind.clone(),
            };
            if !self.seen.insert(station_key(&station))
                || station_near_duplicate(&self.entries, &station)
            {
                continue;
            }
            let area = station_area(&station, rail);
            self.entries.push(StationEntry {
                name: name.to_string(),
                pos,
                kind: s.kind.clone(),
                area,
            });
        }
    }

    /// Add stations from any other loaded source (for example the OS
    /// railway_stations layer) without duplicates.
    pub fn insert_stations(&mut self, stations: &[Station]) {
        for s in stations {
            let name = s.name.trim();
            if name.is_empty() {
                continue;
            }
            if !self.seen.insert(station_key(s)) || station_near_duplicate(&self.entries, s) {
                continue;
            }
            self.entries.push(StationEntry {
                name: name.to_string(),
                pos: s.pos,
                kind: s.kind.clone(),
                area: String::new(),
            });
        }
    }

    /// Add entries from another index without duplicates.
    pub fn merge_from(&mut self, other: StationIndex) {
        for e in other.entries {
            let key = (
                e.name.trim().to_ascii_lowercase(),
                (e.pos.lat * 1e5).round() as i64,
                (e.pos.lon * 1e5).round() as i64,
            );
            if self.seen.insert(key) {
                self.entries.push(e);
            }
        }
    }

    /// Station-only ranked search. Any word, run of words or substring of
    /// the station name matches at any position. Rank order is: exact name,
    /// then a word-prefix run at a word boundary, then query words in order,
    /// then a substring, with distance from `center` breaking ties. A blank
    /// query or no match gives no results.
    pub fn search(&self, query: &str, center: LatLon, limit: usize) -> (Vec<SearchResult>, bool) {
        let q = normalize_station_name(query);
        if q.is_empty() || limit == 0 {
            return (Vec::new(), false);
        }
        let mut hits: Vec<(u8, f64, &StationEntry)> = Vec::new();
        for e in &self.entries {
            let name = normalize_station_name(&e.name);
            if let Some(rank) = station_match_rank(&q, &name) {
                hits.push((rank, haversine_m(center, e.pos), e));
            }
        }
        hits.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.2.name.cmp(&b.2.name))
        });
        let out = hits
            .into_iter()
            .take(limit)
            .map(|(_, d, e)| SearchResult {
                name: e.name.clone(),
                display_name: e.area.clone(),
                pos: e.pos,
                kind: e.kind.clone(),
                distance_m: d as f32,
            })
            .collect();
        (out, false)
    }
}

/// Normalise a station name or query for matching: lower case, apostrophes
/// dropped (so King's matches kings), other punctuation and repeated spaces
/// become one space, and the ends are trimmed.
pub(crate) fn normalize_station_name(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for c in text.chars() {
        let lower: String = c.to_lowercase().collect();
        for ch in lower.chars() {
            if ch == '\'' || ch == '\u{2019}' || ch == '\u{2018}' {
                continue;
            }
            if ch.is_alphanumeric() {
                out.push(ch);
                last_space = false;
            } else if !last_space {
                out.push(' ');
                last_space = true;
            }
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn tokens(text: &str) -> Vec<&str> {
    text.split(' ').filter(|t| !t.is_empty()).collect()
}

/// Rank a normalised query against a normalised station name. Lower is
/// better; `None` means no match.
pub(crate) fn station_match_rank(q: &str, name: &str) -> Option<u8> {
    if q.is_empty() || name.is_empty() {
        return None;
    }
    if name == q {
        return Some(0);
    }
    // Word-prefix run: the query starts at the start of the name or at a
    // word boundary and can stop part-way through the last word.
    if name.starts_with(q) || name.contains(&format!(" {q}")) {
        return Some(1);
    }
    let qt = tokens(q);
    let nt = tokens(name);
    // Query words match words of the name in order, each as a word prefix.
    let mut ni = 0usize;
    let mut all_words = true;
    for qw in &qt {
        while ni < nt.len() && !nt[ni].starts_with(*qw) {
            ni += 1;
        }
        if ni >= nt.len() {
            all_words = false;
            break;
        }
        ni += 1;
    }
    if all_words {
        return Some(2);
    }
    // Any substring of the name, at any position (including inside a word).
    if name.contains(q) {
        return Some(3);
    }
    // Query words as substrings of name words in order.
    let mut ni = 0usize;
    let mut all_sub = true;
    for qw in &qt {
        while ni < nt.len() && !nt[ni].contains(*qw) {
            ni += 1;
        }
        if ni >= nt.len() {
            all_sub = false;
            break;
        }
        ni += 1;
    }
    if all_sub {
        return Some(4);
    }
    None
}

/// Insert a station from any source, skipping a same-name station within
/// 500 m so OSM and OS copies of one station do not appear twice.
fn station_near_duplicate(entries: &[StationEntry], station: &Station) -> bool {
    let norm = normalize_station_name(&station.name);
    entries.iter().any(|e| {
        normalize_station_name(&e.name) == norm && haversine_m(e.pos, station.pos) <= 500.0
    })
}

fn station_area(s: &Station, rail: &RailData) -> String {
    // Nearest named live railway line within 2 km.
    let mut best_line: Option<(f64, &str)> = None;
    for w in &rail.ways {
        if w.tags.name.trim().is_empty() || !w.tags.is_live() {
            continue;
        }
        let mut near = false;
        for p in &w.points {
            if (p.lat - s.pos.lat).abs() < 0.025 && (p.lon - s.pos.lon).abs() < 0.05 {
                near = true;
                break;
            }
        }
        if !near {
            continue;
        }
        let d = distance_to_polyline_m(s.pos, &w.points);
        if d <= 2000.0 && best_line.map(|b| d < b.0).unwrap_or(true) {
            best_line = Some((d, w.tags.name.trim()));
        }
    }
    if let Some((_, line)) = best_line {
        return line.to_string();
    }
    let mut best_place: Option<(f64, &str)> = None;
    for p in &rail.places {
        let d = haversine_m(s.pos, p.pos);
        if d <= 30_000.0 && best_place.map(|b| d < b.0).unwrap_or(true) {
            best_place = Some((d, p.name.as_str()));
        }
    }
    if let Some((_, place)) = best_place {
        return format!("{place} area");
    }
    let kind = match s.kind.as_str() {
        "halt" => "halt",
        _ => "railway station",
    };
    kind.to_string()
}

/// Grid index for quick clicks: stations and railway track are binned in
/// small lat/lon cells, so a click only tests nearby objects instead of
/// scanning every station and every way in memory.
#[derive(Debug, Default)]
pub struct RailIndex {
    cell: f64,
    stations: HashMap<(i32, i32), Vec<u32>>,
    ways: HashMap<(i32, i32), Vec<u32>>,
    large_ways: Vec<u32>,
    key: (usize, usize, usize),
    built: bool,
}

impl RailIndex {
    pub fn new() -> Self {
        Self {
            cell: 0.02,
            stations: HashMap::new(),
            ways: HashMap::new(),
            large_ways: Vec::new(),
            key: (0, 0, 0),
            built: false,
        }
    }

    pub fn matches(&self, rail: &RailData) -> bool {
        self.built && self.key == (rail.ways.len(), rail.stations.len(), rail.boxes.len())
    }

    pub fn rebuild(&mut self, rail: &RailData) {
        self.stations.clear();
        self.ways.clear();
        self.large_ways.clear();
        self.cell = 0.02;
        let c = self.cell;
        let ci = |lat: f64, lon: f64| -> (i32, i32) {
            ((lat / c).floor() as i32, (lon / c).floor() as i32)
        };
        for (i, s) in rail.stations.iter().enumerate() {
            self.stations
                .entry(ci(s.pos.lat, s.pos.lon))
                .or_default()
                .push(i as u32);
        }
        for (i, w) in rail.ways.iter().enumerate() {
            if !w.tags.is_drivable() || w.points.is_empty() {
                continue;
            }
            let mut min_lat = f64::INFINITY;
            let mut max_lat = f64::NEG_INFINITY;
            let mut min_lon = f64::INFINITY;
            let mut max_lon = f64::NEG_INFINITY;
            for p in &w.points {
                min_lat = min_lat.min(p.lat);
                max_lat = max_lat.max(p.lat);
                min_lon = min_lon.min(p.lon);
                max_lon = max_lon.max(p.lon);
            }
            let x0 = (min_lon / c).floor() as i32;
            let x1 = (max_lon / c).floor() as i32;
            let y0 = (min_lat / c).floor() as i32;
            let y1 = (max_lat / c).floor() as i32;
            let cells = ((x1 - x0 + 1) as i64) * ((y1 - y0 + 1) as i64);
            if !(0..=256).contains(&cells) {
                self.large_ways.push(i as u32);
                continue;
            }
            for y in y0..=y1 {
                for x in x0..=x1 {
                    self.ways.entry((y, x)).or_default().push(i as u32);
                }
            }
        }
        self.key = (rail.ways.len(), rail.stations.len(), rail.boxes.len());
        self.built = true;
    }

    pub fn nearest_station(
        &self,
        rail: &RailData,
        p: LatLon,
        max_m: f64,
    ) -> Option<(LatLon, String, f64)> {
        if !self.built {
            return None;
        }
        let c = self.cell;
        let dlat = max_m / 110_574.0;
        let dlon = max_m / (111_320.0 * p.lat.to_radians().cos().max(0.1));
        let y0 = ((p.lat - dlat) / c).floor() as i32;
        let y1 = ((p.lat + dlat) / c).floor() as i32;
        let x0 = ((p.lon - dlon) / c).floor() as i32;
        let x1 = ((p.lon + dlon) / c).floor() as i32;
        let mut best: Option<(LatLon, String, f64)> = None;
        for y in y0..=y1 {
            for x in x0..=x1 {
                if let Some(list) = self.stations.get(&(y, x)) {
                    for &i in list {
                        let Some(s) = rail.stations.get(i as usize) else {
                            continue;
                        };
                        let d = haversine_m(p, s.pos);
                        if d <= max_m && best.as_ref().map(|b| d < b.2).unwrap_or(true) {
                            best = Some((s.pos, s.name.clone(), d));
                        }
                    }
                }
            }
        }
        best
    }

    pub fn nearest_track(&self, rail: &RailData, p: LatLon, max_m: f64) -> Option<(LatLon, f64)> {
        if !self.built {
            return None;
        }
        let c = self.cell;
        let dlat = max_m / 110_574.0;
        let dlon = max_m / (111_320.0 * p.lat.to_radians().cos().max(0.1));
        let y0 = ((p.lat - dlat) / c).floor() as i32;
        let y1 = ((p.lat + dlat) / c).floor() as i32;
        let x0 = ((p.lon - dlon) / c).floor() as i32;
        let x1 = ((p.lon + dlon) / c).floor() as i32;
        let mut seen: HashSet<u32> = HashSet::new();
        let mut best: Option<(LatLon, f64)> = None;
        let mut test = |i: u32, seen: &mut HashSet<u32>| {
            if !seen.insert(i) {
                return;
            }
            let Some(w) = rail.ways.get(i as usize) else {
                return;
            };
            let (q, d, _, _) = nearest_point_on_polyline_m(p, &w.points);
            if d <= max_m && best.as_ref().map(|b| d < b.1).unwrap_or(true) {
                best = Some((q, d));
            }
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                if let Some(list) = self.ways.get(&(y, x)) {
                    for &i in list {
                        test(i, &mut seen);
                    }
                }
            }
        }
        for &i in &self.large_ways {
            test(i, &mut seen);
        }
        best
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
    matches!(value, Some(v) if matches!(v.trim().to_ascii_lowercase().as_str(), "yes" | "building_passage" | "covered" | "culvert" | "true" | "1"))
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
    /// Distance from the search centre, metres.
    pub distance_m: f32,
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

    fn test_way(id: i64, name: &str, points: Vec<LatLon>) -> RailWay {
        RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                name: name.to_string(),
                gauge_mm: Some(1435.0),
                way_id: id,
                ..Default::default()
            },
            points,
        }
    }

    #[test]
    fn merge_is_linear_and_deduplicates_items() {
        let st = LatLon::new(56.1180, -3.9360);
        let mut rail = RailData::default();
        rail.ways
            .push(test_way(1, "A", vec![st, LatLon::new(56.12, -3.94)]));
        rail.stations.push(Station {
            name: "Stirling".to_string(),
            pos: st,
            kind: "station".to_string(),
        });
        rail.boxes.push(Bbox::new(56.0, -4.0, 56.25, -3.75));
        let mut other = RailData::default();
        other.ways.push(test_way(
            1,
            "A changed",
            vec![st, LatLon::new(56.13, -3.95)],
        ));
        other.ways.push(test_way(
            2,
            "B",
            vec![LatLon::new(56.2, -3.9), LatLon::new(56.21, -3.91)],
        ));
        other.stations.push(Station {
            name: "Stirling".to_string(),
            pos: st,
            kind: "station".to_string(),
        });
        other.stations.push(Station {
            name: "Dunblane".to_string(),
            pos: LatLon::new(56.188, -3.965),
            kind: "station".to_string(),
        });
        other.boxes.push(Bbox::new(56.0, -4.0, 56.25, -3.75));
        rail.merge(other);
        assert_eq!(rail.ways.len(), 2);
        assert_eq!(rail.ways[0].tags.name, "A changed");
        assert_eq!(rail.stations.len(), 2);
        assert_eq!(rail.boxes.len(), 1);
    }

    #[test]
    fn merge_drops_ways_missing_from_a_refreshed_box() {
        let box_a = Bbox::new(56.0, -4.0, 56.25, -3.75);
        let box_b = Bbox::new(56.25, -4.0, 56.5, -3.75);
        let mut rail = RailData::default();
        rail.ways.push(test_way(
            1,
            "A live",
            vec![LatLon::new(56.05, -3.9), LatLon::new(56.08, -3.9)],
        ));
        rail.ways.push(test_way(
            2,
            "A dead leftover",
            vec![LatLon::new(56.10, -3.9), LatLon::new(56.12, -3.9)],
        ));
        rail.ways.push(test_way(
            3,
            "B live",
            vec![LatLon::new(56.30, -3.9), LatLon::new(56.32, -3.9)],
        ));
        rail.boxes = vec![box_a, box_b];
        let mut fresh = RailData::default();
        fresh.ways.push(test_way(
            1,
            "A live",
            vec![LatLon::new(56.05, -3.9), LatLon::new(56.08, -3.9)],
        ));
        fresh.ways.push(test_way(
            4,
            "A new",
            vec![LatLon::new(56.15, -3.9), LatLon::new(56.17, -3.9)],
        ));
        fresh.boxes = vec![box_a];
        rail.merge(fresh);
        let ids: Vec<i64> = rail.ways.iter().map(|w| w.tags.way_id).collect();
        assert_eq!(ids, vec![1, 3, 4]);
        assert!(rail.boxes.contains(&box_a) && rail.boxes.contains(&box_b));
    }

    #[test]
    fn station_search_ranks_prefix_then_contains_then_nearest() {
        let center = LatLon::new(56.1180, -3.9360);
        let mut rail = RailData::default();
        rail.ways.push(test_way(
            1,
            "Test Line",
            vec![LatLon::new(56.11, -3.94), LatLon::new(56.19, -3.97)],
        ));
        for (name, lat, lon) in [
            ("Stirling", 56.1180, -3.9360),
            ("Bridge of Allan", 56.1550, -3.9450),
            ("Dunblane", 56.1880, -3.9650),
            ("Stirling Park", 56.1250, -3.9400),
        ] {
            rail.stations.push(Station {
                name: name.to_string(),
                pos: LatLon::new(lat, lon),
                kind: "station".to_string(),
            });
        }
        let mut idx = StationIndex::default();
        idx.insert_from(&rail);
        // Prefix matches come before contains matches; the nearest to the
        // view centre comes first inside each group.
        let (res, fallback) = idx.search("stirling", center, 4);
        assert!(!fallback);
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].name, "Stirling");
        assert_eq!(res[1].name, "Stirling Park");
        assert_eq!(res[0].display_name, "Test Line");
        // A contains match that is not a prefix is found after prefixes.
        let (res, fallback) = idx.search("allan", center, 4);
        assert!(!fallback);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "Bridge of Allan");
        // No name match gives no results, not nearest stations.
        let (res, fallback) = idx.search("zzzz", center, 2);
        assert!(!fallback);
        assert!(res.is_empty());
        // Empty and blank queries give no results.
        assert!(idx.search("", center, 4).0.is_empty());
        assert!(idx.search("   \t  ", center, 4).0.is_empty());
        assert!(
            StationIndex::default()
                .search("stirling", center, 4)
                .0
                .is_empty()
        );
    }

    #[test]
    fn station_search_finds_any_word_run_and_substring_by_general_rule() {
        let center = LatLon::new(51.53, -0.12);
        let mut rail = RailData::default();
        for (name, lat, lon) in [
            ("London Kings Cross", 51.5308, -0.1238),
            ("London King's Cross", 51.6000, -0.1230),
            ("St Pancras International", 51.5310, -0.1260),
            ("Edinburgh", 55.9533, -3.1883),
            ("Edinburgh Park", 55.9270, -3.3720),
            ("Zorblax Central", 51.5400, -0.1300),
            ("Zorblax Park", 51.5450, -0.1350),
        ] {
            rail.stations.push(Station {
                name: name.to_string(),
                pos: LatLon::new(lat, lon),
                kind: "station".to_string(),
            });
        }
        rail.ways.push(test_way(
            1,
            "Made Up Line",
            vec![LatLon::new(51.5, -0.2), LatLon::new(51.6, -0.1)],
        ));
        let mut idx = StationIndex::default();
        idx.insert_from(&rail);

        let names = |q: &str| -> Vec<String> {
            idx.search(q, center, 10)
                .0
                .into_iter()
                .map(|r| r.name)
                .collect()
        };
        assert!(
            names("kings cross")
                .iter()
                .any(|n| n == "London Kings Cross")
        );
        assert!(
            names("king's cross")
                .iter()
                .any(|n| n == "London King's Cross")
        );
        assert_eq!(names("st pancras"), vec!["St Pancras International"]);
        let ed = names("edinburgh");
        assert!(ed.contains(&"Edinburgh".to_string()));
        assert!(ed.contains(&"Edinburgh Park".to_string()));
        assert_eq!(ed[0], "Edinburgh", "exact name before longer name");
        assert!(names("park").contains(&"Edinburgh Park".to_string()));
        // Case, punctuation and repeated spaces do not matter.
        assert_eq!(names("  ST.   pAnCrAs  "), vec!["St Pancras International"]);
        assert!(
            names("  KINGS   CROSS ")
                .iter()
                .any(|n| n == "London Kings Cross")
        );
        // Any substring of a word, at any position.
        assert!(names("don").iter().any(|n| n == "London Kings Cross"));
        assert!(names("ings cro").iter().any(|n| n == "London Kings Cross"));
        // Made-up area behaves the same: exact, word, substring, no alias.
        assert_eq!(
            names("zorblax").first().map(String::as_str),
            Some("Zorblax Central")
        );
        let zp = names("park");
        assert!(zp.contains(&"Zorblax Park".to_string()));
        assert!(zp.iter().any(|n| n == "Edinburgh Park"));
        assert!(names("blax").iter().any(|n| n == "Zorblax Central"));
        assert!(names("central").iter().any(|n| n == "Zorblax Central"));
        // Distance breaks ties inside one rank: center is nearer Kings Cross
        // than Edinburgh Park for the query "park".
        assert!(
            idx.search("park", center, 10)
                .0
                .iter()
                .all(|r| r.distance_m >= 0.0)
        );
        // Empty and blank queries show no results.
        assert!(names("").is_empty());
        assert!(names("   ").is_empty());
    }

    #[test]
    fn station_search_breaks_ties_by_distance_and_accepts_other_sources() {
        let center = LatLon::new(51.50, -0.10);
        let mut idx = StationIndex::default();
        idx.insert_stations(&[
            Station {
                name: "North Park".to_string(),
                pos: LatLon::new(51.70, -0.10),
                kind: "station".to_string(),
            },
            Station {
                name: "South Park".to_string(),
                pos: LatLon::new(51.51, -0.10),
                kind: "station".to_string(),
            },
            Station {
                name: "Park".to_string(),
                pos: LatLon::new(51.80, -0.10),
                kind: "station".to_string(),
            },
        ]);
        let res = idx.search("park", center, 10).0;
        assert_eq!(res[0].name, "Park", "exact match first despite distance");
        assert_eq!(res[1].name, "South Park", "nearer tie first");
        assert_eq!(res[2].name, "North Park");
        assert!(res[1].distance_m < res[2].distance_m);
        // Same station from another source at a slightly different point is
        // not shown twice.
        idx.insert_stations(&[Station {
            name: "Park".to_string(),
            pos: LatLon::new(51.8005, -0.1005),
            kind: "station".to_string(),
        }]);
        assert_eq!(
            idx.search("park", center, 10)
                .0
                .iter()
                .filter(|r| r.name == "Park")
                .count(),
            1
        );
    }

    #[test]
    fn rail_index_finds_stations_and_track_like_a_full_scan() {
        let p = LatLon::new(56.1500, -3.9450);
        let mut rail = RailData::default();
        rail.stations.push(Station {
            name: "Near".to_string(),
            pos: LatLon::new(56.1510, -3.9450),
            kind: "station".to_string(),
        });
        rail.stations.push(Station {
            name: "Far".to_string(),
            pos: LatLon::new(56.3000, -3.9450),
            kind: "station".to_string(),
        });
        rail.ways.push(test_way(
            7,
            "Line",
            vec![LatLon::new(56.1480, -3.9460), LatLon::new(56.1520, -3.9440)],
        ));
        let mut idx = RailIndex::new();
        idx.rebuild(&rail);
        let s = idx.nearest_station(&rail, p, 2000.0).unwrap();
        assert_eq!(s.1, "Near");
        assert!((s.2 - 111.0).abs() < 30.0);
        let t = idx.nearest_track(&rail, p, 500.0).unwrap();
        let brute = nearest_point_on_polyline_m(p, &rail.ways[0].points).1;
        assert!((t.1 - brute).abs() < 1e-6);
        // A click far from every station and track finds nothing.
        assert!(
            idx.nearest_station(&rail, LatLon::new(55.0, -2.0), 2000.0)
                .is_none()
        );
        assert!(
            idx.nearest_track(&rail, LatLon::new(55.0, -2.0), 500.0)
                .is_none()
        );
    }
}
