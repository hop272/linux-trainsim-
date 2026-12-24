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
use super::route_build::metres_per_deg;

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
}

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

/// Fit one source polyline as a real alignment. With `lock_tangents` the
/// first and last tangent keep their source direction, which preserves the
/// turnout angle of a switch or crossing link.
pub fn fit_track_line(source: &[LatLon], lock_tangents: bool) -> FittedTrack {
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
        };
    }
    let origin = pts[0];
    let (mx, my) = metres_per_deg(origin.lat);
    let local: Vec<(f32, f32)> = pts
        .iter()
        .map(|p| {
            (
                ((p.lon - origin.lon) * mx) as f32,
                ((p.lat - origin.lat) * my) as f32,
            )
        })
        .collect();
    let n = local.len();
    let ds: Vec<f32> = local
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .collect();
    let mut s = vec![0.0f32];
    for d in &ds {
        s.push(s.last().copied().unwrap_or(0.0) + *d);
    }
    let total = *s.last().unwrap_or(&0.0);
    if n == 2 || total < 1e-3 {
        return FittedTrack {
            points: pts,
            curvature: vec![0.0; n],
            max_error_m: 0.0,
            max_curvature_step: 0.0,
            issues: Vec::new(),
        };
    }
    let h: Vec<f32> = local
        .windows(2)
        .map(|w| (w[1].1 - w[0].1).atan2(w[1].0 - w[0].0))
        .collect();

    // Curvature at each source vertex from the turn of the adjacent chords.
    let mut k = vec![0.0f32; n];
    let mut kinks: Vec<(usize, f32)> = Vec::new();
    let mut issues: Vec<FitIssue> = Vec::new();
    let max_supported_angle = TRACK_MAX_CURVATURE * TRACK_MAX_CURVATURE / TRACK_MAX_CURVATURE_RATE;
    for i in 1..n - 1 {
        let di = wrap_angle(h[i] - h[i - 1]);
        let left = if i >= 2 {
            wrap_angle(h[i - 1] - h[i - 2])
        } else {
            0.0
        };
        let right = if i + 1 < h.len() {
            wrap_angle(h[i + 1] - h[i])
        } else {
            0.0
        };
        let isolated =
            di.abs() > 0.5f32.to_radians() && di.abs() > 3.0 * (left.abs() + right.abs()) + 1e-4;
        if isolated {
            // A single hard corner in the source: replace its curvature spike
            // with a ramp at the allowed rate. If the angle is too sharp for
            // the curvature limits, flag the bad data.
            kinks.push((i, di));
            if di.abs() > max_supported_angle + 1e-5 {
                issues.push(FitIssue {
                    kind: FitIssueKind::TooSharp,
                    point_index: Some(i),
                    position: pts[i],
                    value: di.abs(),
                    limit: max_supported_angle,
                });
            }
        } else {
            k[i] = 2.0 * di / (ds[i - 1] + ds[i]).max(1e-6);
        }
    }
    k[0] = k[1];
    k[n - 1] = k[n - 2];

    // Flag source curvature jumps above the chosen rate.
    for i in 1..n - 2 {
        let ds_mid = ((s[i + 1] - s[i]).max(0.05) + (s[i] - s[i - 1]).max(0.05)) * 0.5;
        let rate = (k[i + 1] - k[i]).abs() / ds_mid;
        if rate > TRACK_MAX_CURVATURE_RATE * 1.05 {
            issues.push(FitIssue {
                kind: FitIssueKind::CurvatureRate,
                point_index: Some(i + 1),
                position: pts[i + 1],
                value: rate,
                limit: TRACK_MAX_CURVATURE_RATE,
            });
        }
    }

    // Sample the curvature profile on the fitted grid and interpolate it
    // linearly between source vertices.
    let m = ((total / TRACK_FIT_STEP_M).ceil() as usize).max(1);
    let step = total / m as f32;
    let ss: Vec<f32> = (0..=m).map(|j| total * j as f32 / m as f32).collect();
    let mut kf: Vec<f32> = Vec::with_capacity(m + 1);
    for &sj in &ss {
        let mut i = 0usize;
        while i + 2 < n && s[i + 1] < sj {
            i += 1;
        }
        let span = (s[i + 1] - s[i]).max(1e-6);
        let t = ((sj - s[i]) / span).clamp(0.0, 1.0);
        kf.push(k[i] * (1.0 - t) + k[i + 1] * t);
    }
    // Replace each isolated corner by a symmetric transition at the maximum
    // allowed curvature rate. The area under the triangle is the exact angle.
    for (i, di) in &kinks {
        let sign = if *di >= 0.0 { 1.0 } else { -1.0 };
        let mut half_len = (di.abs() / TRACK_MAX_CURVATURE_RATE).sqrt();
        let mut peak = TRACK_MAX_CURVATURE_RATE * half_len;
        if peak > TRACK_MAX_CURVATURE {
            peak = TRACK_MAX_CURVATURE;
            half_len = peak / TRACK_MAX_CURVATURE_RATE;
        }
        for (j, &sj) in ss.iter().enumerate() {
            let d = (sj - s[*i]).abs();
            if d < half_len {
                kf[j] = sign * (peak - TRACK_MAX_CURVATURE_RATE * d);
            }
        }
    }
    // Slope limit the curvature profile so no sample changes curvature faster
    // than the allowed rate, whichever side of a jump it comes from.
    let lim = TRACK_MAX_CURVATURE_RATE * step;
    for _ in 0..3 {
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

    // Integrate the heading and the position. The first tangent is corrected
    // for the curvature over the first source chord unless the endpoint
    // tangent must stay as mapped (a switch or crossing link).
    let mut theta = if lock_tangents {
        h[0]
    } else {
        h[0] - kf[0] * ds[0] * 0.5
    };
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
    // Spread the small remaining endpoint error linearly along the line. This
    // pins both endpoints exactly to the source nodes without changing the
    // curvature or adding a kink at a join.
    let end_err = (local[n - 1].0 - out[m].0, local[n - 1].1 - out[m].1);
    let end_err_len = (end_err.0 * end_err.0 + end_err.1 * end_err.1).sqrt();
    // Only spread a small endpoint error along the line. A large error means
    // the source is too sharp or too bent for the curvature limits; that is
    // flagged as bad data and left as a smooth line rather than pulling the
    // whole fit into a kink just to pin the far endpoint.
    if end_err_len <= 1.0 {
        for (j, p) in out.iter_mut().enumerate() {
            let t = j as f32 / m as f32;
            p.0 += end_err.0 * t;
            p.1 += end_err.1 * t;
        }
    }

    let max_error_m = local
        .iter()
        .map(|p| dist_point_polyline(*p, &out))
        .fold(0.0f32, f32::max);
    if max_error_m > TRACK_FIT_TOLERANCE_M + 1e-4 {
        let (wi, wp) = local
            .iter()
            .enumerate()
            .max_by(|a, b| {
                dist_point_polyline(*a.1, &out)
                    .partial_cmp(&dist_point_polyline(*b.1, &out))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, p)| (i, *p))
            .unwrap_or((n - 1, local[n - 1]));
        issues.push(FitIssue {
            kind: FitIssueKind::OffTolerance,
            point_index: Some(wi),
            position: pts[wi],
            value: dist_point_polyline(wp, &out),
            limit: TRACK_FIT_TOLERANCE_M,
        });
    }
    let max_curvature_step = kf
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);

    let points: Vec<LatLon> = out
        .iter()
        .map(|&(x, y)| LatLon::new(origin.lat + y as f64 / my, origin.lon + x as f64 / mx))
        .collect();
    FittedTrack {
        points,
        curvature: kf,
        max_error_m,
        max_curvature_step,
        issues,
    }
}

/// Fit every OSM rail way in a corridor where OSM is the rail source. NWR
/// links (ids <= -2,000,000) and OS lines (negative ids) are already fitted
/// or come from the local OS layer, so they are left as they are.
pub fn fit_corridor_osm_rail(corridor: &mut CorridorData) -> usize {
    let mut issue_links = 0usize;
    for way in &mut corridor.rail.ways {
        if way.tags.way_id < 0 || way.points.len() < 2 {
            continue;
        }
        let fit = fit_track_line(&way.points, false);
        if !fit.issues.is_empty() {
            issue_links += 1;
            for issue in &fit.issues {
                bevy::log::warn!(
                    "Open World OSM rail way {} at {:.5},{:.5}: {} (value {:.4}, limit {:.4})",
                    way.tags.way_id,
                    issue.position.lat,
                    issue.position.lon,
                    issue.kind.label(),
                    issue.value,
                    issue.limit
                );
            }
        }
        way.points = fit.points;
    }
    issue_links
}

/// Report one fit issue with the link id, ELR/name and position.
pub fn log_fit_issue(link_id: i64, elr: &str, issue: &FitIssue) {
    bevy::log::warn!(
        "Open World NWR link {} ELR {} at {:.5},{:.5}: {} (value {:.4}, limit {:.4})",
        link_id,
        elr,
        issue.position.lat,
        issue.position.lon,
        issue.kind.label(),
        issue.value,
        issue.limit
    );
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
