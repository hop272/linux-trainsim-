//! OpenRails view frame helpers.
//!
//! The simulation and track geometry stay in the raw MSTS frame. The main
//! camera mirrors clip-space X so the image matches OpenRails, which negates
//! Z on all world geometry. That mirror reverses triangle winding. Every
//! material must draw both sides, and `double_sided` must stay off so the PBR
//! shader does not flip normals on the now back-facing triangles.

use bevy::prelude::*;

/// Keep every standard material two-sided without normal flipping.
pub fn enforce_two_sided_materials(
    mut events: MessageReader<AssetEvent<StandardMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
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
}
