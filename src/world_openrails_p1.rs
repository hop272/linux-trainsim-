use super::util::*;
use super::*;
use bevy::math::Affine2;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Scenery is loaded mainly ahead of the train and kept a short way behind,
/// then unloaded behind with a buffer as the train moves on.
pub(super) const SCENERY_BACK_M: f32 = 500.0;
pub(super) const SCENERY_AHEAD_M: f32 = 2300.0;
/// Sideways distance from the track that still gets scenery objects.
pub(super) const SCENERY_LATERAL_M: f32 = 700.0;
/// Real terrain is drawn inside this radius around the train, in metres.
pub(super) const TERRAIN_RADIUS_M: f32 = 2100.0;
/// The real terrain height is for the bare ground; the track ballast and
/// sleepers sit above it. This drop keeps the ground under the rail top.
const GROUND_DROP: f32 = 0.9;

/// Draw the scenery objects read from OpenRails `.w` files as simple
/// procedural shapes: conifers, bushes, small buildings and crates. The cloud
/// of objects is moved so its centre sits at the middle of the loaded track,
/// because real route tiles use large world coordinates. Objects far from the
/// line are skipped. Roads and track shapes stay logged only.
pub(super) fn spawn_openrails_scenery(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    items: &[openrails::SceneryItem],
    quality: Quality,
    folder: Option<&Path>,
    center: f32,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
    tex_index: &RouteTextureIndex,
    mat_cache: &mut TerrainMaterialCache,
) {
    use openrails::SceneryKind;
    if items.is_empty() {
        return;
    }
    let anchored = track.world_anchor.is_some();
    let limit = match quality {
        Quality::Low => 220,
        Quality::Medium => 900,
        Quality::High => 1800,
    };
    let center_pos = track.sample(center.clamp(0.0, track.length)).position;
    // Pick the objects to draw: on a real route only the window of track
    // around the train, nearest first. Sample routes keep the old cloud.
    let mut chosen: Vec<&openrails::SceneryItem> = Vec::new();
    if anchored {
        let mut near: Vec<&openrails::SceneryItem> = items
            .iter()
            .filter(|item| {
                item.s >= center - SCENERY_BACK_M
                    && item.s <= center + SCENERY_AHEAD_M
                    && item.lateral.abs() <= SCENERY_LATERAL_M
            })
            .collect();
        near.sort_by(|a, b| {
            let da =
                (a.position[0] - center_pos.x).powi(2) + (a.position[2] - center_pos.z).powi(2);
            let db =
                (b.position[0] - center_pos.x).powi(2) + (b.position[2] - center_pos.z).powi(2);
            da.total_cmp(&db)
        });
        chosen.extend(near.into_iter().take(limit));
    } else {
        for item in items.iter().take(2000) {
            if chosen.len() >= limit {
                break;
            }
            let pos = Vec3::new(item.position[0], 0.0, item.position[2]);
            let sample = track.sample(item.s);
            let offset = pos - sample.position;
            if item.lateral.abs() > 150.0 || offset.length() > 420.0 {
                continue;
            }
            chosen.push(item);
        }
    }

    // Route terrain heights from `terrain.ron`, when the route has one.
    let terrain = folder.and_then(|folder| match openrails::world_terrain(folder) {
        Ok(grid) => grid,
        Err(reason) => {
            warn!("OpenRails terrain.ron ignored: {reason}");
            crate::content::problem("Terrain", format!("terrain.ron ignored: {reason}"));
            None
        }
    });

    let bark = plain(materials, Color::srgb(0.30, 0.20, 0.11), 0.0, 0.9);
    let pine = plain(materials, Color::srgb(0.07, 0.22, 0.09), 0.0, 0.92);
    let leaf = plain(materials, Color::srgb(0.15, 0.32, 0.10), 0.0, 0.9);
    let bush_mat = plain(materials, Color::srgb(0.12, 0.25, 0.08), 0.0, 0.93);
    let brick = plain(materials, Color::srgb(0.58, 0.33, 0.24), 0.0, 0.88);
    let roof = plain(materials, Color::srgb(0.17, 0.18, 0.20), 0.1, 0.7);
    let glass = plain(materials, Color::srgb(0.06, 0.11, 0.15), 0.5, 0.15);
    let crate_mat = plain(materials, Color::srgb(0.42, 0.36, 0.26), 0.0, 0.85);

    let trunk_mesh = meshes.add(Cylinder::new(0.24, 3.0));
    let cone_wide = meshes.add(Cone::new(2.0, 3.6));
    let cone_top = meshes.add(Cone::new(1.3, 3.0));
    let leaf_mesh = meshes.add(Sphere::new(1.9).mesh().uv(10, 8));
    let bush_mesh = meshes.add(Sphere::new(0.9).mesh().uv(8, 6));
    let crate_mesh = meshes.add(Cuboid::new(2.0, 2.0, 2.0));

    let mid = track.sample(track.length * 0.5).position;
    let mut shapes_drawn = 0usize;
    let mut stand_ins = 0usize;

    let (mut planted, mut trees, mut bushes, mut buildings, mut boxes) = (0, 0, 0, 0, 0);
    for item in chosen {
        let s = item.s.clamp(0.0, track.length);
        let sample = track.sample(s);
        let lateral = item.lateral;
        let terrain_h = terrain
            .as_ref()
            .map(|g| {
                g.height_at(
                    (item.position[0] - mid.x) / g.width_m + 0.5,
                    (item.position[2] - mid.z) / g.depth_m + 0.5,
                )
            })
            .unwrap_or(0.0);
        // Real terrain tiles give the true ground height at the object's
        // real position, relative to the real rail height at the same place.
        let ground_y = if let Some(tiles) = terrain_tiles {
            tiles
                .height_at_real(item.world[0], item.world[1])
                .map(|h| h - GROUND_DROP)
                .unwrap_or(sample.position.y - GROUND_DROP)
        } else {
            let y_extra = if anchored {
                0.0
            } else {
                item.position[1].clamp(-1.0, 6.0)
            };
            sample.position.y + terrain_offset(s, lateral) + y_extra + terrain_h
        };
        let pos = Vec3::new(item.position[0], 0.0, item.position[2]);
        let root = commands
            .spawn((
                Transform::from_translation(Vec3::new(pos.x, ground_y, pos.z))
                    .with_rotation(Quat::from_rotation_y(item.yaw))
                    .with_scale(Vec3::splat(item.scale)),
                Visibility::default(),
                SceneryRoot,
                crate::settings::SessionEntity,
            ))
            .id();
        planted += 1;
        // Prefer the real `.s` shape geometry when the shape can be read.
        let mut drew_shape = false;
        if let Some(folder) = folder {
            let key = item.shape.to_ascii_lowercase();
            let entry = shape_cache.entry(key).or_insert_with(|| {
                match shapes::load_shape(folder, &item.shape) {
                    Ok(data) => {
                        info!(
                            "OpenRails shape {}: {} points, {} triangles, {} image(s)",
                            item.shape,
                            data.positions.len(),
                            data.triangle_count(),
                            data.images.len()
                        );
                        // Some route files contain huge backdrop or broken
                        // shapes. Skip shapes far larger than a real lineside
                        // object so they do not cover the view.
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
                        if extent > 500.0 {
                            warn!(
                                "OpenRails shape {}: extent {:.0} m is too big; skipped",
                                item.shape, extent
                            );
                            return Some(Vec::new());
                        }
                        crate::content::info(
                            "Shapes",
                            format!(
                                "{}: {} points, {} triangles, {} image(s)",
                                item.shape,
                                data.positions.len(),
                                data.triangle_count(),
                                data.images.len()
                            ),
                        );
                        let shape_mats =
                            shape_materials(materials, images, folder, &data, &item.shape);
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
                        info!(
                            "OpenRails shape {}: {} material group(s)",
                            item.shape,
                            parts.len()
                        );
                        Some(parts)
                    }
                    Err(reason) => {
                        warn!(
                            "OpenRails shape {}: {reason} - using the stand-in",
                            item.shape
                        );
                        crate::content::problem(
                            "Shapes",
                            format!("{}: {reason} - using the stand-in", item.shape),
                        );
                        None
                    }
                }
            });
            if let Some(parts) = entry.clone() {
                commands.entity(root).with_children(|p| {
                    for (mesh, material, no_shadow) in parts {
                        if no_shadow {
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
                shapes_drawn += 1;
                drew_shape = true;
            }
        }
        if drew_shape {
            continue;
        }
        stand_ins += 1;
        match item.kind {
            SceneryKind::Tree => {
                trees += 1;
                commands.entity(root).with_children(|p| {
                    part(p, trunk_mesh.clone(), bark.clone(), [0.0, 1.5, 0.0]);
                    part(p, cone_wide.clone(), pine.clone(), [0.0, 4.2, 0.0]);
                    part(p, cone_top.clone(), pine.clone(), [0.0, 6.6, 0.0]);
                    part(p, leaf_mesh.clone(), leaf.clone(), [0.0, 5.0, 0.0]);
                });
            }
            SceneryKind::Bush => {
                bushes += 1;
                commands.entity(root).with_children(|p| {
                    part(p, bush_mesh.clone(), bush_mat.clone(), [0.0, 0.6, 0.0]);
                });
            }
            SceneryKind::Building => {
                buildings += 1;
                commands.entity(root).with_children(|p| {
                    box_part(p, meshes, &brick, [8.0, 4.6, 6.0], [0.0, 2.3, 0.0]);
                    box_part(p, meshes, &roof, [8.8, 0.5, 6.8], [0.0, 4.85, 0.0]);
                    box_part(p, meshes, &glass, [1.2, 2.2, 0.14], [-2.0, 1.2, 3.02]);
                    box_part(p, meshes, &glass, [1.5, 1.1, 0.14], [1.8, 2.6, 3.02]);
                    box_part(p, meshes, &glass, [0.9, 2.2, 0.14], [-2.0, 1.2, 3.02]);
                    box_part(p, meshes, &glass, [1.5, 1.1, 0.14], [-2.5, 2.7, -3.02]);
                });
            }
            SceneryKind::Box => {
                boxes += 1;
                commands.entity(root).with_children(|p| {
                    part(p, crate_mesh.clone(), crate_mat.clone(), [0.0, 1.0, 0.0]);
                });
            }
        }
    }
    // Heightfield ground from terrain.ron when the route has one. Routes
    // with real `.t` terrain use `spawn_route_terrain` instead.
    if folder.is_some() && terrain_tiles.is_none() {
        if let Some(grid) = terrain.as_ref() {
            if grid.width_m >= 200.0 && grid.depth_m >= 200.0 {
                let mid = track.sample(track.length * 0.5).position;
                let ground = terrain_ron_material(
                    mat_cache,
                    terrain_materials,
                    images,
                    &tex_index.0,
                );
                let drawn_m = 1400.0_f32;
                let cells = match quality {
                    Quality::Low => 24,
                    Quality::Medium => 40,
                    Quality::High => 56,
                };
                let mesh = terrain_mesh(grid, drawn_m, drawn_m, cells, Some((&track, mid)));
                commands.spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(ground),
                    Transform::from_xyz(mid.x, mid.y - 1.35, mid.z),
                    NotShadowCaster,
                    crate::settings::SessionEntity,
                    SceneryRoot,
                ));
                info!(
                    "OpenRails terrain: heightfield ground from terrain.ron ({}x{} samples, {} x {} m, drawn {:.0} m, {cells}x{cells} cells)",
                    grid.nx, grid.nz, grid.width_m, grid.depth_m, drawn_m
                );
                crate::content::info(
                    "Terrain",
                    format!(
                        "heightfield ground from terrain.ron ({}x{} samples, {} x {} m)",
                        grid.nx, grid.nz, grid.width_m, grid.depth_m
                    ),
                );
            }
        } else if terrain_tiles.is_none() {
            info!("OpenRails terrain: procedural ground (no terrain.ron or .t heights found)");
            crate::content::info(
                "Terrain",
                "procedural ground from the terrain window (no terrain.ron or .t heights found)",
            );
        }
    }
    info!(
        "OpenRails scenery: drew {planted} of {} objects around {:.0} m ({shapes_drawn} from .s shapes, {stand_ins} stand-ins: {trees} trees, {bushes} bushes, {buildings} buildings, {boxes} boxes)",
        items.len(),
        center
    );
    crate::content::info(
        "Scenery",
        format!(
            "drew {planted} of {} objects from .w world files near the train ({shapes_drawn} from .s shapes, {stand_ins} stand-ins: {trees} tree, {bushes} bush, {buildings} building, {boxes} box); a {:.0} m window around the train, up to {:.0} m sideways and the quality cap are used",
            items.len(),
            SCENERY_AHEAD_M,
            SCENERY_LATERAL_M
        ),
    );
}

