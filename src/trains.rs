//! Catalog of trains the player can pick in the menu.
//!
//! The real British classes, their numbers, consists and specs live in
//! `assets/trains.ron`. All cars are modelled in code from many parts (see
//! `train.rs`), because no suitably licensed British glTF models were found.

use bevy::prelude::*;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum TrainKind {
    DieselLoco,
    Hst,
    Dmu,
    /// Electric locomotive or EMU: no diesel sound, electric hum instead.
    Electric,
    /// Small shunter: slow and heavy.
    Shunter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum VehicleKind {
    Loco,
    PowerCar,
    DmuCar,
    Coach,
    Wagon,
}

impl VehicleKind {
    pub fn is_powered(self) -> bool {
        matches!(
            self,
            VehicleKind::Loco | VehicleKind::PowerCar | VehicleKind::DmuCar
        )
    }

    pub fn has_cab(self) -> bool {
        matches!(
            self,
            VehicleKind::Loco | VehicleKind::PowerCar | VehicleKind::DmuCar
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Livery {
    Gbrf,
    Intercity,
    Northern,
    Coal,
    /// Silver body, red doors and stripe, dark window band.
    Pendolino,
    /// BR green with a yellow warning panel.
    BrGreen,
}

/// Optional per-vehicle physics values. Missing values are derived from the
/// train totals and the vehicle kind. OpenRails `.eng` / `.wag` loaders fill
/// these from the vehicle files.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VehiclePhysicsSpec {
    pub mass_t: Option<f32>,
    pub power_kw: Option<f32>,
    pub max_tractive_kn: Option<f32>,
    pub max_brake_kn: Option<f32>,
    pub max_speed_kmh: Option<f32>,
    /// OpenRails `ORTSLengthCarBody`, m.
    pub length_carbody_m: Option<f32>,
    /// OpenRails `ORTSLengthCouplerFace`, m.
    pub length_coupler_face_m: Option<f32>,
    pub bogie_centre_length_m: Option<f32>,
    pub bogie_pivot_height_m: Option<f32>,
    pub bogie_count: Option<usize>,
    pub axle_offsets_m: Option<Vec<f32>>,
    pub powered_axles: Option<usize>,
    pub wheel_radius_m: Option<f32>,
    pub rigid_wheelbase_m: Option<f32>,
    pub tilting: Option<bool>,
    pub electric: Option<bool>,
    pub type_: Option<String>,
    pub bearing_type: Option<String>,
    pub davis_a_n: Option<f32>,
    pub davis_b_n_per_ms: Option<f32>,
    pub davis_c_n_per_ms2: Option<f32>,
    pub standstill_friction_n: Option<f32>,
    pub merge_speed_mps: Option<f32>,
    pub frontal_area_m2: Option<f32>,
    pub drag_constant: Option<f32>,
    pub max_cylinder_pressure_psi: Option<f32>,
    pub reference_pressure_psi: Option<f32>,
    pub cylinder_spring_pressure_psi: Option<f32>,
    pub brake_pipe_pressure_psi: Option<f32>,
    pub skid_friction: Option<f32>,
    pub adhesion_multiplier: Option<f32>,
    pub curtius_kniffler_a: Option<f32>,
    pub curtius_kniffler_b: Option<f32>,
    pub curtius_kniffler_c: Option<f32>,
    pub max_continuous_force_n: Option<f32>,
    pub unloading_speed_mps: Option<f32>,
    pub r0_x_m: Option<f32>,
    pub simple_stiffness_np_m: Option<f32>,
    /// Advanced coupler values from OpenRails files.
    pub tension_r0_y_m: Option<f32>,
    pub tension_slack_a_m: Option<f32>,
    pub tension_slack_b_m: Option<f32>,
    pub tension_stiffness_1_np_m: Option<f32>,
    pub tension_stiffness_2_np_m: Option<f32>,
    pub compression_r0_y_m: Option<f32>,
    pub compression_slack_a_m: Option<f32>,
    pub compression_slack_b_m: Option<f32>,
    pub compression_stiffness_1_np_m: Option<f32>,
    pub compression_stiffness_2_np_m: Option<f32>,
    pub break1_n: Option<f32>,
    pub break2_n: Option<f32>,
    pub rigid_coupler: Option<bool>,
    pub advanced_coupler: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VehicleSpec {
    pub kind: VehicleKind,
    pub length_m: f32,
    pub livery: Livery,
    pub label: String,
    /// MSTS / OpenRails shape file name (`.s`) from the `.eng` or `.wag`.
    /// Built-in trains have no shape and are drawn from code.
    #[serde(default)]
    pub shape: Option<String>,
    /// Folder that holds the `.eng` / `.wag` and its shape and texture
    /// files. Used with `shape`.
    #[serde(default)]
    pub shape_folder: Option<PathBuf>,
    /// Per-vehicle physics values. Empty for built-in vehicles unless the
    /// asset file overrides them.
    #[serde(default)]
    pub physics: VehiclePhysicsSpec,
    /// Sound definition files named by `Sound (...)` in the `.eng` or `.wag`.
    /// Relative names are looked up in `<shape_folder>/SOUND/`.
    #[serde(default)]
    pub sound_sms: Vec<String>,
    /// Cab view data from the `.eng` file: `CabView`, `HeadOut`, and the
    /// `ORTS3DCab` block when the content provides a 3D cab.
    #[serde(default)]
    pub cab: Option<CabSpec>,
    /// Exhaust stack position in vehicle-local coordinates (X left, Y up,
    /// Z forward), from the `.eng` `Effects ( DieselSpecialEffects (...) )`
    /// data. `None` when the vehicle file gives no trusted stack position.
    #[serde(default)]
    pub exhaust_stack: Option<[f32; 3]>,
}

/// Cab view description read from a locomotive `.eng` file.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CabSpec {
    /// `.cvf` file name, normally relative to the train's `CABVIEW` folder.
    #[serde(default)]
    pub cabview: Option<String>,
    /// `ORTS3DCabFile` shape, normally relative to `CABVIEW3D`.
    #[serde(default)]
    pub shape_3d: Option<String>,
    /// `ORTS3DCabHeadPos`: eye position in the 3D shape.
    #[serde(default)]
    pub head_pos: Option<[f32; 3]>,
    /// `ORTS3DCabRotationLimit`: pitch/yaw limits in degrees.
    #[serde(default)]
    pub rotation_limit: Option<[f32; 3]>,
    /// `ORTS3DCabStartDirection`: initial pitch/yaw in degrees.
    #[serde(default)]
    pub start_direction: Option<[f32; 3]>,
    /// `HeadOut` position in locomotive coordinates.
    #[serde(default)]
    pub head_out: Option<[f32; 3]>,
    /// Folder of the `.eng` file, used to find `CABVIEW` and `CABVIEW3D`.
    #[serde(default)]
    pub folder: Option<PathBuf>,
}

/// Real-world performance figures for the whole consist.
#[derive(Debug, Clone, Deserialize)]
pub struct TrainSpec {
    pub name: String,
    pub number: String,
    pub description: String,
    pub kind: TrainKind,
    pub mass_kg: f32,
    pub power_kw: f32,
    pub max_tractive_kn: f32,
    pub max_brake_kn: f32,
    pub max_speed_kmh: f32,
    pub vehicles: Vec<VehicleSpec>,
}

/// Extra spacing used only by code-built vehicles, which draw couplers and
/// buffers outside their nominal body length. Real OpenRails shapes carry
/// their coupler faces in the model and use the vehicle data instead.
const BUILTIN_COUPLER_GAP_M: f32 = 0.9;

impl TrainSpec {
    /// Length between the coupler faces of vehicle `index`, m. This is the
    /// MSTS `Size` length unless `ORTSLengthCouplerFace` (or the car body
    /// length plus the OpenRails 0.8 m coupler overhang) gives a real value.
    pub fn vehicle_coupler_face_length_m(&self, index: usize) -> f32 {
        let Some(vehicle) = self.vehicles.get(index) else {
            return 0.0;
        };
        let o = &vehicle.physics;
        // OpenRails MSTSWagon: coupler-face length defaults to Size length;
        // car body length defaults to coupler-face length minus 0.8 m.
        let length = o
            .length_coupler_face_m
            .or_else(|| o.length_carbody_m.map(|b| b + 0.8))
            .unwrap_or_else(|| {
                if vehicle.shape.is_some() {
                    vehicle.length_m
                } else {
                    vehicle.length_m + BUILTIN_COUPLER_GAP_M
                }
            });
        length.max(2.0)
    }

    /// Gap between the coupler faces of vehicles `index` and `index + 1`.
    /// This is the OpenRails coupler zero length (`Coupler.R0X`).
    pub fn vehicle_coupler_gap_m(&self, index: usize) -> f32 {
        let Some(a) = self.vehicles.get(index) else {
            return 0.0;
        };
        let Some(b) = self.vehicles.get(index + 1) else {
            return 0.0;
        };
        a.physics
            .r0_x_m
            .unwrap_or(0.0)
            .max(b.physics.r0_x_m.unwrap_or(0.0))
            .clamp(0.0, 0.5)
    }

    pub fn consist_length_m(&self) -> f32 {
        if self.vehicles.is_empty() {
            return 0.0;
        }
        let mut length = self.vehicle_coupler_face_length_m(0) * 0.5;
        for i in 1..self.vehicles.len() {
            length += (self.vehicle_coupler_face_length_m(i - 1)
                + self.vehicle_coupler_face_length_m(i))
                * 0.5
                + self.vehicle_coupler_gap_m(i - 1);
        }
        length += self.vehicle_coupler_face_length_m(self.vehicles.len() - 1) * 0.5;
        length
    }

    /// Distance from the front of the train back to the centre of vehicle `index`.
    pub fn vehicle_center_offset(&self, index: usize) -> f32 {
        if self.vehicles.is_empty() {
            return 0.0;
        }
        let mut center = self.vehicle_coupler_face_length_m(0) * 0.5;
        for i in 0..self.vehicles.len() {
            if i == index {
                return center;
            }
            if i + 1 < self.vehicles.len() {
                center += (self.vehicle_coupler_face_length_m(i)
                    + self.vehicle_coupler_face_length_m(i + 1))
                    * 0.5
                    + self.vehicle_coupler_gap_m(i);
            }
        }
        center
    }

    /// True when vehicle `index` is a powered diesel or diesel-hydraulic
    /// vehicle. Electric locomotives and unpowered cars never make exhaust.
    pub fn vehicle_is_exhaust_powered(&self, index: usize) -> bool {
        let Some(vehicle) = self.vehicles.get(index) else {
            return false;
        };
        if self.kind == TrainKind::Electric || vehicle.physics.electric == Some(true) {
            return false;
        }
        vehicle.kind.is_powered()
    }

    /// Local exhaust stack offset for vehicle `index`, if it has a trusted
    /// position. Real OpenRails stock gets this from `DieselSpecialEffects`;
    /// code-built stock uses the position of the stack modelled in
    /// `train_build_a.rs` / `train_build_b.rs`. A shape vehicle without
    /// stack data returns `None`, so it emits no smoke rather than smoke at
    /// a guessed place.
    pub fn exhaust_stack_offset(&self, index: usize) -> Option<[f32; 3]> {
        if !self.vehicle_is_exhaust_powered(index) {
            return None;
        }
        let vehicle = self.vehicles.get(index)?;
        let limit_z = (vehicle.length_m * 0.75).max(6.0);
        if let Some(p) = vehicle.exhaust_stack {
            if p.iter().all(|v| v.is_finite())
                && p[0].abs() <= 4.0
                && p[1] >= 0.5
                && p[1] <= 8.0
                && p[2].abs() <= limit_z
            {
                return Some(p);
            }
            return None;
        }
        // Only code-built vehicles have a known modelled stack without
        // OpenRails effect data.
        if vehicle.shape.is_some() {
            return None;
        }
        let l = vehicle.length_m;
        match vehicle.kind {
            VehicleKind::Loco => Some([-0.45, 4.43, -l * 0.02]),
            VehicleKind::PowerCar => Some([0.55, 4.00, -l * 0.28]),
            VehicleKind::DmuCar => {
                let dir = if index == 0 || self.kind != TrainKind::Dmu {
                    1.0
                } else {
                    -1.0
                };
                Some([0.5, 4.30, dir * 2.6])
            }
            _ => None,
        }
    }

    /// Distance from the front to the centre of the leading vehicle.
    pub fn loco_center_offset(&self) -> f32 {
        self.vehicles
            .first()
            .map(|_| self.vehicle_coupler_face_length_m(0) / 2.0)
            .unwrap_or(10.0)
    }

    /// Build the physics data for one vehicle, using the per-vehicle values
    /// when given and the train totals otherwise.
    pub fn vehicle_physics(&self, index: usize) -> crate::physics::VehiclePhysics {
        use crate::physics::*;
        let n = self.vehicles.len().max(1) as f32;
        let vehicle = match self.vehicles.get(index) {
            Some(v) => v,
            None => return VehiclePhysics::default_vehicle(20.0),
        };
        let o = &vehicle.physics;
        let length = vehicle.length_m.max(2.0).min(60.0);
        let mut p = VehiclePhysics::default_vehicle(length);
        p.coupler_face_length_m = self.vehicle_coupler_face_length_m(index);
        p.car_body_length_m = o
            .length_carbody_m
            .unwrap_or((p.coupler_face_length_m - 0.8).max(1.0));
        let powered_vehicles = self
            .vehicles
            .iter()
            .filter(|v| v.kind.is_powered())
            .count()
            .max(1) as f32;
        let powered = vehicle.kind.is_powered();
        let mass_t = o.mass_t.unwrap_or_else(|| (self.mass_kg / 1000.0) / n);
        p.mass_kg = (mass_t * 1000.0).max(1000.0);
        p.power_w = o
            .power_kw
            .map(|k| k * 1000.0)
            .unwrap_or(if powered { self.power_kw * 1000.0 / powered_vehicles } else { 0.0 });
        p.max_tractive_force_n = o
            .max_tractive_kn
            .map(|k| k * 1000.0)
            .unwrap_or(if powered { self.max_tractive_kn * 1000.0 / powered_vehicles } else { 0.0 });
        p.max_braking_force_n = o
            .max_brake_kn
            .map(|k| k * 1000.0)
            .unwrap_or(self.max_brake_kn * 1000.0 / n);
        p.max_speed_mps = o
            .max_speed_kmh
            .unwrap_or(self.max_speed_kmh)
            .clamp(5.0, 500.0)
            / 3.6;
        p.electric = o.electric.unwrap_or(self.kind == TrainKind::Electric);
        p.tilting = o.tilting.unwrap_or(self.kind == TrainKind::Electric);
        p.wagon_type = match o.type_.as_deref().map(|s| s.to_ascii_lowercase()) {
            Some(t) if t.contains("engine") || t.contains("loco") => WagonType::Engine,
            Some(t) if t.contains("pass") || t.contains("coach") => WagonType::Passenger,
            Some(t) if t.contains("tender") => WagonType::Tender,
            Some(t) if t.contains("freight") || t.contains("wagon") => WagonType::Freight,
            _ => match vehicle.kind {
                VehicleKind::Wagon => WagonType::Freight,
                VehicleKind::Loco => WagonType::Engine,
                _ => WagonType::Passenger,
            },
        };
        p.bearing_type = match o.bearing_type.as_deref().map(|s| s.to_ascii_lowercase()) {
            Some(t) if t.contains("roller") => BearingType::Roller,
            Some(t) if t.contains("low") => BearingType::Low,
            Some(t) if t.contains("grease") => BearingType::Grease,
            _ => BearingType::Friction,
        };

        let bogie_count = o.bogie_count.unwrap_or(if self.kind == TrainKind::Shunter && self.vehicles.len() == 1 {
            1
        } else {
            2
        });
        p.bogie_count = bogie_count.max(1);
        p.bogie_centre_length_m = o
            .bogie_centre_length_m
            .unwrap_or_else(|| (length - BOGIE_CENTRE_INSET_M).max(1.0));
        if let Some(h) = o.bogie_pivot_height_m {
            p.bogie_pivot_height_m = h;
        }
        let three_axle = matches!(self.kind, TrainKind::DieselLoco | TrainKind::Shunter)
            && vehicle.kind == VehicleKind::Loco;
        let axles_per_bogie = if three_axle { 3 } else { 2 };
        let rigid_default = if three_axle {
            RIGID_WHEELBASE_LOCO_3AXLE_M
        } else if p.wagon_type == WagonType::Passenger {
            RIGID_WHEELBASE_PASSENGER_M
        } else {
            RIGID_WHEELBASE_FREIGHT_M
        };
        p.rigid_wheelbase_m = o.rigid_wheelbase_m.unwrap_or(rigid_default);
        p.axle_offsets_m = match &o.axle_offsets_m {
            Some(list) if !list.is_empty() => {
                let mut list = list.clone();
                list.sort_by(f32::total_cmp);
                list
            }
            _ => default_axle_offsets(
                p.bogie_centre_length_m,
                p.rigid_wheelbase_m,
                p.bogie_count,
                axles_per_bogie,
            ),
        };
        p.powered_axles = o
            .powered_axles
            .unwrap_or(if powered { p.axle_offsets_m.len() } else { 0 })
            .min(p.axle_offsets_m.len());
        p.wheel_radius_m = o.wheel_radius_m.unwrap_or(WHEEL_RADIUS_M);
        p.frontal_area_m2 = o.frontal_area_m2.unwrap_or(p.frontal_area_m2);
        p.drag_constant = o.drag_constant.unwrap_or(p.drag_constant);
        // Davis coefficients: explicit values, or the OpenRails formula from
        // bearing type, mass and axle count.
        p.davis_a_n = o
            .davis_a_n
            .unwrap_or_else(|| davis_a_value(p.bearing_type, p.mass_kg, p.axle_offsets_m.len()));
        p.davis_b_n_per_ms = o.davis_b_n_per_ms.unwrap_or_else(|| {
            davis_b_value(p.bearing_type, p.mass_kg, p.axle_offsets_m.len(), p.wagon_type)
        });
        p.davis_c_n_per_ms2 = o
            .davis_c_n_per_ms2
            .unwrap_or_else(|| davis_c_value(p.frontal_area_m2, p.drag_constant));
        if let Some(v) = o.standstill_friction_n {
            p.standstill_friction_n = v;
        }
        if let Some(v) = o.merge_speed_mps {
            p.merge_speed_mps = v;
        }
        if let Some(v) = o.max_continuous_force_n {
            p.max_continuous_force_n = v;
        }
        if let Some(v) = o.unloading_speed_mps {
            p.unloading_speed_mps = v;
        }
        let cyl = o.max_cylinder_pressure_psi.unwrap_or(64.0);
        p.max_cylinder_pressure_psi = cyl;
        p.reference_pressure_psi = o.reference_pressure_psi.unwrap_or(cyl);
        p.cylinder_spring_pressure_psi = o.cylinder_spring_pressure_psi.unwrap_or(0.0);
        p.brake_pipe_pressure_psi = o.brake_pipe_pressure_psi.unwrap_or(90.0);
        p.skid_friction = o.skid_friction.unwrap_or(SKID_FRICTION_DEFAULT);
        p.adhesion_multiplier = o.adhesion_multiplier.unwrap_or(1.3);
        p.curtius_kniffler_a = o.curtius_kniffler_a.unwrap_or(7.5);
        p.curtius_kniffler_b = o.curtius_kniffler_b.unwrap_or(44.0);
        p.curtius_kniffler_c = o.curtius_kniffler_c.unwrap_or(0.161);

        let mut coupler = CouplerSpec::default();
        if let Some(v) = o.r0_x_m {
            coupler.r0_x_m = v;
        }
        if let Some(v) = o.simple_stiffness_np_m {
            coupler.simple_stiffness_np_m = v;
        }
        if let Some(v) = o.rigid_coupler {
            coupler.rigid = v;
        }
        if let Some(v) = o.advanced_coupler {
            coupler.advanced = v;
        }
        if let Some(v) = o.tension_r0_y_m {
            coupler.tension_r0_y_m = v;
        }
        if let Some(v) = o.tension_slack_a_m {
            coupler.tension_slack_a_m = v;
        }
        if let Some(v) = o.tension_slack_b_m {
            coupler.tension_slack_b_m = v;
        }
        if let Some(v) = o.tension_stiffness_1_np_m {
            coupler.tension_stiffness_1_np_m = v;
        }
        if let Some(v) = o.tension_stiffness_2_np_m {
            coupler.tension_stiffness_2_np_m = v;
        }
        if let Some(v) = o.compression_r0_y_m {
            coupler.compression_r0_y_m = v;
        }
        if let Some(v) = o.compression_slack_a_m {
            coupler.compression_slack_a_m = v;
        }
        if let Some(v) = o.compression_slack_b_m {
            coupler.compression_slack_b_m = v;
        }
        if let Some(v) = o.compression_stiffness_1_np_m {
            coupler.compression_stiffness_1_np_m = v;
        }
        if let Some(v) = o.compression_stiffness_2_np_m {
            coupler.compression_stiffness_2_np_m = v;
        }
        if let Some(v) = o.break1_n {
            coupler.break1_n = v;
        }
        if let Some(v) = o.break2_n {
            coupler.break2_n = v;
        }
        p.coupler = coupler;
        p
    }

    /// Physics for every vehicle, in consist order.
    pub fn vehicle_physics_list(&self) -> Vec<crate::physics::VehiclePhysics> {
        (0..self.vehicles.len())
            .map(|i| self.vehicle_physics(i))
            .collect()
    }
}

#[derive(Deserialize)]
struct TrainFile {
    trains: Vec<TrainSpec>,
}

/// One train the player can pick in the menu.
#[derive(Debug, Clone)]
pub struct TrainInfo {
    pub name: String,
    pub description: String,
    pub spec: TrainSpec,
}

#[derive(Resource, Debug, Clone)]
pub struct TrainCatalog {
    pub trains: Vec<TrainInfo>,
}

impl TrainCatalog {
    pub fn builtin() -> Self {
        let file: TrainFile =
            ron::from_str(include_str!("../assets/trains.ron")).expect("valid assets/trains.ron");
        Self {
            trains: file
                .trains
                .into_iter()
                .map(|spec| TrainInfo {
                    name: spec.name.clone(),
                    description: spec.description.clone(),
                    spec,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn exhaust_stack_offsets_follow_loco_type() {
        let catalog = TrainCatalog::builtin();
        let class66 = &catalog.trains[0].spec;
        assert!(class66.vehicle_is_exhaust_powered(0));
        close(
            class66.exhaust_stack_offset(0).expect("diesel loco stack"),
            [-0.45, 4.43, -20.1 * 0.02],
        );
        assert!(!class66.vehicle_is_exhaust_powered(1));
        assert_eq!(class66.exhaust_stack_offset(1), None);

        let hst = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Hst)
            .expect("HST")
            .spec
            .clone();
        for index in [0, 5] {
            assert!(hst.vehicle_is_exhaust_powered(index));
            close(
                hst.exhaust_stack_offset(index).expect("power car stack"),
                [0.55, 4.00, -17.5 * 0.28],
            );
        }
        for index in 1..5 {
            assert!(!hst.vehicle_is_exhaust_powered(index));
            assert_eq!(hst.exhaust_stack_offset(index), None);
        }

        let dmu = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Dmu)
            .expect("DMU")
            .spec
            .clone();
        close(dmu.exhaust_stack_offset(0).expect("DMU front stack"), [0.5, 4.30, 2.6]);
        close(dmu.exhaust_stack_offset(1).expect("DMU rear stack"), [0.5, 4.30, -2.6]);

        let shunter = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Shunter)
            .expect("shunter")
            .spec
            .clone();
        close(
            shunter.exhaust_stack_offset(0).expect("shunter stack"),
            [-0.45, 4.43, -8.9 * 0.02],
        );

        let electric = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Electric)
            .expect("electric")
            .spec
            .clone();
        for index in 0..electric.vehicles.len() {
            assert!(!electric.vehicle_is_exhaust_powered(index));
            assert_eq!(electric.exhaust_stack_offset(index), None);
        }
    }

    #[test]
    fn electrics_and_unpowered_cars_get_no_exhaust() {
        use crate::trains::{Livery, VehiclePhysicsSpec, VehicleSpec};
        let make = |kind: VehicleKind,
                    shape: Option<&str>,
                    stack: Option<[f32; 3]>,
                    electric: Option<bool>| VehicleSpec {
            kind,
            length_m: 20.0,
            livery: Livery::Gbrf,
            label: "test".to_string(),
            shape: shape.map(str::to_string),
            shape_folder: None,
            physics: VehiclePhysicsSpec {
                electric,
                ..Default::default()
            },
            sound_sms: Vec::new(),
            cab: None,
            exhaust_stack: stack,
        };
        let train = |kind: TrainKind, vehicles: Vec<VehicleSpec>| TrainSpec {
            name: "Test".to_string(),
            number: "1".to_string(),
            description: String::new(),
            kind,
            mass_kg: 100_000.0,
            power_kw: 1000.0,
            max_tractive_kn: 100.0,
            max_brake_kn: 100.0,
            max_speed_kmh: 100.0,
            vehicles,
        };
        let diesels = train(
            TrainKind::DieselLoco,
            vec![
                make(VehicleKind::Loco, Some("loco_a.s"), Some([0.0, 4.83, 3.683]), Some(false)),
                make(VehicleKind::Loco, Some("loco_b.s"), Some([0.2, 4.70, -3.1]), Some(false)),
                make(VehicleKind::Loco, Some("loco_c.s"), None, Some(false)),
                make(VehicleKind::Wagon, Some("box.s"), Some([0.0, 4.0, 0.0]), Some(false)),
            ],
        );
        close(diesels.exhaust_stack_offset(0).unwrap(), [0.0, 4.83, 3.683]);
        close(diesels.exhaust_stack_offset(1).unwrap(), [0.2, 4.70, -3.1]);
        assert_ne!(
            diesels.exhaust_stack_offset(0),
            diesels.exhaust_stack_offset(1)
        );
        // A shape loco with no trusted stack data emits nothing.
        assert_eq!(diesels.exhaust_stack_offset(2), None);
        // An unpowered wagon emits nothing even if data names a stack.
        assert!(!diesels.vehicle_is_exhaust_powered(3));
        assert_eq!(diesels.exhaust_stack_offset(3), None);

        let electric = train(
            TrainKind::DieselLoco,
            vec![make(
                VehicleKind::Loco,
                Some("electric.s"),
                Some([0.0, 4.2, 0.0]),
                Some(true),
            )],
        );
        assert!(!electric.vehicle_is_exhaust_powered(0));
        assert_eq!(electric.exhaust_stack_offset(0), None);

        let electric_train = train(
            TrainKind::Electric,
            vec![make(VehicleKind::Loco, None, Some([0.0, 4.2, 0.0]), None)],
        );
        assert!(!electric_train.vehicle_is_exhaust_powered(0));
        assert_eq!(electric_train.exhaust_stack_offset(0), None);
    }

    #[test]
    fn catalog_has_two_locomotives_and_a_dmu_with_real_specs() {
        let catalog = TrainCatalog::builtin();
        assert_eq!(catalog.trains.len(), 5);
        let kinds: Vec<TrainKind> = catalog.trains.iter().map(|t| t.spec.kind).collect();
        assert!(kinds.contains(&TrainKind::DieselLoco));
        assert!(kinds.contains(&TrainKind::Hst));
        assert!(kinds.contains(&TrainKind::Dmu));
        assert!(kinds.contains(&TrainKind::Electric));
        assert!(kinds.contains(&TrainKind::Shunter));
        for train in &catalog.trains {
            let spec = &train.spec;
            let min_mass = if spec.kind == TrainKind::Shunter {
                40_000.0
            } else {
                50_000.0
            };
            assert!(spec.mass_kg > min_mass, "{} mass", spec.name);
            assert!(spec.power_kw > 100.0, "{} power", spec.name);
            assert!(spec.max_tractive_kn > 10.0, "{} tractive effort", spec.name);
            assert!(spec.max_brake_kn > 10.0, "{} brake force", spec.name);
            let min_speed = if spec.kind == TrainKind::Shunter {
                20.0
            } else {
                80.0
            };
            assert!(spec.max_speed_kmh > min_speed, "{} max speed", spec.name);
            let min_cars = if spec.kind == TrainKind::Shunter {
                1
            } else {
                2
            };
            assert!(spec.vehicles.len() >= min_cars, "{} consist", spec.name);
            let length = spec.consist_length_m();
            assert!(
                spec.vehicle_center_offset(spec.vehicles.len() - 1) < length,
                "{} offsets",
                spec.name
            );
            // Description must state the specs in real units.
            assert!(spec.description.contains("kW"));
            assert!(spec.description.contains("km/h"));
        }
        let class66 = &catalog.trains[0].spec;
        assert_eq!(class66.number, "66752");
        assert_eq!(class66.max_speed_kmh, 120.0);
        assert_eq!(class66.power_kw, 2460.0);
        assert_eq!(class66.max_tractive_kn, 409.0);
        // The electric unit tops the 125 mph (201 km/h) range.
        let electric = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Electric)
            .expect("electric train");
        assert!((electric.spec.max_speed_kmh - 201.0).abs() < 0.5);
        assert!(electric.spec.power_kw > 4000.0);
        // The shunter is slow and heavy for its size.
        let shunter = catalog
            .trains
            .iter()
            .find(|t| t.spec.kind == TrainKind::Shunter)
            .expect("shunter");
        assert!(shunter.spec.max_speed_kmh <= 40.0);
        assert!(shunter.spec.max_tractive_kn > 100.0);
    }
}
