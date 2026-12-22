/// Load (or reuse) the mesh parts of one `.s` shape. Large backdrop or
/// broken shapes are skipped. Keeps the shape material cache shared by all
/// streamed tiles.
#[allow(clippy::too_many_arguments)]
pub(crate) type ShapeParts = Vec<(Handle<Mesh>, Handle<StandardMaterial>, bool)>;

fn cached_shape_parts(
    shape_name: &str,
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) -> Option<ShapeParts> {
    let key = shape_name.to_ascii_lowercase();
    let entry =
        shape_cache
            .entry(key)
            .or_insert_with(|| match shapes::load_shape(folder, shape_name) {
                Ok(data) => {
                    let mut min = [f32::INFINITY; 3];
                    let mut max = [f32::NEG_INFINITY; 3];
                    let mut bad = data.positions.is_empty();
                    for p in &data.positions {
                        for axis in 0..3 {
                            if !p[axis].is_finite() {
                                bad = true;
                            }
                            min[axis] = min[axis].min(p[axis]);
                            max[axis] = max[axis].max(p[axis]);
                        }
                    }
                    let extent = if bad {
                        f32::INFINITY
                    } else {
                        (0..3)
                            .map(|axis| max[axis] - min[axis])
                            .fold(0.0_f32, f32::max)
                    };
                    if extent > 900.0 {
                        warn!(
                            "OpenRails shape {}: extent {:.0} m is too big; skipped",
                            shape_name, extent
                        );
                        return Some(Vec::new());
                    }
                    let shape_mats = shape_materials(materials, images, folder, &data, shape_name);
                    let parts: ShapeParts = shapes::material_groups(&data)
                        .into_iter()
                        .map(|(material_index, indices)| {
                            let mesh = meshes.add(shape_mesh_part(&data, &indices));
                            let material = shape_mats
                                .get(material_index)
                                .map(|(handle, _)| handle.clone())
                                .unwrap_or_else(|| shape_mats[0].0.clone());
                            let no_shadow = shape_mats
                                .get(material_index)
                                .map(|(_, no_shadow)| *no_shadow)
                                .unwrap_or(true);
                            (mesh, material, no_shadow)
                        })
                        .collect();
                    Some(parts)
                }
                Err(reason) => {
                    info!("OpenRails shape {}: {reason} - skipped", shape_name);
                    crate::content::problem("Shapes", format!("{shape_name}: {reason}"));
                    None
                }
            });
    entry.clone()
}

/// Spawn a slice of already aligned scenery items (one streamed `.w` tile).
/// Real `.s` shapes are always preferred. A tree or bush whose shape cannot
/// be read is skipped, never drawn as a cone or blob.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_scenery_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    items: &[openrails::SceneryItem],
    folder: Option<&Path>,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
    quality: Quality,
) -> Vec<Entity> {
    use openrails::SceneryKind;
    let mut out = Vec::new();
    let mut stand_ins = 0usize;
    for item in items {
        let plant = matches!(item.kind, SceneryKind::Tree | SceneryKind::Bush);
        // Deterministic variation per object: stable across frames and runs.
        let mut h = item.position[0].to_bits().wrapping_mul(0x9E37_79B1)
            ^ item.position[2].to_bits().wrapping_mul(0x85EB_CA6B)
            ^ item.position[1].to_bits().wrapping_mul(0xC2B2_AE35);
        for b in item.shape.bytes() {
            h = h.wrapping_mul(31).wrapping_add(b as u32);
        }
        h = h.wrapping_mul(0x1656_67B1);
        let frac = (h & 0xFFFF) as f32 / 65_535.0;
        // Density by preset: High draws every plant, Medium drops one in ten,
        // Low keeps three in ten of the smallest/nearest extras to stay fast.
        if plant {
            let bucket = h % 10;
            let keep = match quality {
                Quality::High => true,
                Quality::Medium => bucket != 0,
                Quality::Low => bucket < 6,
            };
            if !keep {
                continue;
            }
        }
        let ground_y = if let Some(tiles) = terrain_tiles {
            tiles
                .height_at_real(item.world[0], item.world[1])
                .map(|h| h - GROUND_DROP)
                .unwrap_or(item.position[1] - GROUND_DROP)
        } else {
            item.position[1]
        };
        // Plants get varied sizes and a small yaw change so a group of the
        // same shape does not look cloned.
        let scale = if plant {
            item.scale * (0.80 + 0.48 * frac)
        } else {
            item.scale
        };
        let yaw = if plant {
            item.yaw + ((((h >> 16) & 0xFF) as f32 / 255.0) - 0.5) * 0.9
        } else {
            item.yaw
        };
        let rotation = Quat::from_rotation_y(yaw);
        let root = commands
            .spawn((
                Transform::from_xyz(item.position[0], ground_y, item.position[2])
                    .with_rotation(rotation)
                    .with_scale(Vec3::splat(scale)),
                Visibility::default(),
                SceneryRoot,
                crate::settings::SessionEntity,
            ))
            .id();
        if plant {
            commands.entity(root).insert(crate::world::WindSway {
                base: rotation,
                phase: frac * 6.283,
                amplitude: 0.65 + 0.55 * frac,
            });
        }
        let mut drew = false;
        if let Some(folder) = folder {
            if let Some(parts) =
                cached_shape_parts(&item.shape, folder, shape_cache, meshes, materials, images)
            {
                if !parts.is_empty() {
                    commands.entity(root).with_children(|p| {
                        for (mesh, material, part_plant) in parts {
                            if plant || part_plant {
                                // Alpha-cutout foliage cards must not cast
                                // solid quad shadows, which made dark blobs
                                // under tree clusters and in house shapes.
                                p.spawn((
                                    Mesh3d(mesh),
                                    MeshMaterial3d(material),
                                    Transform::default(),
                                    NotShadowCaster,
                                ));
                            } else {
                                p.spawn((
                                    Mesh3d(mesh),
                                    MeshMaterial3d(material),
                                    Transform::default(),
                                ));
                            }
                        }
                    });
                    drew = true;
                }
            }
        }
        if !drew {
            // No stand-in cones or blobs for plants. Small buildings and
            // utility boxes keep a simple block fallback when a shape fails.
            match item.kind {
                SceneryKind::Tree | SceneryKind::Bush => {
                    commands.entity(root).try_despawn();
                    continue;
                }
                _ => {
                    stand_ins += 1;
                    let colour = match item.kind {
                        SceneryKind::Building => Color::srgb(0.55, 0.45, 0.36),
                        _ => Color::srgb(0.42, 0.36, 0.26),
                    };
                    let mat = plain(materials, colour, 0.0, 0.88);
                    let mesh = meshes.add(Cuboid::new(3.0, 2.6, 3.0));
                    commands.entity(root).with_children(|p| {
                        p.spawn((
                            Mesh3d(mesh),
                            MeshMaterial3d(mat),
                            Transform::from_xyz(0.0, 1.3, 0.0),
                        ));
                    });
                }
            }
        }
        out.push(root);
    }
    if stand_ins > 0 {
        info!("OpenRails scenery tile: {stand_ins} simple fallback block(s)");
    }
    out
}

/// Spawn the road pieces of one streamed `.w` tile from the real `.s` road
/// shapes. The pieces use the route/global road textures.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_road_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    roads: &[openrails::RoadItem],
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
) -> Vec<Entity> {
    let mut out = Vec::new();
    for road in roads {
        let (pos, s, lateral) = crate::openrails::align_real_point(track, road.position);
        if lateral.abs() > 900.0 || s < -50.0 || s > track.length + 100.0 {
            continue;
        }
        let ground_y = terrain_tiles
            .and_then(|t| t.height_at_real(road.world[0], road.world[1]))
            .unwrap_or(road.position[1]);
        let root = commands
            .spawn((
                Transform::from_xyz(pos[0], ground_y, pos[2])
                    .with_rotation(Quat::from_rotation_y(road.yaw))
                    .with_scale(Vec3::splat(road.scale)),
                Visibility::default(),
                crate::settings::SessionEntity,
            ))
            .id();
        let mut drew = false;
        if let Some(parts) =
            cached_shape_parts(&road.shape, folder, shape_cache, meshes, materials, images)
        {
            if !parts.is_empty() {
                commands.entity(root).with_children(|p| {
                    for (mesh, material, no_shadow) in parts {
                        if no_shadow {
                            // Alpha-cutout cards (rock faces, fences, signs)
                            // and plants must not cast a solid rectangular
                            // shadow slab onto the ground.
                            p.spawn((
                                Mesh3d(mesh),
                                MeshMaterial3d(material),
                                Transform::default(),
                                NotShadowCaster,
                            ));
                        } else {
                            p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
                        }
                    }
                });
                drew = true;
            }
        }
        if !drew {
            // Simple asphalt ribbon along the road piece when its `.s` shape
            // has no drawable parts.
            let length = road
                .shape
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<f32>()
                .ok()
                .filter(|v| (4.0..=400.0).contains(v))
                .unwrap_or(30.0);
            let asphalt = plain(materials, Color::srgb(0.22, 0.22, 0.23), 0.0, 0.92);
            let mesh = meshes.add(Cuboid::new(8.0, 0.12, length));
            commands.entity(root).with_children(|p| {
                p.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(asphalt),
                    Transform::from_xyz(0.0, 0.08, 0.0),
                ));
            });
        }
        out.push(root);
    }
    out
}

/// Spawn the signal shape models of one streamed `.w` tile, read from
/// `sigcfg.dat`. Active heads get an emissive lamp sphere that changes colour
/// with the aspect state. Returns entities and new track signal sites.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_signal_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    signals: &[openrails::SignalItem],
    sigcfg: Option<&openrails::SigConfig>,
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
    lamp_mesh: &Handle<Mesh>,
    off_material: &Handle<StandardMaterial>,
) -> (Vec<Entity>, Vec<crate::route::SignalSite>) {
    let mut entities = Vec::new();
    let mut sites = Vec::new();
    for signal in signals {
        let (pos, s, lateral) = crate::openrails::align_real_point(track, signal.position);
        if lateral.abs() > 120.0 || s < -5.0 || s > track.length + 5.0 {
            continue;
        }
        let ground_y = terrain_tiles
            .and_then(|t| t.height_at_real(signal.world[0], signal.world[1]))
            .unwrap_or(signal.position[1]);
        let root = commands
            .spawn((
                Transform::from_xyz(pos[0], ground_y, pos[2])
                    .with_rotation(Quat::from_rotation_y(signal.yaw)),
                Visibility::default(),
                SceneryRoot,
                crate::settings::SessionEntity,
            ))
            .id();
        let mut drew_shape = false;
        if let Some(parts) = cached_shape_parts(
            &signal.shape,
            folder,
            shape_cache,
            meshes,
            materials,
            images,
        ) {
            if !parts.is_empty() {
                commands.entity(root).with_children(|p| {
                    for (mesh, material, no_shadow) in parts {
                        if no_shadow {
                            // Alpha-cutout cards (rock faces, fences, signs)
                            // and plants must not cast a solid rectangular
                            // shadow slab onto the ground.
                            p.spawn((
                                Mesh3d(mesh),
                                MeshMaterial3d(material),
                                Transform::default(),
                                NotShadowCaster,
                            ));
                        } else {
                            p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
                        }
                    }
                });
                drew_shape = true;
            }
        }
        // Active head indices from the shape definition in sigcfg.dat.
        let mut heads: Vec<(usize, String, f32)> = Vec::new();
        if let (Some(cfg), Some(shape_cfg)) = (sigcfg, sigcfg.and_then(|c| c.shape(&signal.shape)))
        {
            for head in &shape_cfg.heads {
                let bit_on = signal.subobj_bits == 0
                    || (signal.subobj_bits & (1u32 << head.index)) != 0
                    || signal.units.contains(&(head.index as u32));
                if !bit_on {
                    continue;
                }
                let radius = cfg
                    .types
                    .get(&head.signal_type.to_ascii_lowercase())
                    .and_then(|t| t.lights.first())
                    .map(|l| l.radius)
                    .unwrap_or(0.112);
                heads.push((head.index, head.signal_type.clone(), radius));
            }
        }
        if heads.is_empty() {
            heads.push((0, String::new(), 0.112));
        }
        let head_count = heads.len();
        let mut lamp_ys: Vec<f32> = Vec::new();
        for (slot, (_idx, _kind, radius)) in heads.into_iter().enumerate() {
            let y = if head_count <= 1 {
                4.45
            } else if slot == 0 {
                4.55
            } else {
                3.65
            };
            lamp_ys.push(y);
            commands.entity(root).with_children(|p| {
                let mesh = meshes.add(Sphere::new((radius * 1.7).max(0.17)).mesh().uv(12, 8));
                p.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(off_material.clone()),
                    crate::signals::SignalLamp { index: 0, s },
                    Transform::from_xyz(0.0, y, 0.0),
                ));
            });
        }
        entities.push(root);
        sites.push(crate::route::SignalSite {
            name: format!("Signal {}", signal.uid),
            at_m: s,
        });
        if !drew_shape {
            let _ = &lamp_ys;
        }
    }
    (entities, sites)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foliage_texture_names_are_recognised() {
        assert!(is_plant_texture("ENRDecid1.ace"));
        assert!(is_plant_texture("ENRFir2.dds"));
        assert!(is_plant_texture("tree_oak2.ace"));
        assert!(is_plant_texture("ENRGrass.ace"));
        assert!(!is_plant_texture("ENRHome1.ace"));
        assert!(!is_plant_texture("ENRDrive.ace"));
        assert!(!is_plant_texture("brickbuild2.ace"));
    }

    #[test]
    fn shape_mesh_keeps_msts_uvs_for_openrails_frame() {
        // OpenRails keeps the UV values from the shape file. The camera's
        // mirrored projection supplies the OpenRails view, so U stays as is.
        let shape = ShapeData {
            name: "test".to_string(),
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.1, 0.2], [0.8, 0.2], [0.1, 0.9]],
            indices: vec![0, 1, 2],
            images: vec!["test.ace".to_string()],
            tri_material: vec![Some(0)],
        };
        let mesh = shape_mesh_part(&shape, &[0, 1, 2]);
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvs)) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("mesh has no UV attribute");
        };
        assert!((uvs[0][0] - 0.1).abs() < 1e-6);
        assert!((uvs[1][0] - 0.8).abs() < 1e-6);
        assert!((uvs[2][0] - 0.1).abs() < 1e-6);
        assert!((uvs[0][1] - 0.2).abs() < 1e-6);
        assert!((uvs[2][1] - 0.9).abs() < 1e-6);
        assert_eq!(mesh.indices().map(|i| i.len()), Some(3));
    }
}
