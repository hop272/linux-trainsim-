use super::util::*;
use super::*;
use std::fs;
use std::path::PathBuf;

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
    images: &mut Assets<Image>,
    track: &TrackPath,
    items: &[openrails::SceneryItem],
    quality: Quality,
    folder: Option<&Path>,
    center: f32,
    shape_cache: &mut HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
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
                        let parts: Vec<(Handle<Mesh>, Handle<StandardMaterial>)> =
                            shapes::material_groups(&data)
                                .into_iter()
                                .map(|(material_index, indices)| {
                                    let mesh = meshes.add(shape_mesh_part(&data, &indices));
                                    let material = shape_mats
                                        .get(material_index)
                                        .cloned()
                                        .unwrap_or_else(|| shape_mats[0].clone());
                                    (mesh, material)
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
                    for (mesh, material) in parts {
                        p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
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
                let ground = plain(materials, Color::srgb(0.24, 0.34, 0.17), 0.0, 0.95);
                let drawn_m = 1400.0_f32;
                let cells = match quality {
                    Quality::Low => 24,
                    Quality::Medium => 40,
                    Quality::High => 56,
                };
                let mesh = terrain_mesh(grid, drawn_m, drawn_m, cells);
                commands.spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(ground),
                    Transform::from_xyz(mid.x, mid.y - 1.35, mid.z),
                    NotShadowCaster,
                    crate::settings::SessionEntity,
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

/// Draw the real OpenRails `.t` / `_y.raw` terrain tiles around the train as
/// smooth heightfield meshes. Steep faces get a grey rock material, the rest
/// a grass material. The mesh is rebuilt when the scenery window moves.
pub(super) fn spawn_route_terrain(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    tiles: Option<&openrails::TerrainTiles>,
    textures: &Textures,
    folder: Option<&Path>,
    center: f32,
    quality: Quality,
) {
    let Some(tiles) = tiles else {
        return;
    };
    if tiles.is_empty() {
        return;
    }
    let center = center.clamp(0.0, track.length);
    let real_center = openrails::real_point_at_s(track, center).unwrap_or_else(|| {
        let game_center = track.sample(center).position;
        tiles.real_from_game(game_center.x, game_center.z)
    });
    // Terrain real X/Z maps to the same local frame as the track. Heights
    // are absolute; a 0.45 m drop puts the ground just under the rail top.
    let map_to_game = |rx: f32, rz: f32| -> [f32; 2] { tiles.game_from_real(rx, rz) };
    let min_tx = ((real_center[0] - TERRAIN_RADIUS_M + 1024.0) / 2048.0).floor() as i32;
    let max_tx = ((real_center[0] + TERRAIN_RADIUS_M + 1024.0) / 2048.0).floor() as i32;
    let min_tz = ((real_center[1] - TERRAIN_RADIUS_M + 1024.0) / 2048.0).floor() as i32;
    let max_tz = ((real_center[1] + TERRAIN_RADIUS_M + 1024.0) / 2048.0).floor() as i32;
    let grass = graphics::material(
        materials,
        &textures.grass,
        Color::srgb(0.60, 0.73, 0.50),
        0.0,
        0.97,
        1.0,
    );
    let rock = graphics::material(
        materials,
        &textures.gravel,
        Color::srgb(0.62, 0.62, 0.60),
        0.0,
        0.95,
        1.0,
    );
    let mut terrain_mats: HashMap<String, Handle<StandardMaterial>> = HashMap::new();
    let mut drawn_tiles = 0usize;
    let mut textured_tiles = 0usize;
    let mut drawn_triangles = 0usize;
    for tz in min_tz..=max_tz {
        for tx in min_tx..=max_tx {
            let Some(tile) = tiles.tiles.get(&(tx, tz)) else {
                continue;
            };
            let n_raw = tile.sample_count;
            if n_raw < 3 || tile.heights.len() != n_raw * n_raw {
                continue;
            }
            let step = match quality {
                Quality::Low => 4usize,
                Quality::Medium | Quality::High => 2usize,
            };
            let n = (n_raw - 1) / step + 1;
            let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n * n);
            let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n * n);
            let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(n * n);
            let mut grid_h: Vec<f32> = Vec::with_capacity(n * n);
            let spacing = tile.sample_size * step as f32;
            for iz in 0..n {
                for ix in 0..n {
                    let raw_x = (ix * step).min(n_raw - 1);
                    let raw_z = (iz * step).min(n_raw - 1);
                    let real_x = tx as f32 * 2048.0 - 1024.0 + raw_x as f32 * tile.sample_size;
                    let real_z = tz as f32 * 2048.0 + 1024.0 - raw_z as f32 * tile.sample_size;
                    let h = tile.heights[raw_z * n_raw + raw_x];
                    grid_h.push(h);
                    let game = map_to_game(real_x, real_z);
                    positions.push([game[0], h - GROUND_DROP, game[1]]);
                    // Real TERRTEX ground textures tile every 32 m, in the
                    // same way route terrain textures repeat in OpenRails.
                    uvs.push([real_x / 32.0, real_z / 32.0]);
                }
            }
            // Smooth normals from the placed game-space terrain grid.
            for iz in 0..n {
                for ix in 0..n {
                    let at = |x: isize, z: isize| {
                        let x = x.clamp(0, n as isize - 1) as usize;
                        let z = z.clamp(0, n as isize - 1) as usize;
                        Vec3::from(positions[z * n + x])
                    };
                    let txv = at(ix as isize + 1, iz as isize) - at(ix as isize - 1, iz as isize);
                    let tzv = at(ix as isize, iz as isize + 1) - at(ix as isize, iz as isize - 1);
                    let mut nrm = txv.cross(tzv);
                    if nrm.y < 0.0 {
                        nrm = -nrm;
                    }
                    let nrm = nrm.normalize_or_zero();
                    let nrm = if nrm == Vec3::ZERO { Vec3::Y } else { nrm };
                    normals.push([nrm.x, nrm.y, nrm.z]);
                }
            }
            // Ground material from the route TERRTEX texture named in the
            // `.t` shader list, with the procedural grass as the fallback.
            let ground_material = match (folder, tile.texture.as_deref()) {
                (Some(route_folder), Some(texture_name)) => {
                    if let Some(handle) = terrain_mats.get(texture_name).cloned() {
                        handle
                    } else {
                        let loaded = shapes::load_route_texture(route_folder, texture_name)
                            .ok()
                            .flatten()
                            .map(|(width, height, pixels)| {
                                let image = Image::new(
                                    Extent3d {
                                        width,
                                        height,
                                        depth_or_array_layers: 1,
                                    },
                                    TextureDimension::D2,
                                    pixels,
                                    TextureFormat::Rgba8UnormSrgb,
                                    RenderAssetUsages::default(),
                                );
                                let image = images.add(image);
                                materials.add(StandardMaterial {
                                    base_color_texture: Some(image),
                                    perceptual_roughness: 0.96,
                                    ..default()
                                })
                            })
                            .unwrap_or_else(|| grass.clone());
                        terrain_mats.insert(texture_name.to_string(), loaded.clone());
                        loaded
                    }
                }
                _ => grass.clone(),
            };
            let textured = tile.texture.is_some() && folder.is_some();
            let mut grass_idx: Vec<u32> = Vec::new();
            let mut rock_idx: Vec<u32> = Vec::new();
            for iz in 0..n - 1 {
                for ix in 0..n - 1 {
                    let a = (iz * n + ix) as u32;
                    let b = a + 1;
                    let d = a + n as u32;
                    let e = d + 1;
                    let ha = grid_h[iz * n + ix];
                    let hb = grid_h[iz * n + ix + 1];
                    let hd = grid_h[(iz + 1) * n + ix];
                    let slope = ((hb - ha).abs().max((hd - ha).abs())) / spacing;
                    let target = if slope > 0.55 {
                        &mut rock_idx
                    } else {
                        &mut grass_idx
                    };
                    target.extend_from_slice(&[a, b, d, b, e, d]);
                }
            }
            let mut spawn_mesh = |indices: Vec<u32>, material: Handle<StandardMaterial>| {
                if indices.is_empty() {
                    return;
                }
                let mut mesh = Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::default(),
                );
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
                mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals.clone());
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs.clone());
                mesh.insert_indices(Indices::U32(indices));
                commands.spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(material),
                    Transform::default(),
                    crate::settings::SessionEntity,
                    RouteTerrainRoot,
                ));
            };
            drawn_triangles += grass_idx.len() / 3 + rock_idx.len() / 3;
            spawn_mesh(grass_idx, ground_material);
            spawn_mesh(rock_idx, rock.clone());
            if textured {
                textured_tiles += 1;
            }
            drawn_tiles += 1;
        }
    }
    info!(
        "OpenRails terrain: drew {drawn_tiles} real .t tile(s), {drawn_triangles} triangles around {:.0} m",
        center
    );
    crate::content::info(
        "Terrain",
        format!(
            "real OpenRails .t / _y.raw heightfield: {drawn_tiles} tile(s), {textured_tiles} with route TERRTEX texture, {drawn_triangles} triangles around the train"
        ),
    );
}

/// Build a heightfield mesh for `drawn_w` by `drawn_d` metres centred on the
/// track middle, sampled from the route terrain grid.
pub(super) fn terrain_mesh(
    grid: &openrails::TerrainGrid,
    drawn_w: f32,
    drawn_d: f32,
    cells: usize,
) -> Mesh {
    let n = cells + 1;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let x = -drawn_w * 0.5 + drawn_w * ix as f32 / cells as f32;
            let z = -drawn_d * 0.5 + drawn_d * iz as f32 / cells as f32;
            let h = grid.height_at(x / grid.width_m + 0.5, z / grid.depth_m + 0.5);
            positions.push([x, h, z]);
            uvs.push([x / TEXTURE_METRES, z / TEXTURE_METRES]);
        }
    }
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let at = |x: usize, z: usize| {
                let x = x.min(n - 1);
                let z = z.min(n - 1);
                positions[z * n + x][1]
            };
            let dx =
                (at(ix + 1, iz) - at(ix.saturating_sub(1), iz)) / (2.0 * drawn_w / cells as f32);
            let dz =
                (at(ix, iz + 1) - at(ix, iz.saturating_sub(1))) / (2.0 * drawn_d / cells as f32);
            let normal = Vec3::new(-dx, 1.0, -dz).normalize();
            normals.push([normal.x, normal.y, normal.z]);
        }
    }
    let mut indices: Vec<u32> = Vec::with_capacity(cells * cells * 6);
    for iz in 0..cells {
        for ix in 0..cells {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let d = a + n as u32;
            let e = d + 1;
            indices.extend_from_slice(&[a, d, b, b, d, e]);
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Build a Bevy mesh from parsed `.s` shape data, using only the triangles
/// in `indices` (one material group).
pub(super) fn shape_mesh_part(shape: &ShapeData, indices: &[u32]) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, shape.positions.clone());
    let normals: Vec<[f32; 3]> = if shape.normals.len() == shape.positions.len() {
        shape.normals.clone()
    } else {
        // Flat normals per vertex, averaged over the triangles that use it.
        let mut sums = vec![Vec3::ZERO; shape.positions.len()];
        for tri in shape.indices.chunks_exact(3) {
            let a = Vec3::from(shape.positions[tri[0] as usize]);
            let b = Vec3::from(shape.positions[tri[1] as usize]);
            let c = Vec3::from(shape.positions[tri[2] as usize]);
            let n = (b - a).cross(c - a);
            for index in tri {
                sums[*index as usize] += n;
            }
        }
        sums.into_iter()
            .map(|n| {
                let n = n.normalize_or_zero();
                if n == Vec3::ZERO {
                    [0.0, 1.0, 0.0]
                } else {
                    [n.x, n.y, n.z]
                }
            })
            .collect()
    };
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shape.uvs.clone());
    mesh.insert_indices(Indices::U32(indices.to_vec()));
    mesh
}

/// One material per image of a shape: its route texture (PPM, DDS or ACE)
/// when one can be read, else a plain colour chosen from the image name.
/// Anything unsupported is logged with the reason.
pub(super) fn shape_materials(
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    folder: &Path,
    shape: &ShapeData,
    shape_name: &str,
) -> Vec<Handle<StandardMaterial>> {
    let names: Vec<String> = if shape.images.is_empty() {
        vec![shape_name.to_string()]
    } else {
        shape.images.clone()
    };
    names
        .iter()
        .enumerate()
        .map(|(index, texture)| {
            match shapes::load_route_texture(folder, texture) {
                Ok(Some((width, height, pixels))) => {
                    let image = Image::new(
                        Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        TextureDimension::D2,
                        pixels.clone(),
                        TextureFormat::Rgba8UnormSrgb,
                        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
                    );
                    let handle = images.add(image);
                    info!(
                        "OpenRails shape {shape_name}: texture {texture} ({}x{})",
                        width, height
                    );
                    crate::content::info(
                        "Textures",
                        format!("{shape_name}: {texture} loaded ({width}x{height})"),
                    );
                    // Tree and plant textures are dark in OpenRails content.
                    // Lift them a little so they keep detail in daylight.
                    let lower = texture.to_ascii_lowercase();
                    let is_plant = [
                        "tree", "fir", "pine", "bush", "grass", "decid", "leaf", "leav", "weed",
                        "conifer", "spruce",
                    ]
                    .iter()
                    .any(|key| lower.contains(key));
                    materials.add(StandardMaterial {
                        base_color: if is_plant {
                            Color::srgb(1.30, 1.38, 1.18)
                        } else {
                            Color::WHITE
                        },
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.9,
                        cull_mode: None,
                        alpha_mode: if pixels.chunks_exact(4).any(|p| p[3] < 128) {
                            AlphaMode::Mask(0.5)
                        } else {
                            AlphaMode::Opaque
                        },
                        double_sided: true,
                        ..default()
                    })
                }
                Ok(None) => {
                    info!(
                        "OpenRails shape {shape_name}: no texture file for {texture}, using the placeholder pattern"
                    );
                    crate::content::problem(
                        "Textures",
                        format!("{shape_name}: no texture file found for {texture}; using the placeholder pattern"),
                    );
                    placeholder_shape_material(materials, images, texture, index)
                }
                Err(reason) => {
                    warn!(
                        "OpenRails shape {shape_name}: texture {texture} not used ({reason}), using the placeholder pattern"
                    );
                    crate::content::problem(
                        "Textures",
                        format!("{shape_name}: {texture} could not be read ({reason}); using the placeholder pattern"),
                    );
                    placeholder_shape_material(materials, images, texture, index)
                }
            }
        })
        .collect()
}

/// Visible check pattern used when a shape texture is missing or unreadable,
/// so a missing texture is never mistaken for a plain coloured box.
pub(super) fn placeholder_shape_material(
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    name: &str,
    index: usize,
) -> Handle<StandardMaterial> {
    let (width, height, pixels) = shapes::placeholder_texture(&format!("{name}#{index}"));
    let handle = images.add(Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    ));
    materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(handle),
        perceptual_roughness: 0.85,
        cull_mode: None,
        double_sided: true,
        ..default()
    })
}

pub(super) fn plain_shape_material(
    materials: &mut Assets<StandardMaterial>,
    name: &str,
    index: usize,
) -> Handle<StandardMaterial> {
    let palette = [
        Color::srgb(0.58, 0.33, 0.24),
        Color::srgb(0.72, 0.68, 0.58),
        Color::srgb(0.45, 0.47, 0.50),
        Color::srgb(0.16, 0.34, 0.16),
    ];
    let hash: usize = name.bytes().map(|b| b as usize).sum::<usize>() + index;
    let colour = palette[hash % palette.len()];
    materials.add(StandardMaterial {
        base_color: colour,
        perceptual_roughness: 0.85,
        cull_mode: None,
        ..default()
    })
}

// --- Route terrain textures, multi-shader tiles and streaming --------------

/// Index route textures by lower-case file name so terrain and streaming
/// loads do not search the whole route folder for every texture.
pub(super) fn build_texture_index(folder: &Path) -> HashMap<String, std::path::PathBuf> {
    let mut out = HashMap::new();
    let mut roots = vec![
        folder.join("TERRTEX"),
        folder.join("TerrTex"),
        folder.join("terrtex"),
        folder.join("TEXTURES"),
        folder.join("Textures"),
        folder.join("textures"),
    ];
    let mut ancestor = folder.parent();
    for _ in 0..3 {
        if let Some(dir) = ancestor {
            for sub in ["GLOBAL/Textures", "Global/Textures", "global/textures"] {
                roots.push(dir.join(sub));
            }
            ancestor = dir.parent();
        }
    }
    for root in roots {
        collect_texture_files(&root, &mut out, 0);
    }
    out
}

fn collect_texture_files(dir: &Path, out: &mut HashMap<String, std::path::PathBuf>, depth: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 3 {
                collect_texture_files(&path, out, depth + 1);
            }
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        out.entry(lower).or_insert(path);
    }
}

fn load_indexed_image(
    index: &HashMap<String, std::path::PathBuf>,
    name: &str,
) -> Option<(u32, u32, Vec<u8>)> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = Path::new(base)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(base)
        .to_ascii_lowercase();
    for ext in ["ace", "dds", "png", "bmp", "tga"] {
        let key = format!("{stem}.{ext}");
        let Some(path) = index.get(&key) else {
            continue;
        };
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let parsed = match ext {
            "dds" => shapes::parse_dds(&bytes),
            "png" => shapes::parse_png(&bytes),
            "bmp" => shapes::parse_bmp(&bytes),
            "tga" => shapes::parse_tga(&bytes),
            _ => shapes::parse_ace(&bytes),
        };
        if let Ok(image) = parsed {
            return Some(image);
        }
    }
    None
}

fn sample_wrap(image: &(u32, u32, Vec<u8>), u: f32, v: f32) -> [f32; 3] {
    let (w, h, pixels) = image;
    if *w == 0 || *h == 0 || pixels.len() < (*w * *h * 4) as usize {
        return [0.5, 0.5, 0.5];
    }
    let x = ((u.rem_euclid(1.0) * *w as f32) as u32).min(*w - 1);
    let y = (((1.0 - v.rem_euclid(1.0)) * *h as f32) as u32).min(*h - 1);
    let i = ((y * *w + x) * 4) as usize;
    [
        pixels[i] as f32 / 255.0,
        pixels[i + 1] as f32 / 255.0,
        pixels[i + 2] as f32 / 255.0,
    ]
}

/// Combine the base terrain texture with the detail overlay exactly as
/// OpenRails' terrain shader does (base * overlay * 2), tiled `scale` times
/// per patch for the overlay. Returns an RGBA8 image of `size` square.
fn composite_terrain_texture(
    base: &(u32, u32, Vec<u8>),
    overlay: Option<&(u32, u32, Vec<u8>)>,
    size: u32,
    scale: f32,
) -> (Vec<u8>, Vec<u8>) {
    let mut out = vec![255u8; (size * size * 4) as usize];
    let mut lum = vec![0f32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32;
            let v = (y as f32 + 0.5) / size as f32;
            let b = sample_wrap(base, u, v);
            let mut c = b;
            if let Some(ov) = overlay {
                let o = sample_wrap(ov, u * scale, v * scale);
                c = [
                    (b[0] * o[0] * 2.0).min(1.0),
                    (b[1] * o[1] * 2.0).min(1.0),
                    (b[2] * o[2] * 2.0).min(1.0),
                ];
            }
            let i = ((y * size + x) * 4) as usize;
            out[i] = (c[0] * 255.0).round() as u8;
            out[i + 1] = (c[1] * 255.0).round() as u8;
            out[i + 2] = (c[2] * 255.0).round() as u8;
            out[i + 3] = 255;
            lum[(y * size + x) as usize] = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11;
        }
    }
    // Bump/normal map from the composited ground texture. OpenRails ground is
    // lit with strong sun and ambient; a real normal map gives the grass,
    // rock and ballast grain visible light and shade instead of flat paint.
    let mut normal = vec![255u8; (size * size * 4) as usize];
    let nx = |v: f32| -> f32 { v.clamp(-1.0, 1.0) };
    let sample = |px: i64, py: i64| -> f32 {
        let sx = px.rem_euclid(size as i64) as usize;
        let sy = py.rem_euclid(size as i64) as usize;
        lum[sy * size as usize + sx]
    };
    let strength = 2.6_f32;
    for y in 0..size {
        for x in 0..size {
            let dx = (sample(x as i64 + 1, y as i64) - sample(x as i64 - 1, y as i64)) * strength;
            let dy = (sample(x as i64, y as i64 + 1) - sample(x as i64, y as i64 - 1)) * strength;
            let n = Vec3::new(-dx, -dy, 1.0).normalize_or_zero();
            let i = ((y * size + x) * 4) as usize;
            normal[i] = ((nx(n.x * 0.5 + 0.5)) * 255.0).round() as u8;
            normal[i + 1] = ((nx(n.y * 0.5 + 0.5)) * 255.0).round() as u8;
            normal[i + 2] = ((nx(n.z * 0.5 + 0.5)) * 255.0).round() as u8;
            normal[i + 3] = 255;
        }
    }
    (out, normal)
}

/// Material cache key for one terrain shader.
pub(super) fn terrain_material_key(shader: &openrails::TerrainShader, quality: Quality) -> String {
    let base = shader
        .textures
        .first()
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let overlay = shader
        .textures
        .get(1)
        .cloned()
        .unwrap_or_else(|| "microtex.ace".to_string())
        .to_ascii_lowercase();
    format!("{base}|{overlay}|{:.1}|{:?}", shader.overlay_scale, quality)
}

/// Get or build the composited material for a terrain shader.
pub(super) fn terrain_material_for_shader(
    cache: &mut TerrainMaterialCache,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
    shader: &openrails::TerrainShader,
    quality: Quality,
) -> Option<Handle<StandardMaterial>> {
    let key = terrain_material_key(shader, quality);
    if let Some(entry) = cache.entries.get_mut(&key) {
        entry.last_used = cache.generation;
        return Some(entry.mat.clone());
    }
    let base_name = shader.textures.first()?;
    let base = load_indexed_image(tex_index, base_name)?;
    let overlay_name = shader.textures.get(1).cloned();
    let overlay = overlay_name
        .as_deref()
        .and_then(|name| load_indexed_image(tex_index, name));
    let size = match quality {
        Quality::High => 1024,
        Quality::Medium => 768,
        Quality::Low => 512,
    };
    let (pixels, normal_pixels) =
        composite_terrain_texture(&base, overlay.as_ref(), size, shader.overlay_scale);
    let image = Image::new(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    let image_handle = images.add(image);
    let normal = Image::new(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        normal_pixels,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    let normal_handle = images.add(normal);
    let material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.62, 0.72, 0.50),
        base_color_texture: Some(image_handle.clone()),
        normal_map_texture: Some(normal_handle),
        perceptual_roughness: 0.94,
        metallic: 0.0,
        cull_mode: None,
        double_sided: true,
        ..default()
    });
    info!(
        "OpenRails terrain material: {} + {} (overlay x{:.0}, {}x{})",
        base_name,
        overlay_name.as_deref().unwrap_or("none"),
        shader.overlay_scale,
        size,
        size
    );
    cache.entries.insert(
        key,
        TerrainMatEntry {
            mat: material.clone(),
            image: image_handle,
            last_used: cache.generation,
        },
    );
    Some(material)
}

/// Free cached terrain materials that no loaded tile uses any more.
pub(super) fn retain_terrain_materials(
    cache: &mut TerrainMaterialCache,
    used: &std::collections::HashSet<String>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) {
    let stale: Vec<String> = cache
        .entries
        .keys()
        .filter(|key| !used.contains(*key))
        .cloned()
        .collect();
    for key in stale {
        if let Some(entry) = cache.entries.remove(&key) {
            materials.remove(&entry.mat);
            images.remove(&entry.image);
        }
    }
}

/// Build the terrain meshes of one `.t` tile. Patches are grouped by their
/// terrain shader, so one tile uses several blended shader materials just as
/// OpenRails does. Returns the spawned entities and the material keys used.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_terrain_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    cache: &mut TerrainMaterialCache,
    tex_index: &HashMap<String, PathBuf>,
    tile: &openrails::TerrainTile,
    tiles: &openrails::TerrainTiles,
    quality: Quality,
    fallback: Handle<StandardMaterial>,
) -> (Vec<Entity>, Vec<String>, usize) {
    let n_raw = tile.sample_count;
    if n_raw < 3 || tile.heights.len() != n_raw * n_raw {
        return (Vec::new(), Vec::new(), 0);
    }
    let map_to_game = |rx: f32, rz: f32| -> [f32; 2] { tiles.game_from_real(rx, rz) };
    let map_vec = |rx: f32, rz: f32| -> [f32; 2] { [rx, rz] };
    let sample_step = match quality {
        Quality::Low => 4usize,
        Quality::Medium | Quality::High => 2usize,
    };
    // Each tile has `patch_count` patches along one side, and
    // `patch_count * 16` height samples (256 samples for 16 patches).
    // A patch spans 16 samples, not 15: using (n-1)/count left an 8 m
    // crack between every patch and across every tile edge.
    let patch_samples = if tile.patch_count > 0 && n_raw >= tile.patch_count * 2 {
        n_raw / tile.patch_count
    } else {
        16
    };
    if patch_samples < 2 {
        return (Vec::new(), Vec::new(), 0);
    }
    let cells = (patch_samples / sample_step).max(1);

    struct Group {
        positions: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u32>,
    }
    let mut groups: HashMap<usize, Group> = HashMap::new();
    let height_at = |sx: isize, sz: isize| -> f32 {
        let x = sx.clamp(0, n_raw as isize - 1) as usize;
        let z = sz.clamp(0, n_raw as isize - 1) as usize;
        tile.heights[z * n_raw + x]
    };
    for patch in &tile.patches {
        if !patch.drawable() {
            continue;
        }
        let shader_index = if patch.shader < tile.shaders.len() {
            patch.shader
        } else {
            0
        };
        if tile.shaders.is_empty() {
            continue;
        }
        let group = groups.entry(shader_index).or_insert_with(|| Group {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
        });
        let base_vertex = group.positions.len() as u32;
        let p0x = patch.x * patch_samples;
        let p0z = patch.z * patch_samples;
        for vz in 0..=cells {
            for vx in 0..=cells {
                let local_x = (vx * sample_step).min(patch_samples);
                let local_z = (vz * sample_step).min(patch_samples);
                let sx = (p0x + local_x).min(n_raw - 1);
                let sz = (p0z + local_z).min(n_raw - 1);
                let real_x = tile.tile_x as f32 * 2048.0 - 1024.0 + sx as f32 * tile.sample_size;
                let real_z = tile.tile_z as f32 * 2048.0 + 1024.0 - sz as f32 * tile.sample_size;
                let h = tile.heights[sz * n_raw + sx];
                let game = map_to_game(real_x, real_z);
                group.positions.push([game[0], h - GROUND_DROP, game[1]]);
                // Surface normal from the terrain sample grid, in real X/Z.
                let dx = (height_at(sx as isize + 1, sz as isize)
                    - height_at(sx as isize - 1, sz as isize))
                    / (2.0 * tile.sample_size);
                let dz = (height_at(sx as isize, sz as isize - 1)
                    - height_at(sx as isize, sz as isize + 1))
                    / (2.0 * tile.sample_size);
                let n = Vec3::new(-dx, 1.0, -dz).normalize_or_zero();
                let gv = map_vec(n.x, n.z);
                group.normals.push([gv[0], n.y, gv[1]]);
                // OpenRails terrain UV matrix: U = u*W + v*B + X, V = u*C + v*H + Y,
                // where u and v are the 0..16 patch vertex grid indices.
                let u_coord = local_x as f32;
                let v_coord = local_z as f32;
                let u = u_coord * patch.uv_w + v_coord * patch.uv_b + patch.uv_x;
                let v = u_coord * patch.uv_c + v_coord * patch.uv_h + patch.uv_y;
                group.uvs.push([u, v]);
            }
        }
        let stride = cells + 1;
        for iz in 0..cells {
            for ix in 0..cells {
                let a = base_vertex + (iz * stride + ix) as u32;
                let b = a + 1;
                let d = a + stride as u32;
                let e = d + 1;
                group.indices.extend_from_slice(&[a, b, d, b, e, d]);
            }
        }
    }
    // Water surface: only on patches whose flags say water is enabled, as
    // OpenRails `WaterPrimitive.LoadGeometry` does. Each water patch is a
    // 17 x 17 grid with heights interpolated from the four tile water levels
    // (SW, SE, NE, NW, in metres). A whole-tile sheet would cut through hills
    // and flood valleys with flat grey-blue triangles.
    let mut water_positions: Vec<[f32; 3]> = Vec::new();
    let mut water_normals: Vec<[f32; 3]> = Vec::new();
    let mut water_uvs: Vec<[f32; 2]> = Vec::new();
    let mut water_indices: Vec<u32> = Vec::new();
    if let Some([sw, se, ne, nw]) = tile.water {
        let n = (n_raw - 1).max(1) as f32;
        let water_y = |sx: usize, sz: usize| -> f32 {
            let a = sx as f32 / n;
            let b = sz as f32 / n;
            let north = nw + (ne - nw) * a;
            let south = sw + (se - sw) * a;
            north + (south - north) * b
        };
        const WATER_CELLS: usize = 16;
        for patch in &tile.patches {
            if patch.flags & 0xC0 == 0 {
                continue;
            }
            let base_vertex = water_positions.len() as u32;
            let p0x = (patch.x * patch_samples).min(n_raw - 1);
            let p0z = (patch.z * patch_samples).min(n_raw - 1);
            for gz in 0..=WATER_CELLS {
                for gx in 0..=WATER_CELLS {
                    let sx = (p0x + (gx * patch_samples) / WATER_CELLS).min(n_raw - 1);
                    let sz = (p0z + (gz * patch_samples) / WATER_CELLS).min(n_raw - 1);
                    let real_x =
                        tile.tile_x as f32 * 2048.0 - 1024.0 + sx as f32 * tile.sample_size;
                    let real_z =
                        tile.tile_z as f32 * 2048.0 + 1024.0 - sz as f32 * tile.sample_size;
                    let game = map_to_game(real_x, real_z);
                    water_positions.push([game[0], water_y(sx, sz) - GROUND_DROP, game[1]]);
                    water_normals.push([0.0, 1.0, 0.0]);
                    water_uvs.push([gx as f32 / 4.0, gz as f32 / 4.0]);
                }
            }
            let stride = WATER_CELLS + 1;
            for iz in 0..WATER_CELLS {
                for ix in 0..WATER_CELLS {
                    let a = base_vertex + (iz * stride + ix) as u32;
                    let b = a + 1;
                    let c = a + stride as u32;
                    let d = c + 1;
                    water_indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
        }
    }
    let mut entities = Vec::new();
    let mut keys = Vec::new();
    let mut triangles = 0usize;
    if !water_indices.is_empty() {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, water_positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, water_normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, water_uvs);
        mesh.insert_indices(Indices::U32(water_indices));
        let water_material = materials.add(StandardMaterial {
            base_color: Color::srgb(0.045, 0.13, 0.16),
            perceptual_roughness: 0.10,
            metallic: 0.15,
            reflectance: 0.7,
            cull_mode: None,
            double_sided: true,
            ..default()
        });
        entities.push(
            commands
                .spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(water_material),
                    Transform::default(),
                    crate::settings::SessionEntity,
                    RouteTerrainRoot,
                ))
                .id(),
        );
    }
    for (shader_index, group) in groups {
        if group.indices.is_empty() {
            continue;
        }
        let shader = &tile.shaders[shader_index.min(tile.shaders.len() - 1)];
        let key = terrain_material_key(shader, quality);
        let material =
            terrain_material_for_shader(cache, materials, images, tex_index, shader, quality)
                .unwrap_or_else(|| fallback.clone());
        keys.push(key);
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, group.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, group.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, group.uvs);
        mesh.insert_indices(Indices::U32(group.indices));
        triangles += mesh.indices().map(|i| i.len() / 3).unwrap_or(0);
        let entity = commands
            .spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material),
                Transform::default(),
                crate::settings::SessionEntity,
                RouteTerrainRoot,
            ))
            .id();
        entities.push(entity);
    }
    (entities, keys, triangles)
}

/// Load (or reuse) the mesh parts of one `.s` shape. Large backdrop or
/// broken shapes are skipped. Keeps the shape material cache shared by all
/// streamed tiles.
#[allow(clippy::too_many_arguments)]
fn cached_shape_parts(
    shape_name: &str,
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) -> Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>> {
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
                    let parts: Vec<(Handle<Mesh>, Handle<StandardMaterial>)> =
                        shapes::material_groups(&data)
                            .into_iter()
                            .map(|(material_index, indices)| {
                                let mesh = meshes.add(shape_mesh_part(&data, &indices));
                                let material = shape_mats
                                    .get(material_index)
                                    .cloned()
                                    .unwrap_or_else(|| shape_mats[0].clone());
                                (mesh, material)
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
    shape_cache: &mut HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>,
    terrain_tiles: Option<&openrails::TerrainTiles>,
) -> Vec<Entity> {
    use openrails::SceneryKind;
    let mut out = Vec::new();
    let mut stand_ins = 0usize;
    for item in items {
        let ground_y = if let Some(tiles) = terrain_tiles {
            tiles
                .height_at_real(item.world[0], item.world[1])
                .map(|h| h - GROUND_DROP)
                .unwrap_or(item.position[1] - GROUND_DROP)
        } else {
            item.position[1]
        };
        let root = commands
            .spawn((
                Transform::from_xyz(item.position[0], ground_y, item.position[2])
                    .with_rotation(Quat::from_rotation_y(item.yaw))
                    .with_scale(Vec3::splat(item.scale)),
                Visibility::default(),
                SceneryRoot,
                crate::settings::SessionEntity,
            ))
            .id();
        let mut drew = false;
        if let Some(folder) = folder {
            if let Some(parts) =
                cached_shape_parts(&item.shape, folder, shape_cache, meshes, materials, images)
            {
                if !parts.is_empty() {
                    commands.entity(root).with_children(|p| {
                        for (mesh, material) in parts {
                            p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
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
    shape_cache: &mut HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>,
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
                    for (mesh, material) in parts {
                        p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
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
    shape_cache: &mut HashMap<String, Option<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>>>,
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
                    for (mesh, material) in parts {
                        p.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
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
