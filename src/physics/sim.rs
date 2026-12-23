//! Per-car simulation runtime: gravity, resistance, traction, adhesion,
//! brakes, couplers and motion integration, wired to track placement.

use super::*;
use crate::physics::brakes::brake_retard_force_n;
use crate::physics::traction::grip_force_n;
use crate::route::TrackPath;

/// Dynamic state of one car.
#[derive(Debug, Clone)]
pub struct CarRuntime {
    pub physics: VehiclePhysics,
    /// Track distance of the car centre, m.
    pub s_m: f32,
    /// Signed speed along the track direction, m/s (negative = backwards).
    pub speed_mps: f32,
    pub acceleration_mps2: f32,
    /// Smoothed tilting angle, radians.
    pub tilt_state: f32,
    /// Wheel slip speed state, m/s (0 = no slip).
    pub wheel_slip_mps: f32,
    /// True while the wheels are slipping under traction.
    pub wheel_slipping: bool,
    /// True while the wheels are skidding under braking.
    pub brake_skid: bool,
    pub gravity_force_n: f32,
    pub resistance_force_n: f32,
    pub curve_force_n: f32,
    pub traction_force_n: f32,
    pub brake_force_n: f32,
    pub skid_limited: bool,
    pub coupler_force_n: f32,
    /// Total force excluding couplers, N (for the HUD).
    pub total_force_n: f32,
    /// Latest fitted frame (set after the first simulation step).
    pub frame: Option<CarFrame>,
}

impl CarRuntime {
    fn new(physics: VehiclePhysics) -> Self {
        Self {
            physics,
            s_m: 0.0,
            speed_mps: 0.0,
            acceleration_mps2: 0.0,
            tilt_state: 0.0,
            wheel_slip_mps: 0.0,
            wheel_slipping: false,
            brake_skid: false,
            gravity_force_n: 0.0,
            resistance_force_n: 0.0,
            curve_force_n: 0.0,
            traction_force_n: 0.0,
            brake_force_n: 0.0,
            skid_limited: false,
            coupler_force_n: 0.0,
            total_force_n: 0.0,
            frame: None,
        }
    }
}

/// Whole-train runtime: cars, couplers, air brakes and shared conditions.
#[derive(Debug, Clone)]
pub struct TrainRuntime {
    pub cars: Vec<CarRuntime>,
    pub couplers: Vec<CouplerState>,
    pub air: AirBrakeState,
    pub weather: Weather,
    /// Rail/wheel friction used for curve resistance and brake adhesion.
    pub wagon_friction: f32,
    /// Ambient / bearing temperature used by Davis starting friction, C.
    pub ambient_temp_c: f32,
    pub time_s: f32,
    /// Last automatic brake command, 0..1.
    pub brake_command: f32,
    /// Last wheel-slip / skid flags for HUD.
    pub any_wheel_slip: bool,
    pub any_brake_skid: bool,
    /// Smoothed tilting angles are stored per car in `tilt_state`.
    pub tilt_states: Vec<f32>,
}

impl TrainRuntime {
    pub fn new(vehicles: Vec<VehiclePhysics>) -> Self {
        let n = vehicles.len();
        let specs: Vec<&VehiclePhysics> = vehicles.iter().collect();
        let air = AirBrakeState::from_specs(&specs);
        let cars: Vec<CarRuntime> = vehicles.into_iter().map(CarRuntime::new).collect();
        let couplers = (0..n.saturating_sub(1))
            .map(|_| CouplerState::default())
            .collect();
        let mut rt = Self {
            cars,
            couplers,
            air,
            weather: Weather::Clear,
            wagon_friction: WAGON_FRICTION_DEFAULT,
            ambient_temp_c: 20.0,
            time_s: 0.0,
            brake_command: 0.0,
            any_wheel_slip: false,
            any_brake_skid: false,
            tilt_states: vec![0.0; n],
        };
        rt.set_positions(0.0);
        rt
    }

    pub fn car_count(&self) -> usize {
        self.cars.len()
    }

    pub fn lengths(&self) -> Vec<f32> {
        self.cars.iter().map(|c| c.physics.length_m).collect()
    }

    /// Place the cars at rest with car 0 centred at `first_center_s`.
    /// Car 0 is the front of the train; each following car sits behind it at
    /// a lower track distance, as OpenRails places cars from the rear
    /// traveller forward. Spacing is half the two car lengths plus the
    /// coupler zero length.
    pub fn set_positions(&mut self, first_center_s: f32) {
        let mut s = first_center_s;
        for i in 0..self.cars.len() {
            if i > 0 {
                let prev = &self.cars[i - 1].physics;
                let cur = &self.cars[i].physics;
                let r0 = cur
                    .coupler
                    .zero_length_m()
                    .max(prev.coupler.zero_length_m());
                s -= (prev.coupler_face_length_m + cur.coupler_face_length_m) * 0.5 + r0;
            }
            self.cars[i].s_m = s;
        }
        for c in &mut self.couplers {
            c.slack_m = 0.0;
            c.force_n = 0.0;
        }
    }

    pub fn set_speeds(&mut self, speed_mps: f32) {
        for car in &mut self.cars {
            car.speed_mps = speed_mps;
        }
    }

    /// Total mass of the train, kg.
    pub fn total_mass_kg(&self) -> f32 {
        self.cars.iter().map(|c| c.physics.mass_kg).sum()
    }

    /// Combined length of the train including couplers, m.
    pub fn total_length_m(&self) -> f32 {
        if self.cars.is_empty() {
            return 0.0;
        }
        let sum: f32 = self
            .cars
            .iter()
            .map(|c| c.physics.coupler_face_length_m)
            .sum();
        let gaps: f32 = self
            .couplers
            .iter()
            .enumerate()
            .map(|(i, _)| self.cars[i + 1].physics.coupler.zero_length_m())
            .sum();
        sum + gaps
    }

    pub fn lead_speed_mps(&self) -> f32 {
        self.cars.first().map(|c| c.speed_mps).unwrap_or(0.0)
    }

    pub fn mean_speed_mps(&self) -> f32 {
        if self.cars.is_empty() {
            return 0.0;
        }
        self.cars.iter().map(|c| c.speed_mps).sum::<f32>() / self.cars.len() as f32
    }

    /// Apply an automatic brake command and advance the air system only.
    pub fn update_air(&mut self, dt: f32, brake: f32) {
        self.brake_command = brake.clamp(0.0, 1.0);
        self.air.set_brake(self.brake_command);
        self.air.update(dt);
    }

    fn place_all(
        &mut self,
        track: &TrackPath,
        dt: f32,
        direction: f32,
        speed_for_placement: &[f32],
    ) {
        for i in 0..self.cars.len() {
            let car = &mut self.cars[i];
            let mut tilt = car.tilt_state;
            let v = speed_for_placement[i];
            let frame = place_car(&car.physics, track, car.s_m, v, direction, dt, &mut tilt);
            car.tilt_state = tilt;
            car.frame = Some(frame);
        }
        if self.tilt_states.len() == self.cars.len() {
            for (i, car) in self.cars.iter().enumerate() {
                self.tilt_states[i] = car.tilt_state;
            }
        }
    }

    /// Advance the whole train by `dt` seconds.
    ///
    /// `throttle` is 0..1, `direction` is +1 for forward and -1 for reverse
    /// (0 means neutral), and `brake` is the automatic brake handle 0..1.
    pub fn step(&mut self, dt: f32, track: &TrackPath, throttle: f32, direction: f32, brake: f32) {
        if self.cars.is_empty() || dt <= 0.0 {
            return;
        }
        let dt = dt.clamp(0.0, 0.25);
        self.time_s += dt;
        let throttle = throttle.clamp(0.0, 1.0);
        let direction = if direction > 0.0 {
            1.0
        } else if direction < 0.0 {
            -1.0
        } else {
            0.0
        };

        // Advance air brakes first so cylinder pressures are current.
        self.update_air(dt, brake);

        // Place every car on the track and use the fitted rise, radius and
        // cant for the forces.
        let speeds: Vec<f32> = self.cars.iter().map(|c| c.speed_mps).collect();
        self.place_all(track, dt, direction, &speeds);

        let n = self.cars.len();
        let mut applied_dynamic = vec![0.0_f32; n];
        let mut driving_static = vec![0.0_f32; n];
        let mut static_resistance = vec![0.0_f32; n];
        let mut moving = vec![false; n];

        for i in 0..n {
            let car = &mut self.cars[i];
            let v = car.speed_mps;
            let abs_v = v.abs();
            let phys = &car.physics;
            let frame_opt = car.frame.clone();
            let (rise, radius, cant, curve_sign) = if let Some(frame) = &frame_opt {
                (
                    frame.rise,
                    frame.curve_radius_m,
                    frame.cant_m,
                    frame.curve_sign,
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            let _ = curve_sign;

            // Gravity along the track (positive uphill towards +s).
            let gravity = if frame_opt.is_some() {
                gravity_force_n(phys, rise)
            } else {
                0.0
            };
            car.gravity_force_n = gravity;

            // Straight-track resistance (Davis/starting friction).
            let res_mag = resistance_n(phys, abs_v, self.ambient_temp_c);
            car.resistance_force_n = res_mag;

            // Curve resistance.
            let curve_mag = curve_resistance_n(phys, abs_v, radius, cant, self.wagon_friction);
            car.curve_force_n = curve_mag;

            // Brakes from the air system and skid rule.
            let cyl = self.air.brake_cylinder_psi(i);
            let retard = brake_retard_force_n(phys, cyl, abs_v, 1.0);
            let (brake_force, skid) = skid_limited_force(phys, retard, abs_v, self.wagon_friction);
            car.brake_force_n = brake_force;
            car.brake_skid = skid && abs_v > 0.01;
            car.skid_limited = skid;

            // Traction target and wheel/rail adhesion.
            let mut traction = 0.0_f32;
            if phys.is_powered() && throttle > 0.0 && direction != 0.0 {
                let target = traction_force_n(phys, throttle, abs_v);
                let grip = grip_force_n(phys, abs_v, self.weather);
                // Small tolerance: a force only 1-2% over the calculated
                // grip does not start a slip (OpenRails scales the grip by
                // the adhesion factor in its basic model).
                if target > grip * 1.02 && phys.adhesive_mass_kg() > 0.0 {
                    // OpenRails simple adhesion model: the axle force is
                    // limited to the adhesion limit, so the train still
                    // pulls at the wheel/rail grip instead of cutting
                    // traction to zero. Keep the slip state for the HUD.
                    car.wheel_slipping = true;
                    car.wheel_slip_mps = (car.wheel_slip_mps + dt * 3.0).min(2.0);
                    traction = target.min(grip);
                } else {
                    car.wheel_slipping = false;
                    let decay = (-dt / 0.25).exp();
                    car.wheel_slip_mps *= decay;
                    if car.wheel_slip_mps < 0.001 {
                        car.wheel_slip_mps = 0.0;
                    }
                    traction = target.min(grip);
                }
                traction *= direction;
            } else {
                car.wheel_slipping = false;
                car.wheel_slip_mps *= (-dt / 0.25).exp();
                if car.wheel_slip_mps < 0.001 {
                    car.wheel_slip_mps = 0.0;
                }
            }
            car.traction_force_n = traction;

            let is_moving = abs_v > 0.001;
            moving[i] = is_moving;
            let signing = if v >= 0.0 { 1.0 } else { -1.0 };
            let resistance_signed = res_mag + curve_mag;
            let brake_signed = brake_force;

            // The gravity force field is positive uphill (OpenRails sign);
            // along the +s track direction gravity pulls the other way.
            let gravity_along = -gravity;
            if is_moving {
                // Resistance, curve drag and brakes oppose the velocity.
                applied_dynamic[i] =
                    gravity_along + traction - signing * (resistance_signed + brake_signed);
                driving_static[i] = 0.0;
                static_resistance[i] = 0.0;
            } else {
                // At rest: motive force and gravity must beat static
                // resistance and brake holding force to start moving.
                applied_dynamic[i] = 0.0;
                driving_static[i] = gravity_along + traction;
                let start_res = resistance_n(phys, 0.0, self.ambient_temp_c)
                    + curve_resistance_n(phys, 0.0, radius, cant, self.wagon_friction);
                static_resistance[i] = start_res + brake_force;
            }
        }

        // Solve the simple coupler forces for this step.
        let masses: Vec<f32> = self.cars.iter().map(|c| c.physics.mass_kg).collect();
        let total_force: Vec<f32> = (0..n)
            .map(|i| {
                if moving[i] {
                    applied_dynamic[i]
                } else {
                    driving_static[i]
                }
            })
            .collect();
        let slacks: Vec<f32> = self.couplers.iter().map(|c| c.slack_m).collect();
        let specs: Vec<CouplerSpec> = self
            .cars
            .iter()
            .take(n.saturating_sub(1))
            .map(|c| c.physics.coupler.clone())
            .collect();
        let solved = solve_coupler_forces(&masses, &total_force, &slacks, &specs);
        for i in 0..self.couplers.len() {
            let pair_force = solved.pair_forces_n.get(i).copied().unwrap_or(0.0);
            self.couplers[i].force_n = pair_force;
            if !self.couplers[i].broken {
                let spec = &specs[i.min(specs.len().saturating_sub(1))];
                if pair_force.abs() > spec.break1_n.min(spec.break2_n) {
                    self.couplers[i].broken = true;
                }
            }
        }

        // Integrate each car.
        let mut any_slip = false;
        let mut any_skid = false;
        for i in 0..n {
            let coupler_f = solved.car_coupler_forces_n.get(i).copied().unwrap_or(0.0);
            let car = &mut self.cars[i];
            car.coupler_force_n = coupler_f;
            let mass = car.physics.mass_kg.max(1.0);

            if moving[i] {
                let net = applied_dynamic[i] + coupler_f;
                car.total_force_n = net;
                let a = net / mass;
                car.acceleration_mps2 = a;
                let new_v = car.speed_mps + a * dt;
                // Do not let resistance/brakes reverse a car through zero in
                // one step: stop it at rest instead.
                if car.speed_mps != 0.0 && new_v.signum() != car.speed_mps.signum() {
                    car.speed_mps = 0.0;
                } else {
                    car.speed_mps = new_v;
                }
            } else {
                let drive = driving_static[i] + coupler_f;
                car.total_force_n = drive;
                let hold = static_resistance[i];
                if drive.abs() > hold + 1e-3 {
                    let a = (drive - drive.signum() * hold) / mass;
                    car.acceleration_mps2 = a;
                    let dv = a * dt;
                    if dv.abs() > 1e-5 {
                        car.speed_mps += dv;
                        // Remove residual tiny speed if it did not start.
                        if car.speed_mps.abs() < 1e-4 {
                            car.speed_mps = 0.0;
                        }
                    }
                } else {
                    car.acceleration_mps2 = 0.0;
                    car.speed_mps = 0.0;
                }
            }
            if car.wheel_slipping {
                any_slip = true;
            }
            if car.brake_skid {
                any_skid = true;
            }
        }

        // Coupler limits are rigid stops: when the faces reach the end of
        // their slack and move further apart (or further together), the
        // longitudinal speed difference is taken out as an inelastic
        // impulse. Without this the acceleration-only force balance would
        // keep a relative speed that the slack clamp cannot hold.
        let limits: Vec<f32> = (0..self.couplers.len())
            .map(|i| {
                let spec = &specs[i.min(specs.len().saturating_sub(1))];
                if spec.advanced {
                    let (_a, _b, z3t) = spec.tension_limits_m();
                    let (_c, _d, z3c) = spec.compression_limits_m();
                    z3t.max(z3c).max(spec.slack_2_m())
                } else {
                    spec.slack_2_m()
                }
            })
            .collect();
        for _ in 0..200 {
            let mut any = false;
            for i in 0..self.couplers.len() {
                let lim = limits[i];
                if lim <= 0.0 {
                    continue;
                }
                let slack = self.couplers[i].slack_m;
                let v0 = self.cars[i].speed_mps;
                let v1 = self.cars[i + 1].speed_mps;
                let predicted = slack + (v0 - v1) * dt;
                let hit_upper = v0 > v1 && predicted > lim;
                let hit_lower = v0 < v1 && predicted < -lim;
                if hit_upper || hit_lower {
                    let m0 = self.cars[i].physics.mass_kg.max(1.0);
                    let m1 = self.cars[i + 1].physics.mass_kg.max(1.0);
                    let v = (m0 * v0 + m1 * v1) / (m0 + m1);
                    self.cars[i].speed_mps = v;
                    self.cars[i + 1].speed_mps = v;
                    any = true;
                }
            }
            if !any {
                break;
            }
        }

        // Advance positions with the final coupled velocities.
        for car in self.cars.iter_mut() {
            car.s_m += car.speed_mps * dt;
        }

        // Update coupler slacks from the new velocities and clamp to the
        // OpenRails maximum slack (slack2). Advanced couplers allow their
        // full zone length.
        for i in 0..self.couplers.len() {
            let v0 = self.cars[i].speed_mps;
            let v1 = self.cars[i + 1].speed_mps;
            let limit = limits[i];
            let mut slack = self.couplers[i].slack_m + (v0 - v1) * dt;
            slack = slack.clamp(-limit, limit);
            self.couplers[i].slack_m = slack;
        }
        self.any_wheel_slip = any_slip;
        self.any_brake_skid = any_skid;

        // Re-place the cars with final positions so rendering and the next
        // frame see the updated track positions (tilt advance uses dt = 0).
        let speeds: Vec<f32> = self.cars.iter().map(|c| c.speed_mps).collect();
        self.place_all(track, 0.0, direction, &speeds);
    }

    /// Brake the whole train to a stop (convenience for tests).
    pub fn stop_time_s(&self) -> f32 {
        let v = self.cars.first().map(|c| c.speed_mps.abs()).unwrap_or(0.0);
        if v < 0.01 {
            0.0
        } else {
            let decel = self
                .cars
                .first()
                .map(|c| c.acceleration_mps2.abs())
                .unwrap_or(0.0)
                .max(0.01);
            v / decel
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::placement::place_car;
    use crate::route::TrackPath;

    fn flat_track() -> TrackPath {
        TrackPath::from_parts(
            "sim-flat".to_string(),
            "synthetic".to_string(),
            vec![("flat".to_string(), 10_000.0, 0.0, 0.0)],
        )
        .unwrap()
    }

    fn grade_track(grade: f32) -> TrackPath {
        TrackPath::from_parts(
            "sim-grade".to_string(),
            "synthetic".to_string(),
            vec![("grade".to_string(), 5_000.0, 0.0, grade)],
        )
        .unwrap()
    }

    fn wagon(mass_t: f32) -> VehiclePhysics {
        let mut p = VehiclePhysics::default_vehicle(20.0);
        p.mass_kg = mass_t * 1000.0;
        p.bogie_centre_length_m = 15.7;
        p.axle_offsets_m = vec![-8.65, -6.95, 6.95, 8.65];
        p.rigid_wheelbase_m = 1.7;
        p.max_braking_force_n = 150_000.0;
        p
    }

    #[test]
    fn gravity_rolls_a_free_car_down_a_grade() {
        let track = TrackPath::from_parts(
            "hill".to_string(),
            "synthetic".to_string(),
            vec![
                ("level".to_string(), 100.0, 0.0, 0.0),
                ("up".to_string(), 900.0, 0.0, 1.8),
            ],
        )
        .unwrap();
        let mut rt = TrainRuntime::new(vec![wagon(100.0)]);
        rt.cars[0].s_m = 500.0;
        let g_before = rt.cars[0].s_m;
        // No motive force, no brakes: gravity pulls the car downhill (-s).
        let mut saw_uphill_force = false;
        for _ in 0..600 {
            rt.step(0.05, &track, 0.0, 1.0, 0.0);
            if rt.cars[0].gravity_force_n > 10_000.0 {
                saw_uphill_force = true;
            }
        }
        assert!(saw_uphill_force, "gravity force should be positive uphill");
        assert!(
            rt.cars[0].s_m < g_before - 10.0,
            "car should roll downhill: {} -> {}",
            g_before,
            rt.cars[0].s_m
        );
        assert!(
            rt.cars[0].speed_mps < -1.0,
            "speed {}",
            rt.cars[0].speed_mps
        );
    }

    #[test]
    fn per_car_gravity_and_resistance_match_openrails_on_grade() {
        // 100 t car on an uphill +1.8% grade.
        let track = grade_track(1.8);
        let mut rt = TrainRuntime::new(vec![wagon(100.0)]);
        rt.cars[0].s_m = 1000.0;
        rt.cars[0].speed_mps = 0.0;
        rt.step(0.01, &track, 0.0, 1.0, 0.0);
        let g = rt.cars[0].gravity_force_n;
        assert!((g / 1000.0 - 17.65).abs() < 0.05, "gravity {g}");
        // The fitted body pitch makes the bogies follow the rail height.
        let frame = rt.cars[0].frame.as_ref().unwrap();
        assert!((frame.pitch_rad.to_degrees() - 1.031).abs() < 0.005);
        assert!(
            (rt.cars[0].resistance_force_n - resistance_n(&rt.cars[0].physics, 0.0, 20.0)).abs()
                < 1.0
        );

        // A car at rest on the grade must not roll uphill; it rolls back
        // once gravity beats the starting resistance.
        for _ in 0..200 {
            rt.step(0.05, &track, 0.0, 1.0, 0.0);
        }
        assert!(rt.cars[0].speed_mps < 0.0, "should roll back downhill");
        // At rest, it does not move when net force is below resistance.
        let mut flat = TrainRuntime::new(vec![wagon(100.0)]);
        flat.step(0.05, &flat_track(), 0.0, 1.0, 0.0);
        assert_eq!(flat.cars[0].speed_mps, 0.0);
        assert_eq!(flat.cars[0].s_m, 0.0);
    }

    #[test]
    fn resistance_opposes_motion() {
        let mut p = wagon(100.0);
        let v = 20.0_f32;
        let res = resistance_n(&p, v, 20.0);
        assert!(res > 0.0);
        // A car coasting on flat track decelerates.
        let track = flat_track();
        let mut rt = TrainRuntime::new(vec![p.clone()]);
        rt.cars[0].s_m = 200.0;
        rt.cars[0].speed_mps = v;
        for _ in 0..20 {
            rt.step(0.05, &track, 0.0, 1.0, 0.0);
        }
        assert!(rt.cars[0].speed_mps < v, "coasting must slow down");
        assert!(rt.cars[0].acceleration_mps2 < 0.0);
        // Reversing: the same resistance pushes the other way.
        rt.cars[0].speed_mps = -v;
        rt.step(0.05, &track, 0.0, 1.0, 0.0);
        assert!(rt.cars[0].acceleration_mps2 > 0.0);
        p = wagon(100.0);
        let _ = p;
    }

    fn simple_loco_and_wagons(n_wagons: usize) -> Vec<VehiclePhysics> {
        let mut loco = VehiclePhysics::default_vehicle(20.0);
        loco.mass_kg = 130_000.0;
        loco.power_w = 2_460_000.0;
        loco.max_tractive_force_n = 409_000.0;
        loco.max_speed_mps = 33.5;
        loco.bogie_centre_length_m = 13.0;
        loco.axle_offsets_m = vec![-7.0, -4.5, -2.0, 2.0, 4.5, 7.0];
        loco.powered_axles = 6;
        loco.adhesion_multiplier = 1.3;
        let mut v = vec![loco];
        for _ in 0..n_wagons {
            v.push(wagon(75.0));
        }
        v
    }

    #[test]
    fn running_gear_slack_takeup_60s() {
        // 10 cars: loco + 9 wagons, starting from rest with full throttle.
        let track = flat_track();
        let vehicles = simple_loco_and_wagons(9);
        // Total slack = 9 couplers * 0.03 m.
        let total_slack = 9.0 * SIMPLE_COUPLER_SLACK_1_M;
        let mut rt = TrainRuntime::new(vehicles);
        rt.set_positions(900.0);
        let start: Vec<f32> = rt.cars.iter().map(|c| c.s_m).collect();
        let mut first_move_time = vec![None; rt.cars.len()];
        for step in 0..1200 {
            rt.step(0.05, &track, 1.0, 1.0, 0.0);
            for i in 0..rt.cars.len() {
                if first_move_time[i].is_none() && rt.cars[i].speed_mps.abs() > 0.02 {
                    first_move_time[i] = Some(step as f32 * 0.05);
                }
            }
        }
        // Every car has moved after 60 s.
        for (i, car) in rt.cars.iter().enumerate() {
            assert!(
                car.s_m > start[i] + 1.0,
                "car {i} did not move: {} -> {}",
                start[i],
                car.s_m
            );
            assert!(first_move_time[i].is_some(), "car {i} never started");
        }
        // The first car moved more than the last, by no more than the total
        // slack plus small numerical drift.
        let moved_first = rt.cars[0].s_m - start[0];
        let moved_last = rt.cars[rt.cars.len() - 1].s_m - start[rt.cars.len() - 1];
        let diff = moved_first - moved_last;
        assert!(
            diff >= -0.05 && diff <= total_slack + 0.05,
            "first moved {moved_first}, last {moved_last}, diff {diff}, total slack {total_slack}"
        );
        // The whole train is rolling forward.
        for car in &rt.cars {
            assert!(car.speed_mps > 1.0, "speed {}", car.speed_mps);
        }
        // Couplers transfer the pull: trailing cars carry a tension force.
        assert!(
            rt.couplers[0].force_n < 0.0,
            "coupler 0 {}",
            rt.couplers[0].force_n
        );
    }

    #[test]
    fn brake_holds_at_standstill_and_stops_from_speed() {
        let track = flat_track();
        let mut p = wagon(30.0);
        p.max_braking_force_n = 300_000.0;
        let mut rt = TrainRuntime::new(vec![p.clone()]);
        rt.cars[0].s_m = 500.0;
        // Apply full brake and advance air until full cylinder.
        for _ in 0..400 {
            rt.step(0.05, &track, 0.0, 1.0, 1.0);
        }
        assert!(rt.cars[0].brake_force_n > 100_000.0);
        let held_s = rt.cars[0].s_m;
        assert_eq!(rt.cars[0].speed_mps, 0.0, "brake holds at standstill");
        // Apply gentle motive force that is below the brake holding force.
        for _ in 0..20 {
            rt.step(0.05, &track, 0.1, 1.0, 1.0);
        }
        // No traction on a wagon anyway; position stays fixed.
        assert!((rt.cars[0].s_m - held_s).abs() < 1e-3);

        // Now brakes released: a loco train at speed stops under full brake.
        let mut loco = VehiclePhysics::default_vehicle(20.0);
        loco.mass_kg = 80_000.0;
        loco.power_w = 1_000_000.0;
        loco.max_tractive_force_n = 150_000.0;
        loco.max_braking_force_n = 300_000.0;
        let mut rt = TrainRuntime::new(vec![loco, wagon(30.0)]);
        rt.set_positions(500.0);
        rt.set_speeds(10.0 / 3.6 * 5.0); // 50 km/h
        // Release first, then full brake.
        rt.step(0.05, &track, 0.0, 1.0, 0.0);
        let mut stopped_at = None;
        for step in 1..=1200 {
            rt.step(0.05, &track, 0.0, 1.0, 1.0);
            if stopped_at.is_none() && rt.cars.iter().all(|c| c.speed_mps.abs() < 0.02) {
                stopped_at = Some(step as f32 * 0.05);
            }
        }
        assert!(stopped_at.is_some(), "train must stop under full brake");
        let t = stopped_at.unwrap();
        assert!(t > 1.0 && t < 60.0, "stop time {t} s");
    }

    #[test]
    fn low_adhesion_rail_slips_but_still_pulls_at_grip() {
        let track = flat_track();
        let mut loco = VehiclePhysics::default_vehicle(20.0);
        loco.mass_kg = 129_900.0;
        loco.power_w = 2_460_000.0;
        loco.max_tractive_force_n = 409_000.0;
        loco.max_speed_mps = 33.5;
        loco.axle_offsets_m = vec![-5.0, -3.0, -1.0, 1.0, 3.0, 5.0];
        loco.powered_axles = 6;
        let mut rt = TrainRuntime::new(vec![loco.clone()]);
        rt.cars[0].s_m = 500.0;
        rt.weather = Weather::Clear;
        for _ in 0..20 {
            rt.step(0.05, &track, 0.8, 1.0, 0.0);
        }
        let dry_force = rt.cars[0].traction_force_n;
        assert!(!rt.cars[0].wheel_slipping, "clear rail should not slip");

        // Rain 0.8 and snow 0.6 follow OpenRails weather factors. Snow at
        // full throttle exceeds the grip and starts a slip.
        let mut rt_rain = TrainRuntime::new(vec![loco.clone()]);
        rt_rain.cars[0].s_m = 500.0;
        rt_rain.weather = Weather::Rain;
        for _ in 0..20 {
            rt_rain.step(0.05, &track, 0.8, 1.0, 0.0);
        }
        assert!(
            !rt_rain.cars[0].wheel_slipping,
            "rain grip covers 80% throttle"
        );
        let rain_grip = grip_force_n(&rt_rain.cars[0].physics, 0.0, Weather::Rain);
        assert!(rain_grip < grip_force_n(&loco, 0.0, Weather::Clear));

        let mut rt_snow = TrainRuntime::new(vec![loco]);
        rt_snow.cars[0].s_m = 500.0;
        rt_snow.weather = Weather::Snow;
        for _ in 0..20 {
            rt_snow.step(0.05, &track, 1.0, 1.0, 0.0);
        }
        assert!(
            rt_snow.any_wheel_slip,
            "snow rail must slip at full throttle"
        );
        assert!(rt_snow.cars[0].traction_force_n < dry_force);
        // OpenRails simple adhesion caps traction at the snow grip; it must
        // not collapse to zero while the throttle stays high.
        let snow_grip = grip_force_n(
            &rt_snow.cars[0].physics,
            rt_snow.cars[0].speed_mps.abs(),
            Weather::Snow,
        );
        // Traction was computed at the speed before the last integration step.
        assert!((rt_snow.cars[0].traction_force_n - snow_grip).abs() < 5_000.0);
        assert!(
            rt_snow.cars[0].speed_mps > 0.0,
            "snow train must still pull away"
        );
    }

    #[test]
    fn snow_train_pulls_away_at_sane_throttle() {
        let track = flat_track();
        let mut loco = VehiclePhysics::default_vehicle(20.0);
        loco.mass_kg = 129_900.0;
        loco.power_w = 2_460_000.0;
        loco.max_tractive_force_n = 409_000.0;
        loco.max_speed_mps = 33.5;
        loco.axle_offsets_m = vec![-5.0, -3.0, -1.0, 1.0, 3.0, 5.0];
        loco.powered_axles = 6;
        let mut rt = TrainRuntime::new(vec![loco]);
        rt.cars[0].s_m = 500.0;
        rt.weather = Weather::Snow;
        // 40% throttle: below the OpenRails snow adhesion limit.
        for _ in 0..100 {
            rt.step(0.05, &track, 0.4, 1.0, 0.0);
        }
        assert!(
            rt.cars[0].speed_mps > 1.0,
            "snow train should pull away: {}",
            rt.cars[0].speed_mps
        );
        assert!(!rt.cars[0].wheel_slipping);
        // Full throttle slips at low speed, but simple adhesion still applies
        // grip force, so it keeps pulling instead of staying still.
        let mut rt_full = TrainRuntime::new(vec![rt.cars[0].physics.clone()]);
        rt_full.cars[0].s_m = 500.0;
        rt_full.weather = Weather::Snow;
        let mut slipped = false;
        for _ in 0..100 {
            rt_full.step(0.05, &track, 1.0, 1.0, 0.0);
            slipped |= rt_full.cars[0].wheel_slipping;
        }
        assert!(slipped, "snow full throttle should slip at start");
        assert!(
            rt_full.cars[0].speed_mps > 1.0,
            "full throttle must still pull at grip"
        );
    }

    #[test]
    fn placement_matches_standalone_on_hill() {
        let track = TrackPath::from_parts(
            "hill".to_string(),
            "synthetic".to_string(),
            vec![
                ("level".to_string(), 200.0, 0.0, 0.0),
                ("climb".to_string(), 1000.0, 0.0, 1.8),
            ],
        )
        .unwrap();
        let p = wagon(100.0);
        let mut rt = TrainRuntime::new(vec![p.clone()]);
        rt.cars[0].s_m = 700.0;
        rt.step(0.02, &track, 0.0, 1.0, 0.0);
        let frame = rt.cars[0].frame.clone().unwrap();
        let mut tilt = 0.0;
        let direct = place_car(&p, &track, 700.0, 0.0, 1.0, 0.02, &mut tilt);
        assert!((frame.position - direct.position).length() < 1e-4);
        assert!((frame.pitch_rad - direct.pitch_rad).abs() < 1e-5);
        assert!(
            (frame.position.y - (track.sample(700.0).position.y + REFERENCE_HEIGHT_M)).abs() < 1e-3
        );
    }
}
