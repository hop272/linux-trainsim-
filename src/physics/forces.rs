//! Per-car gravity, Davis/starting resistance and curve resistance.

use super::*;

/// OpenRails `CalcDavisAValue`: Davis A in Newtons from bearing type,
/// mass and axle count (internal imperial formula converted to SI).
pub fn davis_a_value(bearing: BearingType, mass_kg: f32, axles: usize) -> f32 {
    let mut c_t = 1.5_f32;
    let mut c_n = 20.0_f32;
    match bearing {
        BearingType::Grease | BearingType::Friction => {
            if kg_to_us_tons(mass_kg) / (axles.max(1) as f32) < 5.0 {
                c_t = 9.4 * kg_to_us_tons(mass_kg).sqrt();
                c_n = 12.5;
            } else {
                c_t = 1.3;
                c_n = 29.0;
            }
        }
        BearingType::Roller => {
            c_t = 1.5;
            c_n = 18.0;
        }
        BearingType::Low => {
            c_t = 1.5;
            c_n = 11.0;
        }
    }
    lbf_to_n(c_t * kg_to_us_tons(mass_kg) + c_n * axles as f32)
}

/// OpenRails `CalcDavisBValue`: Davis B in N/(m/s).
pub fn davis_b_value(bearing: BearingType, mass_kg: f32, axles: usize, kind: WagonType) -> f32 {
    let mut c_t = 0.03_f32;
    match bearing {
        BearingType::Grease | BearingType::Friction => {
            if kg_to_us_tons(mass_kg) / (axles.max(1) as f32) < 5.0 {
                c_t = 0.009;
            } else {
                c_t = match kind {
                    WagonType::Tender | WagonType::Freight => 0.045,
                    WagonType::Engine | WagonType::Passenger => 0.03,
                };
            }
        }
        BearingType::Roller => {
            c_t = match kind {
                WagonType::Tender | WagonType::Freight => 0.03,
                WagonType::Engine | WagonType::Passenger => 0.02,
            };
        }
        BearingType::Low => {
            c_t = match kind {
                WagonType::Tender | WagonType::Freight => 0.02,
                WagonType::Engine | WagonType::Passenger => 0.015,
            };
        }
    }
    // lbf / mph -> N / (m/s)
    let factor = 4.448_221_6 / MPS_PER_MPH;
    c_t * kg_to_us_tons(mass_kg) * factor
}

/// Gravity force along the track: `Mass * g * rise`, where `rise` is the
/// vertical component of the vehicle forward vector. Positive = uphill.
pub fn gravity_force_n(phys: &VehiclePhysics, forward_y: f32) -> f32 {
    let rise = forward_y.clamp(-1.0, 1.0);
    phys.mass_kg * GRAVITY * rise
}

fn temp_start_factor(temp_c: f32) -> f32 {
    // OpenRails: 1.2 at -10 C, 1.0 at 25 C, linear between.
    const GRAD: f32 = -0.008_571_428_571_428_6;
    const INTERSECT: f32 = 1.214_285_714_285_7;
    if temp_c < -10.0 {
        1.2
    } else if temp_c > 25.0 {
        1.0
    } else {
        GRAD * temp_c + INTERSECT
    }
}

fn temp_running_factor(temp_c: f32) -> f32 {
    const GRAD: f32 = -0.008_571_428_571_428_6;
    const INTERSECT: f32 = 1.214_285_714_285_7;
    if temp_c < -10.0 {
        1.3
    } else if temp_c > 25.0 {
        1.0
    } else {
        GRAD * temp_c + INTERSECT
    }
}

/// Bearing internal starting friction per UK ton, in Newtons, at a
/// temperature from -10 C to 25 C (OpenRails Davis low-speed formula).
fn internal_start_friction(bearing: BearingType, temp_c: f32, wheel_radius_m: f32) -> f32 {
    let wheel_factor = if wheel_radius_m > 0.0 {
        wheel_radius_m / WHEEL_RADIUS_M
    } else {
        1.0
    };
    let (low_lbf, high_lbf) = match bearing {
        BearingType::Low => (7.5, 2.5),
        BearingType::Roller => (12.0, 4.5),
        BearingType::Grease => (45.0, 30.0),
        BearingType::Friction => (30.0, 20.0),
    };
    let low = lbf_to_n(low_lbf) * wheel_factor;
    let high = lbf_to_n(high_lbf) * wheel_factor;
    if temp_c < -10.0 {
        low
    } else if temp_c > 25.0 {
        high
    } else {
        let grad = (low - high) / (-10.0 - 25.0);
        let intersect = low - grad * -10.0;
        grad * temp_c + intersect
    }
}

/// OpenRails legacy MSTS `Friction` block recovery from
/// `MSTSWagon.UpdateTrainBaseResistance_ORTS`: fits Davis A/B/C over
/// V2..80 mph and computes `Friction0N` at 0.25 mph for standstill.
/// Returns `(standstill_friction_n, davis_a_n, davis_b_n_per_ms, davis_c_n_per_ms2)`.
pub fn openrails_legacy_friction(
    friction_c1: f32,
    friction_e1: f32,
    friction_v2_mps: f32,
    friction_c2: f32,
    friction_e2: f32,
) -> Option<(f32, f32, f32, f32)> {
    if !(friction_v2_mps >= 0.0 && friction_v2_mps <= 4.4407) {
        return None;
    }
    if friction_c1 <= 0.0
        || !friction_c1.is_finite()
        || !friction_e1.is_finite()
        || friction_c2 < 0.0
        || !friction_c2.is_finite()
        || !friction_e2.is_finite()
    {
        return None;
    }
    let mps1 = friction_v2_mps;
    let mps2 = 80.0_f32 * 0.44704;
    let s = mps2 - mps1;
    if s <= 0.0 {
        return None;
    }
    let mut x1 = mps1 * mps1;
    let mut x2 = mps2 * mps2;
    let sx = (x2 - x1) / 2.0;
    let mut y1;
    let mut y2;
    let y0 = friction_c1 * mps1.powf(friction_e1) + friction_c2 * mps1;
    if friction_c2 == 0.0 {
        y1 = 0.0;
        y2 = 0.0;
    } else {
        y1 = friction_c2 * mps1.powf(friction_e2) * mps1;
        y2 = friction_c2 * mps2.powf(friction_e2) * mps2;
    }
    let sy = y0 * (mps2 - mps1) + (y2 - y1) / (1.0 + friction_e2);
    y1 *= mps1;
    y2 *= mps2;
    let syx = y0 * (x2 - x1) / 2.0 + (y2 - y1) / (2.0 + friction_e2);
    x1 *= mps1;
    x2 *= mps2;
    let sx2 = (x2 - x1) / 3.0;
    y1 *= mps1;
    y2 *= mps2;
    let syx2 = y0 * (x2 - x1) / 3.0 + (y2 - y1) / (3.0 + friction_e2);
    x1 *= mps1;
    x2 *= mps2;
    let sx3 = (x2 - x1) / 4.0;
    x1 *= mps1;
    x2 *= mps2;
    let sx4 = (x2 - x1) / 5.0;
    let s1 = syx - sy * sx / s;
    let s2 = sx * sx2 / s - sx3;
    let s3 = sx2 - sx * sx / s;
    let s4 = syx2 - sy * sx2 / s;
    let s5 = sx2 * sx2 / s - sx4;
    let s6 = sx3 - sx * sx2 / s;
    let den = s3 * s5 - s2 * s6;
    if den.abs() < 1e-12 {
        return None;
    }
    let davis_c = (s1 * s6 - s3 * s4) / den;
    let davis_b = (s1 + davis_c * s2) / s3;
    let davis_a = (sy - davis_b * sx - davis_c * sx2) / s;
    let mut standstill = friction_c1;
    if friction_e1 < 0.0 {
        standstill *= (0.0025_f32 * 0.44704).powf(friction_e1);
    }
    if !standstill.is_finite()
        || !davis_a.is_finite()
        || !davis_b.is_finite()
        || !davis_c.is_finite()
    {
        return None;
    }
    Some((standstill, davis_a, davis_b, davis_c))
}

/// Starting track resistance from axle load (OpenRails `StartFrictionTrackN`).
fn track_start_friction(axle_load_kg: f32) -> f32 {
    let low_load_kg = 5.0 * KG_PER_UK_TON;
    let high_load_kg = 26.0 * KG_PER_UK_TON;
    let low_grade = 800.0_f32;
    let high_grade = 400.0_f32;
    let grad = (low_grade - high_grade) / (low_load_kg - high_load_kg);
    let intersect = low_grade - grad * low_load_kg;
    let grade = (grad * axle_load_kg + intersect).max(100.0);
    lbf_to_n(1120.0 * (1.0 / grade) * kg_to_uk_tons(axle_load_kg))
}

/// OpenRails starting friction `Friction0N` from bearing, axle load and
/// temperature, without the Davis floor.
fn davis_start_friction_n(phys: &VehiclePhysics, temp_c: f32) -> f32 {
    let internal = internal_start_friction(phys.bearing_type, temp_c, phys.wheel_radius_m);
    let axle_load = phys.axle_load_kg();
    kg_to_uk_tons(phys.mass_kg) * internal + track_start_friction(axle_load)
}

/// High-speed Davis resistance at absolute speed `v`, N.
pub fn davis_high_speed_n(phys: &VehiclePhysics, v_mps: f32, temp_c: f32) -> f32 {
    let a = phys.davis_a_n * temp_running_factor(temp_c);
    a + v_mps * (phys.davis_b_n_per_ms + v_mps * phys.davis_c_n_per_ms2)
}

/// Straight-track resistance (Davis/starting friction), N. Always >= 0.
///
/// Default OpenRails behaviour: below the merge speed (default 5 mph) the
/// resistance falls linearly from the starting friction to the Davis curve;
/// above it, the Davis formula applies. `temp_c` is the wheel bearing
/// temperature (use ambient temperature while stopped).
pub fn resistance_n(phys: &VehiclePhysics, speed_mps: f32, temp_c: f32) -> f32 {
    let v = speed_mps.abs();
    let merge = if phys.merge_speed_mps > 0.0 {
        phys.merge_speed_mps
    } else {
        5.0 * MPS_PER_MPH
    };
    let run_factor = temp_running_factor(temp_c);
    let merge_friction = phys.davis_a_n * run_factor
        + merge * (phys.davis_b_n_per_ms + merge * phys.davis_c_n_per_ms2);
    let zero_friction = if phys.standstill_friction_n > 0.0 {
        phys.standstill_friction_n * temp_start_factor(temp_c)
    } else {
        let base = davis_start_friction_n(phys, temp_c);
        let davis_zero = phys.davis_a_n * run_factor;
        if base < davis_zero {
            davis_zero * 1.2
        } else {
            base
        }
    };
    if v < merge {
        (1.0 - v / merge) * (zero_friction - merge_friction) + merge_friction
    } else {
        davis_high_speed_n(phys, v, temp_c)
    }
}

/// OpenRails `UpdateCurveForce`: base plus speed term, N. `radius_m` is 0 on
/// straight track; `cant_m` is the superelevation; `wagon_friction` is
/// `Train.WagonCoefficientFriction` (default 0.35 in dry weather).
pub fn curve_resistance_n(
    phys: &VehiclePhysics,
    speed_mps: f32,
    radius_m: f32,
    cant_m: f32,
    wagon_friction: f32,
) -> f32 {
    if radius_m <= 0.0 || !radius_m.is_finite() {
        return 0.0;
    }
    let r = radius_m.abs();
    let v = speed_mps.abs();
    let base = GRAVITY * phys.mass_kg * wagon_friction * (TRACK_GAUGE_M + phys.rigid_wheelbase_m)
        / (2.0 * r);
    let speed_constant = 1.5_f32;
    let rspeed_kg_per_tonne =
        speed_constant * ((v * v / r) - (GRAVITY * cant_m / TRACK_GAUGE_M)).abs();
    let speed_term = GRAVITY * (phys.mass_kg / 1000.0) * rspeed_kg_per_tonne;
    base + speed_term
}

/// Simple smoothed value for curve force, mirroring the OpenRails filter.
#[derive(Debug, Clone, Copy, Default)]
pub struct CurveForceFilter {
    pub smoothed: f32,
    pub initialized: bool,
}

impl CurveForceFilter {
    pub fn update(&mut self, dt: f32, raw: f32) -> f32 {
        if !self.initialized || dt <= 0.0 {
            self.smoothed = raw;
            self.initialized = true;
        } else {
            // OpenRails default smoothed data filter has a 0.5 s time constant.
            let alpha = 1.0 - (-dt / 0.5).exp();
            self.smoothed += (raw - self.smoothed) * alpha;
        }
        self.smoothed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_car(mass_t: f32) -> VehiclePhysics {
        let mut p = VehiclePhysics::default_vehicle(23.0);
        p.mass_kg = mass_t * 1000.0;
        p.axle_offsets_m = vec![-8.5, -7.25, 7.25, 8.5];
        p.rigid_wheelbase_m = RIGID_WHEELBASE_PASSENGER_M;
        p
    }

    #[test]
    fn gravity_matches_grade() {
        let p = test_car(100.0);
        let rise_18 = (0.018_f32).atan().sin();
        let rise_15 = (-0.015_f32).atan().sin();
        let g18 = gravity_force_n(&p, rise_18);
        let g15 = gravity_force_n(&p, rise_15);
        assert!((g18 / 1000.0 - 17.65).abs() < 0.02, "g18 {}", g18);
        assert!((g15 / 1000.0 + 14.71).abs() < 0.02, "g15 {}", g15);
        let g10 = gravity_force_n(&p, (0.010_f32).atan().sin());
        assert!((g10 / 1000.0 - 9.806).abs() < 0.01);
    }

    #[test]
    fn curve_resistance_matches_hand_values() {
        let p = test_car(100.0);
        let base = curve_resistance_n(&p, 0.0, 480.0, 0.0, 0.35);
        assert!((base / 1000.0 - 1.385).abs() < 0.005, "base {}", base);
        let total = curve_resistance_n(&p, 100.0 / 3.6, 480.0, 0.0, 0.35);
        assert!((total / 1000.0 - 3.750).abs() < 0.010, "total {}", total);
        assert_eq!(curve_resistance_n(&p, 20.0, 0.0, 0.0, 0.35), 0.0);
    }

    #[test]
    fn davis_fields_and_low_speed_rules() {
        let mut p = VehiclePhysics::default_vehicle(20.0);
        p.davis_a_n = 500.0;
        p.davis_b_n_per_ms = 20.0;
        p.davis_c_n_per_ms2 = 2.0;
        // Above 5 mph (2.2352 m/s), 10 m/s gives 500 + 200 + 200.
        let r10 = resistance_n(&p, 10.0, 25.0);
        assert!((r10 - 900.0).abs() < 0.5, "r10 {r10}");
        // At 5 mph, the low-speed interpolation joins the high-speed curve.
        let v5 = 5.0 * MPS_PER_MPH;
        let low = resistance_n(&p, v5, 25.0);
        let high = davis_high_speed_n(&p, v5, 25.0);
        assert!((low - high).abs() <= high.abs() * 0.001 + 1e-3);
        // At standstill, the starting friction applies.
        let zero = resistance_n(&p, 0.0, 20.0);
        assert!(zero > 0.0);
        // Cold bearing start is higher than warm.
        let cold = resistance_n(&p, 0.0, -20.0);
        let warm = resistance_n(&p, 0.0, 20.0);
        assert!(cold > warm, "cold {cold} warm {warm}");
        // Roller bearings resist less than friction bearings.
        p.bearing_type = BearingType::Roller;
        let roller = resistance_n(&p, 0.0, 20.0);
        p.bearing_type = BearingType::Friction;
        let friction = resistance_n(&p, 0.0, 20.0);
        assert!(roller < friction, "roller {roller} friction {friction}");
        // Heavier axle load raises the track depression (starting) term.
        let mut light = p.clone();
        light.axle_offsets_m = vec![-1.0, 1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0];
        let mut heavy = p.clone();
        heavy.axle_offsets_m = light.axle_offsets_m.clone();
        heavy.mass_kg = light.mass_kg * 2.0;
        // Compare only the track term by using the same mass in both.
        let track_light = track_start_friction(light.axle_load_kg());
        let track_heavy = track_start_friction(heavy.axle_load_kg() * 2.0);
        assert!(track_heavy > track_light);
    }

    #[test]
    fn davis_parameters_follow_openrails_bearing_rules() {
        let a_friction = davis_a_value(BearingType::Friction, 100_000.0, 4);
        let a_roller = davis_a_value(BearingType::Roller, 100_000.0, 4);
        let a_low = davis_a_value(BearingType::Low, 100_000.0, 4);
        assert!(a_roller < a_friction && a_low < a_roller);
        let b_freight = davis_b_value(BearingType::Roller, 100_000.0, 4, WagonType::Freight);
        let b_pass = davis_b_value(BearingType::Roller, 100_000.0, 4, WagonType::Passenger);
        assert!(b_pass < b_freight);
    }

    #[test]
    fn legacy_msts_friction_matches_openrails_fcalc() {
        // BNSF SLI intermodal wagon: Friction ( 556.0N/m/s -0.10 1.5mph 5.318N/m/s 1.962 )
        let (f0, a, b, c) = openrails_legacy_friction(556.0, -0.10, 1.5 * 0.44704, 5.318, 1.962)
            .expect("legacy friction");
        assert!((f0 - 1097.1).abs() < 0.5, "Friction0N {f0}");
        assert!((a - 569.2).abs() < 1.0, "Davis A {a}");
        assert!((b - 5.306).abs() < 0.05, "Davis B {b}");
        assert!((c - 4.509).abs() < 0.05, "Davis C {c}");
        let mut p = VehiclePhysics::default_vehicle(20.0);
        p.mass_kg = 75_000.0;
        p.standstill_friction_n = f0;
        p.davis_a_n = a;
        p.davis_b_n_per_ms = b;
        p.davis_c_n_per_ms2 = c;
        let hold = resistance_n(&p, 0.0, 20.0);
        assert!(hold < 1300.0 && hold > 1000.0, "legacy wagon hold {hold}");
        assert!(openrails_legacy_friction(556.0, -0.10, 5.0, 5.318, 1.962).is_none());
    }
}
