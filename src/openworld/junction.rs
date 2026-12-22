//! Automatic junction detection from OpenStreetMap railway ways.
//!
//! The game must find switches by itself on any line in the world. This
//! module reads the rail ways for a corridor and finds the nodes where a
//! train can choose between two or more drivable track arms. It does not
//! look at hand-made switch lists.
//!
//! Rules (see also the tests at the bottom of this file):
//!
//! * Only drivable rail track ways take part: `railway=rail` or
//!   `railway=light_rail`, standard gauge (1435 mm +/- 15 mm, or untagged so
//!   1435 mm is assumed). Abandoned, disused, dismantled, razed, tram, narrow
//!   gauge and other non-rail ways are ignored.
//! * Service ways `service=siding`, `service=yard`, `service=spur` and
//!   `service=crossover` are ignored unless the way is clearly part of the
//!   drivable line: it has `usage=main` or `usage=branch`, it has a
//!   `maxspeed` tag, or it is at least 500 m long. A crossover is treated as
//!   a short connection between running lines, not as a running line, so it
//!   does not create a turnout of its own. `usage=branch` is kept as a
//!   normal drivable way; it only ranks below `usage=main` when the main line
//!   is chosen at a junction.
//! * Each way is split at every node it shares with another eligible track
//!   way. A node shared by only one way (a bend or a bridge/tunnel split in
//!   the middle of a way) is not a shared node.
//! * A shared node is a junction when at least three drivable arms leave it
//!   and at least two different ways meet there. This covers:
//!     - three or more ways meeting (a Y junction, a station throat, a
//!       yard throat of running lines);
//!     - two ways that both pass through the node (four arms: a diamond
//!       crossing of two tracks that share a node, and a double junction);
//!     - a through way plus one branch way (a passing loop end, a two-track
//!       line merging to one, a trailing/facing turnout).
//! * Two ways that meet at one node and simply continue (two arms total:
//!   a way split in the middle of a straight run, or ways split for a
//!   bridge or tunnel tag) are the same track, not a junction. They are
//!   reported as continuation nodes so the alignment can still smooth a
//!   small join there.
//! * Two ways that cross with no shared node are not a junction.
//! * A closed loop way that touches another track at one node is ignored
//!   for junction detection (a balloon loop, not a running-line turnout).
//! * A shared node where the only other way is a dead end (a way that ends
//!   at the node without a second arm) and the through way continues has
//!   only two arms, so it is a continuation, not a junction. A dead-end
//!   service spur or siding was already skipped above.

use crate::openworld::LatLon;
use crate::openworld::map_data::{RailTags, RailWay, haversine_m};
use std::collections::{HashMap, HashSet};

/// OSM node key: latitude/longitude rounded to 1e-7 degrees (about 1 cm).
pub type NodeKey = (i64, i64);

pub fn node_key(p: LatLon) -> NodeKey {
    ((p.lat * 1e7).round() as i64, (p.lon * 1e7).round() as i64)
}

/// One track arm that leaves a junction node along a way.
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionBranch {
    pub way_id: i64,
    /// Points ordered from the junction node outward, to the next shared
    /// node or to the end of the way.
    pub points: Vec<LatLon>,
    pub length_m: f64,
    pub usage: String,
    pub service: String,
    pub maxspeed_kmh: Option<f64>,
    /// True when the other end of this arm is a free dead end.
    pub is_dead_end: bool,
}

/// One automatically detected junction node.
#[derive(Debug, Clone, PartialEq)]
pub struct Junction {
    pub node: LatLon,
    /// Distinct OSM way IDs that meet here, sorted.
    pub ways: Vec<i64>,
    /// Drivable arms leaving the node, with node coordinates and way IDs.
    pub branches: Vec<JunctionBranch>,
}

/// Result of junction detection for a corridor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detection {
    pub junctions: Vec<Junction>,
    /// Shared nodes where two track pieces merely continue (two arms).
    pub continuations: Vec<LatLon>,
}

fn way_length(points: &[LatLon]) -> f64 {
    points.windows(2).map(|p| haversine_m(p[0], p[1])).sum()
}

fn is_closed_loop(points: &[LatLon]) -> bool {
    points.len() >= 4 && node_key(points[0]) == node_key(points[points.len() - 1])
}

/// True for a way whose service tag says it is not part of the running line,
/// unless the tags or length show it is clearly a running line.
fn service_skipped(tags: &RailTags, length_m: f64) -> bool {
    if !matches!(
        tags.service.as_str(),
        "siding" | "yard" | "spur" | "crossover"
    ) {
        return false;
    }
    let usage_ok = matches!(tags.usage.as_str(), "main" | "branch");
    let speed_ok = tags.maxspeed_kmh.is_some();
    let long_ok = length_m >= 500.0;
    !(usage_ok || speed_ok || long_ok)
}

/// Eligible drivable track ways for junction detection.
fn eligible(ways: &[RailWay]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, w) in ways.iter().enumerate() {
        if w.points.len() < 2 || !w.tags.is_drivable() {
            continue;
        }
        if is_closed_loop(&w.points) {
            continue;
        }
        let len = way_length(&w.points);
        if service_skipped(&w.tags, len) {
            continue;
        }
        out.push(i);
    }
    out
}

/// Find all shared nodes and split each eligible way into arms at them.
pub fn detect(ways: &[RailWay]) -> Detection {
    let eligible_idx = eligible(ways);

    // Count distinct ways that touch each node.
    let mut node_ways: HashMap<NodeKey, Vec<(usize, usize)>> = HashMap::new();
    for &wi in &eligible_idx {
        let way = &ways[wi];
        let mut seen_in_way: HashSet<NodeKey> = HashSet::new();
        for (pi, p) in way.points.iter().enumerate() {
            let k = node_key(*p);
            if !seen_in_way.insert(k) {
                continue;
            }
            node_ways.entry(k).or_default().push((wi, pi));
        }
    }
    let shared: HashSet<NodeKey> = node_ways
        .iter()
        .filter(|(_, list)| list.len() >= 2)
        .map(|(k, _)| *k)
        .collect();

    let mut detection = Detection::default();
    let mut shared_sorted: Vec<NodeKey> = shared.iter().copied().collect();
    shared_sorted.sort();

    for key in shared_sorted {
        let occurrences = &node_ways[&key];
        let node = ways[occurrences[0].0].points[occurrences[0].1];
        let mut branches: Vec<JunctionBranch> = Vec::new();
        let mut ways_here: Vec<i64> = Vec::new();

        for &(wi, pi) in occurrences {
            let way = &ways[wi];
            if !ways_here.contains(&way.tags.way_id) {
                ways_here.push(way.tags.way_id);
            }
            // Forward arm from pi (if the node has a point after it).
            if pi + 1 < way.points.len() {
                if let Some(arm) = collect_arm(way, pi, 1, key, &shared) {
                    branches.push(arm);
                }
            }
            // Backward arm from pi (if the node has a point before it).
            if pi > 0 {
                if let Some(arm) = collect_arm(way, pi, -1, key, &shared) {
                    branches.push(arm);
                }
            }
        }
        ways_here.sort_unstable();
        // Drop zero-length duplicate arms (same way entering and leaving via
        // the same neighbour, never expected on real OSM data).
        branches.retain(|b| b.length_m >= 0.5);
        branches.sort_by(|a, b| {
            a.way_id.cmp(&b.way_id).then_with(|| {
                a.points[1..]
                    .first()
                    .map(|p| node_key(*p))
                    .cmp(&b.points[1..].first().map(|p| node_key(*p)))
            })
        });

        if branches.len() >= 3 && ways_here.len() >= 2 {
            detection.junctions.push(Junction {
                node,
                ways: ways_here,
                branches,
            });
        } else if branches.len() == 2 && ways_here.len() >= 2 {
            detection.continuations.push(node);
        }
    }
    // Stable order by position.
    detection.junctions.sort_by(|a, b| {
        node_key(a.node)
            .0
            .cmp(&node_key(b.node).0)
            .then_with(|| node_key(a.node).1.cmp(&node_key(b.node).1))
    });
    detection.continuations.sort_by_key(|p| node_key(*p));
    detection
}

/// Convenience for callers that only need the junctions.
pub fn detect_junctions(ways: &[RailWay]) -> Vec<Junction> {
    detect(ways).junctions
}

fn collect_arm(
    way: &RailWay,
    start: usize,
    step: isize,
    node: NodeKey,
    shared: &HashSet<NodeKey>,
) -> Option<JunctionBranch> {
    let mut pts = vec![way.points[start]];
    let mut i = start as isize + step;
    while i >= 0 && (i as usize) < way.points.len() {
        let p = way.points[i as usize];
        pts.push(p);
        let k = node_key(p);
        if k != node && shared.contains(&k) {
            break;
        }
        i += step;
    }
    if pts.len() < 2 {
        return None;
    }
    let end_key = node_key(*pts.last().unwrap());
    let length_m = way_length(&pts);
    Some(JunctionBranch {
        way_id: way.tags.way_id,
        points: pts,
        length_m,
        usage: way.tags.usage.clone(),
        service: way.tags.service.clone(),
        maxspeed_kmh: way.tags.maxspeed_kmh,
        is_dead_end: !shared.contains(&end_key) && end_key != node,
    })
}

/// Local metric direction of an arm as it leaves the node (x east, y north).
pub fn arm_heading_xy(arm: &JunctionBranch) -> (f64, f64) {
    let node = arm.points[0];
    let lat0 = node.lat.to_radians();
    let mx = 111_320.0 * lat0.cos();
    let my = 110_574.0;
    let mut target = *arm.points.last().unwrap();
    let mut acc = 0.0;
    for pair in arm.points.windows(2) {
        acc += haversine_m(pair[0], pair[1]);
        if acc >= 25.0 {
            target = pair[1];
            break;
        }
    }
    let dx = (target.lon - node.lon) * mx;
    let dy = (target.lat - node.lat) * my;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-9 {
        (0.0, 0.0)
    } else {
        (dx / len, dy / len)
    }
}

fn usage_rank(usage: &str) -> i32 {
    match usage {
        "main" => 3,
        "branch" | "passenger" | "freight" => 2,
        "" => 1,
        _ => 0,
    }
}

/// Pair of branch indices that forms the straightest through path: the main
/// line of the junction. Ties (within 1 degree of 180) go to higher usage
/// (`main` over `branch`), then higher speed, then longer ways.
pub fn select_main_pair(junction: &Junction) -> Option<(usize, usize)> {
    let n = junction.branches.len();
    if n < 2 {
        return None;
    }
    let dirs: Vec<(f64, f64)> = junction.branches.iter().map(arm_heading_xy).collect();
    let mut best: Option<(usize, usize, f64, (i32, f64, f64))> = None;
    for i in 0..n {
        for k in (i + 1)..n {
            let dot = (dirs[i].0 * dirs[k].0 + dirs[i].1 * dirs[k].1).clamp(-1.0, 1.0);
            let angle = dot.acos().to_degrees(); // 180 = straight through
            let a = &junction.branches[i];
            let b = &junction.branches[k];
            let tie = (
                usage_rank(&a.usage) + usage_rank(&b.usage),
                a.maxspeed_kmh.unwrap_or(0.0) + b.maxspeed_kmh.unwrap_or(0.0),
                a.length_m + b.length_m,
            );
            let take = match &best {
                None => true,
                Some((_, _, best_angle, best_tie)) => {
                    if angle > *best_angle + 1.0 {
                        true
                    } else if angle >= *best_angle - 1.0 {
                        tie > *best_tie
                    } else {
                        false
                    }
                }
            };
            if take {
                best = Some((i, k, angle, tie));
            }
        }
    }
    best.map(|(i, k, _, _)| (i, k))
}

/// Indices of the branch arms that are not part of the main pair.
pub fn branch_indices(junction: &Junction) -> Vec<usize> {
    let main = select_main_pair(junction);
    (0..junction.branches.len())
        .filter(|i| main.map(|(a, b)| *i != a && *i != b).unwrap_or(true))
        .collect()
}

/// Largest heading change per metre along a latitude/longitude polyline, in
/// degrees per metre. This is the "sharp kink" measure used in tests and in
/// the Stirling to Dunblane check.
pub fn sharpest_turn_deg_per_m(points: &[LatLon]) -> (f64, usize) {
    if points.len() < 3 {
        return (0.0, 0);
    }
    let lat0 = points[0].lat.to_radians();
    let mx = 111_320.0 * lat0.cos();
    let my = 110_574.0;
    let xy: Vec<(f64, f64)> = points
        .iter()
        .map(|p| ((p.lon - points[0].lon) * mx, (p.lat - points[0].lat) * my))
        .collect();
    let mut worst = (0.0f64, 0usize);
    for i in 1..xy.len() - 1 {
        let (ax, ay) = (xy[i].0 - xy[i - 1].0, xy[i].1 - xy[i - 1].1);
        let (bx, by) = (xy[i + 1].0 - xy[i].0, xy[i + 1].1 - xy[i].1);
        let la = (ax * ax + ay * ay).sqrt();
        let lb = (bx * bx + by * by).sqrt();
        if la < 1e-6 || lb < 1e-6 {
            continue;
        }
        let cross = ax * by - ay * bx;
        let dot = ax * bx + ay * by;
        let turn = cross.atan2(dot).abs().to_degrees();
        let ds = 0.5 * (la + lb);
        let rate = turn / ds.max(1e-6);
        if rate > worst.0 {
            worst = (rate, i);
        }
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::map_data::RailTags;

    /// Local metres (x east, y north) to LatLon around a base point.
    fn ll(base: LatLon, x: f64, y: f64) -> LatLon {
        let mx = 111_320.0 * base.lat.to_radians().cos();
        let my = 110_574.0;
        LatLon::new(base.lat + y / my, base.lon + x / mx)
    }

    fn base() -> LatLon {
        LatLon::new(56.0, -3.0)
    }

    fn tags(id: i64, usage: &str, service: &str) -> RailTags {
        RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            electrified: "contact_line".to_string(),
            usage: usage.to_string(),
            service: service.to_string(),
            maxspeed_kmh: Some(160.0),
            way_id: id,
            ..Default::default()
        }
    }

    fn way(id: i64, pts: &[(f64, f64)]) -> RailWay {
        let b = base();
        RailWay {
            tags: tags(id, "main", ""),
            points: pts.iter().map(|(x, y)| ll(b, *x, *y)).collect(),
        }
    }

    fn way_tags(id: i64, pts: &[(f64, f64)], usage: &str, service: &str) -> RailWay {
        let mut w = way(id, pts);
        w.tags = tags(id, usage, service);
        w
    }

    /// Straight main line split into two ways at a plain continuation node.
    #[test]
    fn straight_split_is_not_a_junction() {
        let ways = vec![
            way(1, &[(0.0, 0.0), (100.0, 0.0)]),
            way(2, &[(100.0, 0.0), (200.0, 0.0)]),
        ];
        let d = detect(&ways);
        assert!(d.junctions.is_empty());
        assert_eq!(d.continuations.len(), 1);
    }

    /// Ways split for a bridge tag in the middle of the same track.
    #[test]
    fn bridge_split_is_not_a_junction() {
        let mut a = way(1, &[(0.0, 0.0), (100.0, 0.0)]);
        a.tags.bridge = true;
        let mut b = way(2, &[(100.0, 0.0), (200.0, 0.0)]);
        b.tags.bridge = true;
        let d = detect(&[a, b]);
        assert!(d.junctions.is_empty());
        assert_eq!(d.continuations.len(), 1);
    }

    /// Passing loop: main way through with a second loop way between two
    /// shared nodes. Both ends are turnouts.
    #[test]
    fn passing_loop_gives_two_junctions() {
        let ways = vec![
            way(
                1,
                &[
                    (0.0, 0.0),
                    (100.0, 0.0),
                    (200.0, 0.0),
                    (300.0, 0.0),
                    (400.0, 0.0),
                ],
            ),
            way(
                2,
                &[(100.0, 0.0), (150.0, 12.0), (250.0, 12.0), (300.0, 0.0)],
            ),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 2);
        for j in &d.junctions {
            assert_eq!(j.branches.len(), 3);
            assert_eq!(j.ways, vec![1, 2]);
        }
        // Main pair at each end is the straight through way 1.
        for j in &d.junctions {
            let (a, b) = select_main_pair(j).unwrap();
            assert_eq!(j.branches[a].way_id, 1);
            assert_eq!(j.branches[b].way_id, 1);
            let br = branch_indices(j);
            assert_eq!(br.len(), 1);
            assert_eq!(j.branches[br[0]].way_id, 2);
        }
    }

    /// Two tracks merging into one: at the merge node the straightest pair is
    /// one approach track plus the single line onward; the other track is a
    /// branch arm.
    #[test]
    fn two_tracks_merging_to_one_is_one_junction() {
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0)]),
            way(2, &[(-100.0, 4.0), (-20.0, 2.0), (0.0, 0.0)]),
            way(3, &[(0.0, 0.0), (100.0, 0.0)]),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        let j = &d.junctions[0];
        assert_eq!(j.branches.len(), 3);
        let (a, b) = select_main_pair(j).unwrap();
        assert_eq!(j.branches[a].way_id, 1);
        assert_eq!(j.branches[b].way_id, 3);
        let br = branch_indices(j);
        assert_eq!(j.branches[br[0]].way_id, 2);
    }

    /// Y junction: three ways meet at one node.
    #[test]
    fn y_junction_is_detected_and_main_pair_is_straightest() {
        let ways = vec![
            way(1, &[(0.0, 0.0), (-100.0, 0.0)]),
            way(2, &[(0.0, 0.0), (100.0, 0.0)]),
            way(3, &[(0.0, 0.0), (80.0, 60.0)]),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        let j = &d.junctions[0];
        assert_eq!(j.branches.len(), 3);
        let (a, b) = select_main_pair(j).unwrap();
        let ids = [j.branches[a].way_id, j.branches[b].way_id];
        assert!(ids.contains(&1) && ids.contains(&2), "{ids:?}");
        let br = branch_indices(j);
        assert_eq!(j.branches[br[0]].way_id, 3);
    }

    /// Main line tie-break: equal angle, usage=main wins over usage=branch.
    #[test]
    fn main_pair_tie_prefers_usage_then_speed_then_length() {
        // Four-arm node: horizontal way is usage=main, vertical is usage=branch.
        // Both pairs are dead straight (180 degrees), so usage picks the main.
        let ways = vec![
            way_tags(20, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)], "main", ""),
            way_tags(21, &[(0.0, -100.0), (0.0, 0.0), (0.0, 100.0)], "branch", ""),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        let j = &d.junctions[0];
        assert_eq!(j.branches.len(), 4);
        let (a, b) = select_main_pair(j).unwrap();
        let ids = [j.branches[a].way_id, j.branches[b].way_id];
        assert_eq!(ids, [20, 20]);

        // Same geometry, usage swapped: the vertical branch pair wins.
        let ways = vec![
            way_tags(30, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)], "branch", ""),
            way_tags(31, &[(0.0, -100.0), (0.0, 0.0), (0.0, 100.0)], "main", ""),
        ];
        let j = &detect(&ways).junctions[0];
        let (a, b) = select_main_pair(j).unwrap();
        let ids = [j.branches[a].way_id, j.branches[b].way_id];
        assert_eq!(ids, [31, 31]);
    }

    /// Two tracks crossing with no shared node: no junction.
    #[test]
    fn diamond_crossing_without_shared_node_is_not_a_junction() {
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            // Second track passes through the same point but with its own
            // node a few centimetres away (no shared OSM node).
            way(2, &[(-100.0, -100.0), (0.0, 0.02), (100.0, 100.0)]),
        ];
        let d = detect(&ways);
        assert!(d.junctions.is_empty());
        assert!(d.continuations.is_empty());
    }

    /// A diamond crossing where the two tracks do share a node: four arms,
    /// a junction, and the main pair is the straightest pair.
    #[test]
    fn diamond_crossing_with_shared_node_is_a_junction() {
        // Way 1 is longer, so the equal-angle tie goes to it as the main.
        let ways = vec![
            way(1, &[(-200.0, 0.0), (0.0, 0.0), (200.0, 0.0)]),
            way(2, &[(-100.0, 6.0), (0.0, 0.0), (100.0, -6.0)]),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        let j = &d.junctions[0];
        assert_eq!(j.branches.len(), 4);
        let (a, b) = select_main_pair(j).unwrap();
        assert_eq!(j.branches[a].way_id, 1);
        assert_eq!(j.branches[b].way_id, 1);
    }

    /// Siding off a main line is skipped: no junction.
    #[test]
    fn siding_off_main_line_is_skipped_and_not_a_junction() {
        let mut main = way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]);
        main.tags.way_id = 1;
        let mut siding = way_tags(2, &[(0.0, 0.0), (20.0, 15.0), (120.0, 15.0)], "", "siding");
        siding.tags.maxspeed_kmh = None;
        let d = detect(&[main.clone(), siding]);
        assert!(d.junctions.is_empty());
        assert!(d.continuations.is_empty());
        // The main way is not split either.
        assert!(detect_junctions(&[main]).is_empty());
    }

    /// A long service way with usage=main is clearly part of the line and is
    /// kept, even with service=spur.
    #[test]
    fn service_way_kept_when_usage_says_running_line() {
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            way_tags(2, &[(0.0, 0.0), (100.0, 50.0)], "main", "spur"),
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
    }

    /// Spur off a main line is skipped: no junction.
    #[test]
    fn spur_is_skipped() {
        let mut spur = way_tags(2, &[(0.0, 0.0), (80.0, 40.0)], "", "spur");
        spur.tags.maxspeed_kmh = None;
        let ways = vec![way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]), spur];
        let d = detect(&ways);
        assert!(d.junctions.is_empty());
    }

    /// Yard throat: yard ways tagged service=yard are skipped, but the
    /// running-line turnouts at the throat are detected.
    #[test]
    fn yard_throat_detects_only_running_line_turnouts() {
        let mut yard1 = way_tags(2, &[(0.0, 0.0), (80.0, 20.0)], "", "yard");
        yard1.tags.maxspeed_kmh = None;
        let mut yard2 = way_tags(3, &[(0.0, 0.0), (80.0, -20.0)], "", "yard");
        yard2.tags.maxspeed_kmh = None;
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            yard1,
            yard2,
        ];
        assert!(detect(&ways).junctions.is_empty());
        // Real yard throat: running line splits into two drivable running
        // lines which then fan into skipped yard roads.
        let mut yard3 = way_tags(10, &[(100.0, 0.0), (180.0, 25.0)], "", "yard");
        yard3.tags.maxspeed_kmh = None;
        let ways = vec![
            way(8, &[(-100.0, 0.0), (0.0, 0.0)]),
            way(9, &[(0.0, 0.0), (100.0, 0.0)]),
            way(10, &[(0.0, 0.0), (100.0, -30.0)]),
            yard3,
        ];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        assert_eq!(d.junctions[0].branches.len(), 3);
    }

    /// Station throat: two running lines join and split into platform lines,
    /// each node is a junction.
    #[test]
    fn station_throat_gives_multiple_junctions() {
        let ways = vec![
            way(1, &[(-200.0, 0.0), (-100.0, 0.0), (0.0, 0.0)]),
            way(2, &[(-100.0, 0.0), (-50.0, 6.0), (50.0, 6.0), (100.0, 0.0)]),
            way(3, &[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]),
        ];
        let d = detect(&ways);
        // Nodes at x=-100 and x=100 each have 3 arms.
        assert_eq!(d.junctions.len(), 2);
        assert!(d.junctions.iter().all(|j| j.branches.len() == 3));
    }

    /// Crossover service way is skipped and does not make turnouts.
    #[test]
    fn crossover_service_way_is_skipped() {
        let mut cross = way_tags(3, &[(0.0, 0.0), (30.0, 4.0)], "", "crossover");
        cross.tags.maxspeed_kmh = None;
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            way(2, &[(-100.0, 4.0), (30.0, 4.0), (130.0, 4.0)]),
            cross,
        ];
        let d = detect(&ways);
        assert!(d.junctions.is_empty());
    }

    /// Closed loop way touching a main line at one node is ignored.
    #[test]
    fn closed_loop_touching_main_is_not_a_junction() {
        let ways = vec![
            way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            way(
                2,
                &[
                    (0.0, 0.0),
                    (40.0, 20.0),
                    (60.0, 40.0),
                    (20.0, 60.0),
                    (-20.0, 40.0),
                    (-30.0, 15.0),
                    (0.0, 0.0),
                ],
            ),
        ];
        assert!(detect(&ways).junctions.is_empty());
    }

    /// Abandoned, disused and razed ways are not drivable and are ignored.
    #[test]
    fn abandoned_disused_razed_are_ignored() {
        for kind in ["abandoned", "disused", "razed"] {
            let mut old = way(2, &[(0.0, 0.0), (100.0, 80.0)]);
            old.tags.railway = kind.to_string();
            let ways = vec![way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]), old];
            assert!(detect(&ways).junctions.is_empty(), "{kind}");
        }
    }

    /// usage=branch ways are detected as normal branches.
    #[test]
    fn branch_usage_way_is_detected() {
        let mut branch = way_tags(2, &[(0.0, 0.0), (100.0, 80.0)], "branch", "");
        branch.tags.maxspeed_kmh = Some(80.0);
        let ways = vec![way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]), branch];
        let d = detect(&ways);
        assert_eq!(d.junctions.len(), 1);
        assert_eq!(branch_indices(&d.junctions[0]).len(), 1);
        assert_eq!(d.junctions[0].branches.len(), 3);
    }

    /// A dead-end stub way that ends at a node on a through way has only one
    /// extra arm; if it is a non-service rail way it is a branch line.
    /// A node where both ways end (two arms) is a dead end, not a junction.
    #[test]
    fn dead_end_node_with_two_arms_is_not_a_junction() {
        let ways = vec![
            way(1, &[(0.0, 0.0), (100.0, 0.0)]),
            way(2, &[(100.0, 0.0), (150.0, 20.0)]),
        ];
        let d = detect(&ways);
        assert!(d.junctions.is_empty());
        assert_eq!(d.continuations.len(), 1);
    }

    /// Every junction keeps the way IDs and node coordinates that meet there.
    #[test]
    fn junction_records_way_ids_and_coordinates() {
        let ways = vec![
            way(11, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            way(22, &[(0.0, 0.0), (60.0, 70.0)]),
        ];
        let d = detect(&ways);
        let j = &d.junctions[0];
        let expected = ll(base(), 0.0, 0.0);
        assert_eq!(node_key(j.node), node_key(expected));
        assert_eq!(j.ways, vec![11, 22]);
        for b in &j.branches {
            assert_eq!(node_key(b.points[0]), node_key(expected));
        }
    }

    #[test]
    fn sharpest_turn_measure_finds_a_right_angle() {
        let b = base();
        let pts = vec![ll(b, 0.0, 0.0), ll(b, 100.0, 0.0), ll(b, 100.0, 100.0)];
        let (rate, idx) = sharpest_turn_deg_per_m(&pts);
        assert_eq!(idx, 1);
        // 90 degrees over 100 m = 0.9 deg/m.
        assert!((rate - 0.9).abs() < 0.01, "{rate}");
    }
}
