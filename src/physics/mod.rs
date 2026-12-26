//! OpenRails-compatible train physics.
//!
//! Every formula in this module is written from the published OpenRails
//! behaviour and the OpenRails documentation, in our own Rust code. It covers
//! per-vehicle data, bogie and axle placement on the rails, cant and tilt,
//! per-car gravity and resistance, couplers, traction and adhesion, air
//! brakes, wheel slip and weather.

pub mod brakes;
pub mod couplers;
pub mod forces;
pub mod placement;
pub mod sim;
pub mod traction;

pub use brakes::{
    AirBrakeState, brake_shoe_friction_factor, curve_shoe_friction, skid_limited_force,
};
pub use couplers::{
    CouplerForce, CouplerState, solve_advanced_coupler_force, solve_coupler_forces,
    solve_simple_coupler_force,
};
pub use forces::{
    curve_resistance_n, davis_a_value, davis_b_value, gravity_force_n, openrails_legacy_friction,
    resistance_n,
};
pub use placement::{CarFrame, PlacementRequest, place_car, spawn_frame};
pub use sim::{CarRuntime, TrainRuntime};
pub use traction::{
    Weather, adhesion_coefficient, adhesion_force_n, available_traction_force_n,
    sliding_adhesion_force_n, traction_force_n, wagon_friction_coefficient,
};

/// Standard gravity, m/s^2 (OpenRails `GravitationalAccelerationMpS2`).
pub const GRAVITY: f32 = 9.806_65;

/// Height of the rolling stock reference point above the rail top, m
/// (OpenRails `CalcElevationPositionOffset`).
pub const REFERENCE_HEIGHT_M: f32 = 0.275;

/// Standard track gauge, m.
pub const TRACK_GAUGE_M: f32 = 1.435;

/// Default bogie pivot height above the reference point, m.
pub const BOGIE_PIVOT_HEIGHT_M: f32 = 1.06;

/// Default bogie centre length from vehicle length: length - 4.3 m.
pub const BOGIE_CENTRE_INSET_M: f32 = 4.3;

/// Default wheel radius, m.
pub const WHEEL_RADIUS_M: f32 = 0.4572;

/// Default rigid wheelbases, m (OpenRails `RigidWheelBaseM`).
pub const RIGID_WHEELBASE_FREIGHT_M: f32 = 1.6764;
pub const RIGID_WHEELBASE_PASSENGER_M: f32 = 2.4384;
pub const RIGID_WHEELBASE_LOCO_3AXLE_M: f32 = 3.5052;

/// Transport times used by the simple coupler model, m and N/m.
pub const SIMPLE_COUPLER_SLACK_1_M: f32 = 0.03;
pub const SIMPLE_COUPLER_SLACK_2_M: f32 = 0.035;
pub const SIMPLE_COUPLER_STIFFNESS_NP_M: f32 = 2.0e7;

/// OpenRails wagon/rail friction default.
pub const WAGON_FRICTION_DEFAULT: f32 = 0.35;

/// Brake shoe skid friction (OpenRails `SkidFriction`).
pub const SKID_FRICTION_DEFAULT: f32 = 0.08;

pub const KPH_PER_MPS: f32 = 3.6;
pub const MPS_PER_MPH: f32 = 0.447_04;
pub const KG_PER_UK_TON: f32 = 1016.046_9;
pub const KG_PER_US_TON: f32 = 907.184_74;

/// Wheel bearing types from OpenRails `MSTSWagon.BearingTypes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BearingType {
    Friction,
    Roller,
    Low,
    Grease,
}

impl Default for BearingType {
    fn default() -> Self {
        BearingType::Friction
    }
}

/// Vehicle type used by the Davis formulas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WagonType {
    Freight,
    Passenger,
    Engine,
    Tender,
}

impl Default for WagonType {
    fn default() -> Self {
        WagonType::Freight
    }
}

/// Coupler description: the simple model plus the OpenRails three-zone
/// advanced coupler fields.
#[derive(Debug, Clone, PartialEq)]
pub struct CouplerSpec {
    /// Zero length of the coupler, m (`R0`).
    pub r0_x_m: f32,
    pub r0_diff_m: f32,
    pub r0_y_m: f32,
    pub rigid: bool,
    pub simple_stiffness_np_m: f32,
    pub break1_n: f32,
    pub break2_n: f32,
    /// Advanced tension zone values (metres, N/m).
    pub tension_r0_y_m: f32,
    pub tension_slack_a_m: f32,
    pub tension_slack_b_m: f32,
    pub tension_stiffness_1_np_m: f32,
    pub tension_stiffness_2_np_m: f32,
    /// Advanced compression zone values.
    pub compression_r0_y_m: f32,
    pub compression_slack_a_m: f32,
    pub compression_slack_b_m: f32,
    pub compression_stiffness_1_np_m: f32,
    pub compression_stiffness_2_np_m: f32,
    pub advanced: bool,
}

impl Default for CouplerSpec {
    fn default() -> Self {
        Self {
            r0_x_m: 0.0,
            r0_diff_m: 0.0,
            r0_y_m: 0.0,
            rigid: false,
            simple_stiffness_np_m: SIMPLE_COUPLER_STIFFNESS_NP_M,
            break1_n: 1.0e10,
            break2_n: 1.0e10,
            tension_r0_y_m: 0.0,
            tension_slack_a_m: 0.1,
            tension_slack_b_m: 0.1,
            tension_stiffness_1_np_m: 1.0e7,
            tension_stiffness_2_np_m: 2.0e7,
            compression_r0_y_m: 0.0,
            compression_slack_a_m: 0.1,
            compression_slack_b_m: 0.1,
            compression_stiffness_1_np_m: 1.0e7,
            compression_stiffness_2_np_m: 2.0e7,
            advanced: false,
        }
    }
}

impl CouplerSpec {
    /// OpenRails `GetMaximumSimpleCouplerSlack1M`.
    pub fn slack_1_m(&self) -> f32 {
        if self.rigid {
            0.000_1
        } else if self.r0_diff_m > 0.0 {
            self.r0_diff_m
        } else {
            SIMPLE_COUPLER_SLACK_1_M
        }
    }

    /// OpenRails `GetMaximumSimpleCouplerSlack2M`.
    pub fn slack_2_m(&self) -> f32 {
        if self.rigid {
            0.000_2
        } else {
            SIMPLE_COUPLER_SLACK_2_M
        }
    }

    pub fn zero_length_m(&self) -> f32 {
        self.r0_x_m.clamp(0.0, 0.5)
    }

    pub fn stiffness_np_m(&self) -> f32 {
        if self.rigid {
            10.0 * self.simple_stiffness_np_m
        } else {
            self.simple_stiffness_np_m
        }
    }

    /// Maximum tension slack of zone 1 (free play), zone 2 and zone 3.
    pub fn tension_limits_m(&self) -> (f32, f32, f32) {
        if self.rigid {
            (0.000_01, 0.000_1, 0.000_2)
        } else {
            let z1 = self.tension_r0_y_m;
            let z2 = z1 + self.tension_slack_a_m;
            let b = if self.tension_slack_b_m == 0.0 {
                0.1
            } else {
                self.tension_slack_b_m
            };
            (z1, z2, z2 + b)
        }
    }

    pub fn compression_limits_m(&self) -> (f32, f32, f32) {
        if self.rigid {
            (0.000_05, 0.000_1, 0.000_2)
        } else {
            let z1 = self.compression_r0_y_m;
            let z2 = z1 + self.compression_slack_a_m;
            let b = if self.compression_slack_b_m == 0.0 {
                0.1
            } else {
                self.compression_slack_b_m
            };
            (z1, z2, z2 + b)
        }
    }

    pub fn tension_stiffness(&self) -> (f32, f32) {
        if self.rigid {
            (
                10.0 * self.tension_stiffness_1_np_m,
                10.0 * self.tension_stiffness_1_np_m,
            )
        } else {
            (self.tension_stiffness_1_np_m, self.tension_stiffness_2_np_m)
        }
    }

    pub fn compression_stiffness(&self) -> (f32, f32) {
        if self.rigid {
            (
                10.0 * self.compression_stiffness_1_np_m,
                10.0 * self.compression_stiffness_1_np_m,
            )
        } else {
            (
                self.compression_stiffness_1_np_m,
                self.compression_stiffness_2_np_m,
            )
        }
    }
}

/// A throttle/speed tractive force table (`ORTSMaxTractiveForceCurves`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TractionCurve {
    /// One row per throttle value: `(throttle 0..1, points (speed m/s, force N))`.
    pub rows: Vec<(f32, Vec<(f32, f32)>)>,
}

impl TractionCurve {
    /// OpenRails `InterpolatorDiesel2D.Get(t, speed)`: linear interpolation in
    /// speed inside each throttle row, then linear interpolation across
    /// throttle rows.
    pub fn get(&self, throttle: f32, speed_mps: f32) -> f32 {
        if self.rows.is_empty() || throttle <= 0.0 {
            return 0.0;
        }
        let t = throttle.clamp(0.0, 1.0);
        let mut rows: Vec<(f32, f32)> = self
            .rows
            .iter()
            .map(|(th, pts)| (*th, interpolate_points(pts, speed_mps.abs())))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        if t <= rows[0].0 {
            return rows[0].1;
        }
        let last = rows.len() - 1;
        if t >= rows[last].0 {
            return rows[last].1;
        }
        for pair in rows.windows(2) {
            let (t0, f0) = pair[0];
            let (t1, f1) = pair[1];
            if t >= t0 && t <= t1 {
                if (t1 - t0).abs() < 1e-9 {
                    return f1;
                }
                let a = (t - t0) / (t1 - t0);
                return f0 + (f1 - f0) * a;
            }
        }
        rows[last].1
    }
}

fn interpolate_points(points: &[(f32, f32)], x: f32) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    if points.len() == 1 {
        return points[0].1;
    }
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    if x <= sorted[0].0 {
        return sorted[0].1;
    }
    let last = sorted.len() - 1;
    if x >= sorted[last].0 {
        return sorted[last].1;
    }
    for pair in sorted.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if x >= x0 && x <= x1 {
            if (x1 - x0).abs() < 1e-9 {
                return y1;
            }
            let a = (x - x0) / (x1 - x0);
            return y0 + (y1 - y0) * a;
        }
    }
    sorted[last].1
}

/// All physics data for one vehicle in the consist.
#[derive(Debug, Clone, PartialEq)]
pub struct VehiclePhysics {
    pub mass_kg: f32,
    pub power_w: f32,
    pub max_tractive_force_n: f32,
    pub max_braking_force_n: f32,
    pub max_speed_mps: f32,
    pub length_m: f32,
    /// MSTS `Size` length or OpenRails `ORTSLengthCouplerFace`, m. Cars are
    /// spaced by half of each coupler-face length plus the coupler gap.
    pub coupler_face_length_m: f32,
    /// OpenRails `ORTSLengthCarBody` (body ends), m.
    pub car_body_length_m: f32,
    pub bogie_centre_length_m: f32,
    pub bogie_pivot_height_m: f32,
    pub bogie_count: usize,
    /// Axle offsets from the vehicle centre, m, positive towards the front.
    pub axle_offsets_m: Vec<f32>,
    pub powered_axles: usize,
    /// True for electric locomotives (quadratic throttle response).
    pub electric: bool,
    pub wheel_radius_m: f32,
    pub rigid_wheelbase_m: f32,
    pub davis_a_n: f32,
    pub davis_b_n_per_ms: f32,
    pub davis_c_n_per_ms2: f32,
    /// Extra starting friction from `ORTSStandstillFriction`; zero uses the
    /// OpenRails Davis low-speed formula.
    pub standstill_friction_n: f32,
    pub merge_speed_mps: f32,
    pub bearing_type: BearingType,
    pub wagon_type: WagonType,
    pub frontal_area_m2: f32,
    pub drag_constant: f32,
    pub tilting: bool,
    pub traction_curve: Option<TractionCurve>,
    pub max_continuous_force_n: f32,
    pub unloading_speed_mps: f32,
    /// Brake cylinder pressure when full service, psi.
    pub max_cylinder_pressure_psi: f32,
    pub reference_pressure_psi: f32,
    pub cylinder_spring_pressure_psi: f32,
    pub brake_pipe_pressure_psi: f32,
    pub skid_friction: f32,
    pub adhesion_multiplier: f32,
    /// OpenRails `ORTSCurtius_Kniffler` A, B, C (default 7.5, 44.0, 0.161).
    pub curtius_kniffler_a: f32,
    pub curtius_kniffler_b: f32,
    pub curtius_kniffler_c: f32,
    pub coupler: CouplerSpec,
}

impl VehiclePhysics {
    /// A 100 t default vehicle matching the OpenRails defaults.
    pub fn default_vehicle(length_m: f32) -> Self {
        let bogie_centre = (length_m - BOGIE_CENTRE_INSET_M).max(1.0);
        let rigid_wheelbase = RIGID_WHEELBASE_FREIGHT_M;
        let mass_kg = 100_000.0;
        let axles = default_axle_offsets(bogie_centre, rigid_wheelbase, 2, 2);
        let axle_count = axles.len() as f32;
        let davis_a_n = davis_a_value(BearingType::Friction, mass_kg, axle_count as usize);
        let davis_b_n_per_ms = davis_b_value(
            BearingType::Friction,
            mass_kg,
            axle_count as usize,
            WagonType::Freight,
        );
        let frontal_area = 2.9 * 3.4;
        let drag_constant = 0.0005;
        let davis_c = davis_c_value(frontal_area, drag_constant);
        Self {
            mass_kg,
            power_w: 0.0,
            max_tractive_force_n: 0.0,
            max_braking_force_n: 80_000.0,
            max_speed_mps: 100.0 / 3.6,
            length_m,
            coupler_face_length_m: length_m,
            car_body_length_m: (length_m - 0.8).max(1.0),
            bogie_centre_length_m: bogie_centre,
            bogie_pivot_height_m: BOGIE_PIVOT_HEIGHT_M,
            bogie_count: 2,
            axle_offsets_m: axles,
            powered_axles: 0,
            electric: false,
            wheel_radius_m: WHEEL_RADIUS_M,
            rigid_wheelbase_m: rigid_wheelbase,
            davis_a_n,
            davis_b_n_per_ms,
            davis_c_n_per_ms2: davis_c,
            standstill_friction_n: 0.0,
            merge_speed_mps: 5.0 * MPS_PER_MPH,
            bearing_type: BearingType::Friction,
            wagon_type: WagonType::Freight,
            frontal_area_m2: frontal_area,
            drag_constant,
            tilting: false,
            traction_curve: None,
            max_continuous_force_n: 0.0,
            unloading_speed_mps: 0.0,
            max_cylinder_pressure_psi: 64.0,
            reference_pressure_psi: 64.0,
            cylinder_spring_pressure_psi: 0.0,
            brake_pipe_pressure_psi: 90.0,
            skid_friction: SKID_FRICTION_DEFAULT,
            // OpenRails basic adhesion model scales the calculated grip by
            // at least 1.3 (Simulator.Settings.AdhesionFactor 100% = 1.0).
            adhesion_multiplier: 1.3,
            curtius_kniffler_a: 7.5,
            curtius_kniffler_b: 44.0,
            curtius_kniffler_c: 0.161,
            coupler: CouplerSpec::default(),
        }
    }

    pub fn axle_count(&self) -> usize {
        self.axle_offsets_m.len()
    }

    pub fn axle_load_kg(&self) -> f32 {
        if self.axle_count() == 0 {
            self.mass_kg
        } else {
            self.mass_kg / self.axle_count() as f32
        }
    }

    /// Mass carried on the driving axles, kg.
    pub fn adhesive_mass_kg(&self) -> f32 {
        if self.powered_axles == 0 {
            0.0
        } else {
            self.mass_kg * self.powered_axles as f32 / self.axle_count().max(1) as f32
        }
    }

    /// Bogie centre offsets from the vehicle centre, m.
    pub fn bogie_offsets_m(&self) -> Vec<f32> {
        match self.bogie_count {
            0 => vec![0.0],
            1 => vec![0.0],
            n => (0..n)
                .map(|i| {
                    -self.bogie_centre_length_m * 0.5
                        + self.bogie_centre_length_m * i as f32 / (n - 1) as f32
                })
                .collect(),
        }
    }

    pub fn is_powered(&self) -> bool {
        self.power_w > 0.0 || self.max_tractive_force_n > 0.0 || self.traction_curve.is_some()
    }
}

/// Build the default axle offsets for a bogie layout.
pub fn default_axle_offsets(
    bogie_centre_length_m: f32,
    rigid_wheelbase_m: f32,
    bogie_count: usize,
    axles_per_bogie: usize,
) -> Vec<f32> {
    let bogie_count = bogie_count.max(1);
    let offsets: Vec<f32> = match bogie_count {
        1 => vec![0.0],
        n => (0..n)
            .map(|i| {
                -bogie_centre_length_m * 0.5 + bogie_centre_length_m * i as f32 / (n - 1) as f32
            })
            .collect(),
    };
    let per_axle: Vec<f32> = match axles_per_bogie {
        0 | 1 => vec![0.0],
        2 => vec![-rigid_wheelbase_m * 0.5, rigid_wheelbase_m * 0.5],
        n => (0..n)
            .map(|i| -rigid_wheelbase_m * 0.5 + rigid_wheelbase_m * i as f32 / (n - 1) as f32)
            .collect(),
    };
    let mut out = Vec::new();
    for b in &offsets {
        for a in &per_axle {
            out.push(b + a);
        }
    }
    out.sort_by(f32::total_cmp);
    out
}

/// Convert US tons to kg.
pub fn us_tons_to_kg(t: f32) -> f32 {
    t * KG_PER_US_TON
}

pub fn kg_to_us_tons(kg: f32) -> f32 {
    kg / KG_PER_US_TON
}

pub fn kg_to_uk_tons(kg: f32) -> f32 {
    kg / KG_PER_UK_TON
}

pub fn lbf_to_n(lbf: f32) -> f32 {
    lbf * 4.448_221_6
}

/// Davis drag constant to SI C (N / (m/s)^2) from frontal area and the
/// imperial drag constant. OpenRails: `lbf/mph^2` on area in ft^2.
pub fn davis_c_value(frontal_area_m2: f32, drag_constant: f32) -> f32 {
    let ft2 = frontal_area_m2 / (0.3048_f32 * 0.3048);
    // lbf / mph^2 -> N / (m/s)^2
    let factor = 4.448_221_6 / (MPS_PER_MPH * MPS_PER_MPH);
    ft2 * drag_constant * factor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traction_curve_interpolates_speed_and_throttle() {
        let curve = TractionCurve {
            rows: vec![
                (0.5, vec![(0.0, 200_000.0), (20.0, 100_000.0)]),
                (1.0, vec![(0.0, 400_000.0), (20.0, 200_000.0)]),
            ],
        };
        assert!((curve.get(1.0, 0.0) - 400_000.0).abs() < 0.1);
        assert!((curve.get(1.0, 10.0) - 300_000.0).abs() < 0.1);
        assert!((curve.get(0.75, 10.0) - 225_000.0).abs() < 0.1);
        assert_eq!(curve.get(0.0, 10.0), 0.0);
    }

    #[test]
    fn defaults_are_finite_and_positive() {
        let v = VehiclePhysics::default_vehicle(23.0);
        assert!((v.bogie_centre_length_m - 18.7).abs() < 1e-4);
        assert!((v.wheel_radius_m - 0.4572).abs() < 1e-6);
        assert!(v.bogie_pivot_height_m > 0.0);
        assert!(v.axle_offsets_m.len() == 4);
        assert!(v.davis_a_n > 0.0 && v.davis_b_n_per_ms > 0.0);
    }
}
