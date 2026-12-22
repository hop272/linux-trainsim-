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
                                    cull_mode: None,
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
    corridor: Option<(&TrackPath, Vec3)>,
) -> Mesh {
    let n = cells + 1;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(n * n);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(n * n);
    for iz in 0..n {
        for ix in 0..n {
            let x = -drawn_w * 0.5 + drawn_w * ix as f32 / cells as f32;
            let z = -drawn_d * 0.5 + drawn_d * iz as f32 / cells as f32;
            let h = grid.height_at(x / grid.width_m + 0.5, z / grid.depth_m + 0.5);
            // Cut a corridor along the track so the heightfield never buries
            // the line or the train. The hill and valley shape stays, but the
            // ground under the rails follows the track grade and blends into
            // the route terrain further away.
            let mut y = h;
            if let Some((track, mid)) = corridor {
                let wx = mid.x + x;
                let wz = mid.z + z;
                let samples = 96;
                let mut best_d2 = f32::MAX;
                let mut best_track_y = mid.y;
                for k in 0..=samples {
                    let s = track.length * k as f32 / samples as f32;
                    let p = track.sample(s).position;
                    let d2 = (p.x - wx).powi(2) + (p.z - wz).powi(2);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_track_y = p.y;
                    }
                }
                let dist = best_d2.sqrt();
                let t = ((dist - 30.0) / 90.0).clamp(0.0, 1.0);
                let blend = t * t * (3.0 - 2.0 * t);
                let ground_local = best_track_y - mid.y;
                y = ground_local + (h - ground_local) * blend;
            }
            positions.push([x, y, z]);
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
    // OpenRails keeps the MSTS UV values as authored. The main camera's
    // mirrored projection supplies the OpenRails view, so no U flip is needed.
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shape.uvs.clone());
    mesh.insert_indices(Indices::U32(indices.to_vec()));
    mesh
}

/// Shared material cache keyed by folder and texture name. Thousands of
/// route shapes reuse the same texture files; loading one image and one
/// material per texture instead of per shape saves several GB of memory.
type SharedShapeMaterial = (Handle<StandardMaterial>, bool);
static SHARED_SHAPE_MATERIALS: OnceLock<Mutex<HashMap<String, SharedShapeMaterial>>> =
    OnceLock::new();

fn shared_shape_materials() -> &'static Mutex<HashMap<String, SharedShapeMaterial>> {
    SHARED_SHAPE_MATERIALS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shared_plant_materials() -> &'static Mutex<Vec<Handle<StandardMaterial>>> {
    static PLANT_MATERIALS: OnceLock<Mutex<Vec<Handle<StandardMaterial>>>> = OnceLock::new();
    PLANT_MATERIALS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Foliage materials whose flat "vegetation" light is driven by the time of
/// day, the way OpenRails multiplies vegetation colour by its ambient modifier.
pub(crate) fn plant_materials() -> Vec<Handle<StandardMaterial>> {
    shared_plant_materials()
        .lock()
        .map(|list| list.clone())
        .unwrap_or_default()
}

/// Drop shared shape materials at the start of a new session.
pub(super) fn clear_shared_shape_materials() {
    if let Some(cache) = SHARED_SHAPE_MATERIALS.get() {
        if let Ok(mut map) = cache.lock() {
            map.clear();
        }
    }
    if let Ok(mut plants) = shared_plant_materials().lock() {
        plants.clear();
    }
}

/// True when a shape texture name belongs to foliage (trees, bushes, grass).
/// OpenRails uses the shape vertex lighting model to pick its vegetation
/// shader; the texture name gives the same answer for route content.
fn is_plant_texture(texture: &str) -> bool {
    let lower = texture.to_ascii_lowercase();
    [
        "tree", "fir", "pine", "bush", "grass", "decid", "leaf", "leav", "weed", "conifer",
        "spruce", "scrub", "forest", "shrub", "hedge", "brush",
    ]
    .iter()
    .any(|key| lower.contains(key))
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
) -> Vec<(Handle<StandardMaterial>, bool)> {
    // The bool is true when the material must not cast a solid shadow: alpha
    // cutout cards (rock faces, fences, signs) and plants.
    let names: Vec<String> = if shape.images.is_empty() {
        vec![shape_name.to_string()]
    } else {
        shape.images.clone()
    };
    names
        .iter()
        .enumerate()
        .map(|(index, texture)| {
            // Key on folder and image name only: the same route texture
            // appears at different image slots in many shapes and should be
            // decoded and uploaded once.
            let cache_key = format!("{}|{}", folder.display(), texture.to_ascii_lowercase());
            if let Ok(map) = shared_shape_materials().lock() {
                if let Some(entry) = map.get(&cache_key) {
                    return entry.clone();
                }
            }
            let mut no_shadow = is_plant_texture(texture)
                || shape_name.to_ascii_lowercase().contains("road");
            let handled = match shapes::load_route_texture(folder, texture) {
                Ok(Some((width, height, pixels))) => {
                    let is_plant = is_plant_texture(texture);
                    let clear = pixels.chunks_exact(4).filter(|p| p[3] < 128).count();
                    let has_alpha_cutout = clear > 0;
                    // Mip maps are essential for alpha tested foliage and
                    // fine shape textures: without them minified leaf cards
                    // alias into solid dark blobs and masonry shimmers.
                    let image = crate::texture_util::mip_image(
                        width,
                        height,
                        pixels,
                        true,
                        4,
                        true,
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
                    let material = materials.add(StandardMaterial {
                        // Msts foliage textures are stored very dark (about
                        // 50/255 green) for a gamma space renderer. OpenRails
                        // lights vegetation with a flat ambient colour instead
                        // of sun shading; the emissive texture reproduces that
                        // and the environment system scales it by day and night.
                        base_color: if is_plant {
                            Color::srgb(0.5, 0.56, 0.45)
                        } else {
                            Color::WHITE
                        },
                        emissive: if is_plant {
                            LinearRgba::new(4.0, 4.3, 3.6, 1.0)
                        } else {
                            LinearRgba::BLACK
                        },
                        emissive_texture: if is_plant { Some(handle.clone()) } else { None },
                        base_color_texture: Some(handle),
                        perceptual_roughness: if is_plant { 0.82 } else { 0.76 },
                        metallic: 0.0,
                        cull_mode: None,
                        // Alpha test threshold; soft edges with mips keep leaf
                        // cards from breaking into solid dark cores at range.
                        alpha_mode: if has_alpha_cutout {
                            AlphaMode::Mask(0.35)
                        } else {
                            AlphaMode::Opaque
                        },
                        double_sided: false,
                        ..default()
                    });
                    if is_plant {
                        if let Ok(mut plants) = shared_plant_materials().lock() {
                            plants.push(material.clone());
                        }
                    }
                    no_shadow = no_shadow || has_alpha_cutout;
                    material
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
            };
            let entry = (handled, no_shadow);
            if let Ok(mut map) = shared_shape_materials().lock() {
                map.insert(cache_key, entry.clone());
            }
            entry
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
        double_sided: false,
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

/// Index the route's `TERRTEX/SNOW` textures by lower-case file name. Used
/// for snow base maps and the snow microtexture, like OpenRails
/// `Helpers.GetTerrainTextureFile` with `TextureFlags.Snow`.
pub(super) fn build_snow_texture_index(folder: &Path) -> HashMap<String, std::path::PathBuf> {
    let mut out = HashMap::new();
    let mut terrtex_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("terrtex"))
            {
                terrtex_dirs.push(path);
            }
        }
    }
    for terrtex in terrtex_dirs {
        if let Ok(entries) = fs::read_dir(&terrtex) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("snow"))
                {
                    // Top-level SNOW files (microtex, terrain, ORTSDefaultSnow).
                    collect_texture_files(&path, &mut out, 2);
                }
            }
        }
    }
    out
}

fn collect_texture_files(dir: &Path, out: &mut HashMap<String, std::path::PathBuf>, depth: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    // Index top-level files before subfolders so a seasonal copy such as
    // `SNOW/terrain.dds` never replaces the route's `terrain.dds`.
    let mut subfolders = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 3 {
                subfolders.push(path);
            }
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        out.entry(lower).or_insert(path);
    }
    for path in subfolders {
        collect_texture_files(&path, out, depth + 1);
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

