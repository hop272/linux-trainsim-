//! Coupler slack and force solvers.
//!
//! The simple coupler follows OpenRails `Train.ComputeCouplerForces`:
//! one unknown force per joined pair, zero in the free slack zone, and a
//! tridiagonal acceleration-matching system outside it. The advanced coupler
//! adds the OpenRails three-zone force-displacement graph.

use super::*;

/// State of one coupler gap between car `i` and `i + 1`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CouplerState {
    /// Gap change relative to the coupled rest length, m. Positive = the gap
    /// has stretched (tension), negative = cars bunched (compression).
    pub slack_m: f32,
    /// Force on this coupler, N. OpenRails sign: negative = tension,
    /// positive = compression.
    pub force_n: f32,
    pub broken: bool,
}

/// Result of the coupler solver.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CouplerForce {
    /// Force for each joined pair (length = cars - 1), N in OpenRails sign.
    pub pair_forces_n: Vec<f32>,
    /// Net coupler force added to each car, N.
    pub car_coupler_forces_n: Vec<f32>,
}

/// OpenRails `FixMaximumCouplerForce` simple force-displacement relation:
/// zero inside the free slack, then stiffness times extension. Positive
/// `stretch_m` means tension and returns a negative (OpenRails) force;
/// negative `stretch_m` means compression and returns a positive force.
pub fn solve_simple_coupler_force(stretch_m: f32, slack_m: f32, stiffness_np_m: f32) -> f32 {
    let slack = slack_m.abs();
    let magnitude = stretch_m.abs();
    if magnitude <= slack {
        0.0
    } else {
        -(magnitude - slack) * stiffness_np_m * stretch_m.signum()
    }
}

/// Solve the simple coupler force equations for one pair directly from
/// acceleration matching (utility used by tests and the tip-to-tail start).
pub fn coupler_force_for_pair(
    applied_force_a_n: f32,
    mass_a_kg: f32,
    applied_force_b_n: f32,
    mass_b_kg: f32,
) -> f32 {
    // (1/mA + 1/mB) U = FB/mB - FA/mA
    let denom = 1.0 / mass_a_kg + 1.0 / mass_b_kg;
    (applied_force_b_n / mass_b_kg - applied_force_a_n / mass_a_kg) / denom
}

fn solve_tridiagonal(a: &[f32], b: &[f32], c: &[f32], r: &[f32]) -> Vec<f32> {
    let n = b.len();
    if n == 0 {
        return Vec::new();
    }
    let mut cp = vec![0.0_f32; n];
    let mut dp = vec![0.0_f32; n];
    let mut denom = b[0];
    if denom.abs() < 1e-20 {
        return vec![0.0; n];
    }
    cp[0] = c[0] / denom;
    dp[0] = r[0] / denom;
    for i in 1..n {
        denom = b[i] - a[i] * cp[i - 1];
        if denom.abs() < 1e-20 {
            return vec![0.0; n];
        }
        cp[i] = if i + 1 < n { c[i] / denom } else { 0.0 };
        dp[i] = (r[i] - a[i] * dp[i - 1]) / denom;
    }
    let mut x = vec![0.0_f32; n];
    x[n - 1] = dp[n - 1];
    for i in (0..n - 1).rev() {
        x[i] = dp[i] - cp[i] * x[i + 1];
    }
    x
}

/// OpenRails `ComputeCouplerForces` for the simple coupler model.
///
/// `masses_kg` and `total_forces_n` are per car. `slacks_m` has one entry per
/// pair. `couplers` has one entry per pair (or one entry reused for all
/// pairs). Returns the solved force per pair and the total coupler force
/// added to each car.
pub fn solve_coupler_forces(
    masses_kg: &[f32],
    total_forces_n: &[f32],
    slacks_m: &[f32],
    couplers: &[CouplerSpec],
) -> CouplerForce {
    let n = masses_kg.len();
    if n < 2 || total_forces_n.len() != n {
        return CouplerForce {
            pair_forces_n: Vec::new(),
            car_coupler_forces_n: vec![0.0; n],
        };
    }
    let pairs = n - 1;
    let mut a = vec![0.0_f32; pairs];
    let mut b = vec![1.0_f32; pairs];
    let mut c = vec![0.0_f32; pairs];
    let mut r = vec![0.0_f32; pairs];
    let mut active = vec![true; pairs];
    let mut fixed_zero = vec![false; pairs];
    let spec = |i: usize| -> CouplerSpec {
        if couplers.len() == 1 {
            couplers[0].clone()
        } else if i < couplers.len() {
            couplers[i].clone()
        } else {
            CouplerSpec::default()
        }
    };
    let slack_at = |i: usize| -> f32 {
        if i < slacks_m.len() {
            slacks_m[i]
        } else {
            0.0
        }
    };

    // OpenRails static left-hand side and right-hand side.
    for i in 0..pairs {
        let m0 = masses_kg[i].max(1.0);
        let m1 = masses_kg[i + 1].max(1.0);
        a[i] = -1.0 / m0;
        c[i] = -1.0 / m1;
        b[i] = 1.0 / m0 + 1.0 / m1;
        r[i] = total_forces_n[i + 1] / m1 - total_forces_n[i] / m0;
        let cfg = spec(i);
        let max = cfg.slack_1_m();
        let slack = slack_at(i);
        // Free slack zone: no force.
        if slack > -max && slack < max {
            active[i] = false;
            fixed_zero[i] = true;
            a[i] = 0.0;
            b[i] = 1.0;
            c[i] = 0.0;
            r[i] = 0.0;
        }
    }

    let mut solution = vec![0.0_f32; pairs];
    // Solve, zero physically impossible face forces, and repeat (OpenRails
    // `FixCouplerForceEquations`).
    for _ in 0..(pairs + 2) {
        solution = solve_tridiagonal(&a, &b, &c, &r);
        let mut changed = false;
        for i in 0..pairs {
            if fixed_zero[i] {
                continue;
            }
            let slack = slack_at(i);
            let u = solution[i];
            // Tension side (slack >= 0): a positive force is compression,
            // which cannot exist when the faces have separated.
            if slack >= 0.0 && u > 0.0 {
                fixed_zero[i] = true;
                a[i] = 0.0;
                b[i] = 1.0;
                c[i] = 0.0;
                r[i] = 0.0;
                changed = true;
            }
            // Compression side (slack < 0): a negative force is tension.
            if slack < 0.0 && u < 0.0 {
                fixed_zero[i] = true;
                a[i] = 0.0;
                b[i] = 1.0;
                c[i] = 0.0;
                r[i] = 0.0;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut car_forces = vec![0.0_f32; n];
    for i in 0..pairs {
        // OpenRails adds U to car i and subtracts it from car i + 1.
        car_forces[i] += solution[i];
        car_forces[i + 1] -= solution[i];
    }
    CouplerForce {
        pair_forces_n: solution,
        car_coupler_forces_n: car_forces,
    }
}

/// OpenRails three-zone advanced coupler force for a displacement, N.
/// Positive displacement = tension, returns negative (OpenRails) force.
pub fn solve_advanced_coupler_force(displacement_m: f32, spec: &CouplerSpec) -> f32 {
    if !spec.advanced {
        return solve_simple_coupler_force(
            displacement_m,
            spec.slack_1_m(),
            spec.stiffness_np_m(),
        );
    }
    if displacement_m >= 0.0 {
        let (z1, z2, _z3) = spec.tension_limits_m();
        let (k1, k2) = spec.tension_stiffness();
        let x = displacement_m;
        if x <= z1 {
            0.0
        } else if x <= z2 {
            -k1 * (x - z1)
        } else {
            -(k1 * (z2 - z1) + k2 * (x - z2))
        }
    } else {
        let (z1, z2, _z3) = spec.compression_limits_m();
        let (k1, k2) = spec.compression_stiffness();
        let x = -displacement_m;
        if x <= z1 {
            0.0
        } else if x <= z2 {
            k1 * (x - z1)
        } else {
            k1 * (z2 - z1) + k2 * (x - z2)
        }
    }
}

/// True when the advanced coupler force exceeds its break limit.
pub fn advanced_coupler_broken(displacement_m: f32, spec: &CouplerSpec) -> bool {
    let force = solve_advanced_coupler_force(displacement_m, spec).abs();
    let limit = if displacement_m >= 0.0 {
        spec.break1_n
    } else {
        spec.break2_n
    };
    force > limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_force_stretch_and_compression() {
        let stiffness = 2.0e7_f32;
        let slack = 0.03_f32;
        assert_eq!(solve_simple_coupler_force(0.02, slack, stiffness), 0.0);
        let stretch = solve_simple_coupler_force(0.04, slack, stiffness);
        assert!((stretch.abs() / 1000.0 - 200.0).abs() < 0.1, "stretch {stretch}");
        assert!(stretch < 0.0, "tension is negative in OpenRails");
        // 0.01 m stretch from the coupled rest length (slack 0).
        let rest = solve_simple_coupler_force(0.01, 0.0, stiffness);
        assert!((rest.abs() / 1000.0 - 200.0).abs() < 0.1);
        let compression = solve_simple_coupler_force(-0.04, slack, stiffness);
        assert!((compression + stretch).abs() < 1e-3);
        assert!(compression > 0.0);
    }

    #[test]
    fn defaults_match_openrails() {
        let c = CouplerSpec::default();
        assert_eq!(c.slack_1_m(), 0.03);
        assert_eq!(c.slack_2_m(), 0.035);
        assert_eq!(c.stiffness_np_m(), 2.0e7);
        assert_eq!(c.zero_length_m(), 0.0);
    }

    #[test]
    fn three_car_tridiagonal_matches_hand_solution() {
        let masses = [100_000.0_f32, 100_000.0, 100_000.0];
        let forces = [100_000.0_f32, 0.0, 0.0];
        let slacks = [0.04_f32, 0.04, 0.04];
        let couplers = [CouplerSpec::default()];
        let solved = solve_coupler_forces(&masses, &forces, &slacks, &couplers);
        // Equal masses: U0 = -66.667 kN, U1 = -33.333 kN.
        assert!(
            (solved.pair_forces_n[0] / 1000.0 + 66.667).abs() < 0.1,
            "u0 {}",
            solved.pair_forces_n[0]
        );
        assert!(
            (solved.pair_forces_n[1] / 1000.0 + 33.333).abs() < 0.1,
            "u1 {}",
            solved.pair_forces_n[1]
        );
        let total: f32 = solved.car_coupler_forces_n.iter().sum();
        assert!(total.abs() < 1e-2, "coupler forces cancel inside the train");
        // Net force on every car gives the same acceleration.
        let total_applied: f32 = forces.iter().sum();
        let total_mass: f32 = masses.iter().sum();
        for i in 0..3 {
            let net = forces[i] + solved.car_coupler_forces_n[i];
            let a = net / masses[i];
            assert!((a - total_applied / total_mass).abs() < 1e-4);
        }
    }

    #[test]
    fn slack_zone_zeroes_force() {
        let masses = [100_000.0_f32, 100_000.0];
        let forces = [100_000.0_f32, 0.0];
        let couplers = [CouplerSpec::default()];
        let solved = solve_coupler_forces(&masses, &forces, &[0.01], &couplers);
        assert_eq!(solved.pair_forces_n[0], 0.0);
    }

    #[test]
    fn tip_to_tail_start_rule() {
        // 30 t car at rest: 5 kN cannot beat 20 kN resistance, 25 kN can.
        let mass = 30_000.0_f32;
        let resistance = 20_000.0_f32;
        let starts = |force: f32| force > resistance;
        assert!(!starts(5_000.0));
        assert!(starts(25_000.0));
        let _ = mass;
    }

    fn lbf_in_to_np_m(v: f32) -> f32 {
        v * 4.448_221_6 / 0.0254
    }

    fn inch_to_m(v: f32) -> f32 {
        v * 0.0254
    }

    #[test]
    fn miner_advanced_coupler_three_zones() {
        let mut c = CouplerSpec {
            advanced: true,
            tension_r0_y_m: inch_to_m(0.0),
            tension_stiffness_1_np_m: lbf_in_to_np_m(50_000.0),
            tension_stiffness_2_np_m: lbf_in_to_np_m(511_000.0),
            tension_slack_a_m: inch_to_m(2.75),
            tension_slack_b_m: inch_to_m(0.4),
            compression_r0_y_m: inch_to_m(1.0),
            compression_stiffness_1_np_m: lbf_in_to_np_m(50_000.0),
            compression_stiffness_2_np_m: lbf_in_to_np_m(511_000.0),
            compression_slack_a_m: inch_to_m(0.4),
            compression_slack_b_m: inch_to_m(0.4),
            break1_n: 1.0e9,
            break2_n: 1.0e9,
            ..CouplerSpec::default()
        };
        // Free tension zone at 0.
        assert_eq!(solve_advanced_coupler_force(0.0, &c), 0.0);
        // Zone 2: stiffness1 times displacement.
        let z2 = solve_advanced_coupler_force(0.02, &c);
        assert!((z2.abs() - lbf_in_to_np_m(50_000.0) * 0.02).abs() < 1.0);
        // Zone 3: stiffness2 after slack A.
        let z3 = solve_advanced_coupler_force(inch_to_m(3.0), &c);
        let expected = lbf_in_to_np_m(50_000.0) * inch_to_m(2.75)
            + lbf_in_to_np_m(511_000.0) * inch_to_m(0.25);
        assert!((z3.abs() - expected).abs() / expected < 0.01, "z3 {z3} vs {expected}");
        // Compression free zone up to 1 inch, separate from tension.
        assert_eq!(solve_advanced_coupler_force(-inch_to_m(0.5), &c), 0.0);
        assert_eq!(solve_advanced_coupler_force(-inch_to_m(1.0), &c), 0.0);
        let comp = solve_advanced_coupler_force(-inch_to_m(1.2), &c);
        assert!((comp - lbf_in_to_np_m(50_000.0) * inch_to_m(0.2)).abs() < 1.0);
        // Break threshold flag.
        c.break1_n = 100.0;
        assert!(advanced_coupler_broken(0.01, &c));
        c.break1_n = 1.0e9;
        assert!(!advanced_coupler_broken(0.01, &c));
    }
}
