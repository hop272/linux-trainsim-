//! Catalog of trains the player can pick in the menu.
//!
//! Real British classes and their specs live in `assets/trains.ron`. The
//! catalog starts with one entry and grows when real trains are added.

use bevy::prelude::*;

/// One train the player can pick in the menu.
#[derive(Debug, Clone)]
pub struct TrainInfo {
    pub name: String,
    pub description: String,
}

#[derive(Resource, Debug, Clone)]
pub struct TrainCatalog {
    pub trains: Vec<TrainInfo>,
}

impl TrainCatalog {
    pub fn builtin() -> Self {
        Self {
            trains: vec![TrainInfo {
                name: "Cedar Freight Diesel".to_string(),
                description: "One diesel locomotive and three box wagons. 218 t, 320 kN tractive effort, 2.5 MW.".to_string(),
            }],
        }
    }
}
