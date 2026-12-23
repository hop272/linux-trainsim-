//! Tractive effort and wheel/rail adhesion.
//!
//! Matches OpenRails `MSTSLocomotive.GetAvailableTractionForceN` (basic
//! power/force curve and `ORTSMaxTractiveForceCurves`) and the
//! Curtius-Kniffler adhesion coefficient with weather scaling.

use super::*;

/// Weather classes used by OpenRails for adhesion. OpenRails has three
/// activity weather types (Clear, Rain, Snow); fog/frost uses the same
/// visibility factor in `MSTSLocomotive.UpdateFrictionCoefficient`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Weather {
    #[default]
    Clear,
    Rain,
    Snow,
    Fog,
}

/// OpenRails `MSTSLocomotive.UpdateFrictionCoefficient` weather factor:
/// the lower of the precipitation factor and the fog/frost visibility
/// factor, clamped to 0.5..1.0. `precipitation_pps_pm2` is
/// `Weather.PrecipitationIntensityPPSPM2`; `visibility_m` is
/// `Weather.VisibilityM`.
pub fn openrails_weather_factor(precipitation_pps_pm2: f32, visibility_m: f32) -> f32 {
    let pric = precipitation_pps_pm2 * 1000.0;
    // Linear from 60% at the snow intensity (5) to 80% at the rain
    // intensity (10), capped at 90% for heavier precipitation.
    let precip_factor = if pric <= 1.0 {
        1.0
    } else if pric > 0.0 {
        let prec_grad = (0.2_f32 - 0.0) / (10.0_f32 - 5.0_f32);
        ((pric - 5.0) * prec_grad + 0.6).min(0.9)
    } else {
        1.0
    };
    // OpenRails fog range: 20 km is clear; below 2 km the factor reaches
    // 60%, and the final clamp allows down to 50% in dense fog or frost.
    let fog_factor = if visibility_m < 20_000.0 {
        (visibility_m * 2.75e-4 + 0.6).min(1.0)
    } else {
        1.0
    };
    fog_factor.min(precip_factor).clamp(0.5, 1.0)
}

impl Weather {
    /// OpenRails weather defaults from `Weather.SetInitialWeatherParameters`
    /// and `Weather.UpdateWeatherParameters`: clear 20 km with no
    /// precipitation, rain 1 km with 0.010 PPSPM2, snow 500 m with 0.005
    /// PPSPM2. Fog is our fog/frost state; it uses the same low-visibility
    /// path as OpenRails fog with 500 m visibility.
    pub fn openrails_conditions(self) -> (f32, f32) {
        match self {
            Weather::Clear => (0.0, 20_000.0),
            Weather::Rain => (0.010, 1_000.0),
            Weather::Snow => (0.005, 500.0),
            Weather::Fog => (0.0, 500.0),
        }
    }

    /// Weather friction/adhesion factor from OpenRails.
    pub fn adhesion_factor(self) -> f32 {
        let (precipitation_pps_pm2, visibility_m) = self.openrails_conditions();
        openrails_weather_factor(precipitation_pps_pm2, visibility_m)
    }

    pub fn name(self) -> &'static str {
        match self {
            Weather::Clear => "clear",
            Weather::Rain => "rain",
            Weather::Snow => "snow",
            Weather::Fog => "fog/frost",
        }
    }
}

/// OpenRails wagon Curtius-Kniffler constants.
pub const CURTIUS_A: f32 = 7.5;
pub const CURTIUS_B: f32 = 44.0;
pub const CURTIUS_C: f32 = 0.161;

/// Raw Curtius-Kniffler adhesion coefficient for a speed in m/s.
pub fn curtius_adhesion(speed_mps: f32) -> f32 {
    let kmh = speed_mps.abs() * KPH_PER_MPS;
    CURTIUS_A / (kmh + CURTIUS_B) + CURTIUS_C
}

/// Adhesion coefficient used by OpenRails: base Curtius-Kniffler value
/// scaled by the weather factor and an adhesion multiplier, clamped to the
/// OpenRails range 0.05..0.8.
pub fn adhesion_coefficient(speed_mps: f32, weather: Weather, adhesion_multiplier: f32) -> f32 {
    adhesion_coefficient_for(
        speed_mps,
        weather,
        adhesion_multiplier,
        CURTIUS_A,
        CURTIUS_B,
        CURTIUS_C,
    )
}

/// OpenRails `BaseuMax = A / (kmh + B) + C` with the vehicle's
/// `ORTSCurtius_Kniffler` constants, scaled by weather and adhesion multiplier.
pub fn adhesion_coefficient_for(
    speed_mps: f32,
    weather: Weather,
    adhesion_multiplier: f32,
    a: f32,
    b: f32,
    c: f32,
) -> f32 {
    let kmh = speed_mps.abs() * KPH_PER_MPS;
    let base = a / (kmh + b.max(1e-3)) + c;
    (base * weather.adhesion_factor() * adhesion_multiplier).clamp(0.05, 0.8)
}

/// OpenRails `Train.WagonCoefficientFriction`: wagon Curtius-Kniffler
/// coefficient scaled by the same weather factor, used for curve resistance
/// and brake skid.
pub fn wagon_friction_coefficient(speed_mps: f32, weather: Weather) -> f32 {
    curtius_adhesion(speed_mps) * weather.adhesion_factor()
}

/// Grip force from a mass on the driving wheels and a friction coefficient.
pub fn adhesion_force_n(mass_on_drivers_kg: f32, mu: f32) -> f32 {
    mass_on_drivers_kg * GRAVITY * mu
}

/// Grip force available to a vehicle from its adhesion data.
pub fn grip_force_n(phys: &VehiclePhysics, speed_mps: f32, weather: Weather) -> f32 {
    let mu = adhesion_coefficient_for(
        speed_mps,
        weather,
        phys.adhesion_multiplier,
        phys.curtius_kniffler_a,
        phys.curtius_kniffler_b,
        phys.curtius_kniffler_c,
    );
    adhesion_force_n(phys.adhesive_mass_kg(), mu)
}

/// Force available when the wheels are sliding (wheel slip): the kinetic
/// grip is lower than the static grip. OpenRails uses a sliding friction of
/// about 75% of the adhesion limit.
pub fn sliding_adhesion_force_n(phys: &VehiclePhysics, speed_mps: f32, weather: Weather) -> f32 {
    let mu = adhesion_coefficient_for(
        speed_mps,
        weather,
        phys.adhesion_multiplier,
        phys.curtius_kniffler_a,
        phys.curtius_kniffler_b,
        phys.curtius_kniffler_c,
    );
    adhesion_force_n(phys.adhesive_mass_kg(), (mu * 0.75).clamp(0.05, 0.8))
}

/// OpenRails `GetAvailableTractionForceN` without the adhesion limit.
/// `speed_mps` may be negative; its absolute value is used, as in OpenRails.
pub fn traction_force_n(phys: &VehiclePhysics, throttle: f32, speed_mps: f32) -> f32 {
    let t = throttle.clamp(0.0, 1.0);
    if t <= 0.0 || !phys.is_powered() {
        return 0.0;
    }
    let v = speed_mps.abs();
    let mut force_n;
    let mut power_w = f32::INFINITY;
    if let Some(curve) = &phys.traction_curve {
        force_n = curve.get(t, v).max(0.0);
        // A curve already encodes the speed-dependent force; the power limit
        // does not apply to table-driven locomotives in OpenRails.
        power_w = f32::INFINITY;
    } else {
        power_w = if phys.electric {
            phys.power_w * t * t
        } else {
            phys.power_w * t
        };
        if phys.unloading_speed_mps > 0.0 && v > phys.unloading_speed_mps {
            let decay =
                (1.0 - (v - phys.unloading_speed_mps) / phys.unloading_speed_mps).clamp(0.0, 1.0);
            power_w *= decay;
        }
        if v > phys.max_speed_mps {
            force_n = 0.0;
        } else if v > phys.max_speed_mps - 0.05 {
            force_n = 20.0 * (phys.max_speed_mps - v) * phys.max_tractive_force_n;
        } else {
            force_n = phys.max_tractive_force_n;
        }
        force_n *= t;
    }
    if power_w.is_finite() && v > 1e-4 && force_n * v > power_w {
        force_n = power_w / v;
    }
    force_n.max(0.0)
}

/// Traction force after the wheel/rail adhesion limit. A negative throttle
/// gives a negative (reverse) force. `mu_scale` lets wheel-slip state reduce
/// the available grip further.
pub fn available_traction_force_n(
    phys: &VehiclePhysics,
    throttle: f32,
    speed_mps: f32,
    weather: Weather,
    mu_scale: f32,
) -> f32 {
    let t = throttle;
    if t.abs() <= 0.0 || !phys.is_powered() {
        return 0.0;
    }
    let target = traction_force_n(phys, t.abs(), speed_mps);
    let mu = adhesion_coefficient_for(
        speed_mps,
        weather,
        phys.adhesion_multiplier * mu_scale.clamp(0.0, 2.0),
        phys.curtius_kniffler_a,
        phys.curtius_kniffler_b,
        phys.curtius_kniffler_c,
    );
    let grip = adhesion_force_n(phys.adhesive_mass_kg(), mu);
    target.min(grip) * t.signum()
}

/// OpenRails wheel-slip factor used to reduce creep force when slipping:
/// returns a multiplier in 0..1 (1 = no slip).
pub fn creep_force_factor(slip_speed_mps: f32) -> f32 {
    let s = slip_speed_mps.abs();
    if s <= 0.05 {
        1.0
    } else if s >= 1.0 {
        0.0
    } else {
        1.0 - (s - 0.05) / 0.95
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class66() -> VehiclePhysics {
        let mut p = VehiclePhysics::default_vehicle(21.4);
        p.mass_kg = 129_900.0;
        p.axle_offsets_m = vec![-5.0, -3.5, 0.0, 3.5, 5.0, 8.0];
        p.powered_axles = 6;
        p.power_w = 2_460_000.0;
        p.max_tractive_force_n = 409_000.0;
        p.max_speed_mps = 33.5;
        p
    }

    #[test]
    fn diesel_power_and_force_curve() {
        let p = class66();
        assert!((p.adhesion_multiplier - 1.3).abs() < 1e-6);
        // Dry full throttle stays inside the basic adhesion limit.
        let dry_grip = grip_force_n(&p, 0.0, Weather::Clear);
        assert!(traction_force_n(&p, 1.0, 0.0) < dry_grip * 1.02);
        let f5 = traction_force_n(&p, 1.0, 5.0);
        assert!((f5 - 409_000.0).abs() < 1.0, "f5 {f5}");
        let corner = p.power_w / p.max_tractive_force_n;
        assert!((corner - 6.015).abs() < 0.01, "corner {corner}");
        let f20 = traction_force_n(&p, 1.0, 20.0);
        assert!((f20 - 123_000.0).abs() < 10.0, "f20 {f20}");
        // Throttle scales force and power proportionally.
        let half = traction_force_n(&p, 0.5, 5.0);
        assert!((half - 204_500.0).abs() < 1.0, "half {half}");
        // At rest the full starting force applies (power limit does not bite).
        assert!((traction_force_n(&p, 1.0, 0.0) - 409_000.0).abs() < 1.0);
        // Above max speed the force is zero.
        assert_eq!(traction_force_n(&p, 1.0, 40.0), 0.0);
        // Within 0.05 m/s of max speed the linear cutoff applies.
        let near = traction_force_n(&p, 1.0, p.max_speed_mps - 0.02);
        let near_expected: f32 =
            (20.0_f32 * 0.02 * 409_000.0).min(p.power_w / (p.max_speed_mps - 0.02));
        assert!(
            (near - near_expected).abs() < 1.0,
            "near {near} expected {near_expected}"
        );
    }

    #[test]
    fn class158_and_hst_examples() {
        let mut p158 = VehiclePhysics::default_vehicle(23.0);
        p158.mass_kg = 38_300.0;
        p158.power_w = 426_000.0;
        p158.max_tractive_force_n = 60_000.0;
        p158.max_speed_mps = 40.0;
        p158.axle_offsets_m = vec![-8.0, -6.0, 6.0, 8.0];
        p158.powered_axles = 4;
        let f = traction_force_n(&p158, 1.0, 20.0);
        assert!((f - 21_300.0).abs() < 5.0, "158 {f}");

        let mut hst = class66();
        hst.power_w = 4_500_000.0;
        hst.max_tractive_force_n = 358_000.0;
        let f = traction_force_n(&hst, 1.0, 20.0);
        assert!((f - 225_000.0).abs() < 10.0, "hst {f}");
    }

    #[test]
    fn electric_throttle_is_quadratic() {
        let mut p = class66();
        p.electric = true;
        p.power_w = 4_000_000.0;
        p.max_tractive_force_n = 300_000.0;
        let half = traction_force_n(&p, 0.5, 10.0);
        // Max force * 0.5 = 150 kN; power = 4 MW * 0.25 = 1 MW -> 100 kN at 10 m/s.
        assert!((half - 100_000.0).abs() < 10.0, "half {half}");
    }

    #[test]
    fn unloading_speed_reduces_power() {
        let mut p = class66();
        p.unloading_speed_mps = 20.0;
        p.max_tractive_force_n = 1_000_000.0;
        p.power_w = 4_000_000.0;
        // At 25 m/s the decay factor is 0.75 -> 3 MW -> 120 kN.
        let f = traction_force_n(&p, 1.0, 25.0);
        assert!((f - 120_000.0).abs() < 10.0, "f {f}");
        // Decays to zero by 2x unloading speed.
        assert_eq!(traction_force_n(&p, 1.0, 40.0), 0.0);
    }

    #[test]
    fn traction_curve_interpolation() {
        let mut p = class66();
        p.traction_curve = Some(TractionCurve {
            rows: vec![
                (0.5, vec![(0.0, 204_500.0), (20.0, 120_000.0)]),
                (1.0, vec![(0.0, 409_000.0), (20.0, 240_000.0)]),
            ],
        });
        let f = traction_force_n(&p, 1.0, 10.0);
        assert!((f - 324_500.0).abs() < 1.0, "f {f}");
        let half = traction_force_n(&p, 0.5, 10.0);
        assert!((half - 162_250.0).abs() < 1.0, "half {half}");
        let mid = traction_force_n(&p, 0.75, 10.0);
        assert!((mid - 243_375.0).abs() < 1.0, "mid {mid}");
    }

    #[test]
    fn adhesion_curtius_weather_and_limits() {
        let mut p = class66();
        // Use the unscaled OpenRails setting (100% = 1.0) for the published
        // grip examples; the basic model default is 1.3.
        p.adhesion_multiplier = 1.0;
        // Mass on drivers: 129.9 t, all axles powered.
        assert!((p.adhesive_mass_kg() - 129_900.0).abs() < 1.0);
        // Direct grip examples.
        let dry_grip = adhesion_force_n(p.adhesive_mass_kg(), 0.35);
        assert!((dry_grip / 1000.0 - 446.0).abs() < 1.0, "dry {dry_grip}");
        let wet_grip = adhesion_force_n(p.adhesive_mass_kg(), 0.20);
        assert!((wet_grip / 1000.0 - 255.0).abs() < 1.0, "wet {wet_grip}");
        // OpenRails Curtius formula at standstill.
        let raw0 = curtius_adhesion(0.0);
        assert!((raw0 - 0.3315).abs() < 0.002, "raw0 {raw0}");
        // OpenRails weather factors: rain 0.8, snow 0.6, fog/frost 0.7375,
        // and the dense-fog floor is 0.5.
        assert!((Weather::Clear.adhesion_factor() - 1.0).abs() < 1e-6);
        assert!((Weather::Rain.adhesion_factor() - 0.8).abs() < 1e-6);
        assert!((Weather::Snow.adhesion_factor() - 0.6).abs() < 1e-6);
        assert!((Weather::Fog.adhesion_factor() - 0.7375).abs() < 1e-4);
        // OpenRails visibility path (fog/frost); 100 m gives about 0.6275.
        assert!((openrails_weather_factor(0.0, 100.0) - 0.6275).abs() < 1e-4);
        assert!(openrails_weather_factor(0.0, 10.0) >= 0.5);
        // Rain scales the base by 0.8 -> about 0.2652.
        let wet_mu = adhesion_coefficient(0.0, Weather::Rain, 1.0);
        assert!((wet_mu - raw0 * 0.8).abs() < 0.002, "wet mu {wet_mu}");
        let wet_grip = grip_force_n(&p, 0.0, Weather::Rain);
        assert!(
            (wet_grip / 1000.0 - 337.8).abs() < 2.0,
            "wet grip {wet_grip}"
        );
        let snow_grip = grip_force_n(&p, 0.0, Weather::Snow);
        assert!(
            (snow_grip / 1000.0 - 253.4).abs() < 2.0,
            "snow grip {snow_grip}"
        );
        assert!(dry_grip > wet_grip && wet_grip > snow_grip);
        // Weather grip is the limit when the force target is higher.
        let wet_available = available_traction_force_n(&p, 1.0, 0.0, Weather::Rain, 1.0);
        assert!((wet_available - wet_grip).abs() < 1.0);
        let dry_available = available_traction_force_n(&p, 1.0, 0.0, Weather::Clear, 1.0);
        assert!(dry_available > wet_available);
        // Clear mid-speed grip clamps inside 0.05..0.8.
        for v in [0.0_f32, 5.0, 20.0, 100.0] {
            let mu = adhesion_coefficient(v, Weather::Clear, 3.0);
            assert!((0.05..=0.8).contains(&mu), "mu {mu}");
            let mu_low = adhesion_coefficient(v, Weather::Snow, 0.01);
            assert!(mu_low >= 0.05);
        }
        // Grip falls with speed under Curtius-Kniffler.
        assert!(curtius_adhesion(0.0) > curtius_adhesion(20.0));
        // Wagon friction uses the same weather factor.
        assert!((wagon_friction_coefficient(0.0, Weather::Snow) - raw0 * 0.6).abs() < 1e-4);
        // Sliding grip is lower than static grip.
        assert!(sliding_adhesion_force_n(&p, 0.0, Weather::Rain) < wet_grip);
    }
}
