//! Track clearance zone and road crossing constants.
//!
//! One clearance zone is defined around every track centreline: the ballast
//! shoulder width plus a small margin, from the bottom of the track bed up to
//! just over the contact wire. Ground-level objects (trees, bushes, rocks,
//! poles, signs, fences, buildings, roads, water) must stay out of it.
//! Bridges and road underpasses that cross the track are allowed: their decks
//! sit above the clearance and their supports stand outside it.

use bevy::math::Vec2;

use super::route_build::{Alignment, RoadCrossingKind};
use super::world::{BALLAST_DEPTH_M, BALLAST_HALF_W, CONTACT_WIRE_HEIGHT_M, OwRail};

/// Extra half width beyond the ballast shoulder, metres.
pub const CLEARANCE_MARGIN_M: f32 = 0.8;
/// Depth of the track bed below the rail top: ballast depth plus the soil
/// bed under the ballast, metres.
pub const TRACK_BED_DEPTH_M: f32 = BALLAST_DEPTH_M + super::track_look::BALLAST_SHOULDER_DROP_M;
/// Top of the clearance zone above the rail top: over the contact wire,
/// metres (about 5.5 m).
pub const CLEARANCE_TOP_M: f32 = CONTACT_WIRE_HEIGHT_M + 0.2;

/// Height of the tallest train above the rail top, metres. The roof of a
/// Mark 3 coach is about 3.5 m.
pub const TRAIN_HEIGHT_M: f32 = 3.6;
/// Extra gap above the train and the overhead wire under a road bridge, metres.
pub const ROAD_BRIDGE_MARGIN_M: f32 = 1.0;
/// Road bridge deck underside above the rail top, metres: rail top plus the
/// contact wire height plus the train height plus a margin. A tagged road
/// height may raise it, never lower it.
pub const ROAD_BRIDGE_MIN_CLEARANCE_M: f32 =
    CONTACT_WIRE_HEIGHT_M + TRAIN_HEIGHT_M + ROAD_BRIDGE_MARGIN_M;
/// Road bridge deck slab thickness, metres.
pub const ROAD_DECK_SLAB_M: f32 = 0.65;
/// Road bridge parapet height above the deck and thickness, metres.
pub const ROAD_PARAPET_HEIGHT_M: f32 = 1.05;
pub const ROAD_PARAPET_THICK_M: f32 = 0.25;
/// Natural road ramp grade on the approaches to a bridge or underpass.
pub const ROAD_RAMP_GRADE: f32 = 0.06;
/// Road underpass headroom from the road surface to the underside of the
/// railway slab, metres.
pub const UNDERPASS_HEADROOM_M: f32 = 4.3;
/// Thickness of the slab that carries the track over a road underpass.
pub const UNDERPASS_SLAB_M: f32 = 0.7;
/// Wall thickness of a road underpass, metres.
pub const UNDERPASS_WALL_M: f32 = 0.35;

/// Half width of the track clearance zone, metres: ballast half width plus
/// a margin.
pub fn clearance_half_width() -> f32 {
    BALLAST_HALF_W + CLEARANCE_MARGIN_M
}

/// Small extra gap so a curved platform edge does not touch the rail on a
/// chord between two platform rings, metres.
pub const PLATFORM_CURVE_MARGIN_M: f32 = 0.05;

/// Minimum lateral distance from the track centre line to a platform edge:
/// the loading gauge half width plus the full rail head width, metres.
pub fn platform_edge_clearance() -> f32 {
    clearance_half_width() + 2.0 * super::track_look::RAIL_HALF_W_M
}

/// Platform edge geometry offset: the required clearance plus a small curve
/// margin, metres.
pub fn platform_edge_min_lateral() -> f32 {
    platform_edge_clearance() + PLATFORM_CURVE_MARGIN_M
}

/// Distance along the route, signed lateral distance (positive to the right
/// of travel) and rail top height relative to the route base of the closest
/// point on the track to `p` (alignment local frame).
pub fn nearest_lateral(alignment: &Alignment, p: Vec2) -> (f32, f32, f32) {
    let n = alignment.samples.len();
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }
    if n == 1 {
        let sm = &alignment.samples[0];
        let t = Vec2::new(sm.heading.sin(), sm.heading.cos());
        let r = Vec2::new(t.y, -t.x);
        return (
            sm.s_m,
            (p - sm.local).dot(r),
            sm.elev_m - alignment.base_elev_m,
        );
    }
    // Coarse scan over samples, then project on the nearby segments only.
    // Feature and ground ribbon builders call this hundreds of thousands of
    // times; a full walk of every sample each time is quadratic.
    let step = (n / 64).max(1);
    let mut near_i = 0usize;
    let mut near_d2 = f32::INFINITY;
    let mut i = 0usize;
    while i < n {
        let d = alignment.samples[i].local.distance_squared(p);
        if d < near_d2 {
            near_d2 = d;
            near_i = i;
        }
        i += step;
    }
    let lo = near_i.saturating_sub(step + 1);
    let hi = (near_i + step).min(n.saturating_sub(2));
    let mut best = (f32::INFINITY, 0.0f32, 0.0f32, 0.0f32);
    for w in alignment.samples[lo..=hi].windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let ab = b.local - a.local;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-9 {
            ((p - a.local).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = a.local + ab * t;
        let d = p.distance(q);
        if d < best.0 {
            let heading = a.heading + (b.heading - a.heading) * t;
            let dir = Vec2::new(heading.sin(), heading.cos());
            let right = Vec2::new(dir.y, -dir.x);
            let rail_y = (a.elev_m + (b.elev_m - a.elev_m) * t) - alignment.base_elev_m;
            best = (d, ((p - q).dot(right)), rail_y, a.s_m + (b.s_m - a.s_m) * t);
        }
    }
    (best.3, best.1, best.2)
}

/// Absolute lateral distance from the track centreline, metres.
pub fn lateral_distance(alignment: &Alignment, p: Vec2) -> f32 {
    nearest_lateral(alignment, p).1.abs()
}

/// Distance from `p` to a polyline, metres.
fn polyline_distance(p: Vec2, pts: &[Vec2]) -> f32 {
    let mut best = f32::INFINITY;
    if pts.len() == 1 {
        return p.distance(pts[0]);
    }
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = b - a;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-9 {
            ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(p.distance(a + ab * t));
    }
    best
}

/// Horizontal distance from `p` to the nearest other live track centre line
/// beside the driven line (parallel tracks, loops, sidings).
pub fn other_track_distance(rails: &[OwRail], p: Vec2) -> f32 {
    let mut best = f32::INFINITY;
    for r in rails {
        if r.points.len() < 2 {
            continue;
        }
        best = best.min(polyline_distance(p, &r.points));
    }
    best
}

/// Horizontal distance from `p` to the nearest track centre line: the driven
/// line or any other live line beside it. This is the distance that decides
/// whether ground-level scenery enters the track clearance zone.
/// `align_dist` is the already computed distance to the driven line.
pub fn track_lateral_distance(alignment: &Alignment, rails: &[OwRail], p: Vec2) -> f32 {
    lateral_distance(alignment, p).min(other_track_distance(rails, p))
}

/// True when a horizontal point with `radius` stays outside the track
/// clearance zone along the ground.
pub fn point_clears_track(alignment: &Alignment, p: Vec2, radius: f32) -> bool {
    lateral_distance(alignment, p) - radius >= clearance_half_width()
}

/// True when an object stays clear of the track clearance zone.
/// `radius` is the horizontal reach of the object from `p`. `y_bottom` and
/// `y_top` are its vertical extent in the route height frame (rail top at 0
/// at the route start). A bridge deck above the zone or a road below it is
/// allowed.
pub fn object_clears_track(
    alignment: &Alignment,
    p: Vec2,
    radius: f32,
    y_bottom: f32,
    y_top: f32,
) -> bool {
    let (_, lat, rail_y) = nearest_lateral(alignment, p);
    if lat.abs() - radius >= clearance_half_width() {
        return true;
    }
    if y_bottom >= rail_y + CLEARANCE_TOP_M - 1e-3 {
        return true;
    }
    if y_top <= rail_y - TRACK_BED_DEPTH_M - 1e-3 {
        return true;
    }
    // Inside the horizontal zone and overlapping the vertical band.
    false
}

/// True when an object stays clear of the clearance zone of every live track
/// centre line: the driven line and any other line beside it. A bridge deck
/// above the zone or a road below it is allowed.
pub fn object_clears_all_tracks(
    alignment: &Alignment,
    rails: &[OwRail],
    p: Vec2,
    radius: f32,
    y_bottom: f32,
    y_top: f32,
) -> bool {
    let (_, lat, rail_y) = nearest_lateral(alignment, p);
    let d = lat.abs().min(other_track_distance(rails, p));
    if d - radius >= clearance_half_width() {
        return true;
    }
    if y_bottom >= rail_y + CLEARANCE_TOP_M - 1e-3 {
        return true;
    }
    if y_top <= rail_y - TRACK_BED_DEPTH_M - 1e-3 {
        return true;
    }
    false
}

/// True when an object at the rail's own level crosses under the track as a
/// road underpass (used to allow the lower road surface and tunnel floor).
pub fn below_track_clearance(alignment: &Alignment, p: Vec2, y: f32) -> bool {
    let (_, _, rail_y) = nearest_lateral(alignment, p);
    y <= rail_y - TRACK_BED_DEPTH_M - 1e-3
}

/// Clip a polyline to the part outside the track clearance zone. Returns the
/// pieces that stay clear; a fence, hedge or road that crosses the zone is
/// split at the zone edge. `margin` widens the zone by the object's own half
/// width.
pub fn clip_polyline_outside_clearance(
    alignment: &Alignment,
    pts: &[Vec2],
    margin: f32,
) -> Vec<Vec<Vec2>> {
    let limit = clearance_half_width() + margin.max(0.0);
    if pts.len() < 2 || alignment.samples.is_empty() {
        return Vec::new();
    }
    clip_polyline_where(pts, |p| lateral_distance(alignment, p) > limit)
}

/// Clip a polyline to the part outside the clearance zone of every live track
/// centre line: the driven line and any other line beside it. `margin` widens
/// the zone by the object's own half width.
pub fn clip_polyline_outside_tracks(
    alignment: &Alignment,
    rails: &[OwRail],
    pts: &[Vec2],
    margin: f32,
) -> Vec<Vec<Vec2>> {
    let limit = clearance_half_width() + margin.max(0.0);
    if pts.len() < 2 || alignment.samples.is_empty() {
        return Vec::new();
    }
    let inside_any = |p: Vec2| -> bool {
        lateral_distance(alignment, p) <= limit || other_track_distance(rails, p) <= limit
    };
    clip_polyline_where(pts, |p| !inside_any(p))
}

/// Clip a polyline to the pieces where `outside` is true.
fn clip_polyline_where(pts: &[Vec2], outside: impl Fn(Vec2) -> bool) -> Vec<Vec<Vec2>> {
    let mut pieces: Vec<Vec<Vec2>> = Vec::new();
    let mut cur: Vec<Vec2> = Vec::new();
    let mut push = |cur: &mut Vec<Vec2>, p: Vec2| {
        if cur.last().map(|q| q.distance(p) > 1e-3).unwrap_or(true) {
            cur.push(p);
        }
    };
    for seg in pts.windows(2) {
        let (a, b) = (seg[0], seg[1]);
        let len = a.distance(b);
        if len < 1e-4 {
            continue;
        }
        let n = ((len / 0.5).ceil() as usize).max(1);
        let mut prev_t = 0.0f32;
        let mut prev_out = outside(a);
        if prev_out {
            push(&mut cur, a);
        } else if !cur.is_empty() {
            if cur.len() >= 2 {
                pieces.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let p = a.lerp(b, t);
            let out = outside(p);
            if out != prev_out {
                // Find the boundary between prev_t and t by bisection.
                let mut lo = prev_t;
                let mut hi = t;
                for _ in 0..24 {
                    let mid = (lo + hi) * 0.5;
                    if outside(a.lerp(b, mid)) == prev_out {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let bp = a.lerp(b, (lo + hi) * 0.5);
                if prev_out {
                    // Leave the clear part: close the current piece.
                    push(&mut cur, bp);
                    if cur.len() >= 2 {
                        pieces.push(std::mem::take(&mut cur));
                    } else {
                        cur.clear();
                    }
                } else {
                    // Enter the clear part: start a new piece at the boundary.
                    cur.clear();
                    push(&mut cur, bp);
                }
            }
            if out {
                push(&mut cur, p);
            }
            prev_t = t;
            prev_out = out;
        }
    }
    if cur.len() >= 2 {
        pieces.push(cur);
    }
    pieces
}

/// True when the road crossing at `p` is under the track and the point is
/// inside the lower-level road tunnel (not a ground-level object).
pub fn is_road_tunnel_surface(alignment: &Alignment, p: Vec2, y: f32) -> bool {
    for cr in &alignment.road_crossings {
        if cr.kind != RoadCrossingKind::Under {
            continue;
        }
        if cr.road_half_width <= 0.0 {
            continue;
        }
        let rel = p - cr.pos;
        let along = rel.dot(cr.dir);
        if along.abs() <= cr.half_span_m && below_track_clearance(alignment, p, y) {
            return true;
        }
    }
    false
}
