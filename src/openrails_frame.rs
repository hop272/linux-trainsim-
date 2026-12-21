//! OpenRails view frame helpers.
//!
//! The simulation and track geometry stay in the raw MSTS frame. The main
//! camera mirrors clip-space X so the image matches OpenRails, which negates
//! Z on all world geometry. That mirror reverses triangle winding. Every
//! material must draw both sides, and `double_sided` must stay off so the PBR
//! shader does not flip normals on the now back-facing triangles.
//!
//! This applies to plain `StandardMaterial` assets and to the extended terrain
//! material, which wraps a base `StandardMaterial` and takes its cull mode
//! from that base.

use bevy::prelude::*;

use crate::terrain_overlay::TerrainMaterial;

/// Keep every standard material two-sided without normal flipping.
pub fn enforce_two_sided_materials(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut terrain_events: MessageReader<AssetEvent<TerrainMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
) {
    for event in events.read() {
        let id = match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => id,
            _ => continue,
        };
        if let Some(mut material) = materials.get_mut(id) {
            if material.cull_mode.is_some() || material.double_sided {
                material.cull_mode = None;
                material.double_sided = false;
            }
        }
    }
    for event in terrain_events.read() {
        let id = match *event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => id,
            _ => continue,
        };
        if let Some(mut material) = terrain_materials.get_mut(id) {
            if material.base.cull_mode.is_some() || material.base.double_sided {
                material.base.cull_mode = None;
                material.base.double_sided = false;
            }
        }
    }
}
