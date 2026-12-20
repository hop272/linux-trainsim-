//! Catalog of trains the player can pick in the menu.
//!
//! The real British classes, their numbers, consists and specs live in
//! `assets/trains.ron`. All cars are modelled in code from many parts (see
//! `train.rs`), because no suitably licensed British glTF models were found.

use bevy::prelude::*;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum TrainKind {
    DieselLoco,
    Hst,
    Dmu,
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
}

#[derive(Debug, Clone, Deserialize)]
pub struct VehicleSpec {
    pub kind: VehicleKind,
    pub length_m: f32,
    pub livery: Livery,
    pub label: String,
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
        assert_eq!(catalog.trains.len(), 3);
        let kinds: Vec<TrainKind> = catalog.trains.iter().map(|t| t.spec.kind).collect();
        assert!(kinds.contains(&TrainKind::DieselLoco));
        assert!(kinds.contains(&TrainKind::Hst));
        assert!(kinds.contains(&TrainKind::Dmu));
        for train in &catalog.trains {
            let spec = &train.spec;
            assert!(spec.mass_kg > 50_000.0, "{} mass", spec.name);
            assert!(spec.power_kw > 100.0, "{} power", spec.name);
            assert!(spec.max_tractive_kn > 10.0, "{} tractive effort", spec.name);
            assert!(spec.max_brake_kn > 10.0, "{} brake force", spec.name);
            assert!(spec.max_speed_kmh > 80.0, "{} max speed", spec.name);
            assert!(spec.vehicles.len() >= 2, "{} consist", spec.name);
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
    }
}
