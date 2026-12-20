use super::util::*;
use super::*;

/// Length of the stretch of track (either side of the train) that gets
/// OpenRails scenery objects. The scenery is rebuilt when the world window
/// moves by `WINDOW_SHIFT_M`.
pub(super) const SCENERY_WINDOW_M: f32 = 500.0;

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
) {
    use openrails::SceneryKind;
    if items.is_empty() {
        return;
    }
    let anchored = track.world_anchor.is_some();
    let limit = match quality {
        Quality::Low => 50,
        Quality::Medium => 110,
        Quality::High => 200,
    };
    // Pick the objects to draw: on a real route only the window of track
    // around the train, nearest first. Sample routes keep the old cloud.
    let mut chosen: Vec<&openrails::SceneryItem> = Vec::new();
    if anchored {
        let mut near: Vec<&openrails::SceneryItem> = items
            .iter()
            .filter(|item| {
                (item.s - center).abs() <= SCENERY_WINDOW_M && item.lateral.abs() <= 150.0
            })
            .collect();
        near.sort_by(|a, b| (a.s - center).abs().total_cmp(&(b.s - center).abs()));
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
        // Real world Y is an absolute height from another grid; the baked
        // track has its own heights, so objects sit on the local ground.
        let y_extra = if anchored {
            0.0
        } else {
            item.position[1].clamp(-1.0, 6.0)
        };
        let ground_y = sample.position.y + terrain_offset(s, lateral) + y_extra + terrain_h;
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
    // Heightfield ground from terrain.ron when the route has one. Real
    // routes use the procedural ground of the terrain window instead.
    if folder.is_some() {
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
        } else {
            info!(
                "OpenRails terrain: procedural ground (no terrain.ron heights; Open Rails .t terrain is not read)"
            );
            crate::content::info(
                "Terrain",
                "procedural ground from the terrain window (no terrain.ron heights; Open Rails .t terrain is not read)",
            );
        }
    }
    info!(
        "OpenRails scenery: drew {planted} of {} objects around {:.0} m ({shapes_drawn} from .s shapes, {stand_ins} stand-ins: {trees} trees, {bushes} bushes, {buildings} buildings, {boxes} boxes); roads stay counted only",
        items.len(),
        center
    );
    crate::content::info(
        "Scenery",
        format!(
            "drew {planted} of {} objects from .w world files near the train ({shapes_drawn} from .s shapes, {stand_ins} stand-ins: {trees} tree, {bushes} bush, {buildings} building, {boxes} box); a {:.0} m window around the train, up to 150 m sideways and the quality cap are used",
            items.len(),
            SCENERY_WINDOW_M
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
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.85,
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
