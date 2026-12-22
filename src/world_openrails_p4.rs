/// Load (or reuse) the mesh parts of one `.s` shape. Large backdrop or
/// broken shapes are skipped. Keeps the shape material cache shared by all
/// streamed tiles.
#[allow(clippy::too_many_arguments)]
pub(crate) type ShapeParts = Vec<(Handle<Mesh>, Handle<StandardMaterial>, bool)>;

/// Same clearance as `openrails_world::TRACK_CLEARANCE_M`: BNSF ballast is
/// 5.0 m wide (2.5 m half-width), plus 2 m like the OpenRails forest clear
/// distance. A shape is removed when any triangle comes inside this distance
/// of the track centre line.
const TRACK_FOOTPRINT_CLEARANCE_M: f32 = 4.5;

/// True for trees, bushes, grass and rocks that must stay off the track.
fn scenery_is_clearable(kind: crate::openrails::SceneryKind, shape: &str) -> bool {
    use crate::openrails::SceneryKind;
    if matches!(kind, SceneryKind::Tree | SceneryKind::Bush) {
        return true;
    }
    if kind == SceneryKind::Building {
        return false;
    }
    let name = shape.to_ascii_lowercase();
    [
        "grass", "weed", "brush", "shrub", "fern", "bush", "tree", "fir", "pine", "spruce",
        "conifer", "rock", "boulder", "cliff",
    ]
    .iter()
    .any(|key| name.contains(key))
}

struct ShapeFootprint {
    points: Vec<[f32; 2]>,
    triangles: Vec<[u32; 3]>,
    radius: f32,
}

/// Read the horizontal shape footprint once per shape and route folder.
fn shape_footprint(shape_name: &str, folder: &Path) -> Option<std::sync::Arc<ShapeFootprint>> {
    use std::sync::{Arc, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<ShapeFootprint>>>>> = OnceLock::new();
    let key = format!("{}|{}", folder.display(), shape_name.to_ascii_lowercase());
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
    }
    let loaded = shapes::load_shape(folder, shape_name)
        .ok()
        .and_then(|data| {
            let points: Vec<[f32; 2]> = data
                .positions
                .iter()
                .filter(|p| p[0].is_finite() && p[2].is_finite())
                .map(|p| [p[0], p[2]])
                .collect();
            if points.len() != data.positions.len() || points.is_empty() {
                return None;
            }
            let mut triangles = Vec::with_capacity(data.indices.len() / 3);
            for tri in data.indices.chunks_exact(3) {
                let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                if a < points.len() && b < points.len() && c < points.len() {
                    triangles.push([tri[0], tri[1], tri[2]]);
                }
            }
            if triangles.is_empty() {
                return None;
            }
            let radius = points
                .iter()
                .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
                .fold(0.0_f32, f32::max);
            Some(Arc::new(ShapeFootprint {
                points,
                triangles,
                radius,
            }))
        });
    if let Ok(mut map) = cache.lock() {
        map.insert(key, loaded.clone());
    }
    loaded
}

fn point_triangle_distance_squared(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    let cross = |u: [f32; 2], v: [f32; 2]| u[0] * v[1] - u[1] * v[0];
    let ab = [b[0] - a[0], b[1] - a[1]];
    let bc = [c[0] - b[0], c[1] - b[1]];
    let ca = [a[0] - c[0], a[1] - c[1]];
    let ap = [p[0] - a[0], p[1] - a[1]];
    let bp = [p[0] - b[0], p[1] - b[1]];
    let cp = [p[0] - c[0], p[1] - c[1]];
    let d1 = cross(ab, ap);
    let d2 = cross(bc, bp);
    let d3 = cross(ca, cp);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    if !(has_neg && has_pos) {
        return 0.0;
    }
    let segment = |s: [f32; 2], e: [f32; 2]| -> f32 {
        let de = [e[0] - s[0], e[1] - s[1]];
        let len2 = de[0] * de[0] + de[1] * de[1];
        let t = if len2 > 0.0 {
            (((p[0] - s[0]) * de[0] + (p[1] - s[1]) * de[1]) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = p[0] - (s[0] + de[0] * t);
        let dy = p[1] - (s[1] + de[1] * t);
        dx * dx + dy * dy
    };
    segment(a, b).min(segment(b, c)).min(segment(c, a))
}

fn footprint_hits_track(
    track: &crate::route::TrackPath,
    item: &crate::openrails::SceneryItem,
    footprint: &ShapeFootprint,
    scale: f32,
    yaw: f32,
) -> bool {
    let radius = footprint.radius * scale;
    let clearance = TRACK_FOOTPRINT_CLEARANCE_M;
    if !radius.is_finite() || radius <= 0.0 {
        return false;
    }
    // Fast reject: the whole shape is a circle around the root point.
    if item.lateral.abs() > radius + clearance + 2.0 {
        return false;
    }
    let (sin, cos) = yaw.sin_cos();
    let world: Vec<[f32; 2]> = footprint
        .points
        .iter()
        .map(|p| {
            let sx = p[0] * scale;
            let sz = p[1] * scale;
            [
                item.position[0] + sx * cos + sz * sin,
                item.position[2] - sx * sin + sz * cos,
            ]
        })
        .collect();
    let reach = radius + clearance + 2.0;
    let s0 = (item.s - reach).max(0.0);
    let s1 = (item.s + reach).min(track.length);
    let step = 1.0_f32;
    let clear2 = clearance * clearance;
    let mut s = s0;
    while s <= s1 + 0.001 {
        let p = track.sample(s).position;
        let point = [p.x, p.z];
        for tri in &footprint.triangles {
            let a = world[tri[0] as usize];
            let b = world[tri[1] as usize];
            let c = world[tri[2] as usize];
            // Cheap bounding-box reject before the exact distance.
            let min_x = a[0].min(b[0]).min(c[0]);
            let max_x = a[0].max(b[0]).max(c[0]);
            let min_z = a[1].min(b[1]).min(c[1]);
            let max_z = a[1].max(b[1]).max(c[1]);
            if point[0] < min_x - clearance
                || point[0] > max_x + clearance
                || point[1] < min_z - clearance
                || point[1] > max_z + clearance
            {
                continue;
            }
            if point_triangle_distance_squared(point, a, b, c) <= clear2 {
                return true;
            }
        }
        s += step;
    }
    false
}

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

/// Full raw MSTS-frame rotation of a `QDirection` (x, y, z, w). OpenRails
/// builds XNA `(x, y, -z, w)`; conjugating by the Z flip gives `(-x, -y,
/// -z, w)` in our raw frame, the same rule as track pieces.
pub(super) fn static_rotation(quat: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(-quat[0], -quat[1], -quat[2], quat[3]);
    if q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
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
    track: &TrackPath,
    folder: Option<&Path>,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    _terrain_tiles: Option<&openrails::TerrainTiles>,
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
        // OpenRails places every Static object at its stored world position
        // and quaternion (`Scenery.cs` WorldPositionFromMSTSLocation). Do not
        // snap it to the terrain: bridge decks and trestles stand above a
        // valley or water, and snapping drops them below the rails.
        let ground_y = item.position[1];
        // Plants get varied sizes and a small yaw change so a group of the
        // same shape does not look cloned. Keep the route's stored scale and
        // yaw near the track: a large clump turned or enlarged by our scatter
        // variation could reach over the rails. OpenRails draws statics with
        // their stored transform, and only forest trees get clear-distance
        // removal (`Forest.cs`).
        let near_track = item.lateral.abs() <= 25.0;
        let scale = if plant && !near_track {
            item.scale * (0.80 + 0.48 * frac)
        } else {
            item.scale
        };
        let base_rotation = static_rotation(item.quat);
        let mut yaw = item.yaw;
        let rotation = if plant && !near_track {
            let extra = ((((h >> 16) & 0xFF) as f32 / 255.0) - 0.5) * 0.9;
            yaw += extra;
            Quat::from_rotation_y(extra) * base_rotation
        } else {
            base_rotation
        };
        // Remove any tree, bush, grass or rock whose real shape geometry
        // would reach the rails, sleepers or ballast shoulder. This uses the
        // final world yaw and scale (including any scatter variation) and
        // follows the OpenRails forest clear-distance idea, which tests the
        // tree against the track centre line before placing it.
        if scenery_is_clearable(item.kind, &item.shape) {
            if let Some(folder) = folder {
                if let Some(footprint) = shape_footprint(&item.shape, folder) {
                    if footprint_hits_track(track, item, &footprint, scale, yaw) {
                        continue;
                    }
                }
            }
        }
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
            ..Default::default()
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

    #[test]
    fn shape_footprint_clearance_removes_tree_over_ballast() {
        use crate::openrails::{SceneryItem, SceneryKind};
        use crate::route::TrackPath;
        let track = TrackPath::from_ron(
            "(name: \"Footprint\", description: \"\", speed_limit_kmh: 100.0, segments: [(name: \"Line\", length_m: 1000.0, curve: Straight, grade_percent: 0.0)])",
        )
        .unwrap();
        let footprint = ShapeFootprint {
            points: vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            radius: 7.071,
        };
        let mut item = SceneryItem {
            kind: SceneryKind::Tree,
            position: [8.0, 0.0, 500.0],
            yaw: 0.0,
            quat: [0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
            shape: "ENRFir6.s".to_string(),
            s: 500.0,
            lateral: 8.0,
            world: [0.0, 0.0],
            precise: [0.0, 0.0],
        };
        // Shape reaches x = 3 m, inside the 4.5 m clearance.
        assert!(footprint_hits_track(&track, &item, &footprint, 1.0, 0.0));
        // Move the tree well away from the track: keep it.
        item.position[0] = 30.0;
        item.lateral = 30.0;
        assert!(!footprint_hits_track(&track, &item, &footprint, 1.0, 0.0));
        assert!(scenery_is_clearable(SceneryKind::Tree, "ENRFir6.s"));
        assert!(scenery_is_clearable(SceneryKind::Bush, "ENRBushClump3.s"));
        assert!(scenery_is_clearable(SceneryKind::Box, "rockface.s"));
        assert!(scenery_is_clearable(SceneryKind::Box, "tall_grass.s"));
        assert!(!scenery_is_clearable(SceneryKind::Box, "trestle_wood_ns_long.s"));
        assert!(!scenery_is_clearable(SceneryKind::Box, "stone_wall.s"));
        assert!(!scenery_is_clearable(SceneryKind::Building, "StationBuilding.s"));
    }
}
