// Track piece placement from stage-12. Included by world_openrails.rs.

/// Convert a TrackObj `QDirection` quaternion to a Bevy rotation for the
/// raw MSTS world frame used by the game.
///
/// OpenRails builds its world matrix in Z-flipped coordinates and negates
/// the quaternion Z. In our raw frame (Z kept) the matching rotation flips
/// the quaternion X and Y signs, so a piece points along the track tangent.
pub fn track_piece_rotation(quat: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(-quat[0], -quat[1], quat[2], quat[3]);
    if q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Spawn the track pieces of one streamed `.w` tile from the TrackObj records.
/// Each piece uses the real shape model named in tsection.dat, at the exact
/// world position and quaternion from the world file, as OpenRails does.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_track_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    tracks: &[openrails::TrackItem],
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut missing_logged = 0usize;
    for piece in tracks {
        // Subtract the f64 route origin before narrowing to f32, so every
        // piece is drawn at its exact local rail position.
        let local = [
            (piece.precise[0] - track.world_origin_precise[0]) as f32,
            piece.position[1],
            (piece.precise[1] - track.world_origin_precise[1]) as f32,
        ];
        let (pos, s, lateral) = crate::openrails::align_local_point(track, local);
        if lateral.abs() > 900.0 || s < -50.0 || s > track.length + 100.0 {
            continue;
        }
        let q = track_piece_rotation(piece.quat);
        let Some(parts) =
            cached_shape_parts(&piece.shape, folder, shape_cache, meshes, materials, images)
        else {
            missing_logged += 1;
            continue;
        };
        if parts.is_empty() {
            continue;
        }
        let root = commands
            .spawn((
                Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(q),
                Visibility::default(),
                crate::settings::SessionEntity,
            ))
            .id();
        commands.entity(root).with_children(|p| {
            for (mesh, material, part_plant) in &parts {
                if *part_plant {
                    p.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                        NotShadowCaster,
                    ));
                } else {
                    p.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                    ));
                }
            }
        });
        out.push(root);
    }
    if missing_logged > 0 {
        info!("OpenRails track: {missing_logged} piece(s) had no usable shape model");
    }
    out
}
