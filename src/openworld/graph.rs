//! Rail graph and route search for Open World Mode.
//!
//! The same code runs for the map preview and for the final driving route.
//! It never invents a connection: junctions exist only where OSM ways share
//! vertices, and disused, dismantled, abandoned, tram, narrow gauge and
//! non-standard gauge lines are never drivable.

use crate::openworld::LatLon;
use crate::openworld::map_data::{RailData, RailWay, Station, distance_to_polyline_m, haversine_m};
use std::collections::{BinaryHeap, HashMap};

/// Hard snap limits when Start Driving is pressed.
pub const DRIVE_SNAP_STATION_M: f64 = 250.0;
pub const DRIVE_SNAP_RAIL_M: f64 = 80.0;
/// Snap limits used by the map preview and search picks.
pub const PREVIEW_SNAP_STATION_M: f64 = 2000.0;
pub const PREVIEW_SNAP_RAIL_M: f64 = 500.0;

#[derive(Debug, Clone, PartialEq)]
pub struct RoutePlan {
    /// The snapped start and end points on the railway.
    pub start: LatLon,
    pub end: LatLon,
    /// Polyline from start to end along the real track.
    pub points: Vec<LatLon>,
    pub length_m: f64,
    /// Names of stations and halts within 250 m of the path, in travel order.
    pub stations: Vec<String>,
    pub start_snap_m: f64,
    pub end_snap_m: f64,
    /// True when every edge on the path is tagged as electrified.
    pub electrified: bool,
    /// Fraction of the path length that is tagged as electrified.
    pub electrified_fraction: f64,
    /// True when any edge had no gauge tag (1435 mm assumed).
    pub gauge_assumed: bool,
    /// Highest OSM maxspeed on the path, when any edge has one.
    pub maxspeed_kmh: Option<f64>,
    pub tracks_max: u32,
    pub warnings: Vec<String>,
    pub way_count: usize,
}

impl RoutePlan {
    pub fn length_km(&self) -> f64 {
        self.length_m / 1000.0
    }

    /// True when the snap distances are tight enough to start driving.
    pub fn can_drive(&self) -> bool {
        self.start_snap_m <= DRIVE_SNAP_STATION_M && self.end_snap_m <= DRIVE_SNAP_STATION_M
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RouteError {
    TooClose,
    NoRailNearStart {
        nearest_m: f64,
        nonstandard_only: bool,
    },
    NoRailNearEnd {
        nearest_m: f64,
        nonstandard_only: bool,
    },
    NoPath {
        components: usize,
    },
}

impl RouteError {
    pub fn message(&self, start_name: &str, end_name: &str) -> String {
        match self {
            RouteError::TooClose => {
                "Start and end are on the same point of track. Pick two different stations."
                    .to_string()
            }
            RouteError::NoRailNearStart {
                nearest_m,
                nonstandard_only,
            } if *nonstandard_only => format!(
                "No standard gauge railway near {start_name}. The nearest railway is not standard gauge (1435 mm)."
            ),
            RouteError::NoRailNearStart { nearest_m, .. } => format!(
                "No railway near {start_name}. The nearest drivable rail is {:.0} m away.",
                nearest_m
            ),
            RouteError::NoRailNearEnd {
                nearest_m,
                nonstandard_only,
            } if *nonstandard_only => format!(
                "No standard gauge railway near {end_name}. The nearest railway is not standard gauge (1435 mm)."
            ),
            RouteError::NoRailNearEnd { nearest_m, .. } => format!(
                "No railway near {end_name}. The nearest drivable rail is {:.0} m away.",
                nearest_m
            ),
            RouteError::NoPath { components } => format!(
                "No continuous standard gauge rail path between {start_name} and {end_name}. The railway graph has {components} separate parts here."
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct VertexKey(i64, i64);

fn vertex_key(p: LatLon) -> VertexKey {
    VertexKey((p.lat * 1e7).round() as i64, (p.lon * 1e7).round() as i64)
}

struct Edge {
    a: VertexKey,
    b: VertexKey,
    /// Geometry from a to b, including intermediate vertices.
    points: Vec<LatLon>,
    length_m: f64,
    tags: usize,
    way_index: usize,
}

struct Graph {
    edges: Vec<Edge>,
    /// way index per distinct tag set
    ways: Vec<RailWay>,
    adjacency: HashMap<VertexKey, Vec<usize>>,
}

impl Graph {
    fn build(ways: &[RailWay], extra_junctions: &[VertexKey]) -> Self {
        let drivable: Vec<&RailWay> = ways
            .iter()
            .filter(|w| w.tags.is_drivable() && w.points.len() >= 2)
            .collect();
        let mut count: HashMap<VertexKey, u32> = HashMap::new();
        for way in &drivable {
            for p in &way.points {
                *count.entry(vertex_key(*p)).or_insert(0) += 1;
            }
        }
        let mut junctions: Vec<VertexKey> = extra_junctions.to_vec();
        for (key, n) in &count {
            if *n > 1 {
                junctions.push(*key);
            }
        }
        for way in &drivable {
            junctions.push(vertex_key(way.points[0]));
            junctions.push(vertex_key(*way.points.last().unwrap()));
        }
        let mut edges = Vec::new();
        for (wi, way) in drivable.iter().enumerate() {
            let mut start = 0usize;
            for i in 1..way.points.len() {
                let key = vertex_key(way.points[i]);
                let is_end = i == way.points.len() - 1;
                if is_end || junctions.contains(&key) {
                    let pts: Vec<LatLon> = way.points[start..=i].to_vec();
                    let mut len = 0.0;
                    for pair in pts.windows(2) {
                        len += haversine_m(pair[0], pair[1]);
                    }
                    edges.push(Edge {
                        a: vertex_key(pts[0]),
                        b: key,
                        points: pts,
                        length_m: len,
                        tags: wi,
                        way_index: wi,
                    });
                    start = i;
                }
            }
        }
        let mut adjacency: HashMap<VertexKey, Vec<usize>> = HashMap::new();
        for (ei, e) in edges.iter().enumerate() {
            adjacency.entry(e.a).or_default().push(ei);
            adjacency.entry(e.b).or_default().push(ei);
        }
        // `ways` keeps the drivable ways in the same order as `tags`.
        let drivable_owned: Vec<RailWay> = drivable.into_iter().cloned().collect();
        Self {
            edges,
            ways: drivable_owned,
            adjacency,
        }
    }

    fn edge_penalty(&self, ei: usize) -> f64 {
        let wi = self.edges[ei].way_index;
        self.ways
            .get(wi)
            .map(|w| w.tags.cost_penalty())
            .unwrap_or(1.0)
    }

    fn nearest_vertex(&self, p: LatLon) -> Option<(VertexKey, LatLon, f64)> {
        let mut best: Option<(VertexKey, LatLon, f64)> = None;
        for e in &self.edges {
            for q in &e.points {
                let d = haversine_m(p, *q);
                if best.as_ref().map(|b| d < b.2).unwrap_or(true) {
                    best = Some((vertex_key(*q), *q, d));
                }
            }
        }
        best
    }

    fn path_cost(&self, path: &[usize]) -> f64 {
        path.iter()
            .map(|&ei| self.edges[ei].length_m * self.edge_penalty(ei))
            .sum()
    }

    /// Nearest distinct graph vertices to `target`, best first.
    fn nearest_vertices(
        &self,
        target: LatLon,
        limit_m: f64,
        max_count: usize,
    ) -> Vec<(VertexKey, LatLon, f64)> {
        let mut all: Vec<(VertexKey, LatLon, f64)> = Vec::new();
        for e in &self.edges {
            for q in &e.points {
                let d = haversine_m(target, *q);
                if d <= limit_m {
                    let key = vertex_key(*q);
                    if let Some(existing) = all.iter_mut().find(|v| v.0 == key) {
                        if d < existing.2 {
                            existing.1 = *q;
                            existing.2 = d;
                        }
                    } else {
                        all.push((key, *q, d));
                    }
                }
            }
        }
        all.sort_by(|a, b| a.2.total_cmp(&b.2));
        all.truncate(max_count);
        all
    }

    /// Shortest path (distance times way penalty) between two vertices.
    fn shortest_path(&self, from: VertexKey, to: VertexKey) -> Option<Vec<usize>> {
        #[derive(PartialEq)]
        struct State {
            cost: f64,
            node: VertexKey,
        }
        impl Eq for State {}
        impl PartialOrd for State {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for State {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                other
                    .cost
                    .partial_cmp(&self.cost)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        }
        let mut dist: HashMap<VertexKey, f64> = HashMap::new();
        let mut prev: HashMap<VertexKey, (VertexKey, usize)> = HashMap::new();
        let mut heap = BinaryHeap::new();
        dist.insert(from, 0.0);
        heap.push(State {
            cost: 0.0,
            node: from,
        });
        while let Some(State { cost, node }) = heap.pop() {
            if node == to {
                break;
            }
            if cost > *dist.get(&node).unwrap_or(&f64::INFINITY) {
                continue;
            }
            if let Some(list) = self.adjacency.get(&node) {
                for &ei in list {
                    let e = &self.edges[ei];
                    let next = if e.a == node { e.b } else { e.a };
                    let c = cost + e.length_m * self.edge_penalty(ei);
                    if c < *dist.get(&next).unwrap_or(&f64::INFINITY) {
                        dist.insert(next, c);
                        prev.insert(next, (node, ei));
                        heap.push(State {
                            cost: c,
                            node: next,
                        });
                    }
                }
            }
        }
        if !dist.contains_key(&to) {
            return None;
        }
        let mut path = Vec::new();
        let mut cur = to;
        while cur != from {
            let (p, ei) = *prev.get(&cur)?;
            path.push(ei);
            cur = p;
        }
        path.reverse();
        Some(path)
    }

    fn components(&self) -> usize {
        let mut seen: HashMap<VertexKey, bool> = HashMap::new();
        let mut count = 0;
        for key in self.adjacency.keys() {
            if seen.contains_key(key) {
                continue;
            }
            count += 1;
            let mut stack = vec![*key];
            seen.insert(*key, true);
            while let Some(n) = stack.pop() {
                if let Some(list) = self.adjacency.get(&n) {
                    for &ei in list {
                        let e = &self.edges[ei];
                        let next = if e.a == n { e.b } else { e.a };
                        if !seen.contains_key(&next) {
                            seen.insert(next, true);
                            stack.push(next);
                        }
                    }
                }
            }
        }
        count
    }
}

fn nearest_station(stations: &[Station], p: LatLon, limit_m: f64) -> Option<(LatLon, f64, String)> {
    let mut best: Option<(LatLon, f64, String)> = None;
    for s in stations {
        let d = haversine_m(p, s.pos);
        if d <= limit_m && best.as_ref().map(|b| d < b.1).unwrap_or(true) {
            best = Some((s.pos, d, s.name.clone()));
        }
    }
    best
}

fn nearest_nonstandard_distance(ways: &[RailWay], p: LatLon) -> f64 {
    let mut best = f64::INFINITY;
    for w in ways {
        if w.tags.railway == "rail" && w.tags.gauge_odd {
            let d = distance_to_polyline_m(p, &w.points);
            if d < best {
                best = d;
            }
        } else if let Some(g) = w.tags.gauge_mm {
            if w.tags.railway == "rail" && (g - 1435.0).abs() > 15.0 {
                let d = distance_to_polyline_m(p, &w.points);
                if d < best {
                    best = d;
                }
            }
        }
    }
    best
}

/// Plan a driving route between two points from rail data.
///
/// Each end snaps to the nearest station within 1 km when there is one,
/// otherwise to the nearest rail vertex. The returned error explains clearly
/// why no route can be driven.
pub fn plan_route(
    data: &RailData,
    start: LatLon,
    end: LatLon,
    start_name: &str,
    end_name: &str,
) -> Result<RoutePlan, RouteError> {
    let drivable: Vec<RailWay> = data
        .ways
        .iter()
        .filter(|w| w.tags.is_drivable() && w.points.len() >= 2)
        .cloned()
        .collect();
    let dry = Graph::build(&drivable, &[]);
    if dry.edges.is_empty() {
        let ns_start = nearest_nonstandard_distance(&data.ways, start);
        let ns_end = nearest_nonstandard_distance(&data.ways, end);
        return Err(if ns_start < 1000.0 && ns_start <= ns_end {
            RouteError::NoRailNearStart {
                nearest_m: ns_start,
                nonstandard_only: true,
            }
        } else if ns_end < 1000.0 {
            RouteError::NoRailNearEnd {
                nearest_m: ns_end,
                nonstandard_only: true,
            }
        } else {
            RouteError::NoRailNearStart {
                nearest_m: f64::INFINITY,
                nonstandard_only: false,
            }
        });
    }
    // Snap: nearest station first, then a small set of nearest rail vertices
    // around that station (or around the picked point when no station is
    // near). We try the candidate pairs and keep the shortest path, so a
    // platform stub does not force a long detour when the running line is
    // only a few metres further away.
    let snap_candidates =
        |p: LatLon, is_start: bool| -> Result<Vec<(VertexKey, LatLon, f64)>, RouteError> {
            if let Some((station_pos, _sd, _name)) = nearest_station(&data.stations, p, 1000.0) {
                let list = dry.nearest_vertices(station_pos, 400.0, 6);
                if !list.is_empty() {
                    return Ok(list);
                }
            }
            let list = dry.nearest_vertices(p, 5000.0, 6);
            if list.is_empty() {
                return Err(if is_start {
                    RouteError::NoRailNearStart {
                        nearest_m: f64::INFINITY,
                        nonstandard_only: false,
                    }
                } else {
                    RouteError::NoRailNearEnd {
                        nearest_m: f64::INFINITY,
                        nonstandard_only: false,
                    }
                });
            }
            // Report the distance to the nearest vertex when it is too far to
            // start driving from.
            if list[0].2 > 80.0 && nearest_station(&data.stations, p, 1000.0).is_none() {
                // Preview snaps up to 5 km; the drive gate later uses
                // `start_snap_m` / `end_snap_m`.
            }
            Ok(list)
        };
    let start_candidates = snap_candidates(start, true)?;
    let end_candidates = snap_candidates(end, false)?;
    let mut extra: Vec<VertexKey> = Vec::new();
    for c in start_candidates.iter().chain(end_candidates.iter()) {
        if !extra.contains(&c.0) {
            extra.push(c.0);
        }
    }
    // Rebuild the graph with every candidate vertex marked as a junction,
    // so a click in the middle of a long way can be an end point.
    let graph = Graph::build(&drivable, &extra);
    let mut chosen: Option<(
        f64,
        VertexKey,
        LatLon,
        f64,
        VertexKey,
        LatLon,
        f64,
        Vec<usize>,
    )> = None;
    for (sk, sp, sd) in &start_candidates {
        for (ek, ep, ed) in &end_candidates {
            if sk == ek {
                continue;
            }
            let Some(path) = graph.shortest_path(*sk, *ek) else {
                continue;
            };
            let cost = graph.path_cost(&path);
            if chosen.as_ref().map(|c| cost < c.0).unwrap_or(true) {
                chosen = Some((cost, *sk, *sp, *sd, *ek, *ep, *ed, path));
            }
        }
    }
    let Some((_cost, key_a, snap_a, _dist_a_station, key_b, snap_b, _dist_b_station, path)) =
        chosen
    else {
        return Err(RouteError::NoPath {
            components: graph.components(),
        });
    };
    let dist_a = haversine_m(start, snap_a);
    let dist_b = haversine_m(end, snap_b);
    if key_a == key_b {
        return Err(RouteError::TooClose);
    }
    let mut points: Vec<LatLon> = Vec::new();
    for (i, &ei) in path.iter().enumerate() {
        let e = &graph.edges[ei];
        let forward = e.a
            == if i == 0 {
                key_a
            } else {
                graph.edges[path[i - 1]].b
            };
        let iter: Vec<LatLon> = if forward {
            e.points.clone()
        } else {
            e.points.iter().rev().cloned().collect()
        };
        if i == 0 {
            points.extend(iter);
        } else {
            points.extend(iter.into_iter().skip(1));
        }
    }
    let mut length_m = 0.0;
    for pair in points.windows(2) {
        length_m += haversine_m(pair[0], pair[1]);
    }
    let mut electrified_len = 0.0;
    let mut gauge_assumed = false;
    let mut maxspeed: Option<f64> = None;
    let mut tracks_max = 0u32;
    let mut warnings: Vec<String> = Vec::new();
    let mut used_ways: Vec<i64> = Vec::new();
    for &ei in &path {
        let e = &graph.edges[ei];
        let tags = &graph.ways[e.way_index].tags;
        if tags.is_electrified() {
            electrified_len += e.length_m;
        }
        gauge_assumed |= tags.gauge_assumed();
        if let Some(v) = tags.maxspeed_kmh {
            if maxspeed.map(|m| v > m).unwrap_or(true) {
                maxspeed = Some(v);
            }
        }
        tracks_max = tracks_max.max(tags.tracks.unwrap_or(1));
        if !used_ways.contains(&tags.way_id) {
            used_ways.push(tags.way_id);
        }
    }
    if gauge_assumed {
        warnings
            .push("Gauge was not tagged on part of this line: 1435 mm was assumed.".to_string());
    }
    if electrified_len + 1.0 < length_m {
        warnings.push(format!(
            "Only {:.0}% of this line is tagged as electrified in OpenStreetMap.",
            100.0 * electrified_len / length_m.max(1.0)
        ));
    }
    if length_m >= 100_000.0 && length_m < 5000.0 {
        warnings.push("Short route.".to_string());
    }
    // Stations and halts within 250 m of the path, in travel order.
    let mut found: Vec<(usize, f64, String)> = Vec::new();
    for s in &data.stations {
        if s.kind == "platform" {
            continue;
        }
        let mut best_i = 0usize;
        let mut best_d = f64::INFINITY;
        for (i, p) in points.iter().enumerate() {
            let d = haversine_m(*p, s.pos);
            if d < best_d {
                best_d = d;
                best_i = i;
            }
        }
        if best_d <= 250.0 {
            if let Some(existing) = found.iter_mut().find(|f| f.2 == s.name) {
                if best_i < existing.0 {
                    existing.0 = best_i;
                    existing.1 = best_d;
                }
            } else {
                found.push((best_i, best_d, s.name.clone()));
            }
        }
    }
    found.sort_by_key(|f| f.0);
    let stations: Vec<String> = found.into_iter().map(|f| f.2).collect();
    if stations.len() < 2 {
        // A station right on the line is enough; only warn when none at all.
        if stations.is_empty() {
            warnings.push(
                "No station is tagged in OpenStreetMap within 250 m of this route.".to_string(),
            );
        }
    }
    Ok(RoutePlan {
        start: snap_a,
        end: snap_b,
        points,
        length_m,
        stations,
        start_snap_m: dist_a,
        end_snap_m: dist_b,
        electrified: electrified_len >= length_m - 1.0 && length_m > 0.0,
        electrified_fraction: (electrified_len / length_m.max(1.0)).clamp(0.0, 1.0),
        gauge_assumed,
        maxspeed_kmh: maxspeed,
        tracks_max: tracks_max.max(1),
        warnings,
        way_count: used_ways.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::map_data::{RailTags, parse_gauge_mm, parse_maxspeed_kmh};

    fn tags(kind: &str, gauge: Option<f64>) -> RailTags {
        RailTags {
            railway: kind.to_string(),
            gauge_mm: gauge,
            electrified: "contact_line".to_string(),
            usage: "main".to_string(),
            tracks: Some(2),
            ..Default::default()
        }
    }

    fn way(id: i64, pts: &[(f64, f64)], t: RailTags) -> RailWay {
        RailWay {
            tags: RailTags { way_id: id, ..t },
            points: pts
                .iter()
                .map(|(lat, lon)| LatLon::new(*lat, *lon))
                .collect(),
        }
    }

    #[test]
    fn plans_a_path_over_two_connected_ways() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let data = RailData {
            ways: vec![
                way(1, &[(56.0, -3.0), (56.05, -3.0)], a),
                way(2, &[(56.05, -3.0), (56.10, -3.0)], b),
            ],
            stations: vec![
                Station {
                    name: "Alpha".into(),
                    pos: LatLon::new(56.0002, -3.0),
                    kind: "station".into(),
                },
                Station {
                    name: "Beta".into(),
                    pos: LatLon::new(56.0998, -3.0),
                    kind: "station".into(),
                },
            ],
            boxes: vec![],
            places: Vec::new(),
        };
        let plan = plan_route(
            &data,
            LatLon::new(56.0001, -3.0005),
            LatLon::new(56.0999, -3.0005),
            "Alpha",
            "Beta",
        )
        .unwrap();
        assert!(
            plan.length_m > 10_500.0 && plan.length_m < 11_500.0,
            "{}",
            plan.length_m
        );
        assert!(plan.electrified);
        assert_eq!(plan.stations, vec!["Alpha".to_string(), "Beta".to_string()]);
        assert!(plan.can_drive());
    }

    #[test]
    fn disconnected_lines_give_no_path_not_a_fake_connector() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let data = RailData {
            ways: vec![
                way(1, &[(56.0, -3.0), (56.05, -3.0)], a),
                way(2, &[(56.0, -2.8), (56.05, -2.8)], b),
            ],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let err = plan_route(
            &data,
            LatLon::new(56.0, -3.0),
            LatLon::new(56.0, -2.8),
            "A",
            "B",
        )
        .unwrap_err();
        assert!(
            matches!(err, RouteError::NoPath { components: 2 }),
            "{err:?}"
        );
        assert!(
            err.message("A", "B")
                .contains("No continuous standard gauge rail path")
        );
    }

    #[test]
    fn disused_and_nonstandard_lines_are_never_drivable() {
        let mut disused = tags("disused", Some(1435.0));
        disused.way_id = 1;
        let mut narrow = tags("rail", Some(1067.0));
        narrow.way_id = 2;
        let mut metered = tags("narrow_gauge", Some(1435.0));
        metered.way_id = 3;
        let data = RailData {
            ways: vec![
                way(1, &[(56.37, -3.84), (56.40, -3.85)], disused),
                way(2, &[(56.37, -3.84), (56.40, -3.85)], narrow),
                way(3, &[(56.37, -3.84), (56.40, -3.85)], metered),
            ],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let err = plan_route(
            &data,
            LatLon::new(56.37, -3.84),
            LatLon::new(56.40, -3.85),
            "Crieff",
            "Crieff North",
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                RouteError::NoRailNearStart {
                    nonstandard_only: true,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn untagged_gauge_is_assumed_and_warned() {
        let mut a = tags("rail", None);
        a.way_id = 1;
        let data = RailData {
            ways: vec![way(1, &[(56.0, -3.0), (56.05, -3.0)], a)],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let plan = plan_route(
            &data,
            LatLon::new(56.001, -3.0),
            LatLon::new(56.049, -3.0),
            "A",
            "B",
        )
        .unwrap();
        assert!(plan.gauge_assumed);
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("1435 mm was assumed"))
        );
    }

    #[test]
    fn gauge_and_speed_parsers() {
        assert_eq!(parse_gauge_mm("1435"), (Some(1435.0), false));
        assert_eq!(parse_gauge_mm("1,435 mm"), (Some(1435.0), false));
        assert_eq!(parse_gauge_mm("4 ft 8.5 in"), (None, true));
        assert_eq!(parse_maxspeed_kmh("60 mph").unwrap().round(), 97.0);
        assert_eq!(parse_maxspeed_kmh("80"), Some(80.0));
        assert_eq!(parse_maxspeed_kmh("signals"), None);
    }
}
