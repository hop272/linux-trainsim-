/// Bilinear wrapped sample. Smooth sampling of the micro-detail overlay stops
/// nearest-pixel dots and moire in the baked terrain texture.
fn sample_wrap_smooth(image: &(u32, u32, Vec<u8>), u: f32, v: f32) -> [f32; 3] {
    let (w, h, pixels) = image;
    if *w == 0 || *h == 0 || pixels.len() < (*w * *h * 4) as usize {
        return [0.5, 0.5, 0.5];
    }
    let fx = u.rem_euclid(1.0) * *w as f32 - 0.5;
    let fy = (1.0 - v.rem_euclid(1.0)) * *h as f32 - 0.5;
    let x0 = fx.floor() as i64;
    let y0 = fy.floor() as i64;
    let tx = fx - fx.floor();
    let ty = fy - fy.floor();
    let at = |x: i64, y: i64| -> [f32; 3] {
        let sx = x.rem_euclid(*w as i64) as usize;
        let sy = y.rem_euclid(*h as i64) as usize;
        let i = (sy * *w as usize + sx) * 4;
        [
            pixels[i] as f32 / 255.0,
            pixels[i + 1] as f32 / 255.0,
            pixels[i + 2] as f32 / 255.0,
        ]
    };
    let a = at(x0, y0);
    let b = at(x0 + 1, y0);
    let c = at(x0, y0 + 1);
    let d = at(x0 + 1, y0 + 1);
    let mix = |p: f32, q: f32, t: f32| p + (q - p) * t;
    [
        mix(mix(a[0], b[0], tx), mix(c[0], d[0], tx), ty),
        mix(mix(a[1], b[1], tx), mix(c[1], d[1], tx), ty),
        mix(mix(a[2], b[2], tx), mix(c[2], d[2], tx), ty),
    ]
}

/// Smooth value noise on a world-space grid, used for ground macro variation.
fn terrain_noise(x: f32, y: f32, seed: u32) -> f32 {
    let hash = |ix: i32, iy: i32| -> f32 {
        let mut h = (ix as u32)
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add((iy as u32).wrapping_mul(0x85EB_CA6B))
            .wrapping_add(seed.wrapping_mul(0xC2B2_AE35));
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        (h & 0xFFFF) as f32 / 65_535.0
    };
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x.floor();
    let fy = y - y.floor();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash(x0, y0);
    let b = hash(x0 + 1, y0);
    let c = hash(x0, y0 + 1);
    let d = hash(x0 + 1, y0 + 1);
    (a + (b - a) * sx) * (1.0 - sy) + (c + (d - c) * sx) * sy
}

/// Macro colour variation for a world position: broad light and dark patches
/// plus a slight warm/cool drift so large fields never look evenly painted.
fn terrain_macro_tint(x: f32, z: f32) -> [f32; 4] {
    // OpenRails draws terrain textures without a vertex colour. Keep only a
    // very light large-scale variation so the route colours stay true.
    let a = terrain_noise(x * 0.0052, z * 0.0052, 3);
    let b = terrain_noise(x * 0.017, z * 0.017, 17);
    let m = (0.65 * a + 0.35 * b).clamp(0.0, 1.0);
    let tone = 0.94 + 0.12 * m;
    [tone, tone, tone, 1.0]
}

fn add_procedural_image(
    images: &mut Assets<Image>,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) -> Handle<Image> {
    images.add(crate::texture_util::mip_image(
        width, height, pixels, true, 4, true,
    ))
}

/// Shared `microtex` detail texture for the terrain overlay shader. It comes
/// from the route TERRTEX folder when present (OpenRails uses the same file);
/// otherwise a flat neutral grey keeps the base texture unchanged.
/// Periodic value noise for seamless procedural ground textures.
fn tile_noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let x = u * period as f32;
    let y = v * period as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x.floor();
    let fy = y - y.floor();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let hash = |ix: i32, iy: i32| -> f32 {
        let wx = ix.rem_euclid(period) as u32;
        let wy = iy.rem_euclid(period) as u32;
        let mut h = wx
            .wrapping_mul(0x9E37_79B1)
            .wrapping_add(wy.wrapping_mul(0x85EB_CA6B))
            .wrapping_add(seed.wrapping_mul(0xC2B2_AE35));
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        (h & 0xFFFF) as f32 / 65_535.0
    };
    let a = hash(x0, y0);
    let b = hash(x0 + 1, y0);
    let c = hash(x0, y0 + 1);
    let d = hash(x0 + 1, y0 + 1);
    (a + (b - a) * sx) * (1.0 - sy) + (c + (d - c) * sx) * sy
}

fn tile_fbm(u: f32, v: f32, seed: u32) -> f32 {
    0.50 * tile_noise(u, v, 3, seed)
        + 0.28 * tile_noise(u, v, 7, seed + 3)
        + 0.15 * tile_noise(u, v, 17, seed + 11)
        + 0.07 * tile_noise(u, v, 43, seed + 23)
}

fn tile_fbm_large(u: f32, v: f32, seed: u32) -> f32 {
    0.55 * tile_noise(u, v, 1, seed + 101)
        + 0.30 * tile_noise(u, v, 2, seed + 103)
        + 0.15 * tile_noise(u, v, 4, seed + 107)
}

fn srgb_image(width: u32, height: u32, pixels: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Procedural `microtex` for routes without a TERRTEX/microtex file. Like the
/// OpenRails microtex it is mid grey with broad patches and fine noise; the
/// terrain shader multiplies the ground by it at a high tiling frequency.
fn procedural_microtexture(snow: bool, seed: u32) -> Image {
    let (w, h) = (256_u32, 256_u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            // Fine isotropic grain, like the OpenRails microtex detail map.
            // No large blobs here: the microtex repeats many times over the
            // ground, so only grain survives without showing a tile pattern.
            let g1 = tile_noise(u, v, 29, seed + 5);
            let g2 = tile_noise(u, v, 67, seed + 9);
            let g3 = tile_noise(u, v, 131, seed + 13);
            let patch = ((g1 * 0.55 + g2 * 0.30 + g3 * 0.15) - 0.5) * 0.34;
            let value = (0.5 + patch).clamp(0.25, 0.75);
            let (r, g, b) = if snow {
                (value * 0.97, value * 0.99, value * 1.02)
            } else {
                let drift = (tile_noise(u, v, 17, seed + 31) - 0.5) * 0.05;
                (value + drift, value, value - drift)
            };
            pixels.extend_from_slice(&[
                (r.clamp(0.0, 1.0) * 255.0) as u8,
                (g.clamp(0.0, 1.0) * 255.0) as u8,
                (b.clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ]);
        }
    }
    srgb_image(w, h, pixels)
}

/// Procedural fallback ground for routes with a `terrain.ron` heightfield but
/// no real TERRTEX ground map. Multi-scale grass, dry and dark patches plus
/// grain give the same broad mottled look as an OpenRails terrain texture.
fn procedural_ground_base(snow: bool, seed: u32) -> Image {
    let (w, h) = (512_u32, 512_u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ]
    };
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let large = tile_fbm_large(u, v, seed);
            let broad = tile_fbm(u, v, seed);
            let mid = tile_fbm(u, v, seed + 17);
            let fine = tile_noise(u, v, 97, seed + 41);
            let mut c = if snow {
                let drift = tile_fbm_large(u, v, seed + 7);
                let shadow = mix([0.70, 0.76, 0.86], [0.91, 0.93, 0.96], broad);
                mix(shadow, [0.97, 0.98, 1.00], (drift * 1.2 - 0.1).clamp(0.0, 1.0))
            } else {
                let dark = [0.15, 0.23, 0.10];
                let grass = [0.31, 0.43, 0.18];
                let dry = [0.52, 0.47, 0.26];
                let mut c = mix(dark, grass, (broad * 1.8 - 0.15).clamp(0.0, 1.0));
                // Broad 7 m scale light and dry patches give hillsides the
                // mottled look of a real OpenRails terrain texture instead
                // of a flat green sheet.
                let dry_t = ((large - 0.45) * 2.2 + (mid - 0.5) * 0.8).clamp(0.0, 1.0) * 0.75;
                c = mix(c, dry, dry_t);
                let dark_t = ((0.42 - large) * 2.0).clamp(0.0, 1.0) * 0.45;
                c = mix(c, dark, dark_t);
                c
            };
            let shade = 0.88 + 0.22 * fine;
            for value in &mut c {
                *value = (*value * shade).clamp(0.0, 1.0);
            }
            pixels.extend_from_slice(&[
                (c[0] * 255.0) as u8,
                (c[1] * 255.0) as u8,
                (c[2] * 255.0) as u8,
                255,
            ]);
        }
    }
    srgb_image(w, h, pixels)
}

/// Shared `microtex` detail texture for the terrain overlay shader.
pub(super) fn terrain_overlay_texture(
    cache: &mut TerrainMaterialCache,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
) -> Handle<Image> {
    day_overlay_handle(cache, images, tex_index)
}

/// Get the shared day microtex texture. The route index is checked for
/// `microtex`; if there is none, a procedural patch and grain texture is used.
fn day_overlay_handle(
    cache: &mut TerrainMaterialCache,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
) -> Handle<Image> {
    if let Some(handle) = cache.overlay_image.clone() {
        return handle;
    }
    let handle = match load_indexed_image(tex_index, "microtex") {
        Some((width, height, pixels)) => images.add(crate::texture_util::mip_image(
            width, height, pixels, true, 4, true,
        )),
        None => {
            let image = procedural_microtexture(false, 11);
            add_procedural_image(images, 256, 256, image.data.unwrap())
        }
    };
    cache.overlay_image = Some(handle.clone());
    handle
}

/// Shared snow microtexture from TERRTEX/SNOW, or a procedural snow detail.
pub(super) fn terrain_snow_overlay_texture(
    cache: &mut TerrainMaterialCache,
    images: &mut Assets<Image>,
) -> Handle<Image> {
    if let Some(handle) = cache.overlay_snow_image.clone() {
        return handle;
    }
    let handle = match load_indexed_image(&cache.snow_index, "microtex") {
        Some((width, height, pixels)) => images.add(crate::texture_util::mip_image(
            width, height, pixels, true, 4, true,
        )),
        None => {
            let image = procedural_microtexture(true, 71);
            add_procedural_image(images, 256, 256, image.data.unwrap())
        }
    };
    cache.overlay_snow_image = Some(handle.clone());
    handle
}

/// Snow base texture for a terrain shader: TERRTEX/SNOW/<same name>, then the
/// OpenRails default snow textures, then a procedural snow ground.
fn terrain_snow_base_image(
    cache: &mut TerrainMaterialCache,
    images: &mut Assets<Image>,
    base_name: &str,
) -> Handle<Image> {
    let key = base_name.to_ascii_lowercase();
    if let Some(handle) = cache.snow_base_images.get(&key) {
        return handle.clone();
    }
    let loaded = load_indexed_image(&cache.snow_index, base_name)
        .or_else(|| load_indexed_image(&cache.snow_index, "ortsdefaultsnow"))
        .or_else(|| load_indexed_image(&cache.snow_index, "ortsdefaultdmsnow"));
    let snow = match loaded {
        Some((width, height, pixels)) => images.add(crate::texture_util::mip_image(
            width, height, pixels, true, 4, true,
        )),
        None => terrain_snow_fallback_texture(cache, images),
    };
    cache.snow_base_images.insert(key, snow.clone());
    snow
}

/// Shared procedural snow ground for routes with no SNOW base texture.
pub(super) fn terrain_snow_fallback_texture(
    cache: &mut TerrainMaterialCache,
    images: &mut Assets<Image>,
) -> Handle<Image> {
    if let Some(handle) = cache.snow_fallback_image.clone() {
        return handle;
    }
    let loaded = load_indexed_image(&cache.snow_index, "ortsdefaultsnow")
        .or_else(|| load_indexed_image(&cache.snow_index, "terrain"))
        .or_else(|| load_indexed_image(&cache.snow_index, "ortsdefaultdmsnow"));
    let handle = match loaded {
        Some((width, height, pixels)) => images.add(crate::texture_util::mip_image(
            width, height, pixels, true, 4, true,
        )),
        None => {
            let image = procedural_ground_base(true, 53);
            add_procedural_image(images, 512, 512, image.data.unwrap())
        }
    };
    cache.snow_fallback_image = Some(handle.clone());
    handle
}

/// Material cache key for one terrain shader. OpenRails draws the route's own
/// TERRTEX texture for each shader, with its own second texture and overlay
/// scale, so the key includes all of them. Without this, DetailTerrain (scale
/// 9/12) and AlphaTerrain (scale 32) shared one material and one scale.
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
        .unwrap_or_else(|| "microtex".to_string())
        .to_ascii_lowercase();
    format!(
        "{base}|{overlay}|{:.3}|{quality:?}",
        shader.overlay_scale
    )
}

/// Get or build the material for a terrain shader from the route TERRTEX
/// texture at its own resolution, with a full mip chain and anisotropy. The
/// machine keeps one texture per shader key instead of a separate large
/// composite map for every shader, which keeps memory low on routes with
/// thousands of TERRTEX images.
pub(super) fn terrain_material_for_shader(
    cache: &mut TerrainMaterialCache,
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
    shader: &openrails::TerrainShader,
    quality: Quality,
) -> Option<Handle<crate::terrain_overlay::TerrainMaterial>> {
    let key = terrain_material_key(shader, quality);
    if let Some(entry) = cache.entries.get_mut(&key) {
        entry.last_used = cache.generation;
        return Some(entry.mat.clone());
    }
    let base_name = shader.textures.first()?;
    let (width, height, pixels) = load_indexed_image(tex_index, base_name)?;
    let aniso = crate::texture_util::aniso_for(quality);
    let image_handle = images.add(crate::texture_util::mip_image(
        width, height, pixels, true, aniso, true,
    ));
    // OpenRails uses the second shader texture when there is one, else the
    // route microtex. The overlay repeats at OverlayScale times the base UV.
    let overlay_name = shader.textures.get(1).cloned();
    let overlay = match overlay_name.as_deref() {
        Some(name) if !name.eq_ignore_ascii_case("microtex") => {
            load_indexed_image(tex_index, name)
                .map(|(w, h, p)| {
                    images.add(crate::texture_util::mip_image(w, h, p, true, aniso, true))
                })
                .unwrap_or_else(|| day_overlay_handle(cache, images, tex_index))
        }
        _ => day_overlay_handle(cache, images, tex_index),
    };
    let snow_overlay = terrain_snow_overlay_texture(cache, images);
    let snow_image = terrain_snow_base_image(cache, images, base_name);
    let snow_amount = if cache.snow_active {
        1.0
    } else {
        0.0
    };
    let material = terrain_materials.add(crate::terrain_overlay::TerrainOverlay::material(
        image_handle.clone(),
        Color::WHITE,
        overlay,
        snow_image.clone(),
        snow_overlay,
        shader.overlay_scale,
        snow_amount,
    ));
    cache.snow_mats.push(material.clone());
    cache.entries.insert(
        key,
        TerrainMatEntry {
            mat: material.clone(),
            image: image_handle,
            snow_image,
            last_used: cache.generation,
        },
    );
    Some(material)
}

/// Get or build the material for steep terrain. OpenRails shades a whole patch
/// with the route shader texture, so this uses the same route texture set and
/// only exists for the steep-slope group.
fn terrain_rock_material_for_shader(
    cache: &mut TerrainMaterialCache,
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
    shader: &openrails::TerrainShader,
    quality: Quality,
) -> Option<Handle<crate::terrain_overlay::TerrainMaterial>> {
    terrain_material_for_shader(cache, terrain_materials, images, tex_index, shader, quality)
}

/// Terrain material for a fallback heightfield (`terrain.ron` route without
/// real `.t` tiles). It uses route TERRTEX textures when present, otherwise
/// procedural grass ground with the microtex patch/grain overlay, plus the
/// snow texture set so the weather preset covers it too.
pub(super) fn terrain_ron_material(
    cache: &mut TerrainMaterialCache,
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
    images: &mut Assets<Image>,
    tex_index: &HashMap<String, PathBuf>,
) -> Handle<crate::terrain_overlay::TerrainMaterial> {
    // A real route TERRTEX ground map keeps its 7 m tile. The procedural
    // fallback is stretched to 56 m per repeat so its dry and dark patches
    // read as broad landscape variation instead of a 7 m checker pattern;
    // the tiled microtexture still supplies close-up detail.
    let mut procedural_fallback = false;
    let day_base = if let Some(handle) = cache.fallback_day_image.clone() {
        handle
    } else {
        let loaded = load_indexed_image(tex_index, "terrain")
            .or_else(|| load_indexed_image(tex_index, "grass"))
            .map(|(w, h, p)| {
                images.add(crate::texture_util::mip_image(w, h, p, true, 4, true))
            });
        procedural_fallback = loaded.is_none();
        let handle = loaded.unwrap_or_else(|| {
            let image = procedural_ground_base(false, 29);
            add_procedural_image(images, 512, 512, image.data.unwrap())
        });
        cache.fallback_day_image = Some(handle.clone());
        handle
    };
    // The fallback image may be reused by another route in the same process,
    // so check which case it is from the texture index again.
    let has_route_ground = load_indexed_image(tex_index, "terrain").is_some()
        || load_indexed_image(tex_index, "grass").is_some();
    let procedural_fallback = procedural_fallback || !has_route_ground;
    let overlay = day_overlay_handle(cache, images, tex_index);
    let snow_overlay = terrain_snow_overlay_texture(cache, images);
    let snow_base = terrain_snow_base_image(cache, images, "terrain");
    let snow_amount = if cache.snow_active { 1.0 } else { 0.0 };
    let (overlay_scale, base_scale) = if procedural_fallback {
        (8.0, 0.125)
    } else {
        (32.0, 1.0)
    };
    let mut mat = crate::terrain_overlay::TerrainOverlay::material(
        day_base,
        Color::WHITE,
        overlay,
        snow_base,
        snow_overlay,
        overlay_scale,
        snow_amount,
    );
    mat.base.uv_transform = bevy::math::Affine2::from_scale(bevy::math::Vec2::splat(base_scale));
    let mat = terrain_materials.add(mat);
    cache.snow_mats.push(mat.clone());
    mat
}

/// Free cached terrain materials that no loaded tile uses any more.
pub(super) fn retain_terrain_materials(
    cache: &mut TerrainMaterialCache,
    used: &std::collections::HashSet<String>,
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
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
            cache.snow_mats.retain(|handle| handle != &entry.mat);
            terrain_materials.remove(&entry.mat);
            images.remove(&entry.image);
            if !cache.snow_base_images.values().any(|h| h == &entry.snow_image) {
                images.remove(&entry.snow_image);
            }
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
    terrain_materials: &mut Assets<crate::terrain_overlay::TerrainMaterial>,
    images: &mut Assets<Image>,
    cache: &mut TerrainMaterialCache,
    tex_index: &HashMap<String, PathBuf>,
    tile: &openrails::TerrainTile,
    tiles: &openrails::TerrainTiles,
    quality: Quality,
    fallback: Handle<crate::terrain_overlay::TerrainMaterial>,
    folder: Option<&Path>,
    water_layers: &[crate::openrails::route_sky::RouteWaterLayer],
    water_normal: Handle<Image>,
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
        colors: Vec<[f32; 4]>,
        indices: Vec<u32>,
    }
    let new_group = || Group {
        positions: Vec::new(),
        normals: Vec::new(),
        uvs: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
    };
    // Groups are split by terrain shader AND by surface type: flat ground
    // uses the route ground material, steep slopes use the rock material.
    let mut groups: HashMap<(usize, bool), Group> = HashMap::new();
    let height_at = |sx: isize, sz: isize| -> f32 {
        tiles.tile_sample_height(tile, sx, sz)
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
        let p0x = patch.x * patch_samples;
        let p0z = patch.z * patch_samples;

        // Build the patch vertex grid once, then merge each cell into the
        // ground or rock group depending on its slope.
        let stride = cells + 1;
        let mut grid_pos: Vec<[f32; 3]> = Vec::with_capacity(stride * stride);
        let mut grid_norm: Vec<[f32; 3]> = Vec::with_capacity(stride * stride);
        let mut grid_uv: Vec<[f32; 2]> = Vec::with_capacity(stride * stride);
        let mut grid_col: Vec<[f32; 4]> = Vec::with_capacity(stride * stride);
        for vz in 0..=cells {
            for vx in 0..=cells {
                let local_x = (vx * sample_step).min(patch_samples);
                let local_z = (vz * sample_step).min(patch_samples);
                // A patch reaches the next patch edge, and the last patch
                // reaches sample `n_raw` = the first sample of the next tile.
                // Do not clamp to `n_raw - 1`: that made every tile 2040 m
                // wide and left an 8 m strip of sky between neighbours.
                let sx = p0x + local_x;
                let sz = p0z + local_z;
                let real_x = tile.tile_x as f32 * 2048.0 - 1024.0 + sx as f32 * tile.sample_size;
                let real_z = tile.tile_z as f32 * 2048.0 + 1024.0 - sz as f32 * tile.sample_size;
                let h = height_at(sx as isize, sz as isize);
                let game = map_to_game(real_x, real_z);
                grid_pos.push([game[0], h, game[1]]);
                // Surface normal from the terrain sample grid, in real X/Z.
                let dx = (height_at(sx as isize + 1, sz as isize)
                    - height_at(sx as isize - 1, sz as isize))
                    / (2.0 * tile.sample_size);
                let dz = (height_at(sx as isize, sz as isize - 1)
                    - height_at(sx as isize, sz as isize + 1))
                    / (2.0 * tile.sample_size);
                let n = Vec3::new(-dx, 1.0, -dz).normalize_or_zero();
                let gv = map_vec(n.x, n.z);
                grid_norm.push([gv[0], n.y, gv[1]]);
                // OpenRails terrain UV matrix: U = u*W + v*B + X, V = u*C + v*H + Y,
                // where u and v are the 0..16 patch vertex grid indices. No
                // random rotation or offset: patches line up as in OpenRails.
                let u_coord = local_x as f32;
                let v_coord = local_z as f32;
                let u = u_coord * patch.uv_w + v_coord * patch.uv_b + patch.uv_x;
                let v = u_coord * patch.uv_c + v_coord * patch.uv_h + patch.uv_y;
                grid_uv.push([u, v]);
                grid_col.push(terrain_macro_tint(real_x, real_z));
            }
        }
        let mut cells_local: Vec<(usize, usize, bool)> = Vec::with_capacity(cells * cells);
        for iz in 0..cells {
            for ix in 0..cells {
                let corners = [
                    grid_norm[iz * stride + ix][1],
                    grid_norm[iz * stride + ix + 1][1],
                    grid_norm[(iz + 1) * stride + ix][1],
                    grid_norm[(iz + 1) * stride + ix + 1][1],
                ];
                let avg = (corners[0] + corners[1] + corners[2] + corners[3]) * 0.25;
                // OpenRails draws the whole patch with its route shader
                // texture, steep slopes included.
                let _ = avg;
                cells_local.push((ix, iz, false));
            }
        }
        for (ix, iz, is_rock) in cells_local {
            let group = groups
                .entry((shader_index, is_rock))
                .or_insert_with(new_group);
            let base_vertex = group.positions.len() as u32;
            let ids = [
                iz * stride + ix,
                iz * stride + ix + 1,
                (iz + 1) * stride + ix,
                (iz + 1) * stride + ix + 1,
            ];
            for id in ids {
                let mut col = grid_col[id];
                if is_rock {
                    col[0] *= 0.94;
                    col[1] *= 0.93;
                    col[2] *= 0.92;
                }
                group.positions.push(grid_pos[id]);
                group.normals.push(grid_norm[id]);
                group.uvs.push(grid_uv[id]);
                group.colors.push(col);
            }
            group.indices.extend_from_slice(&[
                base_vertex,
                base_vertex + 1,
                base_vertex + 2,
                base_vertex + 1,
                base_vertex + 3,
                base_vertex + 2,
            ]);
        }
    }
    // Water surface: only on patches whose flags say water is enabled, as
    // OpenRails `WaterPrimitive.LoadGeometry` does. Each water patch is a
    // 17 x 17 grid with heights interpolated from the four tile water levels
    // (SW, SE, NE, NW, in metres), and UVs 4 grid steps per patch. OpenRails
    // draws one copy of this mesh for each `world_water_layer` in the route
    // `.env`, offset vertically by the layer height and textured from
    // `ENVFILES/TEXTURES`.
    let mut water_base: Vec<[f32; 3]> = Vec::new();
    let mut water_normals: Vec<[f32; 3]> = Vec::new();
    let mut water_uvs: Vec<[f32; 2]> = Vec::new();
    let mut water_indices: Vec<u32> = Vec::new();
    if let Some([sw, se, ne, nw]) = tile.water {
        let water_y = |sx: usize, sz: usize| -> f32 {
            // Tile corner fractions from the real 2048 m extent, as in
            // OpenRails WaterPrimitive.LoadGeometry.
            let a = (sx as f32 * tile.sample_size / 2048.0).clamp(0.0, 1.0);
            let b = (sz as f32 * tile.sample_size / 2048.0).clamp(0.0, 1.0);
            let north = nw + (ne - nw) * a;
            let south = sw + (se - sw) * a;
            north + (south - north) * b
        };
        const WATER_CELLS: usize = 16;
        for patch in &tile.patches {
            if patch.flags & 0xC0 == 0 {
                continue;
            }
            let base_vertex = water_base.len() as u32;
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
                    water_base.push([game[0], water_y(sx, sz), game[1]]);
                    water_normals.push([0.0, 1.0, 0.0]);
                    water_uvs.push([gx as f32 * 4.0, gz as f32 * 4.0]);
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
    // Build the shared water layer materials once per route. Layer 0 (the
    // river bed in the default environment) is opaque; the upper layers blend
    // over it with their texture alpha.
    if cache.water_layers.is_empty() {
        if let Some(route_folder) = folder {
            for (index, layer) in water_layers.iter().enumerate() {
                let env_dir = route_folder.join("ENVFILES");
                let loaded = shapes::load_route_texture(&env_dir, &layer.texture)
                    .ok()
                    .flatten()
                    .or_else(|| {
                        shapes::load_route_texture(route_folder, &layer.texture)
                            .ok()
                            .flatten()
                    });
                let Some((width, height, pixels)) = loaded else {
                    info!(
                        "OpenRails water: no texture file for {} layer {}",
                        layer.texture,
                        index
                    );
                    continue;
                };
                let image = crate::texture_util::mip_image(width, height, pixels, true, 4, true);
                let texture_handle = images.add(image);
                let opaque = cache.water_layers.is_empty();
                let material = materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    base_color_texture: Some(texture_handle),
                    perceptual_roughness: 1.0,
                    metallic: 0.0,
                    reflectance: 0.0,
                    cull_mode: None,
                    double_sided: true,
                    alpha_mode: if opaque {
                        AlphaMode::Opaque
                    } else {
                        AlphaMode::Blend
                    },
                    depth_bias: 0.02 + index as f32 * 0.02,
                    ..default()
                });
                info!(
                    "OpenRails water: layer {} texture {} ({}x{}) height {:.2} m",
                    index,
                    layer.texture,
                    width,
                    height,
                    layer.height
                );
                cache.water_layers.push((layer.height, material));
            }
        }
        if cache.water_layers.is_empty() {
            // No environment water textures: keep a plain blue surface at the
            // tile water level so water still renders.
            let material = materials.add(StandardMaterial {
                base_color: Color::srgb(0.035, 0.105, 0.13),
                perceptual_roughness: 0.07,
                metallic: 0.28,
                reflectance: 0.82,
                normal_map_texture: Some(water_normal),
                cull_mode: None,
                double_sided: true,
                depth_bias: 0.02,
                ..default()
            });
            cache.water_layers.push((0.0, material));
        }
    }
    let mut entities = Vec::new();
    let mut keys = Vec::new();
    let mut triangles = 0usize;
    if !water_indices.is_empty() {
        for (layer_height, water_material) in cache.water_layers.clone() {
            let mut mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            let positions: Vec<[f32; 3]> = water_base
                .iter()
                .map(|p| [p[0], p[1] + layer_height, p[2]])
                .collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, water_normals.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, water_uvs.clone());
            mesh.insert_indices(Indices::U32(water_indices.clone()));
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
    }
    for ((shader_index, is_rock), group) in groups {
        if group.indices.is_empty() {
            continue;
        }
        let shader = &tile.shaders[shader_index.min(tile.shaders.len() - 1)];
        let key = terrain_material_key(shader, quality);
        let material = if is_rock {
            terrain_rock_material_for_shader(
                cache,
                terrain_materials,
                images,
                tex_index,
                shader,
                quality,
            )
            .unwrap_or_else(|| fallback.clone())
        } else {
            terrain_material_for_shader(
                cache,
                terrain_materials,
                images,
                tex_index,
                shader,
                quality,
            )
            .unwrap_or_else(|| fallback.clone())
        };
        keys.push(if is_rock {
            format!("shared-rock|{quality:?}")
        } else {
            key
        });
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, group.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, group.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, group.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, group.colors);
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
