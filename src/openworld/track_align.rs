//! Fit track centrelines as real alignments: straights, circular arcs and
//! transition curves with continuous curvature.
//!
//! Source points are fitted with a curvature profile along the line. Straight
//! runs have zero curvature, a circular arc has a constant curvature, and a
//! change of curvature is spread over a ramp so the curvature is continuous
//! with no step. The fitted line stays within `TRACK_FIT_TOLERANCE_M` of the
//! source points. Bad data (a point off the fit, or a curvature step above
//! the limit) is reported with its position instead of being hidden.

use super::LatLon;
use super::corridor::CorridorData;
use super::junction::node_key;
use super::route_build::metres_per_deg;
use std::collections::{HashMap, HashSet};

/// The fitted line must stay within this distance of every source point, m.
pub const TRACK_FIT_TOLERANCE_M: f32 = 0.25;
/// Sample spacing of a fitted line, m.
pub const TRACK_FIT_STEP_M: f32 = 2.0;
/// Tightest fitted radius of a normal running line, m.
pub const TRACK_MIN_RADIUS_M: f32 = 80.0;
/// Largest fitted curvature, 1/m.
pub const TRACK_MAX_CURVATURE: f32 = 1.0 / TRACK_MIN_RADIUS_M;
/// Largest allowed change of curvature along the line, 1/m per metre.
/// At 2 m samples this is a curvature tolerance of 0.002 1/m per sample.
pub const TRACK_MAX_CURVATURE_RATE: f32 = 0.001;
/// Largest tangent jump allowed at a link join, degrees.
pub const TRACK_JOIN_TANGENT_LIMIT_DEG: f32 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitIssueKind {
    /// A source point is further than the fit tolerance from the fitted line.
    OffTolerance,
    /// Source curvature changes faster than the allowed rate.
    CurvatureRate,
    /// The source angle is too sharp to fit within the curvature limits.
    TooSharp,
}

impl FitIssueKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::OffTolerance => "source point off fit tolerance",
            Self::CurvatureRate => "curvature jump above rate limit",
            Self::TooSharp => "angle too sharp for curvature limits",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FitIssue {
    pub kind: FitIssueKind,
    pub point_index: Option<usize>,
    pub position: LatLon,
    pub value: f32,
    pub limit: f32,
}

/// A fitted track alignment sampled at `TRACK_FIT_STEP_M`.
#[derive(Debug, Clone)]
pub struct FittedTrack {
    pub points: Vec<LatLon>,
    /// Curvature at each fitted sample, 1/m. Positive is a right-hand turn.
    pub curvature: Vec<f32>,
    pub max_error_m: f32,
    pub max_curvature_step: f32,
    pub issues: Vec<FitIssue>,
    /// Wild source points rejected before the fit, and the worst distance (m)
    /// of a rejected point from the fit line.
    pub dropped_points: usize,
    pub worst_dropped_m: f32,
    /// Source curvature spikes smoothed by the tangent window.
    pub smoothed_kinks: usize,
    /// Length of the fitted line along the kept source points, m.
    pub source_length_m: f32,
    /// True when the first/last source points survived outlier rejection.
    pub source_start_kept: bool,
    pub source_end_kept: bool,
}

/// Source points further than this from the current fit are rejected as bad
/// data. This is far beyond the fit tolerance: small survey jitter is kept and
/// smoothed, while a 60 m outlier is dropped and counted.
pub const TRACK_REJECT_DISTANCE_M: f32 = TRACK_FIT_TOLERANCE_M * 8.0;
/// Arc-length window for the local tangent estimate, m. Averaging headings
/// over a short window removes point-to-point jitter before curvature is
/// integrated, so a curvature spike is smoothed instead of copied into rails.
const TRACK_TANGENT_WINDOW_M: f32 = 8.0;
const TRACK_MAX_REJECTIONS: usize = 64;

fn wrap_angle(a: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    (a + std::f32::consts::PI).rem_euclid(two_pi) - std::f32::consts::PI
}

fn dist_point_polyline(p: (f32, f32), pts: &[(f32, f32)]) -> f32 {
    let mut best = f32::INFINITY;
    for w in pts.windows(2) {
        let (ax, ay) = w[0];
        let (bx, by) = w[1];
        let dx = bx - ax;
        let dy = by - ay;
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-12 {
            (((p.0 - ax) * dx + (p.1 - ay) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let qx = ax + dx * t;
        let qy = ay + dy * t;
        best = best.min(((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt());
    }
    best
}

/// The local-only result of one curvature fit pass, before outlier rejection.
struct CoreFit {
    out: Vec<(f32, f32)>,
    kf: Vec<f32>,
    /// Cumulative source arc length of the points given to this pass.
    s: Vec<f32>,
    total: f32,
    too_sharp: Option<(usize, f32, f32)>,
    smoothed_kinks: usize,
}

fn source_arc(local: &[(f32, f32)]) -> (Vec<f32>, Vec<f32>, f32) {
    let ds: Vec<f32> = local
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .collect();
    let mut s = vec![0.0f32];
    for d in &ds {
        s.push(s.last().copied().unwrap_or(0.0) + *d);
    }
    let total = *s.last().unwrap_or(&0.0);
    (s, ds, total)
}

/// Distance from a source point to the fitted polyline. The source chain is
/// ordered, so look only near the sample expected from its arc length. This
/// keeps the rejection test linear on long NWR links with thousands of points.
fn dist_point_polyline_near(p: (f32, f32), pts: &[(f32, f32)], guess: usize, radius: usize) -> f32 {
    if pts.len() < 2 {
        return pts.first().map_or(f32::INFINITY, |q| {
            ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
        });
    }
    let lo = guess.saturating_sub(radius);
    let hi = (guess + radius + 1).min(pts.len());
    let slice = if hi - lo >= 2 { &pts[lo..hi] } else { pts };
    dist_point_polyline(p, slice)
}

fn solve3(
    mut a: [[f64; 3]; 3],
    mut bx: [f64; 3],
    mut by: [f64; 3],
) -> Option<([f64; 3], [f64; 3])> {
    for col in 0..3 {
        let mut piv = col;
        for r in col + 1..3 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        bx.swap(col, piv);
        by.swap(col, piv);
        for r in col + 1..3 {
            let f = a[r][col] / a[col][col];
            for c in col..3 {
                a[r][c] -= f * a[col][c];
            }
            bx[r] -= f * bx[col];
            by[r] -= f * by[col];
        }
    }
    let mut sx = [0.0f64; 3];
    let mut sy = [0.0f64; 3];
    for r in (0..3).rev() {
        let mut tx = bx[r];
        let mut ty = by[r];
        for c in r + 1..3 {
            tx -= a[r][c] * sx[c];
            ty -= a[r][c] * sy[c];
        }
        sx[r] = tx / a[r][r];
        sy[r] = ty / a[r][r];
    }
    Some((sx, sy))
}

/// Derivative at vertex `i` from a local quadratic least-squares fit over an
/// arc window. This smooths survey noise in the tangent without the bias a
/// plain chord has on a transition ramp.
fn local_tangent(local: &[(f32, f32)], s: &[f32], i: usize, w: f32) -> Option<(f32, f32)> {
    let n = local.len();
    if n < 3 || w <= 1e-4 {
        return None;
    }
    let mut lo = i;
    while lo > 0 && s[i] - s[lo] <= w {
        lo -= 1;
    }
    let mut hi = i;
    while hi + 1 < n && s[hi] - s[i] <= w {
        hi += 1;
    }
    if hi - lo + 1 < 3 {
        return None;
    }
    let mut a = [[0.0f64; 3]; 3];
    let mut bx = [0.0f64; 3];
    let mut by = [0.0f64; 3];
    for j in lo..=hi {
        let t = ((s[j] - s[i]) / w) as f64;
        let b = [1.0, t, t * t];
        for r in 0..3 {
            for c in 0..3 {
                a[r][c] += b[r] * b[c];
            }
            bx[r] += b[r] * local[j].0 as f64;
            by[r] += b[r] * local[j].1 as f64;
        }
    }
    let (sx, sy) = solve3(a, bx, by)?;
    Some(((sx[1] / w as f64) as f32, (sy[1] / w as f64) as f32))
}

/// Fit in the local frame with a tangent window and a curvature limit. The
/// source order is kept (arc length along the chain). Tangents are averaged
/// over a short arc window, so survey jitter and single curvature spikes are
/// smoothed before they reach the curvature profile.
fn fit_core(local: &[(f32, f32)], lock_tangents: bool) -> CoreFit {
    let n = local.len();
    let (s, _ds, total) = source_arc(local);
    let seg_h: Vec<f32> = local
        .windows(2)
        .map(|w| (w[1].1 - w[0].1).atan2(w[1].0 - w[0].0))
        .collect();
    let mut too_sharp: Option<(usize, f32, f32)> = None;
    let mut smoothed_kinks = 0usize;
    for i in 1..n - 1 {
        let di = wrap_angle(seg_h[i] - seg_h[i - 1]);
        let left = if i >= 2 {
            wrap_angle(seg_h[i - 1] - seg_h[i - 2])
        } else {
            0.0
        };
        let right = if i + 1 < seg_h.len() {
            wrap_angle(seg_h[i + 1] - seg_h[i])
        } else {
            0.0
        };
        let arc = 0.5 * ((s[i] - s[i - 1]) + (s[i + 1] - s[i])).max(1e-4);
        let max_supported_angle = TRACK_MAX_CURVATURE * arc * 1.1 + 0.02;
        let isolated =
            di.abs() > 0.5f32.to_radians() && di.abs() > 3.0 * (left.abs() + right.abs()) + 1e-4;
        // A turn between two short survey points can be steep in angle but
        // only a few centimetres off the smooth line. That is point jitter,
        // not a sharp bend: the per-point tolerance, not the angle alone,
        // decides whether the source is too sharp to fit.
        let half_offset = 0.5 * arc * (0.5 * di.abs().min(std::f32::consts::PI)).sin();
        let sharp = di.abs() > max_supported_angle && half_offset > TRACK_FIT_TOLERANCE_M;
        if isolated || di.abs() > max_supported_angle {
            smoothed_kinks += 1;
        }
        if sharp && too_sharp.map_or(true, |(_, a, _)| di.abs() > a) {
            too_sharp = Some((i, di.abs(), max_supported_angle));
        }
    }
    if n == 2 || total < 1e-3 {
        return CoreFit {
            out: local.to_vec(),
            kf: vec![0.0; n],
            s,
            total,
            too_sharp,
            smoothed_kinks,
        };
    }
    // Smooth local tangents from a quadratic least-squares fit over an arc
    // window. The window spans at least two source steps on each side when
    // the link is sparse, so noise in a 15 m NWR point does not integrate into
    // a metre of lateral drift, while a transition ramp still starts near
    // zero curvature.
    let avg_ds = total / (n - 1).max(1) as f32;
    let w = TRACK_TANGENT_WINDOW_M
        .max(2.2 * avg_ds)
        .min(total * 0.3)
        .max(0.5);
    let mut h = vec![0.0f32; n];
    for i in 1..n - 1 {
        if let Some((dx, dy)) = local_tangent(local, &s, i, w) {
            h[i] = dy.atan2(dx);
        } else {
            let (a, b) = (local[i - 1], local[i + 1]);
            h[i] = (b.1 - a.1).atan2(b.0 - a.0);
        }
    }
    if n > 3 {
        h[0] = wrap_angle(2.0 * h[1] - h[2]);
        h[n - 1] = wrap_angle(2.0 * h[n - 2] - h[n - 3]);
    } else {
        h[0] = h[1];
        h[n - 1] = h[n - 2];
    }
    let mut k = vec![0.0f32; n];
    let mut k_seg = vec![0.0f32; n];
    for i in 1..n - 1 {
        let ds_prev = (s[i] - s[i - 1]).max(1e-4);
        let ds_next = (s[i + 1] - s[i]).max(1e-4);
        k_seg[i] = wrap_angle(seg_h[i] - seg_h[i - 1]) / (0.5 * (ds_prev + ds_next));
        let span = (s[i + 1] - s[i - 1]).max(1e-4);
        let kh = wrap_angle(h[i + 1] - h[i - 1]) / span;
        k[i] = if i < 3 || i + 4 > n { k_seg[i] } else { kh };
    }
    if n > 3 {
        k[0] = 2.0 * k[1] - k[2];
        k[n - 1] = 2.0 * k[n - 2] - k[n - 3];
    } else {
        k[0] = k[1];
        k[n - 1] = k[n - 2];
    }

    let m = ((total / TRACK_FIT_STEP_M).ceil() as usize).max(1);
    let step = total / m as f32;
    let mut kf: Vec<f32> = Vec::with_capacity(m + 1);
    let mut i = 0usize;
    for j in 0..=m {
        let sj = total * j as f32 / m as f32;
        while i + 2 < n && s[i + 1] < sj {
            i += 1;
        }
        let span = (s[i + 1] - s[i]).max(1e-6);
        let t = ((sj - s[i]) / span).clamp(0.0, 1.0);
        let mut kv = k[i] * (1.0 - t) + k[i + 1] * t;
        if !kv.is_finite() {
            kv = 0.0;
        }
        kf.push(kv.clamp(-TRACK_MAX_CURVATURE, TRACK_MAX_CURVATURE));
    }
    // Limit the rate of curvature change on the fitted grid. This removes any
    // remaining jump without copying a kink into the rail geometry.
    let lim = TRACK_MAX_CURVATURE_RATE * step;
    for _ in 0..4 {
        for j in 1..=m {
            kf[j] = kf[j].clamp(kf[j - 1] - lim, kf[j - 1] + lim);
        }
        for j in (0..m).rev() {
            kf[j] = kf[j].clamp(kf[j + 1] - lim, kf[j + 1] + lim);
        }
    }
    for kv in &mut kf {
        *kv = kv.clamp(-TRACK_MAX_CURVATURE, TRACK_MAX_CURVATURE);
    }

    let mut theta = if lock_tangents { seg_h[0] } else { h[0] };
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(m + 1);
    out.push(local[0]);
    let (mut x, mut y) = local[0];
    for j in 0..m {
        let k0 = kf[j];
        let k1 = kf[j + 1];
        let th_new = theta + (k0 + k1) * 0.5 * step;
        let th_mid = (theta + th_new) * 0.5;
        x += th_mid.cos() * step;
        y += th_mid.sin() * step;
        out.push((x, y));
        theta = th_new;
    }
    // Pin the kept endpoints exactly. On normal source data the remaining
    // error is small; spreading it along the line keeps joins closed.
    let end_err = (local[n - 1].0 - out[m].0, local[n - 1].1 - out[m].1);
    for (j, p) in out.iter_mut().enumerate() {
        let t = j as f32 / m as f32;
        p.0 += end_err.0 * t;
        p.1 += end_err.1 * t;
    }
    CoreFit {
        out,
        kf,
        s,
        total,
        too_sharp,
        smoothed_kinks,
    }
}

fn sample_turn_rad(pts: &[(f32, f32)], i: usize) -> f32 {
    if i == 0 || i + 1 >= pts.len() {
        return 0.0;
    }
    let a = (pts[i].0 - pts[i - 1].0, pts[i].1 - pts[i - 1].1);
    let b = (pts[i + 1].0 - pts[i].0, pts[i + 1].1 - pts[i].1);
    if a.0.hypot(a.1) < 1e-5 || b.0.hypot(b.1) < 1e-5 {
        return 0.0;
    }
    (a.0 * b.1 - a.1 * b.0).atan2(a.0 * b.0 + a.1 * b.1).abs()
}

fn max_sample_turn(pts: &[(f32, f32)]) -> f32 {
    (0..pts.len())
        .map(|i| sample_turn_rad(pts, i))
        .fold(0.0f32, f32::max)
}

/// Smooth sharp sample turns left by a coarse kink or an endpoint correction,
/// keeping both ends pinned. Normal curved track already has a tiny turn per
/// sample and is left untouched.
fn limit_sample_turns(out: &mut [(f32, f32)], limit: f32) -> usize {
    let m = out.len().saturating_sub(1);
    if m < 2 {
        return 0;
    }
    let mut passes = 0usize;
    for _ in 0..2000 {
        let turn = max_sample_turn(out);
        if turn <= limit {
            break;
        }
        passes += 1;
        let prev = out.to_vec();
        for j in 1..m {
            let ax = (prev[j - 1].0 + prev[j + 1].0) * 0.5;
            let ay = (prev[j - 1].1 + prev[j + 1].1) * 0.5;
            out[j].0 = prev[j].0 + 0.5 * (ax - prev[j].0);
            out[j].1 = prev[j].1 + 0.5 * (ay - prev[j].1);
        }
    }
    passes
}

/// Warp the fitted line gently toward the kept source points when the
/// integrated curvature profile has drifted by more than the tolerance. The
/// residual is averaged over a 24 m window, so survey noise or a curvature
/// spike is not copied back into the rail, while a long real link stays on
/// the mapped centre line. Endpoints stay pinned so joins remain closed.
fn smooth_residual_correction(
    kept: &[(f32, f32)],
    source_s: &[f32],
    out: &mut [(f32, f32)],
    total: f32,
    step: f32,
) {
    let m = out.len().saturating_sub(1);
    if m < 4 || kept.len() < 3 || total < 1.0 {
        return;
    }
    let radius = ((12.0 / step).round() as usize).clamp(1, 60);
    for _ in 0..8 {
        let mut bx = vec![0.0f32; m + 1];
        let mut by = vec![0.0f32; m + 1];
        let mut cnt = vec![0.0f32; m + 1];
        for (i, p) in kept.iter().enumerate() {
            let guess = ((source_s.get(i).copied().unwrap_or(0.0) / total) * m as f32)
                .round()
                .clamp(0.0, m as f32) as usize;
            let lo = guess.saturating_sub(24);
            let hi = (guess + 24).min(m);
            let mut best = (f32::INFINITY, 0usize, 0.0f32);
            for j in lo..hi {
                let (a, b) = (out[j], out[j + 1]);
                let dx = b.0 - a.0;
                let dy = b.1 - a.1;
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 1e-9 {
                    (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let qx = a.0 + dx * t;
                let qy = a.1 + dy * t;
                let d2 = (p.0 - qx).powi(2) + (p.1 - qy).powi(2);
                if d2 < best.0 {
                    best = (d2, j, t);
                }
            }
            if !best.0.is_finite() {
                continue;
            }
            let (_, j, t) = best;
            let (a, b) = (out[j], out[j + 1]);
            let qx = a.0 + (b.0 - a.0) * t;
            let qy = a.1 + (b.1 - a.1) * t;
            let dx = p.0 - qx;
            let dy = p.1 - qy;
            let jf = j as f32 + t;
            let j0 = jf.floor().clamp(1.0, (m - 1).max(1) as f32) as usize;
            let j1 = (j0 + 1).min(m - 1).max(1);
            let frac = (jf - j0 as f32).clamp(0.0, 1.0);
            bx[j0] += dx * (1.0 - frac);
            by[j0] += dy * (1.0 - frac);
            cnt[j0] += 1.0 - frac;
            bx[j1] += dx * frac;
            by[j1] += dy * frac;
            cnt[j1] += frac;
        }
        let populated: Vec<usize> = (1..m).filter(|&j| cnt[j] > 0.0).collect();
        if populated.len() < 2 {
            break;
        }
        let mut rx = vec![0.0f32; m + 1];
        let mut ry = vec![0.0f32; m + 1];
        for &j in &populated {
            rx[j] = bx[j] / cnt[j];
            ry[j] = by[j] / cnt[j];
        }
        for w in populated.windows(2) {
            let (a, b) = (w[0], w[1]);
            for j in a + 1..b {
                let t = (j - a) as f32 / (b - a) as f32;
                rx[j] = rx[a] * (1.0 - t) + rx[b] * t;
                ry[j] = ry[a] * (1.0 - t) + ry[b] * t;
            }
        }
        let first = populated[0];
        let last = *populated.last().unwrap();
        for j in 1..first {
            rx[j] = rx[first];
            ry[j] = ry[first];
        }
        for j in last + 1..m {
            rx[j] = rx[last];
            ry[j] = ry[last];
        }
        let mut sx = rx.clone();
        let mut sy = ry.clone();
        for _ in 0..2 {
            let px = sx.clone();
            let py = sy.clone();
            for j in 1..m {
                let lo = j.saturating_sub(radius);
                let hi = (j + radius).min(m);
                let mut sxy = (0.0f32, 0.0f32);
                let mut n = 0.0f32;
                for k in lo..=hi {
                    sxy.0 += px[k];
                    sxy.1 += py[k];
                    n += 1.0;
                }
                sx[j] = sxy.0 / n;
                sy[j] = sxy.1 / n;
            }
            sx[0] = 0.0;
            sy[0] = 0.0;
            sx[m] = 0.0;
            sy[m] = 0.0;
        }
        let mut moved = 0.0f32;
        for j in 1..m {
            out[j].0 += sx[j];
            out[j].1 += sy[j];
            moved = moved.max(sx[j].abs().max(sy[j].abs()));
        }
        if moved < 0.01 {
            break;
        }
    }
}

fn fit_source_error(
    kept: &[(f32, f32)],
    source_s: &[f32],
    total: f32,
    out: &[(f32, f32)],
) -> (f32, Option<usize>) {
    let m = out.len().saturating_sub(1).max(1);
    let mut max_error = 0.0f32;
    let mut worst = None;
    for (i, p) in kept.iter().enumerate() {
        let t = if total > 1e-6 {
            (source_s.get(i).copied().unwrap_or(0.0) / total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let guess = (t * m as f32).round() as usize;
        let mut d = dist_point_polyline_near(*p, out, guess, 128);
        if d > TRACK_REJECT_DISTANCE_M {
            d = dist_point_polyline(*p, out);
        }
        if d > max_error {
            max_error = d;
            worst = Some(i);
        }
    }
    (max_error, worst)
}

/// Fit one source polyline as a real alignment. With `lock_tangents` the
/// first tangent keeps its source direction, which preserves the turnout
/// angle of a switch or crossing link, and the endpoints are protected so a
/// mapped turnout node is never deleted by outlier rejection.
pub fn fit_track_line(source: &[LatLon], lock_tangents: bool) -> FittedTrack {
    fit_track_line_inner(source, lock_tangents, lock_tangents)
}

fn fit_track_line_inner(source: &[LatLon], lock_tangents: bool, protect_ends: bool) -> FittedTrack {
    let mut pts: Vec<LatLon> = Vec::new();
    for p in source {
        if pts.last().map_or(true, |q| {
            (q.lat - p.lat).abs() > 1e-9 || (q.lon - p.lon).abs() > 1e-9
        }) {
            pts.push(*p);
        }
    }
    if pts.len() < 2 {
        return FittedTrack {
            points: pts.clone(),
            curvature: vec![0.0; pts.len()],
            max_error_m: 0.0,
            max_curvature_step: 0.0,
            issues: Vec::new(),
            dropped_points: 0,
            worst_dropped_m: 0.0,
            smoothed_kinks: 0,
            source_length_m: 0.0,
            source_start_kept: true,
            source_end_kept: true,
        };
    }
    let origin = pts[0];
    let (mx, my) = metres_per_deg(origin.lat);
    let local_all: Vec<(f32, f32)> = pts
        .iter()
        .map(|p| {
            (
                ((p.lon - origin.lon) * mx) as f32,
                ((p.lat - origin.lat) * my) as f32,
            )
        })
        .collect();
    let n_all = local_all.len();
    let (_, _, total_all) = source_arc(&local_all);
    if n_all == 2 || total_all < 1e-3 {
        return FittedTrack {
            points: pts,
            curvature: vec![0.0; n_all],
            max_error_m: 0.0,
            max_curvature_step: 0.0,
            issues: Vec::new(),
            dropped_points: 0,
            worst_dropped_m: 0.0,
            smoothed_kinks: 0,
            source_length_m: total_all,
            source_start_kept: true,
            source_end_kept: true,
        };
    }

    // Robust outlier rejection: fit, measure each source point across the
    // chain, drop the worst point that is far beyond tolerance, then refit.
    let mut kept: Vec<usize> = (0..n_all).collect();
    let mut kept_local: Vec<(f32, f32)> = local_all.clone();
    let mut dropped_points = 0usize;
    let mut worst_dropped_m = 0.0f32;

    // Geometric pre-rejection for wild points and wild chain ends. A point far
    // off the chord between its chain neighbours (or an end point far off the
    // extrapolated tail) is bad survey data, not track. This runs before the
    // fit so a bad endpoint cannot pull the whole integrated line off course.
    // The tolerance grows with the local chord at the tightest real radius,
    // so a coarse but valid curve point is never rejected.
    let mut geom_limit = |chord: f32, span: f32| -> f32 {
        let bend = TRACK_MAX_CURVATURE * chord * chord * span;
        (TRACK_REJECT_DISTANCE_M).max(bend + 0.5)
    };
    for _ in 0..TRACK_MAX_REJECTIONS {
        if kept_local.len() <= 3 {
            break;
        }
        let n = kept_local.len();
        let tdist = |a: (f32, f32), b: (f32, f32)| -> f32 {
            ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
        };
        let line_dev = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| -> f32 {
            let dx = b.0 - a.0;
            let dy = b.1 - a.1;
            let len = dx.hypot(dy);
            if len > 1e-4 {
                ((p.0 - a.0) * dy - (p.1 - a.1) * dx).abs() / len
            } else {
                tdist(p, a)
            }
        };
        let mut worst: Option<(usize, f32)> = None;
        for i in 0..n {
            if protect_ends && (i == 0 || i + 1 == n) {
                continue;
            }
            let (dev, chord, span, spike) = if i == 0 {
                let (a, b) = (kept_local[1], kept_local[2]);
                let chord = tdist(a, b);
                let p = kept_local[0];
                let d = if chord > 1e-4 {
                    line_dev(p, a, b)
                } else {
                    tdist(p, a)
                };
                let gap = tdist(kept_local[0], kept_local[1]);
                let spike = gap > 2.5 * chord.max(0.5);
                (d, gap, 0.5, spike)
            } else if i + 1 == n {
                let (a, b) = (kept_local[n - 3], kept_local[n - 2]);
                let chord = tdist(a, b);
                let p = kept_local[n - 1];
                let d = if chord > 1e-4 {
                    line_dev(p, a, b)
                } else {
                    tdist(p, b)
                };
                let gap = tdist(kept_local[n - 1], b);
                let spike = gap > 2.5 * chord.max(0.5);
                (d, gap, 0.5, spike)
            } else {
                let (a, p, b) = (kept_local[i - 1], kept_local[i], kept_local[i + 1]);
                let chord = tdist(a, b);
                let d = dist_point_polyline(p, &[a, b]);
                let (la, lb) = (tdist(p, a), tdist(p, b));
                let u = (p.0 - a.0, p.1 - a.1);
                let v = (b.0 - p.0, b.1 - p.1);
                let lu = u.0.hypot(u.1).max(1e-4);
                let lv = v.0.hypot(v.1).max(1e-4);
                let turn = ((u.0 * v.0 + u.1 * v.1) / (lu * lv)).clamp(-1.0, 1.0);
                let long_incident = la.max(lb) > 4.0 && la.min(lb) * 4.0 < la.max(lb);
                let spike = turn < -0.5 || long_incident;
                (d, chord, 1.0 / 8.0, spike)
            };
            let limit = geom_limit(chord, span);
            if dev > limit && spike && worst.map_or(true, |w| dev > w.1) {
                worst = Some((i, dev));
            }
        }
        let Some((wi, wd)) = worst else { break };
        dropped_points += 1;
        worst_dropped_m = worst_dropped_m.max(wd);
        kept.remove(wi);
        kept_local.remove(wi);
    }

    let mut core = fit_core(&kept_local, lock_tangents);
    let step = core.total / core.out.len().saturating_sub(1).max(1) as f32;
    let (initial_error, _) = fit_source_error(&kept_local, &core.s, core.total, &core.out);
    // Even when a source bend is flagged as too sharp, the fitted line must
    // stay on the mapped centre line. A flagged bend is reported, never used
    // as a reason to leave a large drift that has to snap back at the joins.
    if initial_error > TRACK_FIT_TOLERANCE_M {
        smooth_residual_correction(
            &kept_local,
            &core.s,
            &mut core.out,
            core.total,
            step.max(0.1),
        );
    }
    limit_sample_turns(&mut core.out, TRACK_MAX_CURVATURE * step.max(0.1) * 0.98);
    let (max_error_m, worst_index) = fit_source_error(&kept_local, &core.s, core.total, &core.out);
    let worst_kept = worst_index.map(|i| (i, max_error_m));
    let mut issues: Vec<FitIssue> = Vec::new();
    if let Some((i, angle, limit)) = core.too_sharp {
        let orig = kept[i.min(kept.len() - 1)];
        issues.push(FitIssue {
            kind: FitIssueKind::TooSharp,
            point_index: Some(orig),
            position: pts[orig],
            value: angle,
            limit,
        });
    }
    if max_error_m > TRACK_FIT_TOLERANCE_M + 1e-4 {
        if let Some((i, d)) = worst_kept {
            let orig = kept[i.min(kept.len() - 1)];
            issues.push(FitIssue {
                kind: FitIssueKind::OffTolerance,
                point_index: Some(orig),
                position: pts[orig],
                value: d,
                limit: TRACK_FIT_TOLERANCE_M,
            });
        }
    }
    let max_curvature_step = core
        .kf
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    let mut points: Vec<LatLon> = core
        .out
        .iter()
        .map(|&(x, y)| LatLon::new(origin.lat + y as f64 / my, origin.lon + x as f64 / mx))
        .collect();
    let start_orig = kept[0];
    let end_orig = *kept.last().unwrap_or(&start_orig);
    points[0] = pts[start_orig];
    let last = points.len() - 1;
    points[last] = pts[end_orig];
    FittedTrack {
        points,
        curvature: core.kf,
        max_error_m,
        max_curvature_step,
        issues,
        dropped_points,
        worst_dropped_m,
        smoothed_kinks: core.smoothed_kinks,
        source_length_m: core.total,
        source_start_kept: start_orig == 0,
        source_end_kept: end_orig + 1 == n_all,
    }
}

/// Fit every OSM rail way in a corridor where OSM is the rail source. NWR
/// links (ids <= -2,000,000) and OS lines (negative ids) are already fitted
/// or come from the local OS layer, so they are left as they are.
pub fn fit_corridor_osm_rail(corridor: &mut CorridorData) -> usize {
    // A shared OSM node can sit in the middle of a way where another way
    // joins it. Fitting the whole way would resample that node away, so the
    // junction would lose its shared vertex. Count nodes that occur on two
    // or more ways, fit each way in pieces split at those nodes, and put the
    // exact shared node back into the fitted way.
    let mut node_ways: HashMap<(i64, i64), usize> = HashMap::new();
    for way in &corridor.rail.ways {
        if way.tags.way_id < 0 || way.points.len() < 2 {
            continue;
        }
        let mut seen: HashSet<(i64, i64)> = HashSet::new();
        for p in &way.points {
            let key = node_key(*p);
            if seen.insert(key) {
                *node_ways.entry(key).or_insert(0) += 1;
            }
        }
    }
    let shared: HashSet<(i64, i64)> = node_ways
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(key, _)| key)
        .collect();
    let mut issue_links = 0usize;
    for way in &mut corridor.rail.ways {
        if way.tags.way_id < 0 || way.points.len() < 2 {
            continue;
        }
        let mut split_at: Vec<usize> = Vec::new();
        for i in 1..way.points.len().saturating_sub(1) {
            if shared.contains(&node_key(way.points[i])) {
                split_at.push(i);
            }
        }
        if split_at.is_empty() {
            // Protect both ends so fitting never turns a shared node into a gap.
            let fit = fit_track_line_inner(&way.points, false, true);
            if let Some(line) = fit_summary_line("OSM rail way", way.tags.way_id, "", &fit) {
                issue_links += 1;
                bevy::log::warn!("{line}");
            }
            way.points = fit.points;
            continue;
        }
        split_at.push(way.points.len() - 1);
        let mut combined: Vec<LatLon> = Vec::new();
        let mut start = 0usize;
        let mut flagged = false;
        let mut dropped = 0usize;
        let mut worst = 0.0f32;
        let mut smoothed = 0usize;
        let mut issues = 0usize;
        for end in split_at {
            if end <= start {
                continue;
            }
            let fit = fit_track_line_inner(&way.points[start..=end], false, true);
            if fit.dropped_points > 0 || fit.smoothed_kinks > 0 || !fit.issues.is_empty() {
                flagged = true;
            }
            dropped += fit.dropped_points;
            worst = worst.max(fit.worst_dropped_m);
            smoothed += fit.smoothed_kinks;
            issues += fit.issues.len();
            if combined.is_empty() {
                combined.extend_from_slice(&fit.points);
            } else {
                combined.extend_from_slice(&fit.points[1..]);
            }
            start = end;
        }
        if flagged {
            issue_links += 1;
            bevy::log::warn!(
                "Open World OSM rail way {}: fit summary across shared-node parts: dropped {} source point(s), worst {:.2} m; smoothed {} curvature spike(s); {} flagged",
                way.tags.way_id,
                dropped,
                worst,
                smoothed,
                issues
            );
        }
        if combined.len() >= 2 {
            way.points = combined;
        }
    }
    issue_links
}

/// One summary line for a fit that dropped points, smoothed curvature spikes
/// or still has a flagged source point. There are no per-point warnings.
pub fn fit_summary_line(
    subject: &str,
    link_id: i64,
    elr: &str,
    fit: &FittedTrack,
) -> Option<String> {
    if fit.dropped_points == 0 && fit.smoothed_kinks == 0 && fit.issues.is_empty() {
        return None;
    }
    let mut line = if elr.is_empty() {
        format!(
            "Open World {subject} {link_id}: fit summary: dropped {} source point(s), worst {:.2} m",
            fit.dropped_points, fit.worst_dropped_m
        )
    } else {
        format!(
            "Open World {subject} {link_id} ELR {elr}: fit summary: dropped {} source point(s), worst {:.2} m",
            fit.dropped_points, fit.worst_dropped_m
        )
    };
    line.push_str(&format!(
        "; smoothed {} curvature spike(s)",
        fit.smoothed_kinks
    ));
    for issue in &fit.issues {
        line.push_str(&format!(
            "; {} (value {:.3}, limit {:.3})",
            issue.kind.label(),
            issue.value,
            issue.limit
        ));
    }
    Some(line)
}

/// Report one summary line for a link, never one line per source point.
pub fn log_fit_summary(subject: &str, link_id: i64, elr: &str, fit: &FittedTrack) {
    if let Some(line) = fit_summary_line(subject, link_id, elr, fit) {
        bevy::log::warn!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::route_build::metres_per_deg;

    fn local_to_ll(origin: LatLon, pts: &[(f32, f32)]) -> Vec<LatLon> {
        let (mx, my) = metres_per_deg(origin.lat);
        pts.iter()
            .map(|&(x, y)| LatLon::new(origin.lat + y as f64 / my, origin.lon + x as f64 / mx))
            .collect()
    }

    fn ll_to_local(origin: LatLon, pts: &[LatLon]) -> Vec<(f32, f32)> {
        let (mx, my) = metres_per_deg(origin.lat);
        pts.iter()
            .map(|p| {
                (
                    ((p.lon - origin.lon) * mx) as f32,
                    ((p.lat - origin.lat) * my) as f32,
                )
            })
            .collect()
    }

    fn sample_curvature(pts: &[(f32, f32)]) -> Vec<f32> {
        let h: Vec<f32> = pts
            .windows(2)
            .map(|w| (w[1].1 - w[0].1).atan2(w[1].0 - w[0].0))
            .collect();
        let ds: Vec<f32> = pts
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .collect();
        (0..h.len() - 1)
            .map(|i| {
                let step = ((ds[i] + ds[i + 1]) * 0.5).max(1e-6);
                wrap_angle(h[i + 1] - h[i]) / step
            })
            .collect()
    }

    #[test]
    fn circular_arc_fits_with_constant_curvature_within_tolerance() {
        let r = 200.0f32;
        let origin = LatLon::new(56.0, -3.0);
        let local: Vec<(f32, f32)> = (0..=10)
            .map(|i| {
                let a = i as f32 * 10.0 / r;
                (r * a.sin(), r * (1.0 - a.cos()))
            })
            .collect();
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(
            fit.max_error_m <= TRACK_FIT_TOLERANCE_M,
            "arc fit error {} m",
            fit.max_error_m
        );
        assert!(fit.issues.is_empty(), "clean arc issues {:?}", fit.issues);
        let k_expected = 1.0 / r;
        for &k in fit.curvature.iter().skip(1).take(fit.curvature.len() - 2) {
            assert!(
                (k - k_expected).abs() < 0.0005,
                "arc curvature {k} vs {k_expected}"
            );
        }
        let out = ll_to_local(origin, &fit.points);
        let measured = sample_curvature(&out);
        let mean = measured.iter().sum::<f32>() / measured.len() as f32;
        assert!(
            (mean - k_expected).abs() < 0.0005,
            "measured curvature {mean} vs {k_expected}"
        );
        let spread = measured
            .iter()
            .fold(0.0f32, |m, k| m.max((k - k_expected).abs()));
        assert!(
            spread < 0.001,
            "arc curvature not constant: spread {spread}"
        );
        assert!(
            fit.max_curvature_step < TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M,
            "arc curvature step {}",
            fit.max_curvature_step
        );
    }

    #[test]
    fn straight_fits_with_zero_curvature() {
        let origin = LatLon::new(56.0, -3.0);
        let local: Vec<(f32, f32)> = (0..=10).map(|i| (i as f32 * 20.0, 0.0)).collect();
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(
            fit.max_error_m <= 0.01,
            "straight error {}",
            fit.max_error_m
        );
        assert!(fit.issues.is_empty());
        assert!(
            fit.curvature.iter().all(|k| k.abs() < 1e-4),
            "straight curvature is not zero: {:?}",
            fit.curvature
        );
    }

    #[test]
    fn transition_curvature_ramps_without_a_step() {
        let origin = LatLon::new(56.0, -3.0);
        // 1 m integration of a 50 m transition from 0 to 1/200, then a 50 m arc.
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut th = 0.0f32;
        let mut local = Vec::new();
        for i in 0..=120 {
            if i % 10 == 0 {
                local.push((x, y));
            }
            let s = i as f32;
            let k = (s / 50.0).min(1.0) / 200.0;
            let th_new = th + k;
            let th_mid = (th + th_new) * 0.5;
            x += th_mid.cos();
            y += th_mid.sin();
            th = th_new;
        }
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(
            fit.max_error_m <= TRACK_FIT_TOLERANCE_M,
            "transition fit error {} m",
            fit.max_error_m
        );
        assert!(fit.issues.is_empty(), "transition issues {:?}", fit.issues);
        let limit = TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M * 1.05;
        assert!(
            fit.max_curvature_step <= limit,
            "curvature step {} above limit {limit}",
            fit.max_curvature_step
        );
        // Curvature starts near zero and ramps up to the arc value.
        let first = fit.curvature[1];
        let peak = fit
            .curvature
            .iter()
            .skip(1)
            .take(fit.curvature.len() - 2)
            .fold(0.0f32, |m, k| m.max(*k));
        assert!(
            first.abs() < 0.001,
            "transition starts near straight: {first}"
        );
        assert!(
            (peak - 0.005).abs() < 0.0008,
            "transition reaches arc curvature: {peak}"
        );
        let mut max_jump = 0.0f32;
        for w in fit.curvature.windows(2) {
            max_jump = max_jump.max((w[1] - w[0]).abs());
            assert!(
                w[0] <= w[1] + 0.0005 || w[0] > 0.0045,
                "ramp steps back unexpectedly: {} -> {}",
                w[0],
                w[1]
            );
        }
        assert!(max_jump <= TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M + 1e-5);
    }

    #[test]
    fn hard_five_degree_kink_is_smoothed_or_flagged_never_sharp() {
        let origin = LatLon::new(56.0, -3.0);
        let a = 5.0f32.to_radians();
        let local = vec![
            (0.0, 0.0),
            (50.0, 0.0),
            (100.0, 0.0),
            (100.0 + 50.0 * a.cos(), 50.0 * a.sin()),
            (100.0 + 100.0 * a.cos(), 100.0 * a.sin()),
        ];
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        let smoothed_within_tolerance = fit.max_error_m <= TRACK_FIT_TOLERANCE_M;
        let flagged = !fit.issues.is_empty();
        assert!(
            smoothed_within_tolerance || flagged,
            "5 degree kink: error {} issues {}",
            fit.max_error_m,
            fit.issues.len()
        );
        // Never a sharp bend: curvature changes no faster than the rate
        // limit and every 2 m sample turns only a small angle.
        assert!(
            fit.max_curvature_step <= TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M + 1e-4,
            "kink curvature step {}",
            fit.max_curvature_step
        );
        let out = ll_to_local(origin, &fit.points);
        let measured = sample_curvature(&out);
        let worst_turn = measured
            .iter()
            .map(|k| k.abs() * TRACK_FIT_STEP_M)
            .fold(0.0f32, f32::max)
            .to_degrees();
        assert!(
            worst_turn <= 1.5,
            "kink still has a sharp sample turn of {worst_turn} deg"
        );
    }

    #[test]
    fn one_wild_outlier_is_rejected_and_the_line_stays_smooth() {
        let origin = LatLon::new(56.0, -3.0);
        let mut local: Vec<(f32, f32)> = (0..=120).map(|i| (i as f32 * 1.0, 0.0)).collect();
        local[60].1 = 60.0;
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(fit.dropped_points >= 1, "wild point must be dropped");
        assert!(
            fit.worst_dropped_m >= 55.0,
            "worst dropped distance {} m",
            fit.worst_dropped_m
        );
        assert!(
            fit.max_error_m <= TRACK_FIT_TOLERANCE_M + 1e-3,
            "kept straight fit error {} m",
            fit.max_error_m
        );
        assert!(
            fit.max_curvature_step <= TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M + 1e-4,
            "outlier left a kink: {}",
            fit.max_curvature_step
        );
        let line = fit_summary_line("NWR link", 7, "TST", &fit).expect("summary");
        assert_eq!(line.lines().count(), 1, "one summary line: {line}");
        assert!(line.contains("dropped 1"), "{line}");
    }

    #[test]
    fn switch_node_is_kept_and_its_turnout_angle_is_not_deleted() {
        let origin = LatLon::new(56.0, -3.0);
        let a = 8.0f32.to_radians();
        let mut local = vec![(0.0, 0.0)];
        for i in 1..=15 {
            let d = i as f32 * 5.0;
            local.push((d * a.cos(), d * a.sin()));
        }
        // The switch node is the first point, as in a diverging link.
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, true);
        assert!(fit.source_start_kept, "switch node must not be dropped");
        assert!(fit.source_end_kept, "far end must not be dropped");
        assert_eq!(fit.dropped_points, 0, "switch link points stay");
        let out = ll_to_local(origin, &fit.points);
        assert!(
            out[0].0.hypot(out[0].1) < 1e-4,
            "switch node point moved: {:?}",
            out[0]
        );
        let h = (out[1].1 - out[0].1).atan2(out[1].0 - out[0].0);
        assert!(
            (wrap_angle(h - a)).abs() < 0.02,
            "turnout angle {} vs {} rad",
            h,
            a
        );
    }

    #[test]
    fn curvature_spike_is_smoothed_and_logged_as_one_summary_line() {
        let origin = LatLon::new(56.0, -3.0);
        let mut local: Vec<(f32, f32)> = (0..=100).map(|i| (i as f32 * 1.0, 0.0)).collect();
        local[50].1 = 0.22;
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(fit.smoothed_kinks >= 1, "spike must be smoothed");
        assert!(
            fit.issues.len() <= 2,
            "issues must not flood per point: {}",
            fit.issues.len()
        );
        assert!(
            fit.max_curvature_step <= TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M + 1e-4,
            "curvature spike passed through: {}",
            fit.max_curvature_step
        );
        let line = fit_summary_line("NWR link", 9, "TST", &fit).expect("summary");
        assert_eq!(line.lines().count(), 1, "one summary line: {line}");
        assert!(line.contains("fit summary"), "{line}");
        assert!(line.contains("smoothed"), "{line}");
    }

    #[test]
    fn extreme_ninety_degree_kink_is_flagged_and_not_drawn_sharp() {
        let origin = LatLon::new(56.0, -3.0);
        let local = vec![(-50.0, 0.0), (0.0, 0.0), (0.0, 50.0)];
        let source = local_to_ll(origin, &local);
        let fit = fit_track_line(&source, false);
        assert!(
            !fit.issues.is_empty(),
            "a 90 degree kink must be flagged as bad data"
        );
        assert!(
            fit.max_curvature_step <= TRACK_MAX_CURVATURE_RATE * TRACK_FIT_STEP_M + 1e-4,
            "no curvature step: {}",
            fit.max_curvature_step
        );
    }
}
