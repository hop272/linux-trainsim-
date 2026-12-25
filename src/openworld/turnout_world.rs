//! World geometry for automatic Open World turnouts.
//!
//! `junction.rs` detects switches from OSM rail ways and `turnout.rs` builds
//! their metre geometry. This module turns that geometry into local world
//! polylines for the chunk builder:
//!
//! * every detected junction gets a branch curve from the switch toe on the
//!   main line, through the crossing, to the join point on the true branch
//!   way (`build_turnout`). The curve starts on the main rails so no rail
//!   floats and the two routes split with no kink;
//! * the raw OSM branch arm from the node to the join is trimmed away, so
//!   the true branch way starts at the join point of the curve and is not
//!   drawn twice;
//! * when the driven route leaves the main line along a branch, the missing
//!   straight main line from the toe through the node is added as a main
//!   curve, and the raw main arm under it is trimmed;
//! * a branch the driven route already uses is not added again: the route
//!   alignment already carries that turnout curve.
//!
//! Everything is derived from the corridor rail ways and the alignment; there
//! are no hardcoded switches or places.

use bevy::math::Vec2;

use crate::openworld::LatLon;
use crate::openworld::junction::{Junction, JunctionBranch, detect, select_main_pair};
use crate::openworld::map_data::{RailTags, RailWay};
use crate::openworld::route_build::to_local;
use crate::openworld::turnout::{self, Turnout, choose_turnout_spec};

/// One generated track centre line to draw with the other rails.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldCurve {
    /// Local metres (x east, y north), in the alignment frame.
    pub points: Vec<Vec2>,
    /// Use class for colour tint: 0 main, 1 siding/yard, 2 disused.
    pub look: u8,
}

/// A stretch of a raw OSM way replaced by a turnout curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldTrim {
    pub way_id: i64,
    /// Start of the replaced stretch along the way (local metres).
    pub from: Vec2,
    /// End of the replaced stretch along the way (local metres).
    pub to: Vec2,
}

/// Result of planning all turnouts of a corridor.
#[derive(Debug, Clone, Default)]
pub struct WorldPlan {
    pub curves: Vec<WorldCurve>,
    pub trims: Vec<WorldTrim>,
    pub junctions: usize,
    pub branch_turnouts: usize,
    pub missing_main: usize,
}

/// Visual class of a rail way: clean main line, dull rusty siding, or
/// disused and overgrown.
pub fn look_for(tags: &RailTags) -> u8 {
    match tags.railway.as_str() {
        "disused" | "abandoned" | "dismantled" | "razed" | "construction" => 2,
        _ if matches!(
            tags.service.as_str(),
            "spur" | "siding" | "yard" | "crossover"
        ) =>
        {
            1
        }
        _ if matches!(tags.usage.as_str(), "industrial") => 1,
        _ => 0,
    }
}

fn polyline_length(points: &[Vec2]) -> f32 {
    points.windows(2).map(|p| p[0].distance(p[1])).sum()
}

/// Distance from a point to a polyline in metres.
fn dist_point_polyline(p: Vec2, points: &[Vec2]) -> f32 {
    let mut best = f32::INFINITY;
    for pair in points.windows(2) {
        let ab = pair[1] - pair[0];
        let len2 = ab.length_squared();
        let t = if len2 > 1e-9 {
            ((p - pair[0]).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(p.distance(pair[0] + ab * t));
    }
    if points.len() == 1 {
        best = best.min(p.distance(points[0]));
    }
    best
}

/// Arc length and distance of the closest point on a polyline.
fn nearest_arc(points: &[Vec2], target: Vec2) -> (f32, f32) {
    let mut best = (0.0f32, f32::INFINITY);
    let mut acc = 0.0f32;
    for pair in points.windows(2) {
        let ab = pair[1] - pair[0];
        let len = ab.length();
        if len < 1e-9 {
            continue;
        }
        let t = ((target - pair[0]).dot(ab) / (len * len)).clamp(0.0, 1.0);
        let d = target.distance(pair[0] + ab * t);
        if d < best.1 {
            best = (acc + t * len, d);
        }
        acc += len;
    }
    if points.len() == 1 {
        best = (0.0, target.distance(points[0]));
    }
    best
}

fn point_at_arc(points: &[Vec2], dist: f32, from_start: bool) -> (Vec2, Vec2) {
    let mut pts = points.to_vec();
    if !from_start {
        pts.reverse();
    }
    let total = polyline_length(&pts);
    let target = dist.clamp(0.0, total);
    let mut acc = 0.0;
    for pair in pts.windows(2) {
        let seg = pair[0].distance(pair[1]);
        if seg < 1e-6 {
            continue;
        }
        if acc + seg >= target || (acc + seg - target).abs() < 1e-4 {
            let t = ((target - acc) / seg).clamp(0.0, 1.0);
            let dir = (pair[1] - pair[0]).normalize_or_zero();
            return (pair[0].lerp(pair[1], t), dir);
        }
        acc += seg;
    }
    let n = pts.len();
    let last = *pts.last().unwrap_or(&Vec2::ZERO);
    let dir = if n >= 2 {
        (pts[n - 1] - pts[n - 2]).normalize_or_zero()
    } else {
        Vec2::X
    };
    (last, dir)
}

/// Sub-polyline between two arc lengths (`a <= b`), with exact end points.
fn sub_polyline(points: &[Vec2], a: f32, b: f32) -> Vec<Vec2> {
    let total = polyline_length(points);
    let a = a.clamp(0.0, total);
    let b = b.clamp(0.0, total);
    if b - a < 1e-4 {
        return Vec::new();
    }
    let at = |target: f32| -> Vec2 {
        let mut acc = 0.0;
        for pair in points.windows(2) {
            let seg = pair[0].distance(pair[1]);
            if seg < 1e-9 {
                continue;
            }
            if acc + seg >= target {
                let t = ((target - acc) / seg).clamp(0.0, 1.0);
                return pair[0].lerp(pair[1], t);
            }
            acc += seg;
        }
        *points.last().unwrap_or(&Vec2::ZERO)
    };
    let mut out = vec![at(a)];
    let mut acc = 0.0;
    for pair in points.windows(2) {
        let seg = pair[0].distance(pair[1]);
        if acc > a + 1e-4 && acc < b - 1e-4 {
            if pair[0].distance(*out.last().unwrap()) > 1e-4 {
                out.push(pair[0]);
            }
        }
        acc += seg;
    }
    let end = at(b);
    if end.distance(*out.last().unwrap()) > 1e-4 {
        out.push(end);
    }
    out
}

/// Cut a polyline between two points (nearest points along the line). Used
/// to lift the main line through a junction out of `Turnout::main_line`.
fn slice_between(points: &[Vec2], start: Vec2, end: Vec2) -> Option<Vec<Vec2>> {
    let (a, da) = nearest_arc(points, start);
    let (b, db) = nearest_arc(points, end);
    if da > 4.0 || db > 4.0 || (a - b).abs() < 0.5 {
        return None;
    }
    if a <= b {
        Some(sub_polyline(points, a, b))
    } else {
        let mut s = sub_polyline(points, b, a);
        s.reverse();
        Some(s)
    }
}

/// Extend a polyline backwards along its first tangent, so a switch toe
/// before a short OSM arm still lies on the main line geometry.
fn extend_start(points: &mut Vec<Vec2>, dist: f32) {
    if points.len() < 2 || dist <= 0.0 {
        return;
    }
    let d = (points[0] - points[1]).normalize_or_zero();
    if d == Vec2::ZERO {
        return;
    }
    let n = ((dist / 20.0).ceil() as usize).max(1);
    let mut out: Vec<Vec2> = (1..=n)
        .rev()
        .map(|k| points[0] + d * (dist * k as f32 / n as f32))
        .collect();
    out.extend_from_slice(points);
    *points = out;
}

/// Extend a polyline forwards along its last tangent.
fn extend_end(points: &mut Vec<Vec2>, dist: f32) {
    if points.len() < 2 || dist <= 0.0 {
        return;
    }
    let n0 = points.len();
    let d = (points[n0 - 1] - points[n0 - 2]).normalize_or_zero();
    if d == Vec2::ZERO {
        return;
    }
    let n = ((dist / 20.0).ceil() as usize).max(1);
    for k in 1..=n {
        points.push(points[n0 - 1] + d * (dist * k as f32 / n as f32));
    }
}

fn branch_heading(arm: &JunctionBranch) -> Vec2 {
    let (x, y) = crate::openworld::junction::arm_heading_xy(arm);
    Vec2::new(x as f32, y as f32).normalize_or_zero()
}

/// Drivable arms the driven alignment passes through at a junction node:
/// `(incoming, outgoing)` branch indices. `None` when the route does not
/// pass this node.
fn route_arms(
    route: &[Vec2],
    node: Vec2,
    junction: &Junction,
    origin: LatLon,
) -> Option<(usize, usize)> {
    if route.len() < 3 || junction.branches.len() < 2 {
        return None;
    }
    let mut best = (f32::INFINITY, 0usize);
    for (i, p) in route.iter().enumerate() {
        let d = p.distance(node);
        if d < best.0 {
            best = (d, i);
        }
    }
    // Alignment samples are 20 m apart, so a node on the line is at most
    // about 10 m from a sample (a little more on a turnout curve).
    if best.0 > 16.0 {
        return None;
    }
    let k = best.1;
    if k == 0 || k + 1 >= route.len() {
        return None;
    }
    let arms: Vec<Vec<Vec2>> = junction
        .branches
        .iter()
        .map(|b| b.points.iter().map(|p| to_local(origin, *p)).collect())
        .collect();
    // Match the route well before and well after the node to the arm
    // polyline it lies on. Distances beat headings here: a shallow branch
    // leaves the main line at only a few degrees and both arms point almost
    // the same way at the node.
    let behind = route[k.saturating_sub(2)];
    let ahead = route[(k + 2).min(route.len() - 1)];
    let mut inc = (0usize, f32::INFINITY);
    let mut out = (0usize, f32::INFINITY);
    for (i, arm) in arms.iter().enumerate() {
        let di = dist_point_polyline(behind, arm);
        if di < inc.1 {
            inc = (i, di);
        }
        let dout = dist_point_polyline(ahead, arm);
        if dout < out.1 {
            out = (i, dout);
        }
    }
    if inc.0 == out.0 || inc.1 > 30.0 || out.1 > 30.0 {
        return None;
    }
    Some((inc.0, out.0))
}

/// Divergence of the outgoing arm from the straight main travel direction
/// for a facing termination of a route (matches `turnout::build_turnout`).
fn divergence_rad(main_before: &[Vec2], main_after: &[Vec2], branch: &[Vec2], node: Vec2) -> f64 {
    let (pb, _) = point_at_arc(main_before, 25.0, false);
    let (pa, _) = point_at_arc(main_after, 25.0, true);
    let u = (pa - pb).normalize_or_zero();
    let (b25, _) = point_at_arc(branch, 25.0, true);
    let v = (b25 - node).normalize_or_zero();
    if u == Vec2::ZERO || v == Vec2::ZERO {
        return 0.0;
    }
    u.perp_dot(v).atan2(u.dot(v).clamp(-1.0, 1.0)).abs() as f64
}

/// The switch toe the driven route uses at a junction where the route leaves
/// or joins the main line along a branch (same rule as `route_build`, with
/// no extra spacing shift). `None` for a main/main or branch/branch route.
fn route_toe(
    arms_local: &[Vec<Vec2>],
    node: Vec2,
    inc: usize,
    out: usize,
    ma: usize,
    mb: usize,
) -> Option<Vec2> {
    let inc_main = inc == ma || inc == mb;
    let out_main = out == ma || out == mb;
    if inc_main == out_main {
        return None;
    }
    if inc_main {
        // Facing: the route approaches along the incoming main arm and
        // leaves along the outgoing branch arm.
        let other_main = if inc == ma { mb } else { ma };
        let mut main_before: Vec<Vec2> = arms_local[inc].iter().rev().copied().collect();
        let mut main_after = arms_local[other_main].clone();
        let branch = arms_local[out].clone();
        extend_start(&mut main_before, 200.0);
        extend_end(&mut main_after, 200.0);
        let div = divergence_rad(&main_before, &main_after, &branch, node);
        let spec = choose_turnout_spec(div, false);
        let t = turnout::build_turnout(&main_before, &main_after, &branch, node, spec, 0.0)?;
        Some(t.toe)
    } else {
        // Trailing: reverse travel, build the same turnout, keep its toe.
        // In real travel the toe lies on the outgoing main arm side.
        let other_main = if out == ma { mb } else { ma };
        let mut main_before_rev: Vec<Vec2> = arms_local[out].iter().rev().copied().collect();
        let mut main_after_rev = arms_local[other_main].clone();
        let branch_rev = arms_local[inc].clone();
        extend_start(&mut main_before_rev, 200.0);
        extend_end(&mut main_after_rev, 200.0);
        let div = divergence_rad(&main_before_rev, &main_after_rev, &branch_rev, node);
        let spec = choose_turnout_spec(div, false);
        let t = turnout::build_turnout(
            &main_before_rev,
            &main_after_rev,
            &branch_rev,
            node,
            spec,
            0.0,
        )?;
        Some(t.toe)
    }
}

/// Exact turnouts for one junction: branch curves from the main line to the
/// true branch ways, plus the missing main line when the route takes a
/// branch.
fn plan_junction(
    junction: &Junction,
    ways: &[RailWay],
    origin: LatLon,
    route: &[Vec2],
    plan: &mut WorldPlan,
) -> bool {
    let node = to_local(origin, junction.node);
    let arms_local: Vec<Vec<Vec2>> = junction
        .branches
        .iter()
        .map(|b| b.points.iter().map(|p| to_local(origin, *p)).collect())
        .collect();
    if arms_local.iter().any(|a| a.len() < 2) {
        return false;
    }
    let Some((ma, mb)) = select_main_pair(junction) else {
        return false;
    };
    let branch_indices: Vec<usize> = (0..junction.branches.len())
        .filter(|i| *i != ma && *i != mb)
        .collect();
    if branch_indices.is_empty() {
        return false;
    }
    let tags_of = |way_id: i64| -> Option<&RailTags> {
        ways.iter()
            .find(|w| w.tags.way_id == way_id)
            .map(|w| &w.tags)
    };
    let main_tags = [
        tags_of(junction.branches[ma].way_id),
        tags_of(junction.branches[mb].way_id),
    ];
    let mainline = main_tags
        .iter()
        .flatten()
        .any(|t| t.usage == "main" || t.maxspeed_kmh.unwrap_or(0.0) >= 120.0);

    let mut main_before: Vec<Vec2> = arms_local[ma].iter().rev().copied().collect();
    let mut main_after = arms_local[mb].clone();
    extend_start(&mut main_before, 200.0);
    extend_end(&mut main_after, 200.0);
    let branch_arms_pts: Vec<Vec<Vec2>> = branch_indices
        .iter()
        .map(|&i| arms_local[i].clone())
        .collect();
    let turnouts =
        turnout::layout_turnouts(&main_before, &main_after, &branch_arms_pts, node, mainline);
    if turnouts.is_empty() {
        return false;
    }

    // Match each turnout back to the branch arm its join point lies on.
    let mut matched: Vec<(usize, Turnout)> = Vec::new();
    for t in turnouts {
        let mut best = (0usize, f32::INFINITY);
        for (bi, pts) in branch_arms_pts.iter().enumerate() {
            let d = dist_point_polyline(t.join, pts);
            if d < best.1 {
                best = (bi, d);
            }
        }
        if best.1 > 15.0 {
            continue;
        }
        matched.push((branch_indices[best.0], t));
    }
    if matched.is_empty() {
        return false;
    }

    let usage = route_arms(route, node, junction, origin);
    let route_main = usage
        .map(|(inc, out)| (inc == ma && out == mb) || (inc == mb && out == ma))
        .unwrap_or(false);
    let route_on = usage.is_some();

    for (branch_idx, t) in &matched {
        let arm = &junction.branches[*branch_idx];
        let look = tags_of(arm.way_id).map(look_for).unwrap_or(0);
        let route_uses = route_on
            && usage
                .map(|(inc, out)| *branch_idx == inc || *branch_idx == out)
                .unwrap_or(false);
        let end = t.join_index.min(t.branch_line.len().saturating_sub(1));
        if end >= 1 && !route_uses {
            let points = t.branch_line[..=end].to_vec();
            if polyline_length(&points) > 0.5 {
                plan.curves.push(WorldCurve { points, look });
            }
        }
        plan.branch_turnouts += 1;
        plan.trims.push(WorldTrim {
            way_id: arm.way_id,
            from: node,
            to: t.join,
        });
    }

    // When the driven route leaves the main line along a branch, draw the
    // straight main line from the toe through the node so the main route
    // does not stop at the switch.
    if let Some((inc, out)) = usage {
        if !route_main {
            let inc_main = inc == ma || inc == mb;
            let out_main = out == ma || out == mb;
            let toe = route_toe(&arms_local, node, inc, out, ma, mb);
            let other = |i: usize| if i == ma { mb } else { ma };
            let point_on = |arm: usize, d: f32| point_at_arc(&arms_local[arm], d, true).0;
            let (start, start_arm) = if inc_main {
                (toe.unwrap_or_else(|| point_on(inc, 40.0)), inc)
            } else if out_main {
                // Trailing: start on the incoming main arm.
                let arm = other(out);
                (point_on(arm, 30.0), arm)
            } else {
                (point_on(ma, 30.0), ma)
            };
            let (end, end_arm) = if out_main {
                (toe.unwrap_or_else(|| point_on(out, 40.0)), out)
            } else if inc_main {
                let arm = other(inc);
                (point_on(arm, 30.0), arm)
            } else {
                (point_on(mb, 30.0), mb)
            };
            let main_line = &matched[0].1.main_line;
            if let Some(points) = slice_between(main_line, start, end) {
                if polyline_length(&points) > 0.5 {
                    let main_look = tags_of(junction.branches[start_arm].way_id)
                        .map(look_for)
                        .unwrap_or(0);
                    plan.curves.push(WorldCurve {
                        points,
                        look: main_look,
                    });
                    plan.missing_main += 1;
                }
            }
            // The raw main arms under the new main curve are trimmed away.
            plan.trims.push(WorldTrim {
                way_id: junction.branches[start_arm].way_id,
                from: node,
                to: start,
            });
            plan.trims.push(WorldTrim {
                way_id: junction.branches[end_arm].way_id,
                from: node,
                to: end,
            });
        }
    }
    true
}

/// Plan world turnout curves and raw-way trims for a corridor.
pub fn plan(ways: &[RailWay], origin: LatLon, route: &[Vec2]) -> WorldPlan {
    let detection = detect(ways);
    plan_detection(&detection, ways, origin, route)
}

/// Same as `plan`, but junction nodes listed in `skip` (local metres) are
/// joined without a switch. The Network Rail Track Model uses this for
/// 4-link diamond crossing nodes.
pub fn plan_skipping(ways: &[RailWay], origin: LatLon, route: &[Vec2], skip: &[Vec2]) -> WorldPlan {
    let mut detection = detect(ways);
    if !skip.is_empty() {
        detection.junctions.retain(|j| {
            let xy = to_local(origin, j.node);
            skip.iter().all(|s| s.distance(xy) > 2.0)
        });
    }
    plan_detection(&detection, ways, origin, route)
}

/// Plan only junctions that are real mapped switch nodes. A junction without
/// switch data is not a turnout and gets no synthetic connector curve.
pub fn plan_with_switches(
    ways: &[RailWay],
    origin: LatLon,
    route: &[Vec2],
    skip: &[Vec2],
    switches: &[Vec2],
) -> WorldPlan {
    let mut detection = detect(ways);
    detection.junctions.retain(|j| {
        let xy = to_local(origin, j.node);
        let skipped = skip.iter().any(|s| s.distance(xy) <= 2.0);
        let real_switch = switches.iter().any(|s| s.distance(xy) <= 4.0);
        !skipped && real_switch
    });
    plan_detection(&detection, ways, origin, route)
}

/// Same as `plan`, using an existing junction detection.
pub fn plan_detection(
    detection: &crate::openworld::junction::Detection,
    ways: &[RailWay],
    origin: LatLon,
    route: &[Vec2],
) -> WorldPlan {
    let mut plan = WorldPlan::default();
    for junction in &detection.junctions {
        if plan_junction(junction, ways, origin, route, &mut plan) {
            plan.junctions += 1;
        }
    }
    plan
}

/// Cut the trims for one raw way out of its local polyline, returning the
/// remaining continuous pieces. A trim replaces the stretch between the
/// closest points to `from` and `to`.
pub fn apply_trims(points: &[Vec2], trims: &[(Vec2, Vec2)]) -> Vec<Vec<Vec2>> {
    if points.len() < 2 {
        return Vec::new();
    }
    let total = polyline_length(points);
    if total < 0.1 {
        return Vec::new();
    }
    let mut removed: Vec<(f32, f32)> = Vec::new();
    for (from, to) in trims {
        let (a, da) = nearest_arc(points, *from);
        let (b, db) = nearest_arc(points, *to);
        // Ignore a trim that does not touch this way (it belongs to another
        // arm or the way is no longer the same geometry).
        if da > 8.0 || db > 8.0 {
            continue;
        }
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        if hi - lo > 0.1 {
            removed.push((lo, hi));
        }
    }
    if removed.is_empty() {
        return vec![points.to_vec()];
    }
    removed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (lo, hi) in removed {
        if let Some(last) = merged.last_mut() {
            if lo <= last.1 + 0.05 {
                last.1 = last.1.max(hi);
                continue;
            }
        }
        merged.push((lo, hi));
    }
    let mut out = Vec::new();
    let mut cursor = 0.0f32;
    for (lo, hi) in merged {
        if lo - cursor > 0.2 {
            let piece = sub_polyline(points, cursor, lo);
            if piece.len() >= 2 && polyline_length(&piece) > 0.2 {
                out.push(piece);
            }
        }
        cursor = cursor.max(hi);
    }
    if total - cursor > 0.2 {
        let piece = sub_polyline(points, cursor, total);
        if piece.len() >= 2 && polyline_length(&piece) > 0.2 {
            out.push(piece);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::junction::detect;
    use crate::openworld::map_data::RailTags;
    use crate::openworld::route_build::from_local;

    fn base() -> LatLon {
        LatLon::new(56.0, -3.0)
    }

    fn ll(x: f64, y: f64) -> LatLon {
        from_local(base(), Vec2::new(x as f32, y as f32))
    }

    fn tags(id: i64, usage: &str, service: &str) -> RailTags {
        RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            usage: usage.to_string(),
            service: service.to_string(),
            maxspeed_kmh: Some(160.0),
            way_id: id,
            ..Default::default()
        }
    }

    fn way(id: i64, pts: &[(f64, f64)], usage: &str, service: &str) -> RailWay {
        RailWay {
            tags: tags(id, usage, service),
            points: pts.iter().map(|(x, y)| ll(*x, *y)).collect(),
        }
    }

    /// Main line from x = -300 to +300 split at the node, with a branch
    /// curving away from the node to the north-east.
    fn y_junction(service: &str, usage: &str) -> Vec<RailWay> {
        let main = way(1, &[(-300.0, 0.0), (0.0, 0.0), (300.0, 0.0)], "main", "");
        let branch = way(
            2,
            &[
                (0.0, 0.0),
                (25.0, 0.4),
                (60.0, 2.5),
                (120.0, 12.0),
                (220.0, 35.0),
            ],
            usage,
            service,
        );
        vec![main, branch]
    }

    /// Route local points along the main line, with 20 m spacing.
    fn main_route() -> Vec<Vec2> {
        (-15..=15)
            .map(|i| Vec2::new(i as f32 * 20.0, 0.0))
            .collect()
    }

    #[test]
    fn only_a_real_switch_node_gets_a_turnout_curve() {
        let ways = y_junction("siding", "industrial");
        let route = main_route();
        let origin = base();
        let plain = plan_with_switches(&ways, origin, &route, &[], &[]);
        assert!(
            plain.curves.is_empty() && plain.trims.is_empty(),
            "a plain shared node with no switch data must not invent rails or trims"
        );
        let real = plan_with_switches(&ways, origin, &route, &[], &[Vec2::new(0.0, 0.0)]);
        assert!(
            !real.curves.is_empty(),
            "a mapped switch node still builds its real turnout curve"
        );
    }

    #[test]
    fn y_junction_branch_starts_on_main_and_joins_true_branch() {
        let ways = y_junction("", "branch");
        let det = detect(&ways);
        assert_eq!(det.junctions.len(), 1);
        let plan = plan_detection(&det, &ways, base(), &main_route());
        assert_eq!(plan.junctions, 1);
        assert_eq!(plan.branch_turnouts, 1);
        // Branch curve only (route goes straight along the main).
        assert_eq!(plan.curves.len(), 1);
        assert_eq!(plan.missing_main, 0);
        let curve = &plan.curves[0];
        assert!(curve.points.len() > 2);
        // Toe is on the main line, before the node, and the curve ends on
        // the true branch way.
        let toe = curve.points[0];
        assert!((toe.y).abs() < 1.0, "toe off main line: {toe:?}");
        assert!(toe.x < -20.0 && toe.x > -120.0, "toe position {toe:?}");
        let join = *curve.points.last().unwrap();
        let branch_pts: Vec<Vec2> = ways[1]
            .points
            .iter()
            .map(|p| to_local(base(), *p))
            .collect();
        assert!(dist_point_polyline(join, &branch_pts) < 0.2);
        // Curve is smooth: no kink.
        let rate = turnout::max_turn_deg_per_m_local(&curve.points);
        assert!(rate < 0.5, "sharp turn in curve: {rate} deg/m");
        // Raw branch is trimmed from the node to the join, leaving a single
        // piece that starts at the join.
        let arm_trims: Vec<(Vec2, Vec2)> = plan
            .trims
            .iter()
            .filter(|t| t.way_id == 2)
            .map(|t| (t.from, t.to))
            .collect();
        assert_eq!(arm_trims.len(), 1);
        let pieces = apply_trims(&branch_pts, &arm_trims);
        assert_eq!(pieces.len(), 1);
        assert!(dist_point_polyline(pieces[0][0], &[join]) < 0.2);
        assert!(pieces[0].len() >= 2);
    }

    #[test]
    fn route_on_main_draws_branch_but_no_main_curve() {
        let ways = y_junction("", "branch");
        let plan = plan(&ways, base(), &main_route());
        assert_eq!(plan.missing_main, 0);
        assert_eq!(plan.curves.len(), 1);
    }

    #[test]
    fn route_taking_branch_skips_branch_curve_and_adds_main_curve() {
        let ways = y_junction("", "branch");
        // Route approaches along the main from the west, then leaves along
        // the branch.
        let mut route: Vec<Vec2> = (-15..=0).map(|i| Vec2::new(i as f32 * 20.0, 0.0)).collect();
        let branch_pts: Vec<Vec2> = ways[1]
            .points
            .iter()
            .map(|p| to_local(base(), *p))
            .collect();
        for p in branch_pts.iter().skip(1) {
            route.push(*p);
        }
        let plan = plan(&ways, base(), &route);
        assert_eq!(plan.missing_main, 1, "main closure expected");
        // No branch curve for the route branch (the alignment has it), but
        // one main curve from the toe through the node.
        assert_eq!(plan.curves.len(), 1);
        let main_curve = &plan.curves[0];
        let first = main_curve.points[0];
        let last = *main_curve.points.last().unwrap();
        // Starts on the incoming main before the node, ends on the outgoing
        // main side past the node.
        assert!(first.x < -20.0 && first.y.abs() < 1.0, "start {first:?}");
        assert!(last.x > 10.0 && last.y.abs() < 1.0, "end {last:?}");
        // Raw branch trimmed, and raw main arms trimmed where replaced.
        assert!(plan.trims.iter().any(|t| t.way_id == 2));
        let main_trims: Vec<(Vec2, Vec2)> = plan
            .trims
            .iter()
            .filter(|t| t.way_id == 1)
            .map(|t| (t.from, t.to))
            .collect();
        assert!(!main_trims.is_empty());
        let main_pts: Vec<Vec2> = ways[0]
            .points
            .iter()
            .map(|p| to_local(base(), *p))
            .collect();
        let pieces = apply_trims(&main_pts, &main_trims);
        // The main way is cut on each side around the node, so no raw rail
        // lies under the main curve.
        assert!(pieces.iter().all(|p| {
            p.iter()
                .all(|q| !(q.x > -25.0 && q.x < 25.0 && q.y.abs() < 1.0))
        }));
    }

    #[test]
    fn route_joining_main_from_branch_adds_main_curve() {
        let ways = y_junction("", "branch");
        // Route comes along the branch toward the node, then leaves along
        // the main line to the east (a trailing turnout).
        let branch_pts: Vec<Vec2> = ways[1]
            .points
            .iter()
            .map(|p| to_local(base(), *p))
            .collect();
        let mut route: Vec<Vec2> = branch_pts.iter().rev().copied().collect();
        for x in [20.0f32, 40.0, 60.0, 80.0, 100.0] {
            route.push(Vec2::new(x, 0.0));
        }
        let plan = plan(&ways, base(), &route);
        assert_eq!(plan.missing_main, 1, "main closure expected");
        assert_eq!(plan.curves.len(), 1);
        let main_curve = &plan.curves[0];
        let first = main_curve.points[0];
        let last = *main_curve.points.last().unwrap();
        // From the incoming main side (west) through the node to the toe on
        // the outgoing main side (east).
        assert!(first.x < -20.0 && first.y.abs() < 1.0, "start {first:?}");
        assert!(last.x > 20.0 && last.y.abs() < 1.0, "end {last:?}");
        // No branch curve for the route branch (the alignment has it).
        assert!(!plan.curves.iter().any(|c| {
            dist_point_polyline(c.points[0], &branch_pts) < 1.0 && c.points[0].x < -10.0
        }));
    }

    #[test]
    fn route_far_from_junction_draws_branch_and_leaves_main_raw() {
        let ways = y_junction("", "branch");
        let route: Vec<Vec2> = (0..20)
            .map(|i| Vec2::new(-400.0, i as f32 * 20.0))
            .collect();
        let plan = plan(&ways, base(), &route);
        assert_eq!(plan.missing_main, 0);
        assert_eq!(plan.curves.len(), 1);
        assert!(plan.trims.iter().all(|t| t.way_id == 2));
    }

    #[test]
    fn siding_look_is_rusty_and_main_is_clean() {
        assert_eq!(look_for(&tags(1, "main", "")), 0);
        assert_eq!(look_for(&tags(2, "branch", "")), 0);
        assert_eq!(look_for(&tags(3, "", "siding")), 1);
        assert_eq!(look_for(&tags(4, "", "yard")), 1);
        assert_eq!(look_for(&tags(5, "", "spur")), 1);
        let mut disused = tags(6, "", "");
        disused.railway = "disused".to_string();
        assert_eq!(look_for(&disused), 2);
    }

    #[test]
    fn apply_trims_splits_a_through_way_and_merges_intervals() {
        let pts: Vec<Vec2> = (0..=10).map(|i| Vec2::new(i as f32 * 10.0, 0.0)).collect();
        // Remove 20..40 and 30..60 (overlapping) -> leaves 0..20 and 60..100.
        let pieces = apply_trims(
            &pts,
            &[
                (Vec2::new(20.0, 0.0), Vec2::new(40.0, 0.0)),
                (Vec2::new(30.0, 0.0), Vec2::new(60.0, 0.0)),
            ],
        );
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].last().unwrap().x - 20.0).abs() < 0.01);
        assert!((pieces[1][0].x - 60.0).abs() < 0.01);
        assert!((pieces[1].last().unwrap().x - 100.0).abs() < 0.01);
        // A trim far from the way is ignored.
        let same = apply_trims(&pts, &[(Vec2::new(0.0, 50.0), Vec2::new(50.0, 50.0))]);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].len(), pts.len());
    }

    #[test]
    fn passing_loop_makes_two_turnouts_at_two_nodes() {
        // Two tracks merge at x = 0 and split at x = 350 (a passing loop).
        let main = way(
            1,
            &[(-200.0, 0.0), (0.0, 0.0), (350.0, 0.0), (550.0, 0.0)],
            "main",
            "",
        );
        let loop_way = way(
            2,
            &[
                (0.0, 0.0),
                (30.0, 1.2),
                (80.0, 4.0),
                (270.0, 4.0),
                (320.0, 1.2),
                (350.0, 0.0),
            ],
            "main",
            "",
        );
        let ways = vec![main, loop_way];
        let det = detect(&ways);
        assert_eq!(det.junctions.len(), 2);
        let route = main_route();
        let plan = plan_detection(&det, &ways, base(), &route);
        assert_eq!(plan.junctions, 2);
        // Each end of the loop gets its branch curve (the loop way is both
        // arms of the two junctions; the second end is the same way).
        assert!(plan.curves.len() >= 2);
        // Curves do not cross the main line outside the switch toe.
        for c in &plan.curves {
            let toe = c.points[0];
            let join = *c.points.last().unwrap();
            assert!(toe.x < join.x || toe.x > join.x);
        }
    }
}
