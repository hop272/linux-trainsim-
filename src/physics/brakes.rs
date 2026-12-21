//! Air brakes, brake shoe force, shoe friction, skid and pipe propagation.

use super::*;

/// Legitimate OpenRails legacy brake-shoe friction adjustment factor at a
/// speed in m/s: `(7.6 / (km/h + 17.5) + 0.07) / 0.2`, clamped 0.01..1.0.
/// The WAG `MaxBrakeForce` value assumes a shoe coefficient of 0.2.
pub fn curve_shoe_friction(speed_mps: f32) -> f32 {
    let kmh = speed_mps.abs() * KPH_PER_MPS;
    ((7.6 / (kmh + 17.5) + 0.07) / 0.2).clamp(0.01, 1.0)
}

/// Same as [`curve_shoe_friction`] with the OpenRails adhesion adjustment
/// multiplier applied once and clamped to 0.01..1.0.
pub fn brake_shoe_friction_factor(speed_mps: f32, adhesion_multiplier: f32) -> f32 {
    (((7.6 / (speed_mps.abs() * KPH_PER_MPS + 17.5) + 0.07) * adhesion_multiplier) / 0.2)
        .clamp(0.01, 1.0)
}

/// OpenRails `BrakeShoeForceN`: shoe force from brake cylinder pressure.
/// `max_brake_force_n` is the WAG `MaxBrakeForce`, `cylinder_psi` the current
/// brake cylinder pressure, `spring_psi` the cylinder spring pressure and
/// `reference_psi` the reference (full service) pressure.
pub fn brake_shoe_force_n(
    max_brake_force_n: f32,
    cylinder_psi: f32,
    spring_psi: f32,
    reference_psi: f32,
) -> f32 {
    let denom = reference_psi - spring_psi;
    if denom.abs() < 1e-6 {
        return if cylinder_psi > spring_psi {
            max_brake_force_n.max(0.0)
        } else {
            0.0
        };
    }
    let fraction = ((cylinder_psi - spring_psi) / denom).max(0.0);
    max_brake_force_n.max(0.0) * fraction
}

/// OpenRails brake retard force on the wheel tread: shoe force times the
/// shoe friction factor (independent of wheel/rail skid).
pub fn brake_retard_force_n(
    phys: &VehiclePhysics,
    cylinder_psi: f32,
    speed_mps: f32,
    adhesion_multiplier: f32,
) -> f32 {
    let shoe_force = brake_shoe_force_n(
        phys.max_braking_force_n,
        cylinder_psi,
        phys.cylinder_spring_pressure_psi,
        phys.reference_pressure_psi,
    );
    shoe_force * brake_shoe_friction_factor(speed_mps, adhesion_multiplier)
}

/// OpenRails skid rule (TrainCar.cs): when the retard force exceeds the
/// wheel/rail adhesive limit (`Mass * g * rail_mu`) while moving, the wheel
/// skids and the brake force is capped at `Mass * g * SkidFriction`.
/// Returns `(applied_force_n, skidding)`.
pub fn skid_limited_force(
    phys: &VehiclePhysics,
    retard_force_n: f32,
    speed_mps: f32,
    rail_mu: f32,
) -> (f32, bool) {
    let adhesive = phys.mass_kg * GRAVITY * rail_mu.max(0.0);
    let skid_cap = phys.mass_kg * GRAVITY * phys.skid_friction.max(0.0);
    let moving = speed_mps.abs() > 0.01;
    if moving && retard_force_n > adhesive {
        (retard_force_n.min(admit_non_negative(skid_cap)), true)
    } else {
        // Standing wheels can hold up to the static adhesive limit.
        (retard_force_n.min(admit_non_negative(adhesive)), false)
    }
}

fn admit_non_negative(v: f32) -> f32 {
    if v.is_finite() {
        v.max(0.0)
    } else {
        0.0
    }
}

/// Air brake pipe propagation for a train.
///
/// `brake` is the automatic brake handle position 0..1 (0 release, 1 full
/// service). A brake reduction takes effect at the front first and reaches
/// each following car after a propagation delay. A release also starts at
/// the front. Brake cylinder pressure follows the local pipe pressure with
/// a short time constant.
#[derive(Debug, Clone)]
pub struct AirBrakeState {
    /// Initial brake pipe pressure for each car, psi.
    pub initial_pipe_psi: Vec<f32>,
    /// Full-service brake cylinder pressure for each car, psi.
    pub max_cylinder_psi: Vec<f32>,
    /// Current brake pipe pressure per car, psi.
    pub pipe_psi: Vec<f32>,
    /// Current brake cylinder pressure per car, psi.
    pub cylinder_psi: Vec<f32>,
    /// Applied automatic brake command, 0..1.
    pub brake: f32,
    /// Brake pipe values when the current command was made.
    pub(crate) pipe_at_command: Vec<f32>,
    elapsed_s: f32,
    command_time_s: f32,
    command_active: bool,
    /// Propagation delay per car, seconds.
    pub propagation_delay_s: f32,
    /// Time for the pressure change to cross one car, seconds.
    pub ramp_time_s: f32,
    /// Brake cylinder response time constant, seconds.
    pub cylinder_tau_s: f32,
}

impl AirBrakeState {
    /// Full-service pipe reduction, psi (OpenRails typical 27 psi).
    pub const FULL_SERVICE_REDUCTION_PSI: f32 = 27.0;

    pub fn from_specs(specs: &[&VehiclePhysics]) -> Self {
        let n = specs.len();
        let initial: Vec<f32> = specs.iter().map(|p| p.brake_pipe_pressure_psi).collect();
        let max_cyl: Vec<f32> = specs.iter().map(|p| p.max_cylinder_pressure_psi).collect();
        Self {
            pipe_psi: initial.clone(),
            cylinder_psi: vec![0.0; n],
            initial_pipe_psi: initial.clone(),
            max_cylinder_psi: max_cyl,
            brake: 0.0,
            pipe_at_command: initial,
            elapsed_s: 0.0,
            command_time_s: 0.0,
            command_active: false,
            propagation_delay_s: 0.05,
            ramp_time_s: 0.05,
            cylinder_tau_s: 0.12,
        }
    }

    pub fn from_count(count: usize, initial_pipe_psi: f32, max_cylinder_psi: f32) -> Self {
        let n = count;
        Self {
            initial_pipe_psi: vec![initial_pipe_psi; n],
            max_cylinder_psi: vec![max_cylinder_psi; n],
            pipe_psi: vec![initial_pipe_psi; n],
            cylinder_psi: vec![0.0; n],
            brake: 0.0,
            pipe_at_command: vec![initial_pipe_psi; n],
            elapsed_s: 0.0,
            command_time_s: 0.0,
            command_active: false,
            propagation_delay_s: 0.05,
            ramp_time_s: 0.05,
            cylinder_tau_s: 0.12,
        }
    }

    pub fn car_count(&self) -> usize {
        self.pipe_psi.len()
    }

    /// Set the automatic brake command (0 = release, 1 = full service).
    pub fn set_brake(&mut self, brake: f32) {
        let b = brake.clamp(0.0, 1.0);
        if (b - self.brake).abs() > 1e-4 || !self.command_active {
            if (b - self.brake).abs() > 1e-4 {
                self.pipe_at_command = self.pipe_psi.clone();
                self.command_time_s = self.elapsed_s;
            }
            self.brake = b;
            self.command_active = true;
        }
    }

    /// Release the brakes (handle to release position).
    pub fn release(&mut self) {
        self.set_brake(0.0);
    }

    /// Advance by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.25);
        self.elapsed_s += dt;
        let n = self.pipe_psi.len();
        for i in 0..n {
            let initial = self.initial_pipe_psi[i];
            let target_pipe = initial - Self::FULL_SERVICE_REDUCTION_PSI * self.brake;
            // Propagation from the front: car i starts after i * delay.
            let start_delay = i as f32 * self.propagation_delay_s;
            let since = self.elapsed_s - self.command_time_s - start_delay;
            let frac = if since <= 0.0 {
                0.0
            } else if self.ramp_time_s <= 1e-6 {
                1.0
            } else {
                (since / self.ramp_time_s).clamp(0.0, 1.0)
            };
            let from = self.pipe_at_command[i];
            let pipe = from + (target_pipe - from) * frac;
            // An empty pipe cannot go below 0 psi.
            self.pipe_psi[i] = pipe.max(0.0);

            // Brake cylinder pressure from the local pipe reduction.
            let reduction = initial - self.pipe_psi[i];
            let reduction_frac =
                (reduction / Self::FULL_SERVICE_REDUCTION_PSI).clamp(0.0, 1.0);
            let target_cyl = self.max_cylinder_psi[i] * reduction_frac;
            let alpha = if dt > 0.0 && self.cylinder_tau_s > 0.0 {
                1.0 - (-dt / self.cylinder_tau_s).exp()
            } else {
                0.0
            };
            self.cylinder_psi[i] += (target_cyl - self.cylinder_psi[i]) * alpha;
            if self.cylinder_psi[i] < 0.0 {
                self.cylinder_psi[i] = 0.0;
            }
        }
    }

    /// Run several steps, returning the final state.
    pub fn step(&mut self, dt: f32, steps: usize) {
        for _ in 0..steps {
            self.update(dt);
        }
    }

    pub fn brake_cylinder_psi(&self, car: usize) -> f32 {
        self.cylinder_psi.get(car).copied().unwrap_or(0.0)
    }

    pub fn brake_pipe_psi(&self, car: usize) -> f32 {
        self.pipe_psi.get(car).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wagon30t() -> VehiclePhysics {
        let mut p = VehiclePhysics::default_vehicle(14.0);
        p.mass_kg = 30_000.0;
        p.max_braking_force_n = 80_000.0;
        p.skid_friction = 0.08;
        p
    }

    #[test]
    fn shoe_force_and_legacy_friction_factor() {
        let p = wagon30t();
        // Full cylinder pressure gives the full WAG brake force.
        let shoe = brake_shoe_force_n(
            p.max_braking_force_n,
            p.reference_pressure_psi,
            p.cylinder_spring_pressure_psi,
            p.reference_pressure_psi,
        );
        assert!((shoe - 80_000.0).abs() < 1.0);
        // No cylinder pressure gives no shoe force.
        assert_eq!(
            brake_shoe_force_n(p.max_braking_force_n, 0.0, 0.0, 64.0),
            0.0
        );
        // Partial pressure scales linearly.
        let half = brake_shoe_force_n(80_000.0, 32.0, 0.0, 64.0);
        assert!((half - 40_000.0).abs() < 1.0);
        // Spring pressure offsets the cylinder pressure.
        let spring = brake_shoe_force_n(80_000.0, 10.0, 5.0, 65.0);
        assert!((spring - 80_000.0 * 5.0 / 60.0).abs() < 1.0);

        // Legacy shoe friction factor at 80 km/h.
        let kmh80 = 80.0 / 3.6;
        let factor = curve_shoe_friction(kmh80);
        assert!((factor - 0.7397).abs() < 0.001, "factor {factor}");
        assert_eq!(curve_shoe_friction(0.0), 1.0);
        let retard = brake_retard_force_n(&p, 64.0, kmh80, 1.0);
        assert!((retard / 1000.0 - 59.2).abs() < 0.1, "retard {retard}");
        let decel = retard / p.mass_kg;
        assert!((decel - 1.97).abs() < 0.02, "decel {decel}");
        // At standstill the clamp gives the full 80 kN.
        let standstill = brake_retard_force_n(&p, 64.0, 0.0, 1.0);
        assert!((standstill - 80_000.0).abs() < 1.0);
        // User adhesion adjustment applies.
        assert!(brake_shoe_friction_factor(kmh80, 0.5) < factor);
    }

    #[test]
    fn skid_caps_brake_force() {
        let p = wagon30t();
        // 30 t, rail mu 0.35 -> adhesive limit about 103 kN; 200 kN retards
        // and skids, capped to 30 t * g * 0.08 = 23.5 kN.
        let (force, skid) = skid_limited_force(&p, 200_000.0, 10.0, 0.35);
        let expected = 30_000.0 * GRAVITY * 0.08;
        assert!(skid);
        assert!((force - expected).abs() < 1.0, "force {force}");
        // A normal brake application below the limit does not skid.
        let (force, skid) = skid_limited_force(&p, 50_000.0, 10.0, 0.35);
        assert!(!skid);
        assert!((force - 50_000.0).abs() < 1.0);
        // Skid needs motion: at standstill the static limit applies.
        let (force, skid) = skid_limited_force(&p, 200_000.0, 0.0, 0.35);
        assert!(!skid);
        assert!((force - 30_000.0 * GRAVITY * 0.35).abs() < 1.0);
    }

    #[test]
    fn air_pipe_propagates_front_to_rear_and_releases_front_first() {
        let mut air = AirBrakeState::from_count(10, 90.0, 64.0);
        // Initial state: no brake cylinder pressure.
        assert!(air.cylinder_psi.iter().all(|p| *p == 0.0));
        air.set_brake(1.0);
        // Immediately after the command only the front has started.
        air.update(0.01);
        assert!(air.pipe_psi[0] < 90.0, "front pipe {}", air.pipe_psi[0]);
        assert_eq!(air.pipe_psi[9], 90.0, "rear pipe must not drop at t=0");
        assert_eq!(air.cylinder_psi[9], 0.0, "rear cylinder at t=0");
        // After a long time all cars have the same steady pressure.
        air.step(0.05, 200);
        let target_pipe = 90.0 - AirBrakeState::FULL_SERVICE_REDUCTION_PSI;
        assert!(
            (air.pipe_psi[0] - target_pipe).abs() < 0.05,
            "front pipe {}",
            air.pipe_psi[0]
        );
        assert!(
            (air.pipe_psi[9] - air.pipe_psi[0]).abs() < 0.1,
            "pipe spread {} vs {}",
            air.pipe_psi[9],
            air.pipe_psi[0]
        );
        assert!(
            (air.cylinder_psi[9] - 64.0).abs() < 0.1,
            "rear cylinder {}",
            air.cylinder_psi[9]
        );
        assert!((air.cylinder_psi[0] - air.cylinder_psi[9]).abs() < 0.1);
        // Release: the front starts to release before the rear.
        air.set_brake(0.0);
        let rear_before = air.cylinder_psi[9];
        air.step(0.01, 5);
        assert!(
            air.pipe_psi[0] > air.pipe_psi[9],
            "release must start at the front: {} vs {}",
            air.pipe_psi[0],
            air.pipe_psi[9]
        );
        assert!(air.cylinder_psi[0] < air.cylinder_psi[9] || rear_before > 0.0);
        assert!(air.cylinder_psi[0] < air.cylinder_psi[9] + 1e-3);
        // Eventually fully released.
        air.step(0.05, 200);
        assert!(air.pipe_psi.iter().all(|p| (*p - 90.0).abs() < 0.05));
        assert!(air.cylinder_psi.iter().all(|p| *p < 0.05));
    }

    #[test]
    fn fifty_car_rear_lag_exceeds_one_second() {
        let mut air = AirBrakeState::from_count(50, 90.0, 64.0);
        air.set_brake(1.0);
        let mut rear_one_psi_time = None;
        for step in 1..=1000 {
            air.update(0.02);
            if rear_one_psi_time.is_none() && air.cylinder_psi[49] > 1.0 {
                rear_one_psi_time = Some(step as f32 * 0.02);
            }
        }
        let t = rear_one_psi_time.expect("rear brakes must apply");
        assert!(t > 1.0, "rear application took {t} s");
        // Front applied much earlier.
        let mut air2 = AirBrakeState::from_count(50, 90.0, 64.0);
        air2.set_brake(1.0);
        air2.update(0.2);
        assert!(air2.cylinder_psi[0] > 1.0, "front must apply before 0.2 s");
        assert!(air2.cylinder_psi[49] < 0.01);
    }

    #[test]
    fn partial_brake_gives_partial_cylinder_pressure() {
        let mut air = AirBrakeState::from_count(2, 90.0, 64.0);
        air.set_brake(0.5);
        air.step(0.05, 200);
        assert!((air.pipe_psi[1] - (90.0 - 0.5 * 27.0)).abs() < 0.05);
        assert!((air.cylinder_psi[1] - 32.0).abs() < 0.2);
    }
}
