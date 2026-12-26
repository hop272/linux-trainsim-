//! Placement of a vehicle on the track: axles and bogies at their own track
//! positions, then a weighted straight-line fit for the body centre line
//! (OpenRails `TrainCar.ComputePosition`, `TrainCarPart.FindCenterLine`).

use super::*;
use crate::route::{TrackPath, TrackSample};
use bevy::prelude::Vec3;

/// One axle placed on its rail point.
#[derive(Debug, Clone)]
pub struct AxlePlacement {
    /// Offset from the vehicle centre along the vehicle axis, m.
    pub offset_m: f32,
    /// Track distance of this axle, m.
    pub s_m: f32,
    /// Rail top height plus the OpenRails reference offset.
    pub position: Vec3,
    pub heading: f32,
    pub roll_rad: f32,
    pub grade_percent: f32,
    pub curvature: f32,
    pub cant_m: f32,
    pub bogie_index: usize,
}

/// One bogie frame fitted through its axles.
#[derive(Debug, Clone)]
pub struct BogiePlacement {
    pub index: usize,
    pub offset_m: f32,
    pub position: Vec3,
    pub forward: Vec3,
    pub side: Vec3,
    pub up: Vec3,
    pub roll_rad: f32,
    pub axle_indices: Vec<usize>,
}

/// Fitted body frame and all lower parts of one vehicle.
#[derive(Debug, Clone)]
pub struct CarFrame {
    /// Track distance of the vehicle centre, m.
    pub center_s_m: f32,
    /// Fitted reference position (rail top + 0.275 m), world metres.
    pub position: Vec3,
    pub forward: Vec3,
    pub side: Vec3,
    pub up: Vec3,
    /// Total body roll about the bogie pivot (cant + tilt), radians.
    pub roll_rad: f32,
    /// Body roll from track cant only, radians.
    pub cant_rad: f32,
    /// Body roll from tilting stock, radians.
    pub tilt_rad: f32,
    pub pitch_rad: f32,
    pub yaw_rad: f32,
    /// Average curve radius over the bogie positions, 0 on straight track.
    pub curve_radius_m: f32,
    /// Sign of the curvature: +1 left, -1 right, 0 straight.
    pub curve_sign: f32,
    /// Average cant over the bogie positions, m.
    pub cant_m: f32,
    /// Vertical component of the forward vector (rise).
    pub rise: f32,
    /// Current grade in percent.
    pub elevation_percent: f32,
    pub axles: Vec<AxlePlacement>,
    pub bogies: Vec<BogiePlacement>,
}

/// Result of placing a vehicle.
pub type PlacementRequest<'a> = (&'a VehiclePhysics, &'a TrackPath, f32);

fn rail_reference(sample: &TrackSample) -> Vec3 {
    sample.rail_top() + Vec3::Y * REFERENCE_HEIGHT_M
}

/// Roll angle from cant, radians.
pub fn cant_roll_rad(cant_m: f32) -> f32 {
    (cant_m.clamp(-TRACK_GAUGE_M, TRACK_GAUGE_M) / TRACK_GAUGE_M).asin()
}

/// OpenRails `UpdateTilting` demand (radians) without the smoothing step.
pub fn tilt_demand_rad(
    phys: &VehiclePhysics,
    speed_mps: f32,
    radius_m: f32,
    cant_angle_rad: f32,
    curve_sign: f32,
    direction: f32,
) -> f32 {
    if !phys.tilting {
        return 0.0;
    }
    let v = speed_mps.abs();
    let min_speed = 50.0 / 3.6;
    let max_tilt = 8.0_f32.to_radians();
    let mut demand = 0.0_f32;
    if v > min_speed && radius_m > 0.0 && radius_m.is_finite() {
        let ideal = ((v * v) / (GRAVITY * radius_m)).min(0.99);
        let ideal_angle = ideal.asin();
        demand = (ideal_angle - cant_angle_rad.abs()).clamp(0.0, max_tilt);
        demand *= curve_sign * direction;
    }
    demand
}

/// Advance the tilting state by `dt` seconds (OpenRails smoothing).
pub fn update_tilt(
    phys: &VehiclePhysics,
    tilt_state: &mut f32,
    speed_mps: f32,
    radius_m: f32,
    cant_angle_rad: f32,
    curve_sign: f32,
    direction: f32,
    dt: f32,
) -> f32 {
    if !phys.tilting {
        *tilt_state = 0.0;
        return 0.0;
    }
    let demand = tilt_demand_rad(
        phys,
        speed_mps,
        radius_m,
        cant_angle_rad,
        curve_sign,
        direction,
    );
    *tilt_state += (demand - *tilt_state) * dt.clamp(0.0, 0.1);
    *tilt_state
}

/// Fit a straight line through `(z, position)` samples with equal weights.
/// Returns `(intercept at z = 0, direction vector)`.
fn fit_line(points: &[(f32, Vec3)]) -> Option<(Vec3, Vec3)> {
    let n = points.len() as f64;
    if points.is_empty() {
        return None;
    }
    // OpenRails does this regression in double precision
    // (TrainCarPart.SumPos / SumPosZOffset are double).
    let mut sum_z = 0.0_f64;
    let mut sum_z2 = 0.0_f64;
    let mut sum_p = [0.0_f64; 3];
    let mut sum_zp = [0.0_f64; 3];
    for (z, p) in points {
        let z = *z as f64;
        let p = [p.x as f64, p.y as f64, p.z as f64];
        sum_z += z;
        sum_z2 += z * z;
        for i in 0..3 {
            sum_p[i] += p[i];
            sum_zp[i] += p[i] * z;
        }
    }
    let denom = n * sum_z2 - sum_z * sum_z;
    if denom.abs() > 1e-20 {
        let mut pos = [0.0_f64; 3];
        let mut dir = [0.0_f64; 3];
        for i in 0..3 {
            pos[i] = (sum_z2 * sum_p[i] - sum_z * sum_zp[i]) / denom;
            dir[i] = (n * sum_zp[i] - sum_z * sum_p[i]) / denom;
        }
        Some((
            Vec3::new(pos[0] as f32, pos[1] as f32, pos[2] as f32),
            Vec3::new(dir[0] as f32, dir[1] as f32, dir[2] as f32),
        ))
    } else {
        Some((
            Vec3::new(
                (sum_p[0] / n) as f32,
                (sum_p[1] / n) as f32,
                (sum_p[2] / n) as f32,
            ),
            Vec3::ZERO,
        ))
    }
}

/// Place one vehicle on the track.
///
/// `center_s_m` is the track distance of the vehicle centre. The body is
/// fitted through its axle rail points. `tilt_state` holds the smoothed
/// tilting angle and is advanced by `dt`.
#[allow(clippy::too_many_arguments)]
pub fn place_car(
    phys: &VehiclePhysics,
    track: &TrackPath,
    center_s_m: f32,
    speed_mps: f32,
    travel_direction: f32,
    dt: f32,
    tilt_state: &mut f32,
) -> CarFrame {
    let bogie_offsets = phys.bogie_offsets_m();
    // Curve and cant are averaged over the bogie positions (UpdateCurvePhys).
    let mut cant_sum = 0.0_f32;
    let mut curvature_sum = 0.0_f32;
    let mut count = 0.0_f32;
    for off in &bogie_offsets {
        let sample = track.sample(center_s_m + off);
        cant_sum += sample.cant_m;
        curvature_sum += sample.curvature;
        count += 1.0;
    }
    let cant_m = if count > 0.0 { cant_sum / count } else { 0.0 };
    let curvature = if count > 0.0 {
        curvature_sum / count
    } else {
        0.0
    };
    let curve_radius_m = if curvature.abs() > 1e-6 {
        1.0 / curvature.abs()
    } else {
        0.0
    };
    let curve_sign = if curvature > 1e-6 {
        1.0
    } else if curvature < -1e-6 {
        -1.0
    } else {
        0.0
    };
    let cant_angle = cant_roll_rad(cant_m);
    let tilt_rad = update_tilt(
        phys,
        tilt_state,
        speed_mps,
        if curve_radius_m > 0.0 {
            curve_radius_m
        } else {
            f32::INFINITY
        },
        cant_angle,
        curve_sign,
        travel_direction,
        dt,
    );

    // Place every axle at its own track distance.
    let axles_per_bogie = if phys.bogie_count > 0 {
        phys.axle_offsets_m.len() / phys.bogie_count.max(1)
    } else {
        phys.axle_offsets_m.len()
    };
    let mut axles = Vec::with_capacity(phys.axle_offsets_m.len());
    let mut axle_points: Vec<(f32, Vec3)> = Vec::with_capacity(phys.axle_offsets_m.len());
    for (idx, offset) in phys.axle_offsets_m.iter().enumerate() {
        let s_m = center_s_m + offset;
        let sample = track.sample(s_m);
        let position = rail_reference(&sample);
        let roll = cant_roll_rad(sample.cant_m);
        let bogie_index = if axles_per_bogie > 0 {
            (idx / axles_per_bogie).min(phys.bogie_count.saturating_sub(1))
        } else {
            0
        };
        axle_points.push((*offset, position));
        axles.push(AxlePlacement {
            offset_m: *offset,
            s_m,
            position,
            heading: sample.heading,
            roll_rad: roll,
            grade_percent: sample.grade_percent,
            curvature: sample.curvature,
            cant_m: sample.cant_m,
            bogie_index,
        });
    }

    // Axle fit fallback: a straight line through the axle rail points.
    let center_sample = track.sample(center_s_m);
    let tangent = Vec3::new(
        center_sample.heading.sin(),
        0.0,
        center_sample.heading.cos(),
    );
    let (mut position, mut direction) =
        fit_line(&axle_points).unwrap_or((rail_reference(&center_sample), tangent));
    if direction.length_squared() < 1e-10 || !direction.is_finite() {
        position = rail_reference(&center_sample);
        direction = tangent;
    }
    // The fit direction must point forward along increasing track distance.
    // Never assume the route runs towards +Z: a route heading with a negative
    // Z component would flip the car 180 degrees.
    if direction.dot(tangent) < 0.0 {
        direction = -direction;
    }
    let mut forward = direction.normalize_or_zero();
    if forward == Vec3::ZERO {
        forward = tangent;
    }
    let side_raw = Vec3::Y.cross(forward);
    let mut side = if side_raw.length_squared() > 1e-10 {
        side_raw.normalize()
    } else {
        Vec3::X
    };
    let mut up = forward.cross(side).normalize_or_zero();
    let cant_roll = if axles.is_empty() {
        cant_angle
    } else {
        axles.iter().map(|a| a.roll_rad).sum::<f32>() / axles.len() as f32
    };

    // Bogie frames fitted through their own axles.
    let mut bogies = Vec::new();
    let mut axle_idx = 0usize;
    for (b, off) in bogie_offsets.iter().enumerate() {
        let group: Vec<usize> = (axle_idx..(axle_idx + axles_per_bogie).min(axles.len()))
            .filter(|i| axles[*i].bogie_index == b)
            .collect();
        axle_idx += axles_per_bogie;
        let points: Vec<(f32, Vec3)> = group
            .iter()
            .map(|i| (axles[*i].offset_m, axles[*i].position))
            .collect();
        let (bpos0, bdir) = fit_line(&points).unwrap_or((position, forward));
        // The fitted line gives the point at the vehicle centre; evaluate it
        // at this bogie's own offset along the vehicle.
        let bpos = bpos0 + bdir * *off;
        let bfwd = if bdir.length_squared() < 1e-10 {
            forward
        } else {
            let n = bdir.normalize();
            if n.dot(forward) < 0.0 { -n } else { n }
        };
        let bside_raw = Vec3::Y.cross(bfwd);
        let mut bside = if bside_raw.length_squared() > 1e-10 {
            bside_raw.normalize()
        } else {
            side
        };
        let mut bup = bfwd.cross(bside).normalize_or_zero();
        let broll = if group.is_empty() {
            cant_roll
        } else {
            group.iter().map(|i| axles[*i].roll_rad).sum::<f32>() / group.len() as f32
        };
        if broll.abs() > 1e-9 {
            let bq = bevy::prelude::Quat::from_axis_angle(bfwd, -broll);
            bside = bq * bside;
            bup = bq * bup;
        }
        bogies.push(BogiePlacement {
            index: b,
            offset_m: *off,
            position: bpos,
            forward: bfwd,
            side: bside,
            up: bup,
            roll_rad: broll,
            axle_indices: group,
        });
    }
    // If there are fewer axle groups than bogies (single bogie stock), the
    // loop above gives one bogie frame; ensure at least one entry.
    if bogies.is_empty() {
        bogies.push(BogiePlacement {
            index: 0,
            offset_m: 0.0,
            position,
            forward,
            side,
            up,
            roll_rad: cant_roll,
            axle_indices: (0..axles.len()).collect(),
        });
    }

    // Body centre line: OpenRails fits the body through the bogie parts
    // (TrainCarPart.AddPartLocation with weight 1 per bogie, then
    // FindCenterLine), not directly through every axle.
    if bogies.len() >= 2 {
        let points: Vec<(f32, Vec3)> = bogies.iter().map(|b| (b.offset_m, b.position)).collect();
        if let Some((bpos, bdir)) = fit_line(&points) {
            if bdir.length_squared() > 1e-10 && bdir.is_finite() {
                let mut f = bdir.normalize();
                if f.dot(tangent) < 0.0 {
                    f = -f;
                }
                position = bpos;
                forward = f;
                let side_raw = Vec3::Y.cross(forward);
                if side_raw.length_squared() > 1e-10 {
                    side = side_raw.normalize();
                }
                up = forward.cross(side).normalize_or_zero();
            }
        }
    }

    let roll_rad = cant_roll + tilt_rad;
    // Superelevation and tilt roll the body about its forward axis.
    let roll_q = bevy::prelude::Quat::from_axis_angle(forward, -roll_rad);
    if roll_rad.abs() > 1e-9 {
        side = roll_q * side;
        up = roll_q * up;
    }
    let pitch_rad = forward.y.clamp(-1.0, 1.0).asin();
    let yaw_rad = forward.x.atan2(forward.z);
    let rise = forward.y;
    let elevation_percent = if rise.abs() < 0.9999 {
        100.0 * rise / (1.0 - rise * rise).sqrt()
    } else {
        0.0
    };

    CarFrame {
        center_s_m,
        position,
        forward,
        side,
        up,
        roll_rad,
        cant_rad: cant_roll,
        tilt_rad,
        pitch_rad,
        yaw_rad,
        curve_radius_m,
        curve_sign,
        cant_m,
        rise,
        elevation_percent,
        axles,
        bogies,
    }
}

impl CarFrame {
    /// World origin of the vehicle root on the rail top centre line.
    /// The fitted reference point is `REFERENCE_HEIGHT_M` above the rail
    /// top in world Y. Removing that vertical offset keeps the root exactly
    /// on the rail top, with no sideways drift on a canted track.
    pub fn root_origin(&self) -> Vec3 {
        self.position - Vec3::Y * REFERENCE_HEIGHT_M
    }

    /// Rotation quaternion for a body part: forward +Z, side +X, up +Y.
    pub fn body_rotation(&self) -> bevy::prelude::Quat {
        // Local XYZ = side, up, forward.
        let m = bevy::prelude::Mat4::from_cols(
            self.side.extend(0.0),
            self.up.extend(0.0),
            self.forward.extend(0.0),
            bevy::prelude::Vec4::W,
        );
        bevy::prelude::Quat::from_mat4(&m)
    }

    /// Rotation for a fit frame built from a direction and a parent roll.
    pub fn rotation_from(forward: Vec3, roll: f32) -> bevy::prelude::Quat {
        let forward = forward.normalize_or_zero();
        let forward = if forward == Vec3::ZERO {
            Vec3::Z
        } else {
            forward
        };
        let side = Vec3::Y.cross(forward).normalize_or_zero();
        let side = if side == Vec3::ZERO { Vec3::X } else { side };
        let up = forward.cross(side).normalize_or_zero();
        let base = bevy::prelude::Quat::from_mat4(&bevy::prelude::Mat4::from_cols(
            side.extend(0.0),
            up.extend(0.0),
            forward.extend(0.0),
            bevy::prelude::Vec4::W,
        ));
        // Roll about the local forward axis (local +Z).
        base * bevy::prelude::Quat::from_rotation_z(roll)
    }
}

/// Frame of a vehicle placed at rest on the track at `center_s_m`.
///
/// The height comes from the track rail top at the vehicle's axles through
/// `place_car`, never from the ballast bed, a shoulder or sampled ground.
/// The body follows only the rail cant (no ground and no neighbour tilt).
pub fn spawn_frame(phys: &VehiclePhysics, track: &TrackPath, center_s_m: f32) -> CarFrame {
    let mut tilt_state = 0.0;
    place_car(phys, track, center_s_m, 0.0, 1.0, 0.0, &mut tilt_state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::VehiclePhysics;

    fn synthetic_track() -> TrackPath {
        TrackPath::from_parts(
            "physics-test".to_string(),
            "synthetic".to_string(),
            vec![
                ("level".to_string(), 100.0, 0.0, 0.0),
                ("climb".to_string(), 800.0, 0.0, 1.8),
                ("descent".to_string(), 1100.0, 0.0, -1.5),
                ("curve".to_string(), 700.0, 1.0 / 480.0, 0.0),
            ],
        )
        .unwrap()
    }

    fn coach_physics() -> VehiclePhysics {
        let mut p = VehiclePhysics::default_vehicle(23.0);
        p.bogie_centre_length_m = 17.0;
        p.axle_offsets_m = vec![-9.75, -7.25, 7.25, 9.75];
        p.wagon_type = WagonType::Passenger;
        p.rigid_wheelbase_m = 2.5;
        p
    }

    #[test]
    fn pitch_and_bogie_heights_on_grade() {
        let track = synthetic_track();
        let p = coach_physics();
        let mut tilt = 0.0;
        // Centre in the middle of the +1.8% climb (between 200 m and 800 m).
        let frame = place_car(&p, &track, 500.0, 20.0, 1.0, 0.01, &mut tilt);
        let deg = frame.pitch_rad.to_degrees();
        assert!((deg - 1.031).abs() < 0.002, "pitch deg {deg}");
        let front = &frame.axles[frame.axles.len() - 1];
        let rear = &frame.axles[0];
        let diff = front.position.y - rear.position.y;
        // Outer axles span 19.5 m; bogie centres span 17.0 m. Use bogie fit.
        let b0 = &frame.bogies[0];
        let b1 = &frame.bogies[1];
        let bogie_diff = b1.position.y - b0.position.y;
        assert!(
            (bogie_diff - 0.306).abs() < 0.001,
            "bogie diff {bogie_diff} (outer diff {diff})"
        );

        // -1.5% descent around s = 1200 m (800..1900 m).
        let mut tilt = 0.0;
        let down = place_car(&p, &track, 1200.0, 20.0, 1.0, 0.01, &mut tilt);
        let deg = down.pitch_rad.to_degrees();
        assert!((deg + 0.859).abs() < 0.002, "descent pitch {deg}");
    }

    #[test]
    fn every_axle_sits_on_the_rail_reference_including_crests() {
        let track = synthetic_track();
        let p = coach_physics();
        let mut tilt = 0.0;
        for center_s in [100.0, 850.0, 950.0, 1000.0, 1700.0, 1850.0, 1900.0] {
            let frame = place_car(&p, &track, center_s, 20.0, 1.0, 0.01, &mut tilt);
            for axle in &frame.axles {
                let sample = track.sample(axle.s_m);
                let expected = sample.position.y + REFERENCE_HEIGHT_M;
                assert!(
                    (axle.position.y - expected).abs() < 0.001,
                    "axle {} at {}: {} vs {}",
                    axle.offset_m,
                    axle.s_m,
                    axle.position.y,
                    expected
                );
            }
        }
    }

    #[test]
    fn curve_follows_chord_and_axles_stay_on_curve() {
        let track = synthetic_track();
        let p = coach_physics();
        let mut tilt = 0.0;
        // Curve starts at 2000 m and runs to 2700 m, radius 480 m.
        let center_s = 2350.0;
        let frame = place_car(&p, &track, center_s, 15.0, 1.0, 0.01, &mut tilt);
        assert!((frame.curve_radius_m - 480.0).abs() < 1.0);
        // Body forward follows the chord between the two bogie rail points.
        let b0 = &frame.bogies[0];
        let b1 = &frame.bogies[1];
        let chord = (b1.position - b0.position).normalize();
        let dot = chord.dot(frame.forward);
        assert!(dot > 0.9999, "chord alignment {dot}");
        // Every axle lies on the curve: its fitted height matches the track.
        for axle in &frame.axles {
            let sample = track.sample(axle.s_m);
            assert!((axle.position.y - (sample.position.y + REFERENCE_HEIGHT_M)).abs() < 0.001);
        }
        // No NaN at the track ends.
        let mut tilt = 0.0;
        for s in [-50.0, 0.0, track.length, track.length + 100.0] {
            let f = place_car(&p, &track, s, 0.0, 1.0, 0.01, &mut tilt);
            assert!(f.position.is_finite() && f.forward.is_finite());
        }
    }

    #[test]
    fn spawn_height_is_the_rail_top_and_not_the_bed_or_ground() {
        use crate::openworld::track_look::RAIL_TOP_ABOVE_BED_M;
        use crate::openworld::world::BALLAST_DEPTH_M;
        let track = TrackPath::from_parts(
            "spawn-height".to_string(),
            "synthetic".to_string(),
            vec![("level".to_string(), 500.0, 0.0, 0.0)],
        )
        .unwrap();
        let p = coach_physics();
        let frame = spawn_frame(&p, &track, 250.0);
        let root = frame.root_origin();
        let rail_top = track.rail_top(250.0);
        assert!(
            (root.y - rail_top.y).abs() < 1e-4,
            "root y {} vs rail top {}",
            root.y,
            rail_top.y
        );
        // The ballast top and the shoulder foot are lower surfaces.
        let ballast_top = rail_top.y - BALLAST_DEPTH_M;
        let shoulder_foot = rail_top.y - RAIL_TOP_ABOVE_BED_M;
        assert!(
            root.y > ballast_top + 0.25,
            "train must not sit on the ballast"
        );
        assert!(
            root.y > shoulder_foot + 0.75,
            "train must not sit on the bed"
        );
        assert!((root.x - rail_top.x).abs() < 1e-4 && (root.z - rail_top.z).abs() < 1e-4);
    }

    #[test]
    fn spawn_body_tilt_follows_the_rail_cant_only() {
        let mut track = TrackPath::from_parts(
            "spawn-cant".to_string(),
            "synthetic".to_string(),
            vec![("level".to_string(), 500.0, 0.0, 0.0)],
        )
        .unwrap();
        let p = coach_physics();
        let flat = spawn_frame(&p, &track, 250.0);
        assert!(flat.roll_rad.abs() < 1e-6, "flat rail has no roll");
        track.set_constant_cant(0.05);
        let frame = spawn_frame(&p, &track, 250.0);
        let expected = cant_roll_rad(0.05);
        assert!(
            (frame.roll_rad - expected).abs() < 1e-6,
            "roll {} vs cant angle {}",
            frame.roll_rad,
            expected
        );
        assert!((frame.cant_rad - expected).abs() < 1e-6);
        // The root stays exactly on the rail top centre line under cant.
        let rail_top = track.rail_top(250.0);
        let root = frame.root_origin();
        assert!(
            (root.y - rail_top.y).abs() < 1e-4,
            "root y {} vs {}",
            root.y,
            rail_top.y
        );
        assert!(
            (root.x - rail_top.x).abs() < 1e-4,
            "root x {} vs {}",
            root.x,
            rail_top.x
        );
        // A gradient changes pitch, never the cant roll.
        let mut grade = TrackPath::from_parts(
            "spawn-grade".to_string(),
            "synthetic".to_string(),
            vec![("climb".to_string(), 500.0, 0.0, 1.8)],
        )
        .unwrap();
        grade.set_constant_cant(0.05);
        let on_grade = spawn_frame(&p, &grade, 250.0);
        assert!((on_grade.roll_rad - expected).abs() < 1e-6);
        assert!(
            on_grade.pitch_rad.abs() > 0.01,
            "pitch follows the rail grade"
        );
    }

    #[test]
    fn spawn_on_one_of_two_shared_bed_tracks_uses_that_tracks_rails() {
        let track_a = TrackPath::from_parts(
            "shared-bed-a".to_string(),
            "synthetic".to_string(),
            vec![("straight".to_string(), 300.0, 0.0, 0.0)],
        )
        .unwrap();
        let mut track_b = track_a.clone();
        track_b.use_alignment_polyline(&[
            (0.0, Vec3::new(4.0, 1.25, 0.0), 0.0, 0.0, 0.0),
            (300.0, Vec3::new(4.0, 1.25, 300.0), 0.0, 0.0, 0.0),
        ]);
        let p = coach_physics();
        let a = spawn_frame(&p, &track_a, 150.0).root_origin();
        let b = spawn_frame(&p, &track_b, 150.0).root_origin();
        assert!((a.x - 0.0).abs() < 1e-4 && (a.y - 0.0).abs() < 1e-4);
        assert!(
            (b.x - 4.0).abs() < 1e-4,
            "train must sit on track B rails, not between tracks: {}",
            b.x
        );
        assert!((b.y - 1.25).abs() < 1e-4, "track B rail top: {}", b.y);
        assert!((a.z - 150.0).abs() < 1e-4 && (b.z - 150.0).abs() < 1e-4);
        assert!((b.x - 2.0).abs() > 1.0, "not midway between the two tracks");
    }

    #[test]
    fn spawn_at_a_dead_end_sits_level_on_the_rail_top() {
        let track = TrackPath::from_parts(
            "dead-end".to_string(),
            "synthetic".to_string(),
            vec![("siding".to_string(), 300.0, 0.0, 0.0)],
        )
        .unwrap();
        let p = coach_physics();
        let center_s = track.length - p.length_m * 0.5;
        let frame = spawn_frame(&p, &track, center_s);
        let root = frame.root_origin();
        let rail_top = track.rail_top(center_s);
        assert!(
            frame.roll_rad.abs() < 1e-6,
            "dead end must sit level: {}",
            frame.roll_rad
        );
        assert!(frame.side.y.abs() < 1e-5, "no roll at dead end");
        assert!(frame.up.y > 0.9999, "body up stays level at dead end");
        assert!((root.y - rail_top.y).abs() < 1e-4);
        assert!((root.x - rail_top.x).abs() < 1e-4);
        // Just inside the end with the front bogie at the buffer stop.
        let near_end = spawn_frame(&p, &track, track.length - 8.5);
        assert!(near_end.roll_rad.abs() < 1e-6);
        assert!((near_end.root_origin().y - track.rail_top(track.length - 8.5).y).abs() < 0.01);
    }

    #[test]
    fn cant_rolls_body_and_tilt_matches_openrails() {
        let mut track = synthetic_track();
        let p = coach_physics();
        let mut tilt = 0.0;
        // First test cant via the pure angle helper.
        let cant_deg = cant_roll_rad(0.05).to_degrees();
        assert!((cant_deg - 1.997).abs() < 0.005, "cant deg {cant_deg}");
        assert_eq!(cant_roll_rad(0.0), 0.0);

        // Tilting stock, no cant, R 480 m.
        let mut tilting = coach_physics();
        tilting.tilting = true;
        let min_speed = 50.0 / 3.6;
        let d49 = tilt_demand_rad(&tilting, 49.0 / 3.6, 480.0, 0.0, 1.0, 1.0);
        assert_eq!(d49, 0.0);
        let d50 = tilt_demand_rad(&tilting, 50.1 / 3.6, 480.0, 0.0, 1.0, 1.0);
        assert!(
            (d50.to_degrees() - 2.35).abs() < 0.02,
            "50.1 km/h demand {}",
            d50.to_degrees()
        );
        let d100 = tilt_demand_rad(&tilting, 100.0 / 3.6, 480.0, 0.0, 1.0, 1.0);
        assert!((d100.to_degrees() - 8.0).abs() < 0.001);
        // Smoothing over 1 s in 60 steps.
        let mut state = 0.0;
        for _ in 0..60 {
            update_tilt(
                &tilting,
                &mut state,
                100.0 / 3.6,
                480.0,
                0.0,
                1.0,
                1.0,
                1.0 / 60.0,
            );
        }
        let expected = 8.0 * (1.0 - (-1.0_f32).exp());
        assert!(
            (state.to_degrees() - expected).abs() < 0.05,
            "tilt after 1s {} vs {}",
            state.to_degrees(),
            expected
        );
        // Straight track and non-tilting cars have zero tilt.
        let mut state = 0.0;
        update_tilt(&tilting, &mut state, 30.0, 0.0, 0.0, 0.0, 1.0, 0.1);
        assert_eq!(state, 0.0);
        let mut normal_state = 0.0;
        update_tilt(&p, &mut normal_state, 30.0, 480.0, 0.0, 1.0, 1.0, 0.1);
        assert_eq!(normal_state, 0.0);

        // Apply cant to a synthetic track sample through place_car.
        // Track sample cant is zero on RON routes; test the helper above and
        // the roll combination with a body frame.
        let mut tilt = 0.0;
        let frame = place_car(&p, &track, 2350.0, 20.0, 1.0, 0.01, &mut tilt);
        assert!(frame.roll_rad.abs() < 1e-6, "no cant means no roll");
        let _ = min_speed;
    }
}
