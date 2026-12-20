use super::*;
use bevy::prelude::Vec2;
use std::collections::HashMap;

// --- World / scenery summary ------------------------------------------------

/// Simple kind of a placed scenery object, chosen from the shape file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneryKind {
    Tree,
    Bush,
    Building,
    Box,
}

/// One scenery object from a `.w` world file, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneryItem {
    pub kind: SceneryKind,
    /// World position in metres (tile offset plus tile-local position).
    pub position: [f32; 3],
    /// Facing around the vertical axis, in radians.
    pub yaw: f32,
    /// Size multiplier from ScaleRange.
    pub scale: f32,
    /// Shape file name from the world file.
    pub shape: String,
    /// Distance along the track of the nearest point (set by `align_scenery`).
    pub s: f32,
    /// Sideways offset from the track, positive to the right (set by
    /// `align_scenery`).
    pub lateral: f32,
    /// Real world X/Z from the `.w` file, kept for the real terrain lookup.
    pub world: [f32; 2],
}

/// Scenery objects for the route loaded from OpenRails world files.
#[derive(Resource, Default, Debug, Clone)]
pub struct SceneryItems(pub Vec<SceneryItem>);

/// Guess what to draw from a shape file name. Real routes use a very wide
/// range of names, so this is a small keyword list with a plain box fallback.
pub fn classify_shape(shape: &str) -> SceneryKind {
    let name = shape.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|key| name.contains(key));
    if has(&[
        "tree", "pine", "conifer", "fir", "spruce", "oak", "birch", "poplar", "willow", "forest",
        "wood",
    ]) {
        SceneryKind::Tree
    } else if has(&["bush", "shrub", "hedge", "fern"]) {
        SceneryKind::Bush
    } else if has(&[
        "house", "building", "station", "barn", "shed", "factory", "depot", "shelter", "platform",
        "hut", "hall", "mill", "church", "town", "sample",
    ]) {
        SceneryKind::Building
    } else {
        SceneryKind::Box
    }
}

/// Tile offset in metres from a world file name like `w-012034+014582.w`.
/// One MSTS world tile is 2048 m wide. Other names give no offset.
fn tile_offset(path: &Path) -> (f32, f32) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let lower = stem.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix('w') else {
        return (0.0, 0.0);
    };
    let bytes = rest.as_bytes();
    // Skip the sign of the first number, then split at the second sign.
    let mut split = None;
    for (i, b) in bytes.iter().enumerate().skip(1) {
        if *b == b'+' || *b == b'-' {
            split = Some(i);
            break;
        }
    }
    let Some(split) = split else {
        return (0.0, 0.0);
    };
    let (x, z) = (&rest[..split], &rest[split..]);
    match (x.parse::<i32>(), z.parse::<i32>()) {
        (Ok(x), Ok(z)) => (x as f32 * 2048.0, z as f32 * 2048.0),
        _ => (0.0, 0.0),
    }
}

/// Read every `.w` world file under `folder` and return the Static scenery
/// objects with a position, facing and scale. TrackObj and RoadObj are not
/// part of this list (they are counted by `world_summary`).
pub fn world_scenery(folder: &Path) -> Vec<SceneryItem> {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let mut out = Vec::new();
    for file in files {
        let (offset_x, offset_z) = tile_offset(&file);
        if let Some(root) = read_binary_world(&file) {
            let mut statics = Vec::new();
            collect_bin(&root, 303, &mut statics);
            for item in statics {
                if out.len() >= 200_000 {
                    return out;
                }
                if let Some(scenery) = scenery_from_bin(item, offset_x, offset_z) {
                    out.push(scenery);
                }
            }
            continue;
        }
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            let mut found = Vec::new();
            node.collect("Static", &mut found);
            for (index, item) in found.iter().enumerate() {
                if out.len() >= 200_000 {
                    return out;
                }
                let shape = item
                    .child("FileName")
                    .and_then(|n| n.first_arg())
                    .unwrap_or("")
                    .to_string();
                let nums = item
                    .child("Position")
                    .map(|n| n.numbers())
                    .unwrap_or_default();
                let (x, y, z) = match nums.as_slice() {
                    [x, y, z, ..] => (*x, *y, *z),
                    [x, z, ..] => (*x, 0.0, *z),
                    // Objects without a Position are spread beside the line.
                    _ => (index as f32 * 16.0 - 24.0, 0.0, 60.0 + index as f32 * 22.0),
                };
                // QDirection ( x y z w ): only the turn around the vertical
                // axis is used.
                let yaw = item
                    .child("QDirection")
                    .map(|q| {
                        let q = q.numbers();
                        if q.len() >= 4 {
                            2.0 * q[1].atan2(q[3])
                        } else {
                            0.0
                        }
                    })
                    .unwrap_or(0.0);
                let scale = item
                    .child("ScaleRange")
                    .map(|s| {
                        let s = s.numbers();
                        if s.is_empty() {
                            1.0
                        } else {
                            (s.iter().sum::<f32>() / s.len() as f32).clamp(0.5, 3.0)
                        }
                    })
                    .unwrap_or(1.0);
                out.push(SceneryItem {
                    kind: classify_shape(&shape),
                    position: [x + offset_x, y, z + offset_z],
                    yaw,
                    scale,
                    shape,
                    s: 0.0,
                    lateral: 0.0,
                    world: [x + offset_x, z + offset_z],
                });
            }
        }
    }
    out
}

/// Count TrackObj, RoadObj and Static objects in every `.w` file under `folder`.
pub fn world_summary(folder: &Path) -> (usize, usize, usize) {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let (mut track, mut roads, mut scenery) = (0, 0, 0);
    for file in files {
        if let Some(root) = read_binary_world(&file) {
            let mut statics = Vec::new();
            collect_bin(&root, 303, &mut statics);
            scenery += statics.len();
            let mut tracks = Vec::new();
            collect_bin(&root, 305, &mut tracks);
            track += tracks.len();
            let mut road_list = Vec::new();
            collect_bin(&root, ROAD_OBJ_TOKEN, &mut road_list);
            roads += road_list.len();
            continue;
        }
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            let mut found = Vec::new();
            node.collect("TrackObj", &mut found);
            track += found.len();
            let mut found = Vec::new();
            node.collect("RoadObj", &mut found);
            roads += found.len();
            let mut found = Vec::new();
            node.collect("Static", &mut found);
            scenery += found.len();
        }
    }
    (track, roads, scenery)
}

/// Names of shapes referenced by `.sd` definition files in the folder.
pub fn shape_definitions(folder: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut files = Vec::new();
    files_recursive(folder, "sd", &mut files, 0);
    for file in files {
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            if let Some(shape) = node.find("Shape") {
                if let Some(arg) = shape.first_arg() {
                    if !out.iter().any(|s| s == arg) {
                        out.push(arg.to_string());
                    }
                }
            }
        }
    }
    out
}

// --- Terrain heights --------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TerrainFileData {
    width_m: f32,
    depth_m: f32,
    nx: usize,
    nz: usize,
    heights_m: Vec<f32>,
}

/// Heights of a route terrain grid: `nx` rows across (X) and `nz` columns
/// along (Z) over an area `width_m` by `depth_m` metres, centred on the
/// middle of the loaded track. Heights are metres relative to that middle.
///
/// Open Rails itself stores terrain in binary `.t` files. This game does not
/// read that binary layout; it reads `terrain.ron` in the route folder, which
/// holds the same height grid and falls back to a flat plane when missing.
#[derive(Debug, Clone)]
pub struct TerrainGrid {
    pub width_m: f32,
    pub depth_m: f32,
    pub nx: usize,
    pub nz: usize,
    pub heights_m: Vec<f32>,
}

impl TerrainGrid {
    /// Height at `u` across (0..1, X) and `v` along (0..1, Z), bilinear.
    pub fn height_at(&self, u: f32, v: f32) -> f32 {
        if self.nx < 2 || self.nz < 2 || self.heights_m.len() != self.nx * self.nz {
            return 0.0;
        }
        let fx = (u.clamp(0.0, 1.0) * (self.nx - 1) as f32).clamp(0.0, (self.nx - 1) as f32);
        let fz = (v.clamp(0.0, 1.0) * (self.nz - 1) as f32).clamp(0.0, (self.nz - 1) as f32);
        let x0 = (fx.floor() as usize).min(self.nx - 2);
        let z0 = (fz.floor() as usize).min(self.nz - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let at = |x: usize, z: usize| self.heights_m[z * self.nx + x];
        let a = at(x0, z0) * (1.0 - tx) + at(x0 + 1, z0) * tx;
        let b = at(x0, z0 + 1) * (1.0 - tx) + at(x0 + 1, z0 + 1) * tx;
        a * (1.0 - tz) + b * tz
    }
}

/// Read `terrain.ron` from a route folder (or its `terrain` sub-folder).
/// `Ok(None)` means the route has no terrain file; `Err` gives the reason a
/// file that exists could not be used.
pub fn world_terrain(folder: &Path) -> Result<Option<TerrainGrid>, String> {
    let candidates = [
        folder.join("terrain.ron"),
        folder.join("terrain/terrain.ron"),
    ];
    let Some(path) = candidates.into_iter().find(|p| p.is_file()) else {
        return Ok(None);
    };
    let text = read_text(&path).map_err(|e| format!("cannot read terrain.ron: {e}"))?;
    let data: TerrainFileData =
        ron::from_str(&text).map_err(|e| format!("terrain.ron is not valid: {e}"))?;
    if data.nx < 2 || data.nz < 2 || data.nx > 257 || data.nz > 257 {
        return Err(format!("grid size {}x{} is out of range", data.nx, data.nz));
    }
    if data.heights_m.len() != data.nx * data.nz {
        return Err(format!(
            "{} heights given, expected {} for a {}x{} grid",
            data.heights_m.len(),
            data.nx * data.nz,
            data.nx,
            data.nz
        ));
    }
    if !(data.width_m.is_finite() && data.depth_m.is_finite())
        || data.width_m <= 0.0
        || data.depth_m <= 0.0
        || data.width_m > 20_000.0
        || data.depth_m > 20_000.0
    {
        return Err("terrain size is not valid".to_string());
    }
    if data
        .heights_m
        .iter()
        .any(|h| !h.is_finite() || h.abs() > 400.0)
    {
        return Err("a terrain height is not finite or is over 400 m".to_string());
    }
    Ok(Some(TerrainGrid {
        width_m: data.width_m,
        depth_m: data.depth_m,
        nx: data.nx,
        nz: data.nz,
        heights_m: data.heights_m,
    }))
}

// --- Real OpenRails terrain tiles (.t + _y.raw) -----------------------------

/// One 2048 m terrain tile from OpenRails `.t` + `_y.raw` files. Heights are
/// metres above sea level.
#[derive(Debug, Clone)]
pub struct TerrainTile {
    pub tile_x: i32,
    pub tile_z: i32,
    pub sample_size: f32,
    pub sample_count: usize,
    pub heights: Vec<f32>,
    /// First terrain texture file name from the `.t` shader list, such as
    /// `terrain.ace` (resolved in the route TERRTEX folder).
    pub texture: Option<String>,
}

/// All real route terrain tiles plus the mapping between real world X/Z and
/// the baked game track coordinates.
#[derive(Debug, Clone, Default)]
pub struct TerrainTiles {
    pub tiles: HashMap<(i32, i32), TerrainTile>,
    /// Game X/Z of real anchor `anchor`.
    origin: [f32; 2],
    anchor: [f32; 2],
    cos: f32,
    sin: f32,
    /// Height subtracted so the terrain meets the baked track at the start.
    pub base_y: f32,
}

impl TerrainTiles {
    /// Real world X/Z for a game X/Z point.
    pub fn real_from_game(&self, x: f32, z: f32) -> [f32; 2] {
        let vx = x - self.origin[0];
        let vz = z - self.origin[1];
        let dx = vx * self.cos - vz * self.sin;
        let dz = vx * self.sin + vz * self.cos;
        [self.anchor[0] + dx, self.anchor[1] + dz]
    }

    /// Game X/Z for a real world X/Z point.
    pub fn game_from_real(&self, x: f32, z: f32) -> [f32; 2] {
        let dx = x - self.anchor[0];
        let dz = z - self.anchor[1];
        [
            self.origin[0] + dx * self.cos + dz * self.sin,
            self.origin[1] - dx * self.sin + dz * self.cos,
        ]
    }

    /// Real terrain height at a real world X/Z point, bilinear.
    pub fn height_at_real(&self, x: f32, z: f32) -> Option<f32> {
        let tile_x = ((x + 1024.0) / 2048.0).floor() as i32;
        let tile_z = ((z + 1024.0) / 2048.0).floor() as i32;
        let tile = self.tiles.get(&(tile_x, tile_z))?;
        let n = tile.sample_count;
        if n < 2 || tile.heights.len() != n * n {
            return None;
        }
        let local_x = x - tile_x as f32 * 2048.0;
        let local_z = z - tile_z as f32 * 2048.0;
        let fx = ((local_x + 1024.0) / tile.sample_size).clamp(0.0, (n - 1) as f32);
        let fz = ((1024.0 - local_z) / tile.sample_size).clamp(0.0, (n - 1) as f32);
        let x0 = (fx.floor() as usize).min(n - 2);
        let z0 = (fz.floor() as usize).min(n - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let at = |ix: usize, iz: usize| tile.heights[iz * n + ix];
        let a = at(x0, z0) * (1.0 - tx) + at(x0 + 1, z0) * tx;
        let b = at(x0, z0 + 1) * (1.0 - tx) + at(x0 + 1, z0 + 1) * tx;
        Some(a * (1.0 - tz) + b * tz)
    }

    /// Terrain height in game coordinates, relative to the baked track base.
    pub fn height_at_game(&self, x: f32, z: f32) -> Option<f32> {
        let real = self.real_from_game(x, z);
        self.height_at_real(real[0], real[1])
            .map(|height| height - self.base_y)
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
}

/// Decode a terrain tile basename such as `-01b5e210` into tile X/Z. This is
/// the inverse of OpenRails `TileName.FromTileXZ` at zoom 15 (2 km tiles).
fn decode_tile_name(stem: &str) -> Option<(i32, i32)> {
    let s = stem.trim();
    let hex = s.strip_prefix('-').or_else(|| s.strip_prefix('_'))?;
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bits = u32::from_str_radix(hex, 16).ok()?;
    let levels = hex.len() * 4 / 2;
    let mut rect_x = -16384i32;
    let mut rect_z = -16384i32;
    let mut rect_w = 16384i32;
    let mut rect_h = 16384i32;
    for level in 0..levels {
        let shift = hex.len() * 4 - 2 * (level + 1);
        let code = (bits >> shift) & 3;
        let north = code == 0 || code == 1;
        let east = code == 1 || code == 2;
        if east {
            rect_x += rect_w;
        }
        if north {
            rect_z += rect_h;
        }
        rect_w /= 2;
        rect_h /= 2;
    }
    Some((rect_x, rect_z))
}

/// Real world X/Z of the track at distance `s`, interpolated along the
/// planned `.tdb` section starts. `None` without a real world path.
pub fn real_point_at_s(track: &TrackPath, s: f32) -> Option<[f32; 2]> {
    let path = &track.world_path;
    if path.len() < 2 {
        return None;
    }
    let index = path.partition_point(|(_, s0)| *s0 <= s);
    let i = index.saturating_sub(1).min(path.len() - 2);
    let (p0, s0) = path[i];
    let (p1, s1) = path[i + 1];
    let span = (s1 - s0).max(1e-3);
    let t = ((s - s0) / span).clamp(0.0, 1.0);
    Some([
        p0[0] + (p1[0] - p0[0]) * t + track.world_origin[0],
        p0[1] + (p1[1] - p0[1]) * t + track.world_origin[1],
    ])
}

/// Real terrain height at the real track point for distance `s` along the
/// route. Used to keep the terrain beside the zero-grade baked track.
pub fn rail_height_at_s(tiles: &TerrainTiles, track: &TrackPath, s: f32) -> f32 {
    real_point_at_s(track, s)
        .and_then(|p| tiles.height_at_real(p[0], p[1]))
        .unwrap_or(tiles.base_y - 0.45)
}

/// Public wrapper for tests and content reports.
pub fn decode_terrain_tile_name(stem: &str) -> Option<(i32, i32)> {
    decode_tile_name(stem)
}

fn bin_i32(data: &[u8]) -> Option<i32> {
    data.get(0..4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn bin_string(data: &[u8]) -> Option<String> {
    let count = bin_u16(data, 0)? as usize;
    let bytes = data.get(2..2 + count * 2)?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// Bounds of one block inside a byte slice: `(token, data_start, end)`.
fn bin_block_bounds(data: &[u8], pos: usize) -> Option<(u32, usize, usize)> {
    if pos + 9 > data.len() {
        return None;
    }
    let token = bin_u16(data, pos)? as u32;
    let flags = bin_u16(data, pos + 2)?;
    let length = bin_u32(data.get(pos + 4..)?)? as usize;
    if flags > 0x20 || token > 2200 || length < 1 || pos + 8 + length > data.len() {
        return None;
    }
    let label_len = *data.get(pos + 8)? as usize;
    let start = pos + 9 + label_len * 2;
    let end = pos + 8 + length;
    if start > end {
        return None;
    }
    Some((token, start, end))
}

/// Read the first texture file name from the `terrain_shaders` block (151)
/// of a `.t` file. The shader list holds blocks 152 -> 153 -> 154, where
/// each 154 block starts with a UTF-16 file name.
fn terrain_texture_from_root(root: &BinBlock) -> Option<String> {
    let shaders = bin_child(root, 151)?;
    let data = &shaders.data;
    let count = bin_i32(data)?.clamp(0, 64) as usize;
    let mut pos = 4usize;
    for _ in 0..count {
        let (token, start, end) = bin_block_bounds(data, pos)?;
        if token == 152 {
            let body = &data[start..end];
            let name_len = bin_u16(body, 0)? as usize;
            let after_name = 2 + name_len * 2;
            if let Some((tok2, s2, e2)) = bin_block_bounds(body, after_name) {
                if tok2 == 153 {
                    let list = &body[s2..e2];
                    let n = bin_i32(list).unwrap_or(0).clamp(0, 16) as usize;
                    let mut q = 4usize;
                    for _ in 0..n {
                        if let Some((tok3, s3, e3)) = bin_block_bounds(list, q) {
                            if tok3 == 154 {
                                if let Some(name) = bin_string(&list[s3..e3]) {
                                    if !name.trim().is_empty() {
                                        return Some(name);
                                    }
                                }
                            }
                            // Each slot has its A/B floats after the block.
                            q = e3 + 8;
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        pos = end;
    }
    None
}

/// Read one `.t` terrain file and its `_y.raw` height samples.
fn read_terrain_tile(path: &Path) -> Result<TerrainTile, String> {
    let raw = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let payload = crate::simisa::decompress_simisa(&raw)?;
    if payload.len() < 24 {
        return Err("terrain file is too short".to_string());
    }
    // Binary blocks follow the 16-byte SIMISA sub-header.
    let (root, _) = parse_bin_block(&payload, 16, payload.len(), 0)
        .ok_or_else(|| "terrain file has no root block".to_string())?;
    if root.token != 136 {
        return Err(format!("terrain root token {} is not terrain", root.token));
    }
    let samples =
        bin_child(&root, 139).ok_or_else(|| "terrain file has no samples block".to_string())?;
    let sample_count = bin_child(samples, 140)
        .and_then(|b| bin_i32(&b.data))
        .filter(|n| (2..=1024).contains(n))
        .ok_or_else(|| "terrain sample count is not valid".to_string())?
        as usize;
    let floor = bin_child(samples, 142)
        .and_then(|b| bin_floats(&b.data, 1))
        .and_then(|v| v.first().copied())
        .unwrap_or(0.0);
    let scale = bin_child(samples, 143)
        .and_then(|b| bin_floats(&b.data, 1))
        .and_then(|v| v.first().copied())
        .filter(|v| v.is_finite() && v.abs() > 1e-9)
        .unwrap_or(1.0);
    let sample_size = bin_child(samples, 144)
        .and_then(|b| bin_floats(&b.data, 1))
        .and_then(|v| v.first().copied())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(8.0);
    let ybuffer = bin_child(samples, 146).and_then(|b| bin_string(&b.data));
    let texture = terrain_texture_from_root(&root);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let (tile_x, tile_z) = decode_tile_name(stem)
        .ok_or_else(|| format!("terrain file name {stem} is not a tile key"))?;
    let raw_path = ybuffer
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\']))
        .map(|name| path.with_file_name(name))
        .unwrap_or_else(|| path.with_file_name(format!("{stem}_y.raw")));
    let bytes =
        std::fs::read(&raw_path).map_err(|e| format!("cannot read {}: {e}", raw_path.display()))?;
    let need = sample_count * sample_count * 2;
    if bytes.len() < need {
        return Err(format!(
            "{} has {} bytes, expected {need}",
            raw_path.display(),
            bytes.len()
        ));
    }
    let mut heights = Vec::with_capacity(sample_count * sample_count);
    for chunk in bytes[..need].chunks_exact(2) {
        let value = u16::from_le_bytes([chunk[0], chunk[1]]) as f32;
        heights.push(floor + value * scale);
    }
    Ok(TerrainTile {
        tile_x,
        tile_z,
        sample_size,
        sample_count,
        heights,
        texture,
    })
}

/// Find the `Tiles` folder of a route (any letter case).
fn terrain_folder(folder: &Path) -> Option<PathBuf> {
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("tiles"))
            {
                return Some(path);
            }
        }
    }
    let fallback = folder.join("Tiles");
    fallback.is_dir().then_some(fallback)
}

/// Load every real `.t` + `_y.raw` terrain tile of a route and set up the
/// real-world to game-world transform from the `.tdb` anchor. Returns `None`
/// for routes without a `.tdb` anchor or without terrain tiles.
pub fn load_terrain_tiles(folder: &Path, track: &TrackPath) -> Option<TerrainTiles> {
    let (p0, _p1) = track.world_anchor?;
    let tiles_folder = terrain_folder(folder)?;
    let mut tiles = HashMap::new();
    let entries = fs::read_dir(&tiles_folder).ok()?;
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("t"))
        })
        .collect();
    files.sort();
    for file in files {
        if tiles.len() >= 1200 {
            break;
        }
        if let Ok(tile) = read_terrain_tile(&file) {
            tiles.insert((tile.tile_x, tile.tile_z), tile);
        }
    }
    if tiles.is_empty() {
        return None;
    }
    // The baked track is placed on the real .tdb positions shifted by the
    // route origin, so game coordinates stay small and precise. Real world
    // coordinates are recovered by adding the anchor.
    Some(TerrainTiles {
        tiles,
        origin: [0.0, 0.0],
        anchor: p0,
        cos: 1.0,
        sin: 0.0,
        base_y: 0.0,
    })
}

// --- Binary world files -----------------------------------------------------

/// Token of the `RoadObj` block in the binary world token table.
const ROAD_OBJ_TOKEN: u32 = 304;

/// One block (or value) of a binary `.w` file.
#[derive(Debug, Clone)]
struct BinBlock {
    token: u32,
    children: Vec<BinBlock>,
    data: Vec<u8>,
}

/// Read a binary `.w` world file (`JINX0w0b` after SIMISA decompression) and
/// return the root block. Returns `None` for text world files.
fn read_binary_world(file: &Path) -> Option<BinBlock> {
    let bytes = std::fs::read(file).ok()?;
    let data = crate::simisa::decompress_simisa(&bytes).ok()?;
    if !data.starts_with(b"JINX0w0b") {
        return None;
    }
    let (root, _) = parse_bin_block(&data, 16, data.len(), 300)?;
    if root.token != 375 {
        return None;
    }
    Some(root)
}

fn bin_u16(data: &[u8], pos: usize) -> Option<u16> {
    data.get(pos..pos + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn bin_u32(data: &[u8]) -> Option<u32> {
    data.get(0..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Parse one binary block. A block payload that is a whole list of child
/// blocks becomes `children`; anything else is kept as raw value bytes.
fn parse_bin_block(
    data: &[u8],
    pos: usize,
    limit: usize,
    token_offset: u32,
) -> Option<(BinBlock, usize)> {
    if pos + 9 > limit {
        return None;
    }
    let raw = bin_u16(data, pos)? as u32;
    let flags = bin_u16(data, pos + 2)?;
    let length = bin_u32(data.get(pos + 4..)?)? as usize;
    if flags > 0x20 || raw > 2200 || length < 1 || pos + 8 + length > limit {
        return None;
    }
    let label_len = *data.get(pos + 8)? as usize;
    if 1 + label_len * 2 > length {
        return None;
    }
    let start = pos + 9 + label_len * 2;
    let end = pos + 8 + length;
    let mut children: Vec<BinBlock> = Vec::new();
    let mut p = start;
    let mut whole = true;
    while p < end {
        match parse_bin_block(data, p, end, token_offset) {
            Some((child, next)) if next > p => {
                children.push(child);
                p = next;
            }
            _ => {
                whole = false;
                break;
            }
        }
    }
    if !whole || p != end {
        children.clear();
    }
    let data = if children.is_empty() {
        data[start..end].to_vec()
    } else {
        Vec::new()
    };
    Some((
        BinBlock {
            token: raw + token_offset,
            children,
            data,
        },
        end,
    ))
}

fn collect_bin<'a>(block: &'a BinBlock, token: u32, out: &mut Vec<&'a BinBlock>) {
    if block.token == token {
        out.push(block);
    }
    for child in &block.children {
        collect_bin(child, token, out);
    }
}

fn bin_child<'a>(block: &'a BinBlock, token: u32) -> Option<&'a BinBlock> {
    block.children.iter().find(|c| c.token == token)
}

fn bin_floats(data: &[u8], count: usize) -> Option<Vec<f32>> {
    if data.len() < count * 4 {
        return None;
    }
    Some(
        (0..count)
            .map(|i| {
                f32::from_le_bytes([
                    data[i * 4],
                    data[i * 4 + 1],
                    data[i * 4 + 2],
                    data[i * 4 + 3],
                ])
            })
            .collect(),
    )
}

/// Build a scenery item from one binary `Static` block.
fn scenery_from_bin(block: &BinBlock, offset_x: f32, offset_z: f32) -> Option<SceneryItem> {
    let file = bin_child(block, 395)?;
    let count = bin_u16(&file.data, 0)? as usize;
    let bytes = file.data.get(2..2 + count * 2)?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let shape = String::from_utf16_lossy(&units);
    if shape.is_empty() {
        return None;
    }
    let pos = bin_floats(&bin_child(block, 397)?.data, 3)?;
    let yaw = bin_child(block, 945)
        .and_then(|q| bin_floats(&q.data, 4).map(|q| 2.0 * q[1].atan2(q[3])))
        .unwrap_or(0.0);
    let scale = bin_child(block, 503)
        .and_then(|s| bin_floats(&s.data, 2))
        .map(|s| ((s[0] + s[1]) * 0.5).clamp(0.5, 3.0))
        .unwrap_or(1.0);
    Some(SceneryItem {
        kind: classify_shape(&shape),
        position: [pos[0] + offset_x, pos[1], pos[2] + offset_z],
        yaw,
        scale,
        shape,
        s: 0.0,
        lateral: 0.0,
        world: [pos[0] + offset_x, pos[2] + offset_z],
    })
}

// --- Scenery alignment ------------------------------------------------------

/// Line up real world scenery coordinates with the baked track and store the
/// distance along the track and the sideways offset on every item.
///
/// A real `.tdb` stores the true world position of its first two sections.
/// The baked track starts at the origin heading along its first section, so
/// one rotation and one shift maps the whole world file grid onto it.
/// Sample routes without a `.tdb` anchor keep the old cloud shift to the
/// middle of the track.
pub fn align_scenery(track: &TrackPath, items: &mut [SceneryItem]) {
    if items.is_empty() {
        return;
    }
    // Items are in real world X/Z; the track and world_path use local X/Z.
    if track.world_origin != [0.0, 0.0] {
        for item in items.iter_mut() {
            item.position[0] -= track.world_origin[0];
            item.position[2] -= track.world_origin[1];
        }
    }
    if track.world_path.len() >= 2 {
        // Local alignment: every scenery object is placed beside the baked
        // track at the same distance along the line as its real position.
        const PATH_CELL_M: f32 = 100.0;
        let path = &track.world_path;
        let mut pgrid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (index, (p, _)) in path.iter().enumerate() {
            pgrid
                .entry((
                    (p[0] / PATH_CELL_M).floor() as i32,
                    (p[1] / PATH_CELL_M).floor() as i32,
                ))
                .or_default()
                .push(index);
        }
        for item in items.iter_mut() {
            let px = item.position[0];
            let pz = item.position[2];
            let cx = (px / PATH_CELL_M).floor() as i32;
            let cz = (pz / PATH_CELL_M).floor() as i32;
            let mut best = usize::MAX;
            let mut best_d = f32::INFINITY;
            for radius in [2, 6] {
                for ox in -radius..=radius {
                    for oz in -radius..=radius {
                        if let Some(list) = pgrid.get(&(cx + ox, cz + oz)) {
                            for index in list {
                                let p = path[*index].0;
                                let d = (p[0] - px).powi(2) + (p[1] - pz).powi(2);
                                if d < best_d {
                                    best_d = d;
                                    best = *index;
                                }
                            }
                        }
                    }
                }
                if best != usize::MAX {
                    break;
                }
            }
            if best == usize::MAX {
                // Far from the line: keep it out of every window.
                item.s = -1.0e9;
                item.lateral = 1.0e9;
                continue;
            }
            let p_real = path[best].0;
            let s0 = path[best].1;
            let prev = path[best.saturating_sub(1)].0;
            let next = path[(best + 1).min(path.len() - 1)].0;
            let mut tangent = Vec2::new(next[0] - prev[0], next[1] - prev[1]);
            if tangent.length_squared() < 1e-6 {
                tangent = Vec2::new(0.0, 1.0);
            } else {
                tangent = tangent.normalize();
            }
            let right_real = Vec2::new(-tangent.y, tangent.x);
            let dx = px - p_real[0];
            let dz = pz - p_real[1];
            let lateral = dx * right_real.x + dz * right_real.y;
            let along = dx * tangent.x + dz * tangent.y;
            let next_s = path
                .get(best + 1)
                .map(|(_, s)| *s)
                .unwrap_or(track.length)
                .max(s0);
            let s = (s0 + along)
                .clamp(s0, next_s.max(s0 + 1.0))
                .clamp(0.0, track.length);
            let sample = track.sample(s);
            let right = sample.right();
            item.position[0] = sample.position.x + right.x * lateral;
            item.position[2] = sample.position.z + right.z * lateral;
        }
    } else if let Some((p0, p1)) = track.world_anchor {
        let start = track.sample(0.0);
        let game = Vec2::new(start.heading.sin(), start.heading.cos());
        let real = Vec2::new(p1[0] - p0[0], p1[1] - p0[1]);
        if real.length_squared() > 1e-6 {
            let real = real.normalize();
            let cos = game.x * real.x + game.y * real.y;
            let sin = game.y * real.x - game.x * real.y;
            let origin = start.position;
            for item in items.iter_mut() {
                let dx = item.position[0] - p0[0];
                let dz = item.position[2] - p0[1];
                item.position[0] = origin.x + dx * cos + dz * sin;
                item.position[2] = origin.z - dx * sin + dz * cos;
            }
        }
    } else {
        let mut sum = Vec2::ZERO;
        for item in items.iter() {
            sum += Vec2::new(item.position[0], item.position[2]);
        }
        let centre = sum / items.len() as f32;
        let mid = track.sample(track.length * 0.5).position;
        let shift = Vec2::new(mid.x - centre.x, mid.z - centre.y);
        for item in items.iter_mut() {
            item.position[0] += shift.x;
            item.position[2] += shift.y;
        }
    }

    // Coarse lookup grid of track points so each object finds the nearest
    // point of the line without scanning every track sample.
    const CELL_M: f32 = 100.0;
    let coarse = (track.length / 4000.0).max(10.0);
    let count = (track.length / coarse) as usize + 1;
    let mut grid: HashMap<(i32, i32), Vec<f32>> = HashMap::new();
    for index in 0..=count {
        let s = (index as f32 * coarse).min(track.length);
        let pos = track.sample(s).position;
        let key = (
            (pos.x / CELL_M).floor() as i32,
            (pos.z / CELL_M).floor() as i32,
        );
        grid.entry(key).or_default().push(s);
    }
    let step = track.step_len.max(0.1);
    for item in items.iter_mut() {
        let px = item.position[0];
        let pz = item.position[2];
        let cx = (px / CELL_M).floor() as i32;
        let cz = (pz / CELL_M).floor() as i32;
        let mut best = f32::NAN;
        let mut best_d = f32::INFINITY;
        for ox in -2..=2 {
            for oz in -2..=2 {
                if let Some(list) = grid.get(&(cx + ox, cz + oz)) {
                    for s in list {
                        let p = track.sample(*s).position;
                        let d = (p.x - px).powi(2) + (p.z - pz).powi(2);
                        if d < best_d {
                            best_d = d;
                            best = *s;
                        }
                    }
                }
            }
        }
        if best.is_nan() {
            // Far from the line: keep it out of every window.
            item.s = -1.0e9;
            item.lateral = 1.0e9;
            continue;
        }
        // Refine with a short walk at the baked sample spacing.
        let walk = (coarse / step).ceil() as i32;
        let mut best_s = best;
        for dir in [-1.0_f32, 1.0] {
            for k in 1..=walk {
                let s = (best + dir * k as f32 * step).clamp(0.0, track.length);
                let p = track.sample(s).position;
                let d = (p.x - px).powi(2) + (p.z - pz).powi(2);
                if d < best_d {
                    best_d = d;
                    best_s = s;
                }
            }
        }
        let sample = track.sample(best_s);
        let right = sample.right();
        let mut lateral = (px - sample.position.x) * right.x + (pz - sample.position.z) * right.z;
        // Keep trees, bushes and boxes clear of the rails, as OpenRails does.
        if lateral.abs() < 3.0
            && matches!(
                item.kind,
                SceneryKind::Tree | SceneryKind::Bush | SceneryKind::Box
            )
        {
            let side = if lateral >= 0.0 { 1.0 } else { -1.0 };
            lateral = side * 4.5;
            item.position[0] = sample.position.x + right.x * lateral;
            item.position[2] = sample.position.z + right.z * lateral;
        }
        item.s = best_s;
        item.lateral = lateral;
    }
}
