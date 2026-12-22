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
    /// Cab view data from the `.eng` file: `CabView`, `HeadOut`, and the
    /// `ORTS3DCab` block when the content provides a 3D cab.
    #[serde(default)]
    pub cab: Option<CabSpec>,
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

impl TrainSpec {
    pub fn consist_length_m(&self) -> f32 {
        self.vehicles.iter().map(|v| v.length_m).sum::<f32>()
            + (self.vehicles.len().saturating_sub(1)) as f32 * 0.9
    }

    /// Distance from the front of the train back to the centre of vehicle `index`.
    pub fn vehicle_center_offset(&self, index: usize) -> f32 {
        let mut offset = 0.0;
        for (i, vehicle) in self.vehicles.iter().enumerate() {
            if i == index {
                return offset + vehicle.length_m / 2.0;
            }
            offset += vehicle.length_m + 0.9;
        }
        offset
    }

    /// Distance from the front to the centre of the leading vehicle.
    pub fn loco_center_offset(&self) -> f32 {
        self.vehicles
            .first()
            .map(|v| v.length_m / 2.0)
            .unwrap_or(10.0)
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
