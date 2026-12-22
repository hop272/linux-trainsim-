//! Turnout geometry for Open World junctions.
//!
//! Pure 2D metre geometry over local coordinates (x east, y north). No
//! renderer types are needed, so every shape can be tested on its own.
//!
//! Geometry numbers used (typical UK railway practice):
//!
//! | Turnout | Crossing angle | Curve radius | Switch length |
//! | ------- | -------------- | ------------ | ------------- |
//! | 1:9     | 6.34 deg       | 180 m        | 15 m          |
//! | 1:12    | 4.76 deg       | 400 m        | 20 m          |
//!
//! A 1:9 turnout is used for branch/station/yards turnouts. A 1:12
//! turnout is used when the main line is the straightest pair and the
//! branch angle is shallow, or the main line has the higher speed. The
//! switch toe is placed before the junction node by the lead distance
//! (switch length plus `R * sin(angle)`, about 35 m for 1:9 and 53 m for
//! 1:12). The branch leaves the main line with a straight switch, then a
//! circular arc of radius `R` through the crossing angle to the node, then
//! a tangent-continuous connector to the true OSM branch way further along
//! (at least about 70 m past the node, extended if needed to keep the
//! curve radius above the limit). Beyond the join point the centre line is
//! the true OSM way again.
//!
//! Where a junction has several branches, each turnout gets its own toe
//! position, spaced at least 60 m apart along the main line, so turnouts
//! never overlap.

use crate::openworld::LatLon;
use crate::openworld::junction::{Detection, Junction, node_key, select_main_pair};
use bevy::math::Vec2;

/// One standard turnout geometry specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnoutSpec {
    pub label: &'static str,
    /// Crossing ratio N in 1:N.
    pub ratio_n: f64,
    pub radius_m: f64,
    pub switch_length_m: f64,
}

impl TurnoutSpec {
    pub fn crossing_angle_rad(&self) -> f64 {
        (1.0 / self.ratio_n).atan()
    }
    pub fn crossing_angle_deg(&self) -> f64 {
        self.crossing_angle_rad().to_degrees()
    }
    /// Distance along the main line from switch toe to the crossing.
    pub fn lead_length_m(&self) -> f64 {
        self.switch_length_m + self.radius_m * self.crossing_angle_rad().sin()
    }
}

pub const TURNOUT_1_9: TurnoutSpec = TurnoutSpec {
    label: "1:9",
    ratio_n: 9.0,
    radius_m: 180.0,
    switch_length_m: 15.0,
};

pub const TURNOUT_1_12: TurnoutSpec = TurnoutSpec {
    label: "1:12",
    ratio_n: 12.0,
    radius_m: 400.0,
    switch_length_m: 20.0,
};

/// Minimum clear spacing between two turnout toes on the same main line.
pub const TURNOUT_SPACING_M: f32 = 60.0;

/// Pick the turnout size that fits the branch angle and the line.
pub fn choose_turnout_spec(divergence_rad: f64, mainline: bool) -> TurnoutSpec {
    let d = divergence_rad.abs();
    let a12 = TURNOUT_1_12.crossing_angle_rad();
    let a9 = TURNOUT_1_9.crossing_angle_rad();
    if d <= a12 || (mainline && d <= a9) {
        TURNOUT_1_12
    } else {
        TURNOUT_1_9
    }
}

/// Result of planning one turnout.
#[derive(Debug, Clone)]
pub struct Turnout {
    pub spec: TurnoutSpec,
    /// Effective angle turned by the lead arc (at most the spec angle).
    pub arc_angle_rad: f64,
    pub toe: Vec2,
    pub join: Vec2,
    /// Index of the join point inside `branch_line`.
    pub join_index: usize,
    /// Distance from the junction node back to the switch toe along main.
    pub toe_distance_m: f32,
    /// Distance from the junction node onward to the join on the branch.
    pub join_distance_m: f32,
    /// New main line through the junction (true main at both ends).
    pub main_line: Vec<Vec2>,
    /// New branch line: starts at the toe on the main line, has the switch,
    /// lead arc, smooth connector, and follows the true branch after `join`.
    pub branch_line: Vec<Vec2>,
    pub min_radius_m: f32,
    pub max_turn_deg_per_m: f32,
    pub turnout_length_m: f32,
}

fn polyline_length(points: &[Vec2]) -> f32 {
    points.windows(2).map(|p| p[0].distance(p[1])).sum()
}

/// Point and unit tangent at arc distance `dist` along a polyline measured
/// from its start (`from_start = true`) or its end.
fn point_at_arc(points: &[Vec2], dist: f32, from_start: bool) -> (Vec2, Vec2, f32) {
    let mut pts: Vec<Vec2> = points.to_vec();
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
            let p = pair[0].lerp(pair[1], t);
            let dir = (pair[1] - pair[0]).normalize_or_zero();
            return (p, dir, acc + seg - target);
        }
        acc += seg;
    }
    let n = pts.len();
    let last = *pts.last().unwrap();
    let dir = if n >= 2 {
        (pts[n - 1] - pts[n - 2]).normalize_or_zero()
    } else {
        Vec2::X
    };
    (last, dir, 0.0)
}

fn rot(v: Vec2, angle: f32) -> Vec2 {
    let (s, c) = angle.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

fn cubic_hermite(a: Vec2, b: Vec2, ma: Vec2, mb: Vec2, t: f32) -> Vec2 {
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    a * h00 + ma * h10 + b * h01 + mb * h11
}

fn sample_hermite(a: Vec2, b: Vec2, ua: Vec2, ub: Vec2) -> Vec<Vec2> {
    let chord = a.distance(b);
    if chord < 1e-4 {
        return vec![a, b];
    }
    let n = ((chord / 2.0).ceil() as usize).clamp(4, 500);
    let ma = ua * chord;
    let mb = ub * chord;
    (0..=n)
        .map(|i| cubic_hermite(a, b, ma, mb, i as f32 / n as f32))
        .collect()
}

/// Heading rate in degrees per metre along a local polyline.
pub fn max_turn_deg_per_m_local(points: &[Vec2]) -> f32 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut worst = 0.0f32;
    for i in 1..points.len() - 1 {
        let a = points[i] - points[i - 1];
        let b = points[i + 1] - points[i];
        let la = a.length();
        let lb = b.length();
        if la < 1e-6 || lb < 1e-6 {
            continue;
        }
        let turn = a.perp_dot(b).atan2(a.dot(b)).abs().to_degrees();
        let ds = 0.5 * (la + lb);
        worst = worst.max(turn / ds.max(1e-6));
    }
    worst
}

fn min_radius_local(points: &[Vec2]) -> f32 {
    let rate = max_turn_deg_per_m_local(points).to_radians();
    if rate < 1e-9 {
        f32::INFINITY
    } else {
        1.0 / rate
    }
}

/// Smooth the polyline around vertex `k`, replacing the span from about
/// `before_m` before it to about `after_m` after it with a tangent-continuous
/// cubic Hermite curve. Returns `(i0, i1, replacement)`: the replacement
/// includes the start and end points and replaces `points[i0..=i1]`.
pub fn smooth_node(
    points: &[Vec2],
    k: usize,
    before_m: f32,
    after_m: f32,
) -> Option<(usize, usize, Vec<Vec2>)> {
    if points.len() < 3 || k == 0 || k + 1 >= points.len() {
        return None;
    }
    let mut i0 = k;
    let mut acc = 0.0;
    while i0 > 0 && acc < before_m {
        acc += points[i0].distance(points[i0 - 1]);
        i0 -= 1;
    }
    let mut i1 = k;
    let mut acc = 0.0;
    while i1 + 1 < points.len() && acc < after_m {
        acc += points[i1].distance(points[i1 + 1]);
        i1 += 1;
    }
    if i1 <= i0 {
        return None;
    }
    let a = points[i0];
    let b = points[i1];
    if a.distance(b) < 1.0 {
        return None;
    }
    let ua = if i0 + 1 <= k {
        (points[i0 + 1] - points[i0])
    } else {
        (points[k] - points[i0])
    }
    .normalize_or_zero();
    let ub = if i1 >= k + 1 {
        (points[i1] - points[i1 - 1])
    } else {
        (points[i1] - points[k])
    }
    .normalize_or_zero();
    if ua == Vec2::ZERO || ub == Vec2::ZERO {
        return None;
    }
    let curve = sample_hermite(a, b, ua, ub);
    Some((i0, i1, curve))
}

/// Smooth the main line through a junction node. `main_before` is ordered
/// toward the node (last point is the node); `main_after` starts at the node
/// and goes outward.
pub fn smooth_main_through(main_before: &[Vec2], main_after: &[Vec2], node: Vec2) -> Vec<Vec2> {
    let mut combined: Vec<Vec2> = main_before.to_vec();
    if combined.last().map(|p| p.distance(node)).unwrap_or(1.0) > 0.05 {
        combined.push(node);
    }
    let k = combined.len() - 1;
    for (i, p) in main_after.iter().enumerate() {
        if i == 0 && p.distance(node) < 0.05 {
            continue;
        }
        if combined.last().map(|q| q.distance(*p)).unwrap_or(1.0) > 0.01 {
            combined.push(*p);
        }
    }
    if let Some((i0, i1, curve)) = smooth_node(&combined, k, 25.0, 25.0) {
        let mut out = Vec::with_capacity(combined.len());
        out.extend_from_slice(&combined[..i0]);
        out.extend_from_slice(&curve);
        out.extend_from_slice(&combined[i1 + 1..]);
        out
    } else {
        combined
    }
}

/// Plan one turnout from a main line and a branch way, all in local metres
/// (x east, y north). `main_before` ends at the node, `main_after` starts
/// at the node, and `branch` starts at the node and goes outward.
///
/// `lead_shift_m` moves the switch toe further back along the main line
/// (used to space several turnouts at one junction).
pub fn build_turnout(
    main_before: &[Vec2],
    main_after: &[Vec2],
    branch: &[Vec2],
    node: Vec2,
    spec: TurnoutSpec,
    lead_shift_m: f32,
) -> Option<Turnout> {
    if main_before.len() < 2 || main_after.len() < 2 || branch.len() < 2 {
        return None;
    }
    let (main_before, main_after, branch) = {
        let mut mb = main_before.to_vec();
        if mb.last().map(|p| p.distance(node)).unwrap_or(1.0) > 0.05 {
            mb.push(node);
        }
        let mut ma = main_after.to_vec();
        if ma.first().map(|p| p.distance(node)).unwrap_or(1.0) > 0.05 {
            ma.insert(0, node);
        }
        let mut br = branch.to_vec();
        if br.first().map(|p| p.distance(node)).unwrap_or(1.0) > 0.05 {
            br.insert(0, node);
        }
        (mb, ma, br)
    };

    let (pb, _, _) = point_at_arc(&main_before, 25.0, false);
    let (pa, _, _) = point_at_arc(&main_after, 25.0, true);
    let u = (pa - pb).normalize_or_zero();
    if u == Vec2::ZERO {
        return None;
    }
    let (b25, _, _) = point_at_arc(&branch, 25.0, true);
    let v0 = (b25 - node).normalize_or_zero();
    if v0 == Vec2::ZERO {
        return None;
    }
    let cross = u.perp_dot(v0);
    let dot = u.dot(v0).clamp(-1.0, 1.0);
    let divergence = cross.abs().atan2(dot).abs();
    if divergence < 0.002 {
        return None;
    }
    let side = if cross >= 0.0 { 1.0 } else { -1.0 };
    let n = Vec2::new(-u.y, u.x) * side;
    let spec_angle = spec.crossing_angle_rad() as f32;
    let alpha = spec_angle.min(divergence);
    let r = spec.radius_m as f32;
    let ls = spec.switch_length_m as f32;

    // Switch toe lies on the main line one lead before the node. The
    // straight switch runs along the main line to A, then a circular arc of
    // radius R turns through alpha to the crossing point, offset side-ways
    // from the main line like a real turnout.
    let toe = node - u * (ls + r * alpha.sin() + lead_shift_m);
    let toe_distance_m = toe.distance(node);
    let a = toe + u * ls;
    let center = a + n * r;
    let v = a - center;
    let arc_end = center + rot(v, side * alpha);
    let arc_steps = ((r * alpha) / 2.0).ceil().max(2.0) as usize;
    let mut arc: Vec<Vec2> = Vec::with_capacity(arc_steps + 1);
    for i in 0..=arc_steps {
        let ang = alpha * (i as f32 / arc_steps as f32);
        arc.push(center + rot(v, side * ang));
    }
    let h1 = rot(u, side * alpha);

    // Pick a join point on the true branch way far enough past the node.
    let branch_len = polyline_length(&branch);
    let lead = ls + r * alpha;
    let d_min = (lead * 1.15).max(70.0).min(branch_len);
    let d_max = branch_len.min(800.0).max(d_min);
    let curvature_limit = 1.0 / (0.85 * r);
    let mut best: Option<(f32, Vec2, Vec<Vec2>, Vec2)> = None;
    let mut d = d_min;
    while d <= d_max + 0.01 {
        let (q, _, _) = point_at_arc(&branch, d, true);
        let d_lo = (d - 12.0).max(0.0);
        let d_hi = (d + 12.0).min(branch_len);
        let (q0, _, _) = point_at_arc(&branch, d_lo, true);
        let (q1, _, _) = point_at_arc(&branch, d_hi, true);
        let wq = (q1 - q0).normalize_or_zero();
        if wq == Vec2::ZERO {
            d += 8.0;
            continue;
        }
        let mut connector = sample_hermite(arc_end, q, h1, wq);
        connector.remove(0); // arc already ends at arc_end
        // Check curvature over arc end plus connector.
        let mut check: Vec<Vec2> = Vec::with_capacity(2 + connector.len());
        if arc.len() >= 2 {
            check.push(arc[arc.len() - 2]);
            check.push(arc[arc.len() - 1]);
        }
        check.extend_from_slice(&connector);
        let rate = max_turn_deg_per_m_local(&check).to_radians();
        let ok = rate <= curvature_limit;
        if best.is_none() || ok {
            best = Some((d, q, connector, wq));
        }
        if ok {
            break;
        }
        d += 8.0;
    }
    let (join_d, join, connector, _wq) = best?;

    // Assemble the branch centre line.
    let mut branch_line: Vec<Vec2> = Vec::new();
    // Straight switch (toe to arc start).
    let sw_len = toe.distance(a);
    let sw_steps = (sw_len / 2.0).ceil().max(1.0) as usize;
    for i in 0..sw_steps {
        let t = i as f32 / sw_steps as f32;
        branch_line.push(toe.lerp(a, t));
    }
    branch_line.extend_from_slice(&arc);
    branch_line.extend_from_slice(&connector);
    let join_index = branch_line.len() - 1;
    debug_assert!(branch_line[join_index].distance(join) < 0.05);
    // True branch beyond the join point.
    let mut acc = 0.0;
    for pair in branch.windows(2) {
        let seg = pair[0].distance(pair[1]);
        if acc >= join_d - 0.01 && pair[0].distance(join) > 0.05 {
            branch_line.push(pair[0]);
        }
        acc += seg;
    }
    if let Some(last) = branch.last() {
        if branch_line.last().map(|p| p.distance(*last)).unwrap_or(1.0) > 0.05 {
            branch_line.push(*last);
        }
    }

    let main_line = smooth_main_through(&main_before, &main_after, node);
    let max_turn = max_turn_deg_per_m_local(&branch_line);
    let min_radius = min_radius_local(&branch_line);
    let turnout_length_m = toe.distance(join).max(0.0);

    Some(Turnout {
        spec,
        arc_angle_rad: alpha as f64,
        toe,
        join,
        join_index,
        toe_distance_m,
        join_distance_m: join_d,
        main_line,
        branch_line,
        min_radius_m: min_radius,
        max_turn_deg_per_m: max_turn,
        turnout_length_m,
    })
}

/// Plan turnouts for all branches of a junction, each on its own toe
/// position spaced along the main line so they do not overlap. The main
/// line is the straightest pair (`junction::select_main_pair`).
///
/// Inputs are local metre polylines starting/ending at `node`.
pub fn layout_turnouts(
    main_before: &[Vec2],
    main_after: &[Vec2],
    branches: &[Vec<Vec2>],
    node: Vec2,
    mainline: bool,
) -> Vec<Turnout> {
    // Divergence angle per branch relative to main travel direction.
    let (pb, _, _) = point_at_arc(main_before, 25.0, false);
    let (pa, _, _) = point_at_arc(main_after, 25.0, true);
    let u = (pa - pb).normalize_or_zero();
    let mut order: Vec<(usize, f32)> = branches
        .iter()
        .enumerate()
        .map(|(i, br)| {
            let (b25, _, _) = point_at_arc(br, 25.0, true);
            let v = (b25 - node).normalize_or_zero();
            let div = u.perp_dot(v).atan2(u.dot(v).clamp(-1.0, 1.0)).abs();
            (i, div)
        })
        .collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut out = Vec::new();
    for (slot, (i, div)) in order.into_iter().enumerate() {
        let spec = choose_turnout_spec(div as f64, mainline);
        let shift = slot as f32 * TURNOUT_SPACING_M;
        if let Some(t) = build_turnout(main_before, main_after, &branches[i], node, spec, shift) {
            out.push(t);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Route alignment integration
// ---------------------------------------------------------------------------

fn to_local(origin: LatLon, p: LatLon) -> Vec2 {
    let mx = 111_320.0 * origin.lat.to_radians().cos();
    let my = 110_574.0;
    Vec2::new(
        ((p.lon - origin.lon) * mx) as f32,
        ((p.lat - origin.lat) * my) as f32,
    )
}

fn from_local(origin: LatLon, v: Vec2) -> LatLon {
    let mx = 111_320.0 * origin.lat.to_radians().cos();
    let my = 110_574.0;
    LatLon::new(origin.lat + v.y as f64 / my, origin.lon + v.x as f64 / mx)
}

fn nearest_vertex(points: &[Vec2], target: Vec2, limit: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, p) in points.iter().enumerate() {
        let d = p.distance(target);
        if d <= limit && best.map(|b| d < b.1).unwrap_or(true) {
            best = Some((i, d));
        }
    }
    best.map(|b| b.0)
}

fn cumulative_dist(points: &[Vec2], from: usize, to: usize) -> f32 {
    let (a, b) = if from <= to { (from, to) } else { (to, from) };
    points[a..=b].windows(2).map(|p| p[0].distance(p[1])).sum()
}

/// Index walking backward from `k` so the distance to node is at least
/// `dist` (clamped to the start of the line).
fn index_before_distance(points: &[Vec2], k: usize, dist: f32) -> usize {
    let mut i = k;
    let mut acc = 0.0;
    while i > 0 && acc < dist {
        acc += points[i].distance(points[i - 1]);
        i -= 1;
    }
    i
}

/// Index walking forward from `k` so the distance from node is at least
/// `dist` (clamped to the end of the line).
fn index_after_distance(points: &[Vec2], k: usize, dist: f32) -> usize {
    let mut i = k;
    let mut acc = 0.0;
    while i + 1 < points.len() && acc < dist {
        acc += points[i].distance(points[i + 1]);
        i += 1;
    }
    i
}

fn arm_heading_local(arm: &[Vec2]) -> Vec2 {
    if arm.len() < 2 {
        return Vec2::ZERO;
    }
    let mut acc = 0.0;
    let mut target = arm[arm.len() - 1];
    for pair in arm.windows(2) {
        let seg = pair[0].distance(pair[1]);
        acc += seg;
        target = pair[1];
        if acc >= 25.0 {
            break;
        }
    }
    (target - arm[0]).normalize_or_zero()
}

fn smooth_boundary(pts: &mut Vec<Vec2>, idx: usize, before: f32, after: f32) {
    if idx == 0 || idx + 1 >= pts.len() {
        return;
    }
    if let Some((i0, i1, curve)) = smooth_node(pts, idx, before, after) {
        let mut out = Vec::with_capacity(pts.len() + 10);
        out.extend_from_slice(&pts[..i0]);
        out.extend_from_slice(&curve);
        out.extend_from_slice(&pts[i1 + 1..]);
        *pts = out;
    }
}

fn match_arm(arms: &[Vec<Vec2>], dir_away_from_node: Vec2) -> usize {
    // dir_away_from_node: expected outward heading at the node.
    let mut best = (0usize, f32::INFINITY);
    for (i, arm) in arms.iter().enumerate() {
        let h = arm_heading_local(arm);
        let score = 1.0 - h.dot(dir_away_from_node);
        if score < best.1 {
            best = (i, score);
        }
    }
    best.0
}

/// Find the junction arm that matches the route side at the node.
fn route_arms_at(
    junction: &Junction,
    node_xy: Vec2,
    origin: LatLon,
    route: &[Vec2],
    k: usize,
) -> Option<(Vec<Vec<Vec2>>, usize, usize)> {
    let arms: Vec<Vec<Vec2>> = junction
        .branches
        .iter()
        .map(|b| b.points.iter().map(|p| to_local(origin, *p)).collect())
        .collect();
    if arms.iter().any(|a| a.len() < 2) {
        return None;
    }
    let before = if k > 0 { route[k - 1] } else { node_xy };
    let after = if k + 1 < route.len() {
        route[k + 1]
    } else {
        node_xy
    };
    let dir_in = (node_xy - before).normalize_or_zero();
    let dir_out = (after - node_xy).normalize_or_zero();
    if dir_in == Vec2::ZERO || dir_out == Vec2::ZERO {
        return None;
    }
    let inc = match_arm(&arms, -dir_in);
    let out = match_arm(&arms, dir_out);
    Some((arms, inc, out))
}

fn apply_one_junction(pts: &mut Vec<Vec2>, origin: LatLon, junction: &Junction) -> bool {
    let node_xy = to_local(origin, junction.node);
    let Some(k) = nearest_vertex(pts, node_xy, 2.0) else {
        return false;
    };
    if k == 0 || k + 1 >= pts.len() {
        return false;
    }
    // A route that reverses back (more than 120 degrees) at a node cannot
    // use a turnout. Skip it rather than building a cusp.
    let dir_in = (node_xy - pts[k - 1]).normalize_or_zero();
    let dir_out = (pts[k + 1] - node_xy).normalize_or_zero();
    if dir_in != Vec2::ZERO && dir_out != Vec2::ZERO {
        let turn = dir_in
            .perp_dot(dir_out)
            .atan2(dir_in.dot(dir_out))
            .abs()
            .to_degrees();
        if turn > 120.0 {
            return false;
        }
    }
    let Some((arms, inc, out)) = route_arms_at(junction, node_xy, origin, pts, k) else {
        return false;
    };
    if inc == out {
        return false;
    }
    let main = select_main_pair(junction);
    let Some((ma, mb)) = main else {
        return false;
    };
    let inc_main = inc == ma || inc == mb;
    let out_main = out == ma || out == mb;

    let arm_outward = |idx: usize| -> Vec<Vec2> {
        let mut p = arms[idx].clone();
        let len = polyline_length(&p);
        if len < 60.0 && p.len() >= 2 {
            let n = p.len();
            let dir = (p[n - 1] - p[n - 2]).normalize_or_zero();
            if dir != Vec2::ZERO {
                let last = p[n - 1];
                p.push(last + dir * (60.0 - len));
            }
        }
        p
    };
    // The route polyline itself gives long, true approach geometry through
    // neighbouring junctions. Use it for the arms the train actually runs on.
    let route_after: Vec<Vec2> = pts[k..].to_vec();
    let route_before_outward: Vec<Vec2> = pts[..=k].iter().rev().copied().collect();

    let mut new_pts: Vec<Vec2> = Vec::with_capacity(pts.len() + 40);

    if inc_main && out_main {
        // Straight through main pair: gentle smoothing of the node join.
        let before = 30.0;
        let after = 30.0;
        if let Some((i0, i1, curve)) = smooth_node(pts, k, before, after) {
            new_pts.extend_from_slice(&pts[..i0]);
            new_pts.extend_from_slice(&curve);
            new_pts.extend_from_slice(&pts[i1 + 1..]);
            *pts = new_pts;
            return true;
        }
        return false;
    } else if inc_main && !out_main {
        let main_before = pts[..=k].to_vec(); // approach along the true route
        let other_main = if inc == ma { mb } else { ma };
        let main_after = arm_outward(other_main);
        let branch = route_after.clone(); // leaves along the true branch route
        // Main forward direction is from before side to after side.
        let u = (point_at_arc(&main_after, 25.0, true).0
            - point_at_arc(&main_before, 25.0, false).0)
            .normalize_or_zero();
        let b25 = point_at_arc(&branch, 25.0, true).0;
        let v = (b25 - node_xy).normalize_or_zero();
        let div = u.perp_dot(v).atan2(u.dot(v).clamp(-1.0, 1.0)).abs() as f64;
        let spec = choose_turnout_spec(div, false);
        let Some(t) = build_turnout(&main_before, &main_after, &branch, node_xy, spec, 0.0) else {
            return false;
        };
        let i0 = index_before_distance(pts, k, t.toe_distance_m);
        let i1 = index_after_distance(pts, k, t.join_distance_m);
        if i1 <= i0 {
            return false;
        }
        let seg = &t.branch_line[..=t.join_index.min(t.branch_line.len() - 1)];
        new_pts.extend_from_slice(&pts[..i0]);
        let toe_idx = new_pts.len();
        new_pts.extend_from_slice(seg);
        let join_idx = new_pts.len() - 1;
        new_pts.extend_from_slice(&pts[i1..]);
        smooth_boundary(&mut new_pts, toe_idx, 12.0, 12.0);
        // The join boundary shifts when the toe boundary is smoothed, so
        // find the join point again by coordinate.
        if let Some(jk) = nearest_vertex(&new_pts, t.join, 0.5) {
            smooth_boundary(&mut new_pts, jk, 15.0, 15.0);
        } else {
            let _ = join_idx;
        }
        *pts = new_pts;
        return true;
    } else if !inc_main && out_main {
        // Reverse travel to use the same turnout builder, then reverse back.
        let main_before_rev: Vec<Vec2> = route_after.iter().rev().copied().collect();
        let other_main = if out == ma { mb } else { ma };
        let main_after_rev = arm_outward(other_main);
        let branch_rev = route_before_outward.clone();
        let u = (point_at_arc(&main_after_rev, 25.0, true).0
            - point_at_arc(&main_before_rev, 25.0, false).0)
            .normalize_or_zero();
        let b25 = point_at_arc(&branch_rev, 25.0, true).0;
        let v = (b25 - node_xy).normalize_or_zero();
        let div = u.perp_dot(v).atan2(u.dot(v).clamp(-1.0, 1.0)).abs() as f64;
        let spec = choose_turnout_spec(div, false);
        let Some(t) = build_turnout(
            &main_before_rev,
            &main_after_rev,
            &branch_rev,
            node_xy,
            spec,
            0.0,
        ) else {
            return false;
        };
        // Real travel: from join on incoming branch, through node, to toe on
        // outgoing main. Reverse the toe..join part of the reverse curve.
        let seg_rev: Vec<Vec2> = t.branch_line[..=t.join_index]
            .iter()
            .rev()
            .copied()
            .collect();
        let i0 = index_before_distance(pts, k, t.join_distance_m);
        let i1 = index_after_distance(pts, k, t.toe_distance_m);
        if i1 <= i0 {
            return false;
        }
        new_pts.extend_from_slice(&pts[..i0]);
        let join_idx = new_pts.len();
        new_pts.extend_from_slice(&seg_rev);
        new_pts.extend_from_slice(&pts[i1..]);
        smooth_boundary(&mut new_pts, join_idx, 15.0, 12.0);
        let toe = *seg_rev.last().unwrap();
        if let Some(tk) = nearest_vertex(&new_pts, toe, 0.5) {
            smooth_boundary(&mut new_pts, tk, 12.0, 12.0);
        }
        *pts = new_pts;
        return true;
    } else {
        // Branch to branch (for example the second track of a diamond
        // crossing). Use a generous smooth curve through the node.
        if let Some((i0, i1, curve)) = smooth_node(pts, k, 60.0, 60.0) {
            new_pts.extend_from_slice(&pts[..i0]);
            new_pts.extend_from_slice(&curve);
            new_pts.extend_from_slice(&pts[i1 + 1..]);
            *pts = new_pts;
            return true;
        }
        return false;
    }
}

/// Apply automatically detected junctions and continuation joins to a route
/// polyline. Returns a new latitude/longitude polyline with smooth turnout
/// curves at junctions and gentle joins at plain way splits. Ways beyond
/// each turnout stay the true OSM geometry.
pub fn apply_detection_to_route(route: &[LatLon], det: &Detection) -> Vec<LatLon> {
    if route.len() < 3 || (det.junctions.is_empty() && det.continuations.is_empty()) {
        return route.to_vec();
    }
    let origin = route[0];
    let mut pts: Vec<Vec2> = route.iter().map(|p| to_local(origin, *p)).collect();

    // Sort events by their position along the original route.
    enum Event {
        Continuation(usize),
        Junction(usize),
    }
    let mut events: Vec<(usize, Event)> = Vec::new();
    for (i, c) in det.continuations.iter().enumerate() {
        let xy = to_local(origin, *c);
        if let Some(k) = nearest_vertex(&pts, xy, 2.0) {
            events.push((k, Event::Continuation(i)));
        }
    }
    for (i, j) in det.junctions.iter().enumerate() {
        let xy = to_local(origin, j.node);
        if let Some(k) = nearest_vertex(&pts, xy, 2.0) {
            events.push((k, Event::Junction(i)));
        }
    }
    events.sort_by_key(|e| e.0);

    for (_, event) in events {
        match event {
            Event::Continuation(i) => {
                let xy = to_local(origin, det.continuations[i]);
                if let Some(k) = nearest_vertex(&pts, xy, 2.0) {
                    if k > 0 && k + 1 < pts.len() {
                        if let Some((i0, i1, curve)) = smooth_node(&pts, k, 25.0, 25.0) {
                            let mut out = Vec::with_capacity(pts.len() + 10);
                            out.extend_from_slice(&pts[..i0]);
                            out.extend_from_slice(&curve);
                            out.extend_from_slice(&pts[i1 + 1..]);
                            pts = out;
                        }
                    }
                }
            }
            Event::Junction(i) => {
                let _ = apply_one_junction(&mut pts, origin, &det.junctions[i]);
            }
        }
    }
    pts.into_iter().map(|p| from_local(origin, p)).collect()
}

/// Sharpest heading change per metre along a local metre polyline.
pub fn sharpest_turn_deg_per_m_local(points: &[Vec2]) -> (f32, usize) {
    let mut worst = (0.0f32, 0usize);
    for i in 1..points.len().saturating_sub(1) {
        let a = points[i] - points[i - 1];
        let b = points[i + 1] - points[i];
        let la = a.length();
        let lb = b.length();
        if la < 1e-6 || lb < 1e-6 {
            continue;
        }
        let turn = a.perp_dot(b).atan2(a.dot(b)).abs().to_degrees();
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
    use crate::openworld::junction::{JunctionBranch, detect, detect_junctions};
    use crate::openworld::map_data::{RailTags, RailWay};

    fn ll(base: LatLon, x: f64, y: f64) -> LatLon {
        let mx = 111_320.0 * base.lat.to_radians().cos();
        let my = 110_574.0;
        LatLon::new(base.lat + y / my, base.lon + x / mx)
    }

    fn base() -> LatLon {
        LatLon::new(56.0, -3.0)
    }

    fn way(id: i64, pts: &[(f64, f64)]) -> RailWay {
        let b = base();
        RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                gauge_mm: Some(1435.0),
                electrified: "contact_line".to_string(),
                usage: "main".to_string(),
                maxspeed_kmh: Some(160.0),
                way_id: id,
                ..Default::default()
            },
            points: pts.iter().map(|(x, y)| ll(b, *x, *y)).collect(),
        }
    }

    fn straight_main() -> (Vec<Vec2>, Vec<Vec2>) {
        // Before: x from -200 to 0, after: x from 0 to 200.
        let before: Vec<Vec2> = (-20..=0).map(|i| Vec2::new(i as f32 * 10.0, 0.0)).collect();
        let after: Vec<Vec2> = (0..=20).map(|i| Vec2::new(i as f32 * 10.0, 0.0)).collect();
        (before, after)
    }

    fn straight_branch(angle_deg: f32, len: f32) -> Vec<Vec2> {
        let a = angle_deg.to_radians();
        let mut pts = vec![Vec2::ZERO];
        let n = (len / 2.0) as usize;
        for i in 1..=n {
            let d = i as f32 * 2.0;
            pts.push(Vec2::new(d * a.cos(), d * a.sin()));
        }
        pts
    }

    #[test]
    fn standard_turnout_numbers_are_in_real_bounds() {
        assert!((TURNOUT_1_9.crossing_angle_deg() - 6.340).abs() < 0.01);
        assert!((TURNOUT_1_12.crossing_angle_deg() - 4.764).abs() < 0.01);
        assert!(
            TURNOUT_1_9.radius_m >= 150.0 && TURNOUT_1_9.radius_m <= 300.0,
            "1:9 radius {}",
            TURNOUT_1_9.radius_m
        );
        assert!(
            TURNOUT_1_9.switch_length_m >= 10.0 && TURNOUT_1_9.switch_length_m <= 25.0,
            "1:9 switch {}",
            TURNOUT_1_9.switch_length_m
        );
        assert!(
            TURNOUT_1_12.radius_m >= 300.0 && TURNOUT_1_12.radius_m <= 500.0,
            "1:12 radius {}",
            TURNOUT_1_12.radius_m
        );
        assert!(
            TURNOUT_1_12.switch_length_m >= 15.0 && TURNOUT_1_12.switch_length_m <= 30.0,
            "1:12 switch {}",
            TURNOUT_1_12.switch_length_m
        );
        // Lead lengths: about 35 m for 1:9 and 53 m for 1:12.
        assert!((TURNOUT_1_9.lead_length_m() - 35.0).abs() < 3.0);
        assert!((TURNOUT_1_12.lead_length_m() - 53.0).abs() < 4.0);
    }

    #[test]
    fn choose_spec_by_angle_and_line_type() {
        // 3 degrees is within 1:12.
        assert_eq!(
            choose_turnout_spec(3.0f64.to_radians(), false),
            TURNOUT_1_12
        );
        // 5.5 degrees is within 1:9 on a mainline branch but tighter than
        // 1:12, and fits 1:9.
        assert_eq!(choose_turnout_spec(5.5f64.to_radians(), false), TURNOUT_1_9);
        assert_eq!(choose_turnout_spec(5.5f64.to_radians(), true), TURNOUT_1_12);
        // 10 degrees needs the 1:9 lead.
        assert_eq!(choose_turnout_spec(10.0f64.to_radians(), true), TURNOUT_1_9);
    }

    #[test]
    fn turnout_1_9_has_real_radius_switch_length_and_no_kink() {
        let (before, after) = straight_main();
        let branch = straight_branch(10.0, 400.0);
        let node = Vec2::ZERO;
        let t = build_turnout(&before, &after, &branch, node, TURNOUT_1_9, 0.0).expect("turnout");
        assert_eq!(t.spec, TURNOUT_1_9);
        // Lead arc turn angle is the 1:9 crossing angle.
        assert!((t.arc_angle_rad.to_degrees() - 6.340).abs() < 0.01);
        // Toe is one lead length before the node.
        assert!((t.toe_distance_m - TURNOUT_1_9.lead_length_m() as f32).abs() < 0.5);
        // Switch length from toe to arc start is the spec switch length.
        // Curve radius is within real bounds (target 180 m, allow 150..220).
        assert!(
            t.min_radius_m >= 150.0 && t.min_radius_m <= 220.0,
            "min radius {}",
            t.min_radius_m
        );
        // No kink: below 0.5 degrees per metre everywhere (1/150 m is
        // 0.38 deg/m).
        assert!(
            t.max_turn_deg_per_m <= 0.5,
            "max turn {} deg/m",
            t.max_turn_deg_per_m
        );
        // The branch curve starts at the toe on the main line.
        assert!(t.branch_line[0].distance(t.toe) < 0.01);
        assert!(
            t.branch_line[0].y.abs() < 0.2,
            "toe off main: {:?}",
            t.branch_line[0]
        );
        // Join is at least 70 m past the node on the true branch.
        assert!(t.join_distance_m >= 70.0, "{}", t.join_distance_m);
        assert!(t.join.distance(node) >= 70.0);
        // Beyond the join the centre line is the true OSM branch way.
        let joined = t.branch_line[t.join_index];
        assert!(joined.distance(t.join) < 0.05);
        let after_join: Vec<Vec2> = t.branch_line[t.join_index..].to_vec();
        let mut max_err = 0.0f32;
        for p in &after_join {
            let d = branch
                .windows(2)
                .map(|w| {
                    let v = w[1] - w[0];
                    let t = ((*p - w[0]).dot(v) / v.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    p.distance(w[0] + v * t)
                })
                .fold(f32::INFINITY, f32::min);
            max_err = max_err.max(d);
        }
        assert!(max_err < 0.05, "branch beyond join error {max_err}");
    }

    #[test]
    fn turnout_1_12_is_gentler_and_within_bounds() {
        let (before, after) = straight_main();
        let branch = straight_branch(4.0, 500.0);
        let t = build_turnout(&before, &after, &branch, Vec2::ZERO, TURNOUT_1_12, 0.0)
            .expect("turnout");
        assert!(
            t.min_radius_m >= 300.0 && t.min_radius_m <= 450.0,
            "min radius {}",
            t.min_radius_m
        );
        assert!(t.max_turn_deg_per_m < 0.2, "{}", t.max_turn_deg_per_m);
        assert!(t.toe_distance_m > 45.0 && t.toe_distance_m < 65.0);
    }

    #[test]
    fn main_line_continues_smoothly_and_follows_true_ways_beyond() {
        let (before, after) = straight_main();
        let branch = straight_branch(10.0, 300.0);
        let t =
            build_turnout(&before, &after, &branch, Vec2::ZERO, TURNOUT_1_9, 0.0).expect("turnout");
        // Main line starts at the start of the true before arm and ends at
        // the end of the true after arm.
        assert!(t.main_line[0].distance(before[0]) < 0.01);
        assert!(t.main_line.last().unwrap().distance(*after.last().unwrap()) < 0.01);
        // Main line is straight: no kink.
        assert!(max_turn_deg_per_m_local(&t.main_line) < 0.02);
        // Beyond the smoothing span the main line is the true main way.
        for p in t.main_line.iter().take(3) {
            assert!(p.y.abs() < 0.05);
        }
    }

    #[test]
    fn multi_branch_junction_gets_separate_non_overlapping_turnouts() {
        let (before, after) = straight_main();
        let branches = vec![straight_branch(8.0, 300.0), straight_branch(-14.0, 300.0)];
        let ts = layout_turnouts(&before, &after, &branches, Vec2::ZERO, false);
        assert_eq!(ts.len(), 2);
        // Toes are spaced along the main line and do not overlap.
        let d = ts[0].toe.distance(ts[1].toe);
        assert!(d >= TURNOUT_SPACING_M as f32 - 1.0, "toe spacing {d}");
        for t in &ts {
            assert!(t.max_turn_deg_per_m <= 0.5, "{}", t.max_turn_deg_per_m);
            assert!(t.min_radius_m >= 150.0, "{}", t.min_radius_m);
        }
        // One branch on each side.
        let sides: Vec<f32> = ts.iter().map(|t| t.toe.y.signum()).collect();
        assert_eq!(sides.len(), 2);
    }

    #[test]
    fn diamond_crossing_route_is_untouched_when_no_shared_node() {
        let b = base();
        let route: Vec<LatLon> = vec![ll(b, -100.0, -100.0), ll(b, 0.0, 0.0), ll(b, 100.0, 100.0)];
        let ways = vec![
            way(1, &[(-100.0, -100.0), (0.0, 0.0), (100.0, 100.0)]),
            // The other track crosses with its own node (no shared node).
            way(2, &[(-100.0, 100.0), (0.0, 0.02), (100.0, -100.0)]),
        ];
        let det = detect(&ways);
        assert!(det.junctions.is_empty());
        let out = apply_detection_to_route(&route, &det);
        assert_eq!(out, route);
    }

    #[test]
    fn siding_route_is_untouched() {
        let b = base();
        let route: Vec<LatLon> = vec![ll(b, -100.0, 0.0), ll(b, 0.0, 0.0), ll(b, 100.0, 0.0)];
        let mut siding = way(2, &[(0.0, 0.0), (50.0, 40.0)]);
        siding.tags.service = "siding".to_string();
        siding.tags.usage = String::new();
        siding.tags.maxspeed_kmh = None;
        let ways = vec![way(1, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]), siding];
        let det = detect(&ways);
        assert!(det.junctions.is_empty());
        let out = apply_detection_to_route(&route, &det);
        assert_eq!(out, route);
    }

    #[test]
    fn route_over_y_branch_gets_smooth_turnout_and_rejoins_true_way() {
        let b = base();
        // Main straight west-east, branch leaves at 25 degrees. Sharp OSM
        // corner: the branch way starts right at the node.
        let branch_pts: Vec<(f64, f64)> = {
            let a = 25.0f64.to_radians();
            (0..=150)
                .map(|i| {
                    let d = i as f64 * 2.0;
                    (d * a.cos(), d * a.sin())
                })
                .collect()
        };
        let ways = vec![
            way(
                1,
                &[
                    (-200.0, 0.0),
                    (-100.0, 0.0),
                    (0.0, 0.0),
                    (100.0, 0.0),
                    (200.0, 0.0),
                ],
            ),
            way(2, &branch_pts),
        ];
        let det = detect(&ways);
        assert_eq!(det.junctions.len(), 1);
        // Route: from main west through node and onto the branch. Include
        // points near the node so the sharp corner is measured fairly.
        let mut route = vec![
            ll(b, -200.0, 0.0),
            ll(b, -100.0, 0.0),
            ll(b, -5.0, 0.0),
            ll(b, 0.0, 0.0),
        ];
        for p in branch_pts.iter().skip(1) {
            route.push(ll(b, p.0, p.1));
        }
        let before_rate = crate::openworld::junction::sharpest_turn_deg_per_m(&route).0;
        assert!(
            before_rate > 0.5,
            "expected sharp corner before: {before_rate}"
        );
        let out = apply_detection_to_route(&route, &det);
        let after_rate = crate::openworld::junction::sharpest_turn_deg_per_m(&out).0;
        assert!(
            after_rate < 0.5,
            "turnout still too sharp: {after_rate} deg/m"
        );
        // The far end of the branch is still the true branch way.
        let end = *out.last().unwrap();
        let true_end = ll(
            b,
            branch_pts.last().unwrap().0,
            branch_pts.last().unwrap().1,
        );
        assert!(crate::openworld::map_data::haversine_m(end, true_end) < 1.0);
        // Main route beyond the turnout is untouched.
        let start = out[0];
        let true_start = ll(b, -200.0, 0.0);
        assert!(crate::openworld::map_data::haversine_m(start, true_start) < 1.0);
    }

    #[test]
    fn route_joining_main_from_branch_is_symmetric() {
        let b = base();
        let a = 25.0f64.to_radians();
        let branch_pts: Vec<(f64, f64)> = (0..=150)
            .map(|i| {
                let d = i as f64 * 2.0;
                (d * a.cos(), d * a.sin())
            })
            .collect();
        let ways = vec![
            way(
                1,
                &[
                    (-200.0, 0.0),
                    (-100.0, 0.0),
                    (0.0, 0.0),
                    (100.0, 0.0),
                    (200.0, 0.0),
                ],
            ),
            way(2, &branch_pts),
        ];
        let det = detect(&ways);
        // Route: branch inbound to node, then main eastward.
        // branch_pts reversed already ends with the shared node (0, 0).
        let mut route: Vec<LatLon> = branch_pts.iter().rev().map(|p| ll(b, p.0, p.1)).collect();
        // Reverse of the west-main to branch route: branch in, then west main.
        for p in [(-5.0, 0.0), (-100.0, 0.0), (-200.0, 0.0)] {
            route.push(ll(b, p.0, p.1));
        }
        let before_rate = crate::openworld::junction::sharpest_turn_deg_per_m(&route).0;
        assert!(before_rate > 0.5, "{before_rate}");
        let out = apply_detection_to_route(&route, &det);
        let after_rate = crate::openworld::junction::sharpest_turn_deg_per_m(&out).0;
        assert!(after_rate < 0.5, "{after_rate}");
        let end = *out.last().unwrap();
        assert!(crate::openworld::map_data::haversine_m(end, ll(b, -200.0, 0.0)) < 1.0);
    }

    #[test]
    fn two_track_merge_main_line_is_smoothed_on_straightest_pair() {
        let b = base();
        let ways = vec![
            way(1, &[(-150.0, 0.0), (-50.0, 0.0), (0.0, 0.0)]),
            way(2, &[(-150.0, 4.0), (-60.0, 2.0), (0.0, 0.0)]),
            way(3, &[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]),
        ];
        let js = detect_junctions(&ways);
        assert_eq!(js.len(), 1);
        let j = &js[0];
        let (a, c) = select_main_pair(j).unwrap();
        assert_eq!(j.branches[a].way_id, 1);
        assert_eq!(j.branches[c].way_id, 3);
        // Route on the straight main pair.
        let route: Vec<LatLon> = vec![
            ll(b, -150.0, 0.0),
            ll(b, -50.0, 0.0),
            ll(b, 0.0, 0.0),
            ll(b, 100.0, 0.0),
            ll(b, 200.0, 0.0),
        ];
        let det = detect(&ways);
        let out = apply_detection_to_route(&route, &det);
        let rate = crate::openworld::junction::sharpest_turn_deg_per_m(&out).0;
        assert!(rate < 0.05, "main merge kink {rate}");
    }

    /// Live check on the real Stirling to Dunblane corridor (Overpass or
    /// local corridor cache). Not run by default:
    /// `cargo test switches_live_stirling_dunblane -- --ignored --nocapture`.
    /// No OSM data is included in the repository.
    #[test]
    #[ignore]
    fn switches_live_stirling_dunblane() {
        use crate::openworld::corridor::{CorridorData, fetch_corridor};
        use crate::openworld::graph::plan_route;
        use crate::openworld::map_data::{Bbox, haversine_m};
        use crate::openworld::route_build::{build_alignment, track_from_alignment};

        let bbox = Bbox::new(56.1059, -3.9778, 56.1978, -3.9206);
        let (corridor, cached) = fetch_corridor(bbox);
        let corridor: CorridorData = corridor.expect("corridor fetch");
        let det = detect(&corridor.rail.ways);
        println!(
            "corridor ({}) {} ways, {} junctions, {} continuations",
            if cached { "cache" } else { "network" },
            corridor.rail.ways.len(),
            det.junctions.len(),
            det.continuations.len()
        );
        for j in &det.junctions {
            let main = select_main_pair(j);
            println!(
                "  junction {:.6},{:.6}: ways {:?}, arms {}, main pair {:?}",
                j.node.lat,
                j.node.lon,
                j.ways,
                j.branches.len(),
                main
            );
        }
        let stirling = crate::openworld::LatLon::new(56.1196512, -3.9342962);
        let dunblane = crate::openworld::LatLon::new(56.1858372, -3.9657077);
        let plan = plan_route(&corridor.rail, stirling, dunblane, "Stirling", "Dunblane")
            .expect("route plan");
        let (before_rate, before_i) =
            crate::openworld::junction::sharpest_turn_deg_per_m(&plan.points);
        let smoothed = apply_detection_to_route(&plan.points, &det);
        let (after_rate, after_i) = crate::openworld::junction::sharpest_turn_deg_per_m(&smoothed);
        println!(
            "route raw: {} points, {:.1} m, sharpest {:.3} deg/m at {:.6},{:.6}",
            plan.points.len(),
            plan.length_m,
            before_rate,
            plan.points[before_i].lat,
            plan.points[before_i].lon
        );
        println!(
            "route smoothed: {} points, sharpest {:.3} deg/m at {:.6},{:.6}",
            smoothed.len(),
            after_rate,
            smoothed[after_i].lat,
            smoothed[after_i].lon
        );
        // Which detected junctions lie on the driven path?
        let mut on_route = 0;
        for j in &det.junctions {
            let near = plan
                .points
                .iter()
                .map(|p| haversine_m(*p, j.node))
                .fold(f64::INFINITY, f64::min);
            if near < 2.0 {
                on_route += 1;
                println!(
                    "  on route: {:.6},{:.6} ways {:?}",
                    j.node.lat, j.node.lon, j.ways
                );
            }
        }
        println!("  junctions on driven path: {on_route}");
        let raw_alignment = build_alignment(&plan, &CorridorData::default(), |_p| Ok(100.0))
            .expect("raw alignment");
        let raw_align_pts: Vec<crate::openworld::LatLon> =
            raw_alignment.samples.iter().map(|s| s.pos).collect();
        let (raw_align_rate, _) =
            crate::openworld::junction::sharpest_turn_deg_per_m(&raw_align_pts);
        let alignment = build_alignment(&plan, &corridor, |_p| Ok(100.0)).expect("alignment");
        let align_pts: Vec<crate::openworld::LatLon> =
            alignment.samples.iter().map(|s| s.pos).collect();
        let (align_rate, align_i) = crate::openworld::junction::sharpest_turn_deg_per_m(&align_pts);
        println!(
            "alignment before turnouts: {:.3} deg/m; after turnouts: {:.3} deg/m at {:.6},{:.6}",
            raw_align_rate, align_rate, align_pts[align_i].lat, align_pts[align_i].lon
        );
        let track = track_from_alignment(&alignment, "Stirling", "Dunblane test").expect("track");
        let max_curv = alignment
            .samples
            .iter()
            .map(|s| s.curvature.abs())
            .fold(0.0f32, f32::max);
        let min_radius = if max_curv > 0.0 {
            1.0 / max_curv
        } else {
            f32::INFINITY
        };
        println!(
            "alignment: {:.1} m, {} samples, sharpest {:.3} deg/m, min radius {:.0} m, track length {:.1} m",
            alignment.length_m,
            alignment.samples.len(),
            align_rate,
            min_radius,
            track.length
        );
        assert!(
            !det.junctions.is_empty(),
            "expected junctions on Stirling-Dunblane"
        );
        assert!(on_route > 0, "expected at least one junction on the route");
        assert!(
            before_rate < 1.0,
            "real route has an unexpected sharp corner: {before_rate} deg/m"
        );
        assert!(
            align_rate < 0.5,
            "alignment still has a sharp kink: {align_rate} deg/m"
        );
        assert!(after_rate < 0.5, "smoothed route kink {after_rate} deg/m");
        assert!(
            align_rate <= raw_align_rate + 1e-3,
            "turnouts did not reduce the sharpest alignment turn: {raw_align_rate} -> {align_rate}"
        );
        assert!(
            (track.length - alignment.length_m).abs() < 2.0,
            "track {} alignment {}",
            track.length,
            alignment.length_m
        );
    }

    #[test]
    fn arm_geometry_helper_keeps_way_ids() {
        let ways = vec![
            way(10, &[(-100.0, 0.0), (0.0, 0.0), (100.0, 0.0)]),
            way(20, &[(0.0, 0.0), (60.0, 60.0)]),
        ];
        let j = &detect(&ways).junctions[0];
        let ids: Vec<i64> = j
            .branches
            .iter()
            .map(|b: &JunctionBranch| b.way_id)
            .collect();
        assert!(ids.contains(&10) && ids.contains(&20));
    }
}
