//! Rail graph and route search for Open World Mode.
//!
//! The same code runs for the map preview and for the final driving route.
//! It never invents a connection: junctions exist only where OSM ways share
//! vertices, and disused, dismantled, abandoned, tram, narrow gauge and
//! non-standard gauge lines are never drivable.

use crate::openworld::LatLon;
use crate::openworld::map_data::{
    RailData, RailWay, distance_to_polyline_m, haversine_m, nearest_point_on_polyline_m,
};
use serde::{Deserialize, Serialize};
use std::collections::{BinaryHeap, HashMap, HashSet};

/// Hard snap limit when Start Driving is pressed: the true distance from
/// the click to the nearest standard gauge track.
pub const DRIVE_SNAP_STATION_M: f64 = 250.0;
pub const DRIVE_SNAP_RAIL_M: f64 = 80.0;
/// Snap limits used by the map preview and search picks.
pub const PREVIEW_SNAP_STATION_M: f64 = 2000.0;
pub const PREVIEW_SNAP_RAIL_M: f64 = 500.0;
/// How many nearby edges are tried for one click, nearest first.
const SNAP_CANDIDATES: usize = 8;
/// Path length is only a tie-break between snap points: one kilometre of
/// extra track counts the same as one metre of extra snap distance.
const PATH_TIE_BREAK: f64 = 0.001;
/// Largest gap between two facing link ends that is still joined (metres).
pub(crate) const LINK_JOIN_GAP_M: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        nearest_connected: Option<String>,
    },
    /// The click is farther from any standard gauge track than the drive
    /// limit. `nearest_m` is the true distance from the click to the track.
    TooFarFromRail {
        start: bool,
        nearest_m: f64,
        limit_m: f64,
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
            RouteError::NoPath {
                components,
                nearest_connected,
            } => {
                let _ = components;
                match nearest_connected {
                    Some(station) => format!(
                        "{start_name} and {end_name} are not connected by rail. The nearest station connected to {start_name} is {station}."
                    ),
                    None => format!("{start_name} and {end_name} are not connected by rail."),
                }
            }
            RouteError::TooFarFromRail {
                start,
                nearest_m,
                limit_m,
            } => format!(
                "The {} point is {:.0} m from the nearest standard gauge track. To start driving, each end must be within {:.0} m of a track: click on the line or a station.",
                if *start { "start" } else { "end" },
                nearest_m,
                limit_m
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct VertexKey(i64, i64);

fn vertex_key(p: LatLon) -> VertexKey {
    VertexKey((p.lat * 1e7).round() as i64, (p.lon * 1e7).round() as i64)
}

fn unit_tangent(a: LatLon, b: LatLon) -> (f64, f64) {
    let dy = (b.lat - a.lat) * 111_195.0;
    let dx = (b.lon - a.lon) * 111_320.0 * a.lat.to_radians().cos().abs().max(0.01);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-9 {
        (0.0, 0.0)
    } else {
        (dx / len, dy / len)
    }
}

/// Join way endpoints that face each other across a small gap. Endpoints of
/// parallel tracks do not face each other, so close parallel lines stay apart.
#[allow(dead_code)]
fn join_endpoint_keys(ways: &[&RailWay]) -> HashMap<VertexKey, VertexKey> {
    struct End {
        key: VertexKey,
        pos: LatLon,
        out: (f64, f64),
    }
    let mut ends: Vec<End> = Vec::new();
    for way in ways {
        let pts = &way.points;
        if pts.len() < 2 {
            continue;
        }
        let a = pts[0];
        let b = pts[1];
        let mut out = unit_tangent(b, a);
        if out != (0.0, 0.0) {
            ends.push(End {
                key: vertex_key(a),
                pos: a,
                out,
            });
        }
        let a = pts[pts.len() - 2];
        let b = pts[pts.len() - 1];
        out = unit_tangent(a, b);
        if out != (0.0, 0.0) {
            ends.push(End {
                key: vertex_key(b),
                pos: b,
                out,
            });
        }
    }
    let mut parent: HashMap<VertexKey, VertexKey> = HashMap::new();
    for e in &ends {
        parent.entry(e.key).or_insert(e.key);
    }
    fn find(parent: &mut HashMap<VertexKey, VertexKey>, k: VertexKey) -> VertexKey {
        let p = *parent.get(&k).unwrap_or(&k);
        if p == k {
            return k;
        }
        let root = find(parent, p);
        parent.insert(k, root);
        root
    }
    let cell = 0.0002f64;
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, e) in ends.iter().enumerate() {
        let cx = (e.pos.lat / cell).floor() as i32;
        let cy = (e.pos.lon / cell).floor() as i32;
        grid.entry((cx, cy)).or_default().push(i);
    }
    for (i, a) in ends.iter().enumerate() {
        let cx = (a.pos.lat / cell).floor() as i32;
        let cy = (a.pos.lon / cell).floor() as i32;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(list) = grid.get(&(cx + dx, cy + dy)) else {
                    continue;
                };
                for &j in list {
                    if j <= i {
                        continue;
                    }
                    let b = &ends[j];
                    if a.key == b.key {
                        continue;
                    }
                    let gap = haversine_m(a.pos, b.pos);
                    if gap > LINK_JOIN_GAP_M || gap < 1e-6 {
                        continue;
                    }
                    let g = unit_tangent(a.pos, b.pos);
                    let facing = a.out.0 * b.out.0 + a.out.1 * b.out.1 < 0.5;
                    let ahead_a = g.0 * a.out.0 + g.1 * a.out.1;
                    let ahead_b = (-g.0) * b.out.0 + (-g.1) * b.out.1;
                    if facing && ahead_a > 0.2 && ahead_b > 0.2 {
                        let ra = find(&mut parent, a.key);
                        let rb = find(&mut parent, b.key);
                        if ra != rb {
                            if std::env::var("OW_PROOF_ROUTE")
                                .map(|v| !v.trim().is_empty() && v.trim() != "0")
                                .unwrap_or(false)
                            {
                                eprintln!(
                                    "OW_PROOF_ROUTE join ends: {:.6},{:.6} to {:.6},{:.6} gap {:.2} m",
                                    a.pos.lat, a.pos.lon, b.pos.lat, b.pos.lon, gap
                                );
                            }
                            parent.insert(rb, ra);
                        }
                    }
                }
            }
        }
    }
    let keys: Vec<VertexKey> = parent.keys().copied().collect();
    let mut map = HashMap::new();
    for k in keys {
        let root = find(&mut parent, k);
        if root != k {
            map.insert(k, root);
        }
    }
    map
}

struct Edge {
    a: VertexKey,
    b: VertexKey,
    /// Geometry from a to b, including intermediate vertices.
    points: Vec<LatLon>,
    /// Index of `points[0]` in the way's own point list.
    first: usize,
    length_m: f64,
    tags: usize,
    way_index: usize,
}

/// One snap candidate for a clicked point: the nearest point on one edge.
struct Snap {
    key: VertexKey,
    point: LatLon,
    dist_m: f64,
    /// Index into the drivable ways.
    way_index: usize,
    /// Index in the way's point list of the segment that holds `point`.
    after: usize,
    /// Position along that segment (0 to 1).
    t: f64,
    /// True when the snap fell on an existing vertex.
    at_vertex: bool,
}

struct Graph {
    edges: Vec<Edge>,
    /// way index per distinct tag set
    ways: Vec<RailWay>,
    adjacency: HashMap<VertexKey, Vec<usize>>,
    /// Near link ends that were joined share one graph vertex key.
    canonical: HashMap<VertexKey, VertexKey>,
}

impl Graph {
    fn build(ways: &[RailWay], extra_junctions: &[VertexKey]) -> Self {
        let drivable: Vec<&RailWay> = ways
            .iter()
            .filter(|w| w.tags.is_drivable() && w.points.len() >= 2)
            .collect();
        // Only an OSM shared node (the same vertex on both ways) joins two
        // ways. Never guess a join between two ends that merely lie near
        // each other.
        let canonical: HashMap<VertexKey, VertexKey> = HashMap::new();
        let ckey = |key: VertexKey| key;
        let mut count: HashMap<VertexKey, u32> = HashMap::new();
        for way in &drivable {
            for p in &way.points {
                *count.entry(ckey(vertex_key(*p))).or_insert(0) += 1;
            }
        }
        let mut junctions: HashSet<VertexKey> = extra_junctions.iter().map(|k| ckey(*k)).collect();
        for (key, n) in &count {
            if *n > 1 {
                junctions.insert(*key);
            }
        }
        for way in &drivable {
            junctions.insert(ckey(vertex_key(way.points[0])));
            junctions.insert(ckey(vertex_key(*way.points.last().unwrap())));
        }
        let mut edges = Vec::new();
        for (wi, way) in drivable.iter().enumerate() {
            let mut start = 0usize;
            for i in 1..way.points.len() {
                let key = ckey(vertex_key(way.points[i]));
                let is_end = i == way.points.len() - 1;
                if is_end || junctions.contains(&key) {
                    let pts: Vec<LatLon> = way.points[start..=i].to_vec();
                    let mut len = 0.0;
                    for pair in pts.windows(2) {
                        len += haversine_m(pair[0], pair[1]);
                    }
                    edges.push(Edge {
                        a: ckey(vertex_key(pts[0])),
                        b: key,
                        points: pts,
                        first: start,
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
            canonical,
        }
    }

    fn canon(&self, key: VertexKey) -> VertexKey {
        self.canonical.get(&key).copied().unwrap_or(key)
    }

    fn edge_penalty(&self, ei: usize) -> f64 {
        let wi = self.edges[ei].way_index;
        self.ways
            .get(wi)
            .map(|w| w.tags.cost_penalty())
            .unwrap_or(1.0)
    }

    fn path_cost(&self, path: &[usize]) -> f64 {
        path.iter()
            .map(|&ei| self.edges[ei].length_m * self.edge_penalty(ei))
            .sum()
    }

    /// Nearest point on the track to a click, as a real vertex: one
    /// candidate for each of the nearest `max_count` edges within `limit_m`.
    /// The projection falls on a segment, is clamped to it, and becomes a
    /// vertex of that way (an interior vertex is enough; the caller splits
    /// the edge there). The snap distance is the true distance from the
    /// click to the track.
    fn snap_candidates(&self, p: LatLon, max_count: usize, limit_m: f64) -> Vec<Snap> {
        let mut all: Vec<Snap> = Vec::new();
        for e in &self.edges {
            let (point, dist_m, seg, t) = nearest_point_on_polyline_m(p, &e.points);
            if dist_m > limit_m {
                continue;
            }
            let at_vertex = t <= 1e-6 || t >= 1.0 - 1e-6;
            let key = if at_vertex {
                self.canon(vertex_key(if t <= 0.5 {
                    e.points[seg]
                } else {
                    e.points[seg + 1]
                }))
            } else {
                vertex_key(point)
            };
            if all.iter().any(|c| c.key == key) {
                continue;
            }
            all.push(Snap {
                key,
                point,
                dist_m,
                way_index: e.way_index,
                after: e.first + seg,
                t,
                at_vertex,
            });
        }
        all.sort_by(|a, b| a.dist_m.total_cmp(&b.dist_m));
        all.truncate(max_count);
        all
    }

    /// True distance in metres from a point to the nearest track.
    fn nearest_distance(&self, p: LatLon) -> f64 {
        self.edges
            .iter()
            .map(|e| nearest_point_on_polyline_m(p, &e.points).1)
            .fold(f64::INFINITY, f64::min)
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

    fn component_map(&self) -> (HashMap<VertexKey, usize>, Vec<usize>) {
        let mut ids: HashMap<VertexKey, usize> = HashMap::new();
        let mut sizes: Vec<usize> = Vec::new();
        for key in self.edges.iter().map(|e| e.a) {
            if ids.contains_key(&key) {
                continue;
            }
            let id = sizes.len();
            let mut size = 0usize;
            let mut stack = vec![key];
            ids.insert(key, id);
            while let Some(n) = stack.pop() {
                size += 1;
                if let Some(list) = self.adjacency.get(&n) {
                    for &ei in list {
                        let e = &self.edges[ei];
                        let next = if e.a == n { e.b } else { e.a };
                        if !ids.contains_key(&next) {
                            ids.insert(next, id);
                            stack.push(next);
                        }
                    }
                }
            }
            sizes.push(size);
        }
        (ids, sizes)
    }

    fn components(&self) -> usize {
        self.component_map().1.len()
    }

    /// Closest named station (other than the start) that sits on track in one
    /// of the start components.
    fn nearest_connected_station(
        &self,
        data: &RailData,
        start: LatLon,
        start_name: &str,
        start_keys: &[VertexKey],
        ids: &HashMap<VertexKey, usize>,
        limit_m: f64,
    ) -> Option<String> {
        let comps: HashSet<usize> = start_keys
            .iter()
            .filter_map(|k| ids.get(k).copied())
            .collect();
        if comps.is_empty() {
            return None;
        }
        let mut best: Option<(f64, String)> = None;
        for s in &data.stations {
            if s.kind == "platform" || s.name.trim().is_empty() {
                continue;
            }
            if s.name.trim().eq_ignore_ascii_case(start_name.trim()) {
                continue;
            }
            let mut attached = false;
            for e in &self.edges {
                let cid = ids.get(&e.a).copied();
                if !cid.is_some_and(|c| comps.contains(&c)) {
                    continue;
                }
                let (_, d, _, _) = nearest_point_on_polyline_m(s.pos, &e.points);
                if d <= limit_m {
                    attached = true;
                    break;
                }
            }
            if !attached {
                continue;
            }
            let d = haversine_m(start, s.pos);
            if best.as_ref().map(|(bd, _)| d < *bd).unwrap_or(true) {
                best = Some((d, s.name.clone()));
            }
        }
        best.map(|(_, name)| name)
    }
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

/// True when route proof output is requested (OW_PROOF_ROUTE=1).
pub(crate) fn proof_route_enabled() -> bool {
    std::env::var("OW_PROOF_ROUTE")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false)
}

fn print_station_report(
    graph: &Graph,
    point: LatLon,
    label: &str,
    ids: &HashMap<VertexKey, usize>,
    sizes: &[usize],
) {
    let mut best: Option<(f64, usize, usize)> = None;
    for (ei, e) in graph.edges.iter().enumerate() {
        let (_, d, seg, _) = nearest_point_on_polyline_m(point, &e.points);
        if best.as_ref().map(|b| d < b.0).unwrap_or(true) {
            best = Some((d, ei, seg));
        }
    }
    let Some((dist, ei, seg)) = best else {
        eprintln!(
            "  [{label}] {:.6},{:.6}: no mapped rail line",
            point.lat, point.lon
        );
        return;
    };
    let e = &graph.edges[ei];
    let link_id = graph
        .ways
        .get(e.way_index)
        .map(|w| w.tags.way_id)
        .unwrap_or(0);
    let cid = ids.get(&e.a).copied();
    let comp_size = cid.and_then(|c| sizes.get(c)).copied().unwrap_or(0);
    eprintln!(
        "  [{label}] {:.6},{:.6}: nearest link way {} edge {} seg {}, distance {:.2} m, attached {}, component {:?} (size {}); graph links {}, components {}",
        point.lat,
        point.lon,
        link_id,
        ei,
        seg,
        dist,
        dist <= DRIVE_SNAP_STATION_M,
        cid,
        comp_size,
        graph.edges.len(),
        sizes.len()
    );
}

/// Print, for the chosen pair and every station within a few km, the nearest
/// mapped line and link id, the distance to it, station attachment, component
/// id and component sizes.
fn proof_graph_report(
    label: &str,
    graph: &Graph,
    data: &RailData,
    start: LatLon,
    end: LatLon,
    start_name: &str,
    end_name: &str,
) {
    if !proof_route_enabled() {
        return;
    }
    let (ids, sizes) = graph.component_map();
    eprintln!(
        "OW_PROOF_ROUTE {label}: {} edges, {} components, sizes {:?}",
        graph.edges.len(),
        sizes.len(),
        sizes
    );
    let mut seen: Vec<String> = Vec::new();
    eprintln!("  -- chosen pair --");
    print_station_report(graph, start, &format!("start {start_name}"), &ids, &sizes);
    seen.push(start_name.trim().to_ascii_lowercase());
    print_station_report(graph, end, &format!("end {end_name}"), &ids, &sizes);
    seen.push(end_name.trim().to_ascii_lowercase());
    eprintln!("  -- stations within 5 km --");
    for s in &data.stations {
        if s.kind == "platform" {
            continue;
        }
        let near = haversine_m(s.pos, start) <= 5000.0 || haversine_m(s.pos, end) <= 5000.0;
        let key = s.name.trim().to_ascii_lowercase();
        if !near || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        print_station_report(graph, s.pos, &s.name, &ids, &sizes);
    }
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
    proof_graph_report(
        "OSM rail graph",
        &dry,
        data,
        start,
        end,
        start_name,
        end_name,
    );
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
    // Snap each click to the nearest point ON the track, not to a vertex.
    // Up to eight nearby edges are tried per click, nearest first, and the
    // projection on each is inserted as a real vertex by splitting the edge.
    // The station name does not move the click.
    let start_candidates = dry.snap_candidates(start, SNAP_CANDIDATES, DRIVE_SNAP_STATION_M);
    if start_candidates.is_empty() {
        return Err(RouteError::TooFarFromRail {
            start: true,
            nearest_m: dry.nearest_distance(start),
            limit_m: DRIVE_SNAP_STATION_M,
        });
    }
    let end_candidates = dry.snap_candidates(end, SNAP_CANDIDATES, DRIVE_SNAP_STATION_M);
    if end_candidates.is_empty() {
        return Err(RouteError::TooFarFromRail {
            start: false,
            nearest_m: dry.nearest_distance(end),
            limit_m: DRIVE_SNAP_STATION_M,
        });
    }
    // Insert every candidate point into its way and mark it as a junction,
    // so each becomes a vertex of the rebuilt graph.
    let mut ways: Vec<RailWay> = drivable;
    let mut extra: Vec<VertexKey> = Vec::new();
    for snap in start_candidates.iter().chain(end_candidates.iter()) {
        if !extra.contains(&snap.key) {
            extra.push(snap.key);
        }
    }
    for (wi, way) in ways.iter_mut().enumerate() {
        let mut inserts: Vec<(usize, f64, LatLon)> = start_candidates
            .iter()
            .chain(end_candidates.iter())
            .filter(|c| c.way_index == wi && !c.at_vertex)
            .map(|c| (c.after, c.t, c.point))
            .collect();
        if inserts.is_empty() {
            continue;
        }
        inserts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let old = &way.points;
        let mut points = Vec::with_capacity(old.len() + inserts.len());
        let mut next = 0usize;
        for (i, p) in old.iter().enumerate() {
            points.push(*p);
            while next < inserts.len() && inserts[next].0 == i {
                if vertex_key(inserts[next].2) != vertex_key(*p) {
                    points.push(inserts[next].2);
                }
                next += 1;
            }
        }
        way.points = points;
    }
    let graph = Graph::build(&ways, &extra);
    proof_graph_report(
        "OSM rail graph after snap insert",
        &graph,
        data,
        start,
        end,
        start_name,
        end_name,
    );
    // Choose the pair of snap points with the smallest snap distance. Path
    // cost only breaks ties (one kilometre of track counts as one metre of
    // snap distance), so a far vertex never wins because its path is
    // shorter. Pairs are tried nearest first, so most calls route once.
    let mut order: Vec<(f64, usize, usize)> = Vec::new();
    for (i, sc) in start_candidates.iter().enumerate() {
        for (j, ec) in end_candidates.iter().enumerate() {
            order.push((sc.dist_m + ec.dist_m, i, j));
        }
    }
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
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
    let mut same_point = false;
    for (snap_sum, i, j) in order {
        if chosen.as_ref().map(|c| snap_sum >= c.0).unwrap_or(false) {
            break;
        }
        let (sc, ec) = (&start_candidates[i], &end_candidates[j]);
        if sc.key == ec.key {
            same_point = true;
            continue;
        }
        let Some(path) = graph.shortest_path(sc.key, ec.key) else {
            continue;
        };
        let score = snap_sum + PATH_TIE_BREAK * graph.path_cost(&path);
        if chosen.as_ref().map(|c| score < c.0).unwrap_or(true) {
            chosen = Some((
                score, sc.key, sc.point, sc.dist_m, ec.key, ec.point, ec.dist_m, path,
            ));
        }
    }
    let Some((_score, key_a, snap_a, _dist_a_station, key_b, snap_b, _dist_b_station, path)) =
        chosen
    else {
        if same_point {
            return Err(RouteError::TooClose);
        }
        let (ids, sizes) = graph.component_map();
        let start_keys: Vec<VertexKey> = start_candidates.iter().map(|c| c.key).collect();
        let nearest_connected = graph.nearest_connected_station(
            data,
            start,
            start_name,
            &start_keys,
            &ids,
            DRIVE_SNAP_STATION_M,
        );
        return Err(RouteError::NoPath {
            components: sizes.len(),
            nearest_connected,
        });
    };
    let dist_a = haversine_m(start, snap_a);
    let dist_b = haversine_m(end, snap_b);
    // Walk the chosen edges from the start vertex and keep the vertex
    // reached after each edge. A way may be stored in either direction, so
    // the next edge must be oriented from the vertex that the previous edge
    // actually reached. Using the previous edge's `b` end loses the shared
    // node whenever the previous edge was traversed backwards.
    let mut points: Vec<LatLon> = Vec::new();
    let mut at = key_a;
    for (i, &ei) in path.iter().enumerate() {
        let e = &graph.edges[ei];
        let forward = e.a == at;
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
        at = if forward { e.b } else { e.a };
    }
    // A shared node is one point in the route: remove any repeated join
    // point so the track cannot double back or form a zero-length spike.
    points.dedup_by(|a, b| haversine_m(*a, *b) < 1e-4);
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
    if proof_route_enabled() {
        eprintln!(
            "OW_PROOF_ROUTE route found: {:.1} m along {} links/edges, snap {:.2} m / {:.2} m, ways {:?}",
            length_m,
            path.len(),
            dist_a,
            dist_b,
            used_ways
        );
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
    use crate::openworld::map_data::{RailTags, Station, parse_gauge_mm, parse_maxspeed_kmh};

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
            matches!(err, RouteError::NoPath { components: 2, .. }),
            "{err:?}"
        );
        assert!(
            err.message("A", "B")
                .contains("A and B are not connected by rail")
        );
    }

    #[test]
    fn two_stations_on_the_same_straight_line_find_a_route() {
        let mut t = tags("rail", Some(1435.0));
        t.way_id = 1;
        let data = RailData {
            ways: vec![way(1, &[(56.0, -3.0), (56.0, -2.95)], t)],
            stations: vec![
                Station {
                    name: "West".into(),
                    pos: LatLon::new(56.0, -3.0),
                    kind: "station".into(),
                },
                Station {
                    name: "East".into(),
                    pos: LatLon::new(56.0, -2.95),
                    kind: "station".into(),
                },
            ],
            boxes: vec![],
            places: Vec::new(),
        };
        let plan = plan_route(
            &data,
            LatLon::new(56.0, -3.0),
            LatLon::new(56.0, -2.95),
            "West",
            "East",
        )
        .expect("route on one straight line");
        assert!(plan.length_m > 3000.0);
        assert_eq!(plan.stations.first().map(String::as_str), Some("West"));
    }

    #[test]
    fn links_without_a_shared_node_are_not_guessed_together() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let lon_gap = 4.0 / (111_320.0 * 56.0f64.to_radians().cos());
        let data = RailData {
            ways: vec![
                way(1, &[(56.0, -3.0), (56.0, -2.9)], a),
                way(2, &[(56.0, -2.9 + lon_gap), (56.0, -2.85)], b),
            ],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let err = plan_route(
            &data,
            LatLon::new(56.0, -2.999),
            LatLon::new(56.0, -2.851),
            "A",
            "B",
        )
        .expect_err("a gap with no shared node must not be guessed");
        assert!(
            matches!(err, RouteError::NoPath { .. }),
            "plain no-path message expected, got {err:?}"
        );
    }

    #[test]
    fn route_across_a_junction_uses_the_junction() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let j = (56.0, -2.95);
        let data = RailData {
            ways: vec![
                way(1, &[(56.0, -3.0), j], a),
                way(2, &[j, (56.02, -2.95)], b),
            ],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let plan = plan_route(
            &data,
            LatLon::new(56.0, -2.999),
            LatLon::new(56.019, -2.95),
            "A",
            "B",
        )
        .expect("route across junction");
        let junction = LatLon::new(j.0, j.1);
        let nearest = plan
            .points
            .iter()
            .map(|p| haversine_m(*p, junction))
            .fold(f64::INFINITY, f64::min);
        assert!(nearest < 15.0, "route missed junction by {nearest} m");
    }

    #[test]
    fn two_ways_meeting_at_a_shared_node_join_at_exact_point_in_any_direction() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let j = LatLon::new(56.01, -2.95);
        // Way 1 is stored north-to-south so the route starts by going
        // backwards along it. Way 2 continues forward from the same node.
        let data = empty_data(vec![
            way(1, &[(j.lat, j.lon), (56.005, -2.95)], a),
            way(2, &[(j.lat, j.lon), (56.015, -2.95)], b),
        ]);
        let plan = plan_route(
            &data,
            LatLon::new(56.006, -2.95),
            LatLon::new(56.014, -2.95),
            "South",
            "North",
        )
        .expect("route across the shared node");
        assert!(
            (plan.length_km() - 0.89).abs() < 0.05,
            "route doubled back at the shared node: {:.3} km",
            plan.length_km()
        );
        let at_node = plan
            .points
            .iter()
            .filter(|p| haversine_m(**p, j) < 1e-6)
            .count();
        assert_eq!(at_node, 1, "shared node must be one route vertex");
        assert!(
            plan.points
                .windows(2)
                .all(|w| haversine_m(w[0], w[1]) < 1_000.0),
            "route has a jump at the shared node"
        );
    }

    #[test]
    fn a_way_split_at_a_shared_node_joins_back_with_no_gap() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let split = LatLon::new(56.0, -2.95);
        // The same track is mapped as two OSM ways sharing one node. The
        // first way runs opposite to the route, the second with it.
        let data = empty_data(vec![
            way(1, &[(split.lat, split.lon), (56.0, -3.0)], a),
            way(2, &[(split.lat, split.lon), (56.02, -2.95)], b),
        ]);
        let plan = plan_route(
            &data,
            LatLon::new(56.0, -2.999),
            LatLon::new(56.019, -2.95),
            "A",
            "B",
        )
        .expect("route over the split way");
        let at_node = plan
            .points
            .iter()
            .filter(|p| haversine_m(**p, split) < 1e-6)
            .count();
        assert_eq!(at_node, 1, "split node must join back to one vertex");
        assert!(
            plan.length_km() > 5.0 && plan.length_km() < 5.6,
            "split route doubled back: {:.3} km",
            plan.length_km()
        );
    }

    #[test]
    fn three_way_junction_route_keeps_the_shared_node_and_all_branches() {
        let mut main = tags("rail", Some(1435.0));
        main.way_id = 1;
        let mut branch = tags("rail", Some(1435.0));
        branch.way_id = 2;
        let node = LatLon::new(56.0, -2.95);
        let data = empty_data(vec![
            // Main line passes through the shared node, stored with the
            // western side last so the route reaches the node backwards.
            way(
                1,
                &[(56.0, -2.90), (node.lat, node.lon), (56.0, -3.0)],
                main,
            ),
            // Branch leaves the same shared node to the north.
            way(2, &[(node.lat, node.lon), (56.02, -2.95)], branch),
        ]);
        let plan = plan_route(
            &data,
            LatLon::new(56.0, -2.999),
            LatLon::new(56.019, -2.95),
            "West",
            "North",
        )
        .expect("route from the main line onto the branch");
        let at_node = plan
            .points
            .iter()
            .filter(|p| haversine_m(**p, node) < 1e-6)
            .count();
        assert_eq!(at_node, 1, "junction node must remain one vertex");
        assert!(
            plan.length_km() > 5.0 && plan.length_km() < 5.6,
            "route doubled back at the junction: {:.3} km",
            plan.length_km()
        );
    }

    #[test]
    fn unconnected_lines_give_a_plain_message_and_nearest_connected_station() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let data = RailData {
            ways: vec![
                way(1, &[(56.0, -3.0), (56.05, -3.0)], a),
                way(2, &[(56.0, -2.8), (56.05, -2.8)], b),
            ],
            stations: vec![
                Station {
                    name: "Start Station".into(),
                    pos: LatLon::new(56.0, -3.0),
                    kind: "station".into(),
                },
                Station {
                    name: "End Station".into(),
                    pos: LatLon::new(56.0, -2.8),
                    kind: "station".into(),
                },
                Station {
                    name: "Nearby Station".into(),
                    pos: LatLon::new(56.01, -3.0),
                    kind: "station".into(),
                },
            ],
            boxes: vec![],
            places: Vec::new(),
        };
        let err = plan_route(
            &data,
            LatLon::new(56.0, -3.0),
            LatLon::new(56.0, -2.8),
            "Start Station",
            "End Station",
        )
        .unwrap_err();
        let text = err.message("Start Station", "End Station");
        assert!(
            text.contains("not connected by rail"),
            "message was: {text}"
        );
        assert!(text.contains("Nearby Station"), "message was: {text}");
    }

    #[test]
    fn a_station_a_few_metres_off_the_line_still_attaches() {
        let mut t = tags("rail", Some(1435.0));
        t.way_id = 1;
        let data = RailData {
            ways: vec![way(1, &[(56.0, -3.0), (56.0, -2.9)], t)],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let off_lat = 12.0 / 111_195.0;
        let plan = plan_route(
            &data,
            LatLon::new(56.0 + off_lat, -2.99),
            LatLon::new(56.0 - off_lat, -2.91),
            "A",
            "B",
        )
        .expect("stations a few metres off the line attach");
        assert!((plan.start_snap_m - 12.0).abs() < 2.0);
        assert!((plan.end_snap_m - 12.0).abs() < 2.0);
    }

    #[test]
    fn parallel_lines_close_together_attach_each_station_to_the_nearer_line() {
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let mut c = tags("rail", Some(1435.0));
        c.way_id = 3;
        let sep = 6.0 / 111_195.0;
        let lat_a = 56.0;
        let lat_b = 56.0 + sep;
        let east = -2.9;
        let data = RailData {
            ways: vec![
                way(1, &[(lat_a, -3.0), (lat_a, east)], a),
                way(2, &[(lat_b, -3.0), (lat_b, east)], b),
                way(3, &[(lat_a, east), (lat_b, east)], c),
            ],
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        };
        let near_a = 1.0 / 111_195.0;
        let plan = plan_route(
            &data,
            LatLon::new(lat_a + near_a, -2.99),
            LatLon::new(lat_b + near_a, -2.99),
            "A",
            "B",
        )
        .expect("route between parallel lines via their junction");
        assert!(plan.start_snap_m < 2.0, "start snap {}", plan.start_snap_m);
        assert!(plan.end_snap_m < 2.0, "end snap {}", plan.end_snap_m);
        assert!(
            (plan.start.lat - lat_a).abs() < sep * 0.3,
            "start snapped to the wrong parallel line"
        );
        assert!(
            (plan.end.lat - lat_b).abs() < sep * 0.3,
            "end snapped to the wrong parallel line"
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

    fn empty_data(ways: Vec<RailWay>) -> RailData {
        RailData {
            ways,
            stations: vec![],
            boxes: vec![],
            places: Vec::new(),
        }
    }

    /// Longitude offset in degrees for `metres` east of `lat0`.
    fn east(lat0: f64, metres: f64) -> f64 {
        metres / (111_320.0 * lat0.to_radians().cos())
    }

    #[test]
    fn click_three_metres_off_a_long_straight_way_snaps_within_one_metre() {
        // A straight north-south way with vertices 500 m apart.
        let mut t = tags("rail", Some(1435.0));
        t.way_id = 1;
        let data = empty_data(vec![way(
            1,
            &[(56.0000, -3.0), (56.0045, -3.0), (56.0090, -3.0)],
            t,
        )]);
        // Clicks 3 m east of the track, in the middle of two segments.
        let dlon = east(56.00225, 3.0);
        let start = LatLon::new(56.00225, -3.0 + dlon);
        let end = LatLon::new(56.00675, -3.0 + dlon);
        let plan = plan_route(&data, start, end, "A", "B").unwrap();
        assert!(plan.can_drive());
        assert!(
            (plan.start_snap_m - 3.0).abs() < 0.5,
            "start snap {} m",
            plan.start_snap_m
        );
        assert!(
            (plan.end_snap_m - 3.0).abs() < 0.5,
            "end snap {} m",
            plan.end_snap_m
        );
        // The snapped points are the feet of the perpendiculars on the
        // track, not the vertices hundreds of metres away.
        assert!(haversine_m(plan.start, LatLon::new(56.00225, -3.0)) < 1.0);
        assert!(haversine_m(plan.end, LatLon::new(56.00675, -3.0)) < 1.0);
        // The route starts and ends exactly at the snapped points.
        assert_eq!(*plan.points.first().unwrap(), plan.start);
        assert_eq!(*plan.points.last().unwrap(), plan.end);
        assert!(
            (plan.length_km() - 0.4976).abs() < 0.02,
            "{}",
            plan.length_km()
        );
    }

    #[test]
    fn snap_goes_to_a_track_that_reaches_the_other_end() {
        // The click is 2 m from a dead-end stub and 30 m from a through
        // line. The stub cannot reach the end, so the route starts on the
        // through line with its true 30 m snap distance.
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let lon_b = -3.0 + east(56.0, 28.0);
        let data = empty_data(vec![
            way(1, &[(56.0000, -3.0), (56.0060, -3.0)], a),
            way(2, &[(56.0000, lon_b), (56.0200, lon_b)], b),
        ]);
        let start = LatLon::new(56.0020, -3.0 + east(56.002, 2.0));
        let end = LatLon::new(56.0150, lon_b + east(56.015, 2.0));
        let plan = plan_route(&data, start, end, "A", "B").unwrap();
        assert!(plan.can_drive());
        // 28 m gap minus the 2 m offset of the click = 26 m.
        assert!(
            plan.start_snap_m > 20.0 && plan.start_snap_m < 32.0,
            "start snap {} m",
            plan.start_snap_m
        );
        assert!((plan.start.lon - lon_b).abs() < 1e-5);
        assert!((plan.end_snap_m - 2.0).abs() < 1.0, "{}", plan.end_snap_m);
    }

    #[test]
    fn nearest_projection_wins_even_when_its_path_is_longer() {
        // Two parallel lines join only at the north end. The click is 2 m
        // from the west line and 30 m from the east line. The east line
        // gives the shorter path to the end, but the snap distance decides.
        let mut a = tags("rail", Some(1435.0));
        a.way_id = 1;
        let mut b = tags("rail", Some(1435.0));
        b.way_id = 2;
        let mut c = tags("rail", Some(1435.0));
        c.way_id = 3;
        let lon_e = -3.0 + east(56.0, 30.0);
        let data = empty_data(vec![
            way(1, &[(56.0000, -3.0), (56.0200, -3.0)], a),
            way(2, &[(56.0000, lon_e), (56.0200, lon_e)], b),
            way(3, &[(56.0200, -3.0), (56.0200, lon_e)], c),
        ]);
        // Start 2 m east of the west line; end 2 m west of the east line.
        let start = LatLon::new(56.0020, -3.0 + east(56.002, 2.0));
        let end = LatLon::new(56.0050, lon_e - east(56.005, 2.0));
        let plan = plan_route(&data, start, end, "A", "B").unwrap();
        assert!(plan.can_drive());
        assert!(
            (plan.start_snap_m - 2.0).abs() < 1.0,
            "start snap {} m",
            plan.start_snap_m
        );
        assert!((plan.start.lon - (-3.0)).abs() < 1e-5);
        assert!((plan.end_snap_m - 2.0).abs() < 1.0, "{}", plan.end_snap_m);
        // The path goes north on the west line, across, then south: about
        // 2 km, not the 30 m hop between the lines.
        assert!(plan.length_km() > 1.8, "{} km", plan.length_km());
    }

    #[test]
    fn click_400_m_from_any_rail_fails_with_the_real_distance() {
        let mut t = tags("rail", Some(1435.0));
        t.way_id = 1;
        let data = empty_data(vec![way(1, &[(56.0000, -3.0), (56.0500, -3.0)], t)]);
        let far = LatLon::new(56.0200, -3.0 + east(56.02, 400.0));
        let err = plan_route(&data, far, LatLon::new(56.0400, -3.0), "Far", "Near").unwrap_err();
        match &err {
            RouteError::TooFarFromRail {
                start,
                nearest_m,
                limit_m,
            } => {
                assert!(start);
                assert!((nearest_m - 400.0).abs() < 3.0, "{nearest_m} m");
                assert_eq!(*limit_m, DRIVE_SNAP_STATION_M);
            }
            other => panic!("{other:?}"),
        }
        let message = err.message("Far", "Near");
        assert!(message.contains("400 m"), "{message}");
        assert!(message.contains("250 m"), "{message}");
    }

    #[test]
    fn a_station_does_not_move_the_click() {
        // The station node sits 180 m north of the click on the platform.
        // The snap stays at the click, 6 m from the track.
        let mut t = tags("rail", Some(1435.0));
        t.way_id = 1;
        let mut data = empty_data(vec![way(
            1,
            &[(56.0000, -3.0), (56.0100, -3.0), (56.0200, -3.0)],
            t,
        )]);
        data.stations.push(Station {
            name: "Mid".into(),
            pos: LatLon::new(56.0116, -3.0),
            kind: "station".into(),
        });
        let start = LatLon::new(56.0100, -3.0 + east(56.01, 6.0));
        let end = LatLon::new(56.0200, -3.0 + east(56.02, 4.0));
        let plan = plan_route(&data, start, end, "Mid", "North").unwrap();
        assert!(
            (plan.start_snap_m - 6.0).abs() < 0.6,
            "{}",
            plan.start_snap_m
        );
        assert!(plan.start.lat < 56.0101, "start lat {}", plan.start.lat);
        assert_eq!(plan.stations.first().map(|s| s.as_str()), Some("Mid"));
    }

    fn fixture(name: &str) -> RailData {
        // Real OpenStreetMap rail data, cut down to the lines around the
        // stations (ODbL, © OpenStreetMap contributors).
        let json = match name {
            "luzern" => include_str!("testdata/ow_rail_luzern.json"),
            _ => include_str!("testdata/ow_rail_perth_stirling.json"),
        };
        crate::openworld::fetch::parse_overpass_rail(json, Default::default()).unwrap()
    }

    /// The OSM station node sits on a platform. A click there must snap to
    /// the track beside the platform (within 30 m) and give a plan that can
    /// start driving. The route starts and ends at the snapped points.
    #[test]
    fn platform_clicks_at_stirling_dunblane_perth_and_luzern_snap_within_30_m() {
        let scot = fixture("scotland");
        let luzern = fixture("luzern");
        let stirling = LatLon::new(56.1196512, -3.9342962);
        let dunblane = LatLon::new(56.1858372, -3.9657077);
        let perth = LatLon::new(56.3914751, -3.4383963);
        let luz = LatLon::new(47.0502364, 8.3102966);
        let emmen = LatLon::new(47.0706062, 8.2824568);
        let cases: [(&str, &RailData, LatLon, LatLon, &str, &str, f64, f64); 3] = [
            (
                "Stirling to Dunblane",
                &scot,
                stirling,
                dunblane,
                "Stirling",
                "Dunblane",
                7.0,
                12.0,
            ),
            (
                "Perth to Stirling",
                &scot,
                perth,
                stirling,
                "Perth",
                "Stirling",
                50.0,
                60.0,
            ),
            (
                "Luzern to Emmenbrücke",
                &luzern,
                luz,
                emmen,
                "Luzern",
                "Emmenbrücke",
                2.0,
                6.0,
            ),
        ];
        for (label, data, from, to, from_name, to_name, km_min, km_max) in cases {
            let plan = plan_route(data, from, to, from_name, to_name)
                .unwrap_or_else(|e| panic!("{label}: {}", e.message(from_name, to_name)));
            assert!(
                plan.start_snap_m <= 30.0,
                "{label}: start snap {:.0} m",
                plan.start_snap_m
            );
            assert!(
                plan.end_snap_m <= 30.0,
                "{label}: end snap {:.0} m",
                plan.end_snap_m
            );
            assert!(plan.can_drive(), "{label}: not drivable");
            // Snap distance is the true distance from the click to the
            // snapped point, and the route starts and ends there.
            assert!((plan.start_snap_m - haversine_m(from, plan.start)).abs() < 0.01);
            assert!((plan.end_snap_m - haversine_m(to, plan.end)).abs() < 0.01);
            assert_eq!(*plan.points.first().unwrap(), plan.start, "{label}");
            assert_eq!(*plan.points.last().unwrap(), plan.end, "{label}");
            let km = plan.length_km();
            assert!(
                km > km_min && km < km_max,
                "{label}: {km:.2} km is outside {km_min}..{km_max}"
            );
        }
    }

    #[test]
    fn perth_to_stirling_from_platform_clicks_is_drivable_through_the_real_stations() {
        let scot = fixture("scotland");
        let plan = plan_route(
            &scot,
            LatLon::new(56.3914751, -3.4383963),
            LatLon::new(56.1196512, -3.9342962),
            "Perth",
            "Stirling",
        )
        .unwrap();
        assert!(plan.can_drive());
        assert!(plan.start_snap_m < 30.0, "{}", plan.start_snap_m);
        assert!(plan.end_snap_m < 30.0, "{}", plan.end_snap_m);
        assert_eq!(
            plan.stations,
            vec![
                "Perth".to_string(),
                "Gleneagles".to_string(),
                "Dunblane".to_string(),
                "Bridge of Allan".to_string(),
                "Stirling".to_string()
            ]
        );
        // The path leaves the Perth platform and ends on the Stirling
        // platform, where the clicks were.
        assert!(
            haversine_m(plan.end, LatLon::new(56.1196512, -3.9342962)) < 30.0,
            "end {:.0} m from the Stirling platform click",
            haversine_m(plan.end, LatLon::new(56.1196512, -3.9342962))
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
