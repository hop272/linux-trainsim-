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
    /// Facing around the vertical axis, in radians, in the raw MSTS frame.
    pub yaw: f32,
    /// Full `QDirection` (x, y, z, w) from the world file, as stored.
    pub quat: [f32; 4],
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
    /// Real world X/Z in f64. World coordinates are about 26 million metres
    /// on real routes, where f32 has 2 m steps; keep f64 until the route
    /// origin has been subtracted, so objects keep their true lateral offset.
    pub precise: [f64; 2],
}

/// Scenery objects for the route loaded from OpenRails world files.
#[derive(Resource, Default, Debug, Clone)]
pub struct SceneryItems(pub Vec<SceneryItem>);

/// Guess what to draw from a shape file name. Real routes use a very wide
/// range of names, so this is a small keyword list with a plain box fallback.
pub fn classify_shape(shape: &str) -> SceneryKind {
    let name = shape.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|key| name.contains(key));
    // Do not match "wood": it catches timber trestles and bridges, which
    // are track structures, not trees.
    if has(&[
        "tree", "pine", "conifer", "fir", "spruce", "oak", "birch", "poplar", "willow", "forest",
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

/// Half-width of the BNSF main track ballast shoulder (the `.s` track shape
/// is 5.0 m wide) plus the 2 m forest clearance recommended by the OpenRails
/// manual (`ORTSUserPreferenceForestClearDistance`). OpenRails `Forest.cs`
/// removes forest trees when `|lateral| <= ForestClearDistance + treeWidth/2`;
/// route statics are drawn as stored, so apply the same rule to them here to
/// keep vegetation and rocks off the rails, sleepers and ballast shoulder.
const TRACK_CLEARANCE_M: f32 = 4.5;

/// True for shapes that must not sit on the track: trees, bushes, grass and
/// rocks. Buildings and track structures (bridges, trestles, signals, fences)
/// keep their route positions.
fn is_trackside_clearable(kind: SceneryKind, shape: &str) -> bool {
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

/// Tile index from a world file name like `w-012034+014582.w`. Other names
/// give zero. One MSTS world tile is 2048 m wide.
fn tile_indices(path: &Path) -> (i32, i32) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let lower = stem.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix('w') else {
        return (0, 0);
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
        return (0, 0);
    };
    let (x, z) = (&rest[..split], &rest[split..]);
    match (x.parse::<i32>(), z.parse::<i32>()) {
        (Ok(x), Ok(z)) => (x, z),
        _ => (0, 0),
    }
}

/// Tile offset in metres from a world file name like `w-012034+014582.w`.
/// One MSTS world tile is 2048 m wide. Other names give no offset.
fn tile_offset(path: &Path) -> (f32, f32) {
    let (x, z) = tile_indices(path);
    (x as f32 * 2048.0, z as f32 * 2048.0)
}

/// Read every `.w` world file under `folder` and return the Static scenery
/// objects with a position, facing and scale. TrackObj and RoadObj are not
/// part of this list (they are counted by `world_summary`).
pub fn world_scenery(folder: &Path) -> Vec<SceneryItem> {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let mut out = Vec::new();
    for file in files {
        let (ix, iz) = tile_indices(&file);
        let offset_x = ix as f64 * 2048.0;
        let offset_z = iz as f64 * 2048.0;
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
                // QDirection ( x y z w ): keep the full quaternion so
                // bridges and trestles on a grade keep their pitch and roll.
                let quat = item
                    .child("QDirection")
                    .map(|q| {
                        let q = q.numbers();
                        if q.len() >= 4 {
                            [q[0], q[1], q[2], q[3]]
                        } else {
                            [0.0, 0.0, 0.0, 1.0]
                        }
                    })
                    .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let yaw = scenery_yaw(quat);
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
                let px = x as f64 + offset_x;
                let pz = z as f64 + offset_z;
                out.push(SceneryItem {
                    kind: classify_shape(&shape),
                    position: [px as f32, y, pz as f32],
                    yaw,
                    quat,
                    scale,
                    shape,
                    s: 0.0,
                    lateral: 0.0,
                    world: [px as f32, pz as f32],
                    precise: [px, pz],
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

/// One terrain shader of a `.t` tile: base and overlay texture and UV rules.
#[derive(Debug, Clone, Default)]
pub struct TerrainShader {
    pub name: String,
    pub textures: Vec<String>,
    /// Overlay UV multiplier from the second UV calculation (OpenRails default 32).
    pub overlay_scale: f32,
}

/// One terrain patch (16 x 16 quads) with its shader and UV matrix.
#[derive(Debug, Clone)]
pub struct TerrainPatch {
    pub x: usize,
    pub z: usize,
    pub flags: u32,
    pub center_x: f32,
    pub center_z: f32,
    pub radius_m: f32,
    pub shader: usize,
    pub uv_x: f32,
    pub uv_y: f32,
    pub uv_w: f32,
    pub uv_b: f32,
    pub uv_c: f32,
    pub uv_h: f32,
}

impl TerrainPatch {
    pub fn drawable(&self) -> bool {
        self.flags & 1 == 0
    }
}

/// One 2048 m terrain tile from OpenRails `.t` + `_y.raw` files. Heights are
/// metres above sea level.
#[derive(Debug, Clone)]
pub struct TerrainTile {
    pub tile_x: i32,
    pub tile_z: i32,
    pub sample_size: f32,
    pub sample_count: usize,
    pub heights: Vec<f32>,
    pub shaders: Vec<TerrainShader>,
    pub patches: Vec<TerrainPatch>,
    pub patch_count: usize,
    /// First terrain texture file name from the `.t` shader list, such as
    /// `terrain.ace` (resolved in the route TERRTEX folder).
    pub texture: Option<String>,
    /// Water level offsets at the tile corners: SW, SE, NE, NW (metres), from
    /// the `terrain_water_height_offset` block (token 251).
    pub water: Option<[f32; 4]>,
}

/// All real route terrain tiles plus the mapping between real world X/Z and
/// the baked game track coordinates. Tiles are read on demand and freed
/// again when the train has moved away from them.
#[derive(Debug, Clone, Default)]
pub struct TerrainTiles {
    pub tiles: HashMap<(i32, i32), TerrainTile>,
    /// Every `.t` tile file known for the route, indexed by tile X/Z.
    pub tile_files: HashMap<(i32, i32), PathBuf>,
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

    /// Terrain height at a sample of `tile`, with OpenRails wrapping across
    /// tile edges: index 256 takes sample 0 of the tile to the east, and
    /// index -1 takes the last sample of the tile to the west. If the other
    /// tile is not loaded, repeat the edge sample (no cliff).
    pub fn tile_sample_height(&self, tile: &TerrainTile, ux: isize, uz: isize) -> f32 {
        let n = tile.sample_count as isize;
        if n < 1 || tile.heights.len() != (n * n) as usize {
            return 0.0;
        }
        if ux >= 0 && ux < n && uz >= 0 && uz < n {
            return tile.heights[(uz * n + ux) as usize];
        }
        // Same conversion as OpenRails TileManager.GetElevation(Tile, ux, uz)
        // for a zoom-15 tile (Size = 1, 2048 m).
        let x = ux as f32 * tile.sample_size;
        let z = 2048.0 - uz as f32 * tile.sample_size;
        let other_x = tile.tile_x + (x / 2048.0).floor() as i32;
        let other_z = tile.tile_z + ((z - 1.0) / 2048.0).floor() as i32;
        if let Some(other) = self.tiles.get(&(other_x, other_z)) {
            let on = other.sample_count as isize;
            let ox = ((x + 2048.0 * (tile.tile_x - other.tile_x) as f32) / other.sample_size)
                .trunc() as isize;
            let oz = -((z + 2048.0 * (tile.tile_z - other.tile_z - 1) as f32)
                / other.sample_size)
                .trunc() as isize;
            let ox = ox.clamp(0, on - 1);
            let oz = oz.clamp(0, on - 1);
            if on >= 1 && other.heights.len() == (on * on) as usize {
                return other.heights[(oz * on + ox) as usize];
            }
        }
        let cx = ux.clamp(0, n - 1) as usize;
        let cz = uz.clamp(0, n - 1) as usize;
        tile.heights[cz * n as usize + cx]
    }

    /// Real terrain height at a real world X/Z point, bilinear, from a
    /// loaded tile. Real routes use coordinates around 26 million metres,
    /// so the f64 form keeps the true sample position.
    pub fn height_at_precise(&self, x: f64, z: f64) -> Option<f32> {
        let tile_x = ((x + 1024.0) / 2048.0).floor() as i32;
        let tile_z = ((z + 1024.0) / 2048.0).floor() as i32;
        let tile = self.tiles.get(&(tile_x, tile_z))?;
        let n = tile.sample_count;
        if n < 2 || tile.heights.len() != n * n {
            return None;
        }
        let local_x = x - tile_x as f64 * 2048.0;
        let local_z = z - tile_z as f64 * 2048.0;
        let fx = ((local_x + 1024.0) / tile.sample_size as f64).clamp(0.0, (n - 1) as f64) as f32;
        let fz = ((1024.0 - local_z) / tile.sample_size as f64).clamp(0.0, (n - 1) as f64) as f32;
        let x0 = (fx.floor() as isize).min(n as isize - 2);
        let z0 = (fz.floor() as isize).min(n as isize - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let at = |ix: isize, iz: isize| self.tile_sample_height(tile, ix, iz);
        let a = at(x0, z0) * (1.0 - tx) + at(x0 + 1, z0) * tx;
        let b = at(x0, z0 + 1) * (1.0 - tx) + at(x0 + 1, z0 + 1) * tx;
        Some(a * (1.0 - tz) + b * tz)
    }

    /// Real terrain height at a real world X/Z point, bilinear, from a
    /// loaded tile.
    pub fn height_at_real(&self, x: f32, z: f32) -> Option<f32> {
        self.height_at_precise(x as f64, z as f64)
    }

    /// Terrain height in game coordinates, relative to the baked track base.
    pub fn height_at_game(&self, x: f32, z: f32) -> Option<f32> {
        let real = self.real_from_game(x, z);
        self.height_at_real(real[0], real[1])
            .map(|height| height - self.base_y)
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty() && self.tile_files.is_empty()
    }

    pub fn has_tile_file(&self, key: (i32, i32)) -> bool {
        self.tile_files.contains_key(&key)
    }

    /// Read one tile from disk if it is not loaded yet. Returns true when the
    /// tile is available in memory.
    pub fn load_tile(&mut self, key: (i32, i32)) -> bool {
        if self.tiles.contains_key(&key) {
            return true;
        }
        let Some(path) = self.tile_files.get(&key).cloned() else {
            return false;
        };
        match read_terrain_tile(&path) {
            Ok(tile) => {
                self.tiles.insert(key, tile);
                true
            }
            Err(reason) => {
                bevy::log::warn!("OpenRails terrain tile {}: {reason}", path.display());
                false
            }
        }
    }

    /// Free the height data and patch list of a tile behind the train.
    pub fn unload_tile(&mut self, key: (i32, i32)) {
        self.tiles.remove(&key);
    }

    pub fn loaded_tiles(&self) -> usize {
        self.tiles.len()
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

/// Water corner levels from a `terrain_water_height_offset` block payload:
/// SW, SE, NE, NW floats. OpenRails fills missing corners with zero and uses
/// SW for any corner that is zero (`Tiles.cs` WaterNE/NW/SE). Return them in
/// the same SW, SE, NE, NW order so the water mesh matches the terrain cut.
fn terrain_water_levels(data: &[u8]) -> Option<[f32; 4]> {
    if data.len() % 4 != 0 {
        return None;
    }
    let mut raw = [0.0_f32; 4];
    for (i, chunk) in data.chunks_exact(4).take(4).enumerate() {
        let value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !value.is_finite() {
            return None;
        }
        raw[i] = value;
    }
    let sw = raw[0];
    let se = if raw[1] != 0.0 { raw[1] } else { sw };
    let ne = if raw[2] != 0.0 { raw[2] } else { sw };
    let nw = if raw[3] != 0.0 { raw[3] } else { sw };
    Some([sw, se, ne, nw])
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

/// Read the terrain shader list (block 151) of a `.t` file.
fn terrain_shaders_from_root(root: &BinBlock) -> Vec<TerrainShader> {
    let Some(shaders) = bin_child(root, 151) else {
        return Vec::new();
    };
    let data = &shaders.data;
    let Some(count) = bin_i32(data) else {
        return Vec::new();
    };
    let count = count.clamp(0, 256) as usize;
    let mut out = Vec::with_capacity(count);
    let mut pos = 4usize;
    for _ in 0..count {
        let Some((token, start, end)) = bin_block_bounds(data, pos) else {
            break;
        };
        pos = end;
        if token != 152 {
            continue;
        }
        let body = &data[start..end];
        let Some(name_len) = bin_u16(body, 0).map(|n| n as usize) else {
            continue;
        };
        let name = bin_string(body).unwrap_or_default();
        let mut after_name = 2 + name_len * 2;
        let mut textures: Vec<String> = Vec::new();
        let mut overlay_scale = 32.0_f32;
        while let Some((tok, s, e)) = bin_block_bounds(body, after_name) {
            after_name = e;
            let list = &body[s..e];
            if tok == 153 {
                let n = bin_i32(list).unwrap_or(0).clamp(0, 16) as usize;
                let mut q = 4usize;
                for _ in 0..n {
                    let Some((t3, s3, e3)) = bin_block_bounds(list, q) else {
                        break;
                    };
                    q = e3;
                    if t3 == 154 {
                        if let Some(tex) = bin_string(&list[s3..e3]) {
                            if !tex.trim().is_empty() {
                                textures.push(tex);
                            }
                        }
                    }
                }
            } else if tok == 155 {
                let n = bin_i32(list).unwrap_or(0).clamp(0, 16) as usize;
                let mut q = 4usize;
                for i in 0..n {
                    let Some((t3, s3, e3)) = bin_block_bounds(list, q) else {
                        break;
                    };
                    q = e3;
                    if t3 == 156 && i == 1 {
                        // terrain_uvcalc: A, B, C (ints) and D (float).
                        if let Some(d) = bin_floats(&list[s3 + 12..e3], 1) {
                            if d[0].is_finite() && d[0] > 0.0 {
                                overlay_scale = d[0];
                            }
                        }
                    }
                }
            }
        }
        out.push(TerrainShader {
            name,
            textures,
            overlay_scale,
        });
    }
    out
}

fn parse_patch_payload(payload: &[u8], x: usize, z: usize) -> Option<TerrainPatch> {
    if payload.len() < 60 {
        return None;
    }
    let u32_at = |off: usize| {
        u32::from_le_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ])
    };
    let f32_at = |off: usize| {
        f32::from_le_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ])
    };
    let mut shader = u32_at(28) as i32;
    if shader < 0 {
        shader = 0;
    }
    Some(TerrainPatch {
        x,
        z,
        flags: u32_at(0),
        center_x: f32_at(4),
        center_z: f32_at(12),
        radius_m: f32_at(24),
        shader: shader as usize,
        uv_x: f32_at(32),
        uv_y: f32_at(36),
        uv_w: f32_at(40),
        uv_b: f32_at(44),
        uv_c: f32_at(48),
        uv_h: f32_at(52),
    })
}

/// Read the terrain patch list (blocks 157 -> 158 -> 159 -> 163 -> 164).
fn terrain_patches_from_root(root: &BinBlock) -> (usize, Vec<TerrainPatch>) {
    let Some(patches_wrap) = bin_child(root, 157) else {
        return (0, Vec::new());
    };
    let Some(patchsets) = patches_wrap
        .children
        .iter()
        .find(|c| c.token == 158)
        .or_else(|| bin_child(patches_wrap, 158))
    else {
        return (0, Vec::new());
    };
    let data = &patchsets.data;
    let count = bin_i32(data).unwrap_or(0).clamp(0, 16) as usize;
    let mut pos = 4usize;
    let mut patch_count = 0usize;
    let mut out: Vec<TerrainPatch> = Vec::new();
    // OpenRails draws the first (highest detail) patch set.
    for index in 0..count {
        let Some((tok, s, e)) = bin_block_bounds(data, pos) else {
            break;
        };
        pos = e;
        if tok != 159 {
            continue;
        }
        let body = &data[s..e];
        let mut npatches = 0usize;
        let mut q = 0usize;
        while let Some((t2, s2, e2)) = bin_block_bounds(body, q) {
            q = e2;
            match t2 {
                161 => {
                    npatches = bin_i32(&body[s2..e2]).unwrap_or(0).clamp(0, 64) as usize;
                }
                163 => {
                    let mut zpos = s2;
                    while let Some((t3, s3, e3)) = bin_block_bounds(body, zpos) {
                        if t3 != 164 {
                            break;
                        }
                        zpos = e3;
                        let idx = out.len();
                        let gx = if npatches > 0 { idx % npatches } else { 0 };
                        let gz = if npatches > 0 { idx / npatches } else { 0 };
                        if let Some(patch) = parse_patch_payload(&body[s3..e3], gx, gz) {
                            out.push(patch);
                        }
                    }
                }
                _ => {}
            }
        }
        if npatches > 0 {
            patch_count = npatches;
        }
        if index == 0 || patch_count == 0 {
            // Only the first patch set is drawn; keep parsing it fully and
            // stop before the lower-detail copies.
            if index == 0 && npatches > 0 {
                break;
            }
        }
    }
    (patch_count, out)
}

/// Read one `.t` terrain file and its `_y.raw` height samples.
fn read_terrain_tile(path: &Path) -> Result<TerrainTile, String> {
    let raw = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let payload = crate::openrails::simisa::decompress_simisa(&raw)?;
    if payload.len() < 24 {
        return Err("terrain file is too short".to_string());
    }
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
    let shaders = terrain_shaders_from_root(&root);
    let (patch_count, patches) = terrain_patches_from_root(&root);
    let water = bin_child(&root, 251).and_then(|b| terrain_water_levels(&b.data));
    let texture = shaders.iter().find_map(|s| s.textures.first().cloned());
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
        shaders,
        patches,
        patch_count,
        texture,
        water,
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

/// Index every real `.t` terrain tile of a route by scanning the Tiles
/// folder file names. Tile heights and shaders are read on demand while the
/// train moves, so loading does not read all terrain up front. Returns `None`
/// for routes without a `.tdb` anchor or without terrain tiles.
pub fn load_terrain_tiles(folder: &Path, track: &TrackPath) -> Option<TerrainTiles> {
    let (p0, _p1) = track.world_anchor?;
    let tiles_folder = terrain_folder(folder)?;
    let entries = fs::read_dir(&tiles_folder).ok()?;
    let mut tile_files = HashMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file()
            || !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("t"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(key) = decode_tile_name(stem) else {
            continue;
        };
        tile_files.insert(key, path);
    }
    if tile_files.is_empty() {
        return None;
    }
    Some(TerrainTiles {
        tiles: HashMap::new(),
        tile_files,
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
    let data = crate::openrails::simisa::decompress_simisa(&bytes).ok()?;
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
fn scenery_from_bin(block: &BinBlock, offset_x: f64, offset_z: f64) -> Option<SceneryItem> {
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
    let quat = block_qdir(block).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let yaw = scenery_yaw(quat);
    let scale = bin_child(block, 503)
        .and_then(|s| bin_floats(&s.data, 2))
        .map(|s| ((s[0] + s[1]) * 0.5).clamp(0.5, 3.0))
        .unwrap_or(1.0);
    let px = pos[0] as f64 + offset_x;
    let pz = pos[2] as f64 + offset_z;
    Some(SceneryItem {
        kind: classify_shape(&shape),
        position: [px as f32, pos[1], pz as f32],
        yaw,
        quat,
        scale,
        shape,
        s: 0.0,
        lateral: 0.0,
        world: [px as f32, pz as f32],
        precise: [px, pz],
    })
}

/// Raw MSTS-frame yaw of a `QDirection`: negate the quaternion vector part
/// like OpenRails does for the Z-flipped frame, mapped back to our frame.
pub fn scenery_yaw(quat: [f32; 4]) -> f32 {
    2.0 * (-quat[1]).atan2(quat[3])
}

/// Full raw MSTS-frame rotation of a `QDirection` (x, y, z, w). OpenRails
/// builds XNA `(x, y, -z, w)`; conjugating by the Z flip gives `(-x, -y,
/// -z, w)` in our raw frame, the same rule as track pieces.
pub fn world_rotation(quat: [f32; 4]) -> bevy::prelude::Quat {
    let q = bevy::prelude::Quat::from_xyzw(-quat[0], -quat[1], -quat[2], quat[3]);
    if q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        bevy::prelude::Quat::IDENTITY
    }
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
    // Subtract the origin in f64 first so the huge real route coordinates do
    // not round to 2 m steps in f32.
    for item in items.iter_mut() {
        item.position[0] = (item.precise[0] - track.world_origin_precise[0]) as f32;
        item.position[2] = (item.precise[1] - track.world_origin_precise[1]) as f32;
    }
    if track.world_path.len() >= 2 {
        // Exact `.tdb` path: the baked track and the drawn `TrackObj` pieces
        // already use this same local real-world frame (real minus origin),
        // so scenery needs no further rotation or shift.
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
        let lateral = (px - sample.position.x) * right.x + (pz - sample.position.z) * right.z;
        if lateral.abs() <= TRACK_CLEARANCE_M
            && is_trackside_clearable(item.kind, &item.shape)
        {
            // Keep it out of every scenery window: OpenRails Forest.cs drops
            // trees that fall inside the clear distance from the centre line.
            item.s = -1.0e9;
            item.lateral = 1.0e9;
            continue;
        }
        item.s = best_s;
        item.lateral = lateral;
    }
}

// --- Streaming world tiles, roads, signals ---------------------------------

/// One road piece placed in the world from a road TrackObj or RoadObj.
#[derive(Debug, Clone)]
pub struct RoadItem {
    pub shape: String,
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
    pub s: f32,
    pub lateral: f32,
    pub world: [f32; 2],
}

/// One subsection of a dynamic track object (`DyntrackObj`, token 306).
/// `curved` selects an arc (`param1` radians, `param2` radius) or a straight
/// piece (`param1` metres). Unused slots have `uid == u32::MAX` and are skipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynTrackSection {
    pub curved: bool,
    pub param1: f32,
    pub param2: f32,
}

/// A dynamic track object from a `.w` world file. OpenRails draws these with
/// the default track profile because they have no shape model of their own.
#[derive(Debug, Clone, PartialEq)]
pub struct DynTrackItem {
    pub position: [f32; 3],
    pub quat: [f32; 4],
    pub uid: u32,
    pub sections: Vec<DynTrackSection>,
    /// Real world X/Z in f64, kept precise like `TrackItem::precise`.
    pub precise: [f64; 2],
}

/// One track piece placed in the world from a `.w` TrackObj. The shape file
/// comes from the tsection.dat TrackShape table, as OpenRails does.
#[derive(Debug, Clone)]
pub struct TrackItem {
    pub shape: String,
    pub position: [f32; 3],
    pub quat: [f32; 4],
    pub uid: u32,
    pub s: f32,
    pub lateral: f32,
    pub world: [f32; 2],
    /// Real world X/Z in f64. The world files use ~26 million metre tile
    /// coordinates where f32 has 2 m steps; keep f64 until the route origin
    /// has been subtracted, so each drawn piece lands on its true rails.
    pub precise: [f64; 2],
}

/// One trackside signal placed in a `.w` world file.
#[derive(Debug, Clone)]
pub struct SignalItem {
    pub shape: String,
    pub uid: u32,
    pub position: [f32; 3],
    pub yaw: f32,
    /// Bit mask from SignalSubObj: bit i enables SignalSubObjs[i] of the shape.
    pub subobj_bits: u32,
    /// Sub-object indices from SignalUnits.
    pub units: Vec<u32>,
    pub s: f32,
    pub lateral: f32,
    pub world: [f32; 2],
}

#[derive(Debug, Clone, Default)]
pub struct WorldTileData {
    pub scenery: Vec<SceneryItem>,
    pub roads: Vec<RoadItem>,
    pub tracks: Vec<TrackItem>,
    pub dyntracks: Vec<DynTrackItem>,
    pub signals: Vec<SignalItem>,
}

/// List every `.w` world file of a route with its 2048 m tile key. Only file
/// names are read; the tile contents stay on disk until the train nears them.
pub fn world_tile_files(folder: &Path) -> Vec<((i32, i32), PathBuf)> {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let mut out = Vec::new();
    for file in files {
        let (ox, oz) = tile_offset(&file);
        let key = ((ox / 2048.0).round() as i32, (oz / 2048.0).round() as i32);
        out.push((key, file));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Road track-shape IDs from the route, route overlay and global
/// `tsection.dat` files, mapped to their shape file names.
pub fn load_road_shapes(folder: &Path) -> HashMap<u32, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for relative in ["OpenRails/tsection.dat", "tsection.dat"] {
        let path = folder.join(relative);
        if path.is_file() {
            candidates.push(path);
        }
    }
    let mut ancestor = folder.parent();
    for _ in 0..3 {
        if let Some(dir) = ancestor {
            for name in ["GLOBAL/tsection.dat", "global/tsection.dat"] {
                let path = dir.join(name);
                if path.is_file() && !candidates.contains(&path) {
                    candidates.push(path);
                }
            }
            ancestor = dir.parent();
        }
    }
    // Global first, route-specific override last so the route wins.
    candidates.reverse();
    let mut out = HashMap::new();
    for path in candidates {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        for node in &nodes {
            let mut shapes = Vec::new();
            node.collect("TrackShape", &mut shapes);
            for shape in shapes {
                if shape.child("RoadShape").is_none() {
                    continue;
                }
                let Some(id) = shape.args.iter().find_map(|a| a.parse::<u32>().ok()) else {
                    continue;
                };
                let Some(file) = shape
                    .child("FileName")
                    .and_then(|n| n.first_arg())
                    .map(|s| s.to_string())
                else {
                    continue;
                };
                out.insert(id, file);
            }
        }
    }
    out
}

/// All track shape IDs from the route, route overlay and global
/// `tsection.dat` files, mapped to their shape file names. OpenRails uses
/// this table for every TrackObj in the `.w` world files.
pub fn load_track_shapes(folder: &Path) -> HashMap<u32, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for relative in ["OpenRails/tsection.dat", "tsection.dat"] {
        let path = folder.join(relative);
        if path.is_file() {
            candidates.push(path);
        }
    }
    let mut ancestor = folder.parent();
    for _ in 0..3 {
        if let Some(dir) = ancestor {
            for name in ["GLOBAL/tsection.dat", "global/tsection.dat"] {
                let path = dir.join(name);
                if path.is_file() && !candidates.contains(&path) {
                    candidates.push(path);
                }
            }
            ancestor = dir.parent();
        }
    }
    // Route-local tsection files (for example sample.tsection.dat) also
    // define the TrackShape table the renderer uses for TrackObj pieces.
    let mut local = Vec::new();
    files_recursive(folder, "dat", &mut local, 0);
    local.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().contains("tsection"))
            && !candidates.contains(p)
    });
    local.sort();
    candidates.extend(local);
    // Global first, route-specific override last so the route wins.
    candidates.reverse();
    let mut out = HashMap::new();
    for path in candidates {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        for node in &nodes {
            let mut shapes = Vec::new();
            node.collect("TrackShape", &mut shapes);
            for shape in shapes {
                let Some(id) = shape.args.iter().find_map(|a| a.parse::<u32>().ok()) else {
                    continue;
                };
                let Some(file) = shape
                    .child("FileName")
                    .and_then(|n| n.first_arg())
                    .map(|s| s.to_string())
                else {
                    continue;
                };
                out.insert(id, file);
            }
        }
    }
    out
}

fn block_u32(block: &BinBlock, token: u32) -> Option<u32> {
    let data = &bin_child(block, token)?.data;
    data.get(0..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn block_string(block: &BinBlock, token: u32) -> Option<String> {
    bin_string(&bin_child(block, token)?.data)
}

fn block_position(block: &BinBlock) -> Option<[f32; 3]> {
    let v = bin_floats(&bin_child(block, 397)?.data, 3)?;
    Some([v[0], v[1], v[2]])
}

fn block_yaw(block: &BinBlock) -> f32 {
    bin_child(block, 945)
        .and_then(|q| bin_floats(&q.data, 4).map(|q| 2.0 * q[1].atan2(q[3])))
        .unwrap_or(0.0)
}

fn block_qdir(block: &BinBlock) -> Option<[f32; 4]> {
    let q = bin_floats(&bin_child(block, 945)?.data, 4)?;
    Some([q[0], q[1], q[2], q[3]])
}

/// TrackSections (token 409) of a DyntrackObj: up to five TrackSection blocks
/// (token 410). Each TrackSection has a SectionCurve child (token 420) with
/// the curve flag, then UiD, param1 and param2 as little-endian scalars.
fn parse_dyn_track_sections(block: &BinBlock) -> Vec<DynTrackSection> {
    let Some(list) = bin_child(block, 409) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for section in list.children.iter().filter(|c| c.token == 410).take(5) {
        let Some((curve_token, start, end)) = bin_block_bounds(&section.data, 0) else {
            continue;
        };
        // The embedded block stores the world token offset by 300, so the
        // raw token 120 is absolute token 420 (`Curved` / section bounds).
        if curve_token != 120 || end + 12 > section.data.len() {
            continue;
        }
        let curved = bin_u32(&section.data[start..end]).unwrap_or(0) != 0;
        let uid = u32::from_le_bytes([
            section.data[end],
            section.data[end + 1],
            section.data[end + 2],
            section.data[end + 3],
        ]);
        if uid == u32::MAX {
            continue;
        }
        let param1 = f32::from_le_bytes([
            section.data[end + 4],
            section.data[end + 5],
            section.data[end + 6],
            section.data[end + 7],
        ]);
        let param2 = f32::from_le_bytes([
            section.data[end + 8],
            section.data[end + 9],
            section.data[end + 10],
            section.data[end + 11],
        ]);
        if !param1.is_finite() || !param2.is_finite() || param1 == 0.0 {
            continue;
        }
        out.push(DynTrackSection {
            curved,
            param1,
            param2,
        });
    }
    out
}

fn parse_signal_units(block: &BinBlock) -> Vec<u32> {
    let mut out = Vec::new();
    let Some(units) = bin_child(block, 486) else {
        return out;
    };
    let data = &units.data;
    // SignalUnits payload: block of SignalUnit sub-blocks directly. Older
    // files start with a count word before the first block.
    let mut start = 0usize;
    if bin_block_bounds(data, 0).is_none() && data.len() >= 4 {
        start = 4;
    }
    let mut pos = start;
    while let Some((tok, s, e)) = bin_block_bounds(data, pos) {
        pos = e;
        if tok != 487 && tok != 486 {
            continue;
        }
        let body = &data[s..e];
        if body.len() >= 4 {
            let sub = i32::from_le_bytes([body[0], body[1], body[2], body[3]]);
            if sub >= 0 {
                out.push(sub as u32);
            }
        }
    }
    out
}

/// Read one `.w` world tile: Static scenery, road pieces and signals.
pub fn load_world_tile(
    path: &Path,
    road_shapes: &HashMap<u32, String>,
    track_shapes: &HashMap<u32, String>,
) -> WorldTileData {
    let (ox_i, oz_i) = tile_indices(path);
    let ox = ox_i as f32 * 2048.0;
    let oz = oz_i as f32 * 2048.0;
    let ox_p = ox_i as f64 * 2048.0;
    let oz_p = oz_i as f64 * 2048.0;
    let mut out = WorldTileData::default();
    if let Some(root) = read_binary_world(path) {
        let mut statics = Vec::new();
        collect_bin(&root, 303, &mut statics);
        for item in statics {
            if let Some(scenery) = scenery_from_bin(item, ox_p, oz_p) {
                out.scenery.push(scenery);
            }
        }
        // RoadObj blocks (token 304) are shape placements like Statics.
        let mut road_objs = Vec::new();
        collect_bin(&root, ROAD_OBJ_TOKEN, &mut road_objs);
        for item in road_objs {
            if let (Some(shape), Some(pos)) = (block_string(item, 395), block_position(item)) {
                out.roads.push(RoadItem {
                    shape,
                    position: [pos[0] + ox, pos[1], pos[2] + oz],
                    yaw: block_yaw(item),
                    scale: 1.0,
                    s: 0.0,
                    lateral: 0.0,
                    world: [pos[0] + ox, pos[2] + oz],
                });
            }
        }
        // TrackObj blocks: every track piece in the tile, with its shape
        // file from the tsection.dat TrackShape table (as OpenRails draws it).
        let mut tracks = Vec::new();
        collect_bin(&root, 305, &mut tracks);
        for item in tracks {
            let shape_id = block_u32(item, 419);
            let Some(shape) = shape_id.and_then(|id| track_shapes.get(&id).cloned()) else {
                continue;
            };
            let Some(pos) = block_position(item) else {
                continue;
            };
            out.tracks.push(TrackItem {
                shape,
                position: [pos[0] + ox, pos[1], pos[2] + oz],
                quat: block_qdir(item).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                uid: block_u32(item, 408).unwrap_or(0),
                s: 0.0,
                lateral: 0.0,
                world: [ox, oz],
                precise: [
                    ox_i as f64 * 2048.0 + pos[0] as f64,
                    oz_i as f64 * 2048.0 + pos[2] as f64,
                ],
            });
        }
        // Dynamic track objects (DyntrackObj, token 306): procedural track
        // sections defined inline in the world file instead of by a shape.
        let mut dyn_objs = Vec::new();
        collect_bin(&root, 306, &mut dyn_objs);
        for item in dyn_objs {
            let Some(pos) = block_position(item) else {
                continue;
            };
            let sections = parse_dyn_track_sections(item);
            if sections.is_empty() {
                continue;
            }
            out.dyntracks.push(DynTrackItem {
                position: [pos[0] + ox, pos[1], pos[2] + oz],
                quat: block_qdir(item).unwrap_or([0.0, 0.0, 0.0, 1.0]),
                uid: block_u32(item, 408).unwrap_or(0),
                sections,
                precise: [
                    ox_i as f64 * 2048.0 + pos[0] as f64,
                    oz_i as f64 * 2048.0 + pos[2] as f64,
                ],
            });
        }
        // Trackside signals.
        let mut signals = Vec::new();
        collect_bin(&root, 317, &mut signals);
        for item in signals {
            let Some(shape) = block_string(item, 395) else {
                continue;
            };
            let Some(pos) = block_position(item) else {
                continue;
            };
            let uid = block_u32(item, 408).unwrap_or(0);
            let subobj_bits = block_u32(item, 458).unwrap_or(1);
            out.signals.push(SignalItem {
                shape,
                uid,
                position: [pos[0] + ox, pos[1], pos[2] + oz],
                yaw: block_yaw(item),
                subobj_bits,
                units: parse_signal_units(item),
                s: 0.0,
                lateral: 0.0,
                world: [pos[0] + ox, pos[2] + oz],
            });
        }
        let _ = (ox_i, oz_i);
        return out;
    }
    // Text world files (sample routes and some content).
    let Ok(nodes) = parse_file(path) else {
        return out;
    };
    for node in &nodes {
        let mut found = Vec::new();
        node.collect("Static", &mut found);
        for item in found {
            if let Some(scenery) = scenery_from_text(item, ox_p, oz_p) {
                out.scenery.push(scenery);
            }
        }
        let mut roads = Vec::new();
        node.collect("RoadObj", &mut roads);
        for item in roads {
            if let (Some(shape), Some(pos)) = (
                item.child("FileName")
                    .and_then(|n| n.first_arg())
                    .map(String::from),
                text_position(item),
            ) {
                out.roads.push(RoadItem {
                    shape,
                    position: [pos[0] + ox, pos[1], pos[2] + oz],
                    yaw: text_yaw(item),
                    scale: 1.0,
                    s: 0.0,
                    lateral: 0.0,
                    world: [pos[0] + ox, pos[2] + oz],
                });
            }
        }
        let mut tracks = Vec::new();
        node.collect("TrackObj", &mut tracks);
        for item in tracks {
            let shape_id = item
                .child("SectionIdx")
                .and_then(|n| n.numbers().first().copied())
                .map(|v| v as u32);
            let Some(shape) = shape_id.and_then(|id| track_shapes.get(&id).cloned()) else {
                continue;
            };
            let Some(pos) = text_position(item) else {
                continue;
            };
            let quat = item
                .child("QDirection")
                .map(|q| {
                    let q = q.numbers();
                    if q.len() >= 4 {
                        [q[0], q[1], q[2], q[3]]
                    } else {
                        [0.0, 0.0, 0.0, 1.0]
                    }
                })
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            out.tracks.push(TrackItem {
                shape,
                position: [pos[0] + ox, pos[1], pos[2] + oz],
                quat,
                uid: item
                    .child("UiD")
                    .and_then(|n| n.numbers().first().copied())
                    .unwrap_or(0.0) as u32,
                s: 0.0,
                lateral: 0.0,
                world: [ox, oz],
                precise: [ox as f64 + pos[0] as f64, oz as f64 + pos[2] as f64],
            });
        }
        let mut signals = Vec::new();
        node.collect("Signal", &mut signals);
        for item in signals {
            let Some(shape) = item
                .child("FileName")
                .and_then(|n| n.first_arg())
                .map(String::from)
            else {
                continue;
            };
            let Some(pos) = text_position(item) else {
                continue;
            };
            let bits = item
                .child("SignalSubObj")
                .and_then(|n| n.numbers().first().copied())
                .unwrap_or(1.0) as u32;
            out.signals.push(SignalItem {
                shape,
                uid: item
                    .child("UiD")
                    .and_then(|n| n.numbers().first().copied())
                    .unwrap_or(0.0) as u32,
                position: [pos[0] + ox, pos[1], pos[2] + oz],
                yaw: text_yaw(item),
                subobj_bits: bits,
                units: Vec::new(),
                s: 0.0,
                lateral: 0.0,
                world: [pos[0] + ox, pos[2] + oz],
            });
        }
    }
    out
}

fn scenery_from_text(item: &Node, ox: f64, oz: f64) -> Option<SceneryItem> {
    let shape = item.child("FileName")?.first_arg()?.to_string();
    let pos = text_position(item).unwrap_or([0.0, 0.0, 0.0]);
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
    let px = pos[0] as f64 + ox;
    let pz = pos[2] as f64 + oz;
    let quat = item
        .child("QDirection")
        .map(|q| {
            let q = q.numbers();
            if q.len() >= 4 {
                [q[0], q[1], q[2], q[3]]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        })
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    Some(SceneryItem {
        kind: classify_shape(&shape),
        position: [px as f32, pos[1], pz as f32],
        yaw: scenery_yaw(quat),
        quat,
        scale,
        shape,
        s: 0.0,
        lateral: 0.0,
        world: [px as f32, pz as f32],
        precise: [px, pz],
    })
}

fn text_position(item: &Node) -> Option<[f32; 3]> {
    let nums = item.child("Position")?.numbers();
    match nums.as_slice() {
        [x, y, z, ..] => Some([*x, *y, *z]),
        [x, z, ..] => Some([*x, 0.0, *z]),
        _ => None,
    }
}

fn text_yaw(item: &Node) -> f32 {
    item.child("QDirection")
        .map(|q| {
            let q = q.numbers();
            if q.len() >= 4 {
                2.0 * q[1].atan2(q[3])
            } else {
                0.0
            }
        })
        .unwrap_or(0.0)
}

/// Place a point already in the local track frame and give its distance
/// along the line and sideways offset.
pub fn align_local_point(track: &TrackPath, local: [f32; 3]) -> ([f32; 3], f32, f32) {
    let probe = bevy::prelude::Vec3::new(local[0], local[1], local[2]);
    let s = track.nearest_s(probe);
    let sample = track.sample(s);
    let right = sample.right();
    let lateral =
        (local[0] - sample.position.x) * right.x + (local[2] - sample.position.z) * right.z;
    (local, s, lateral)
}

/// Place one real-world point on the baked track frame and give its distance
/// along the line and sideways offset.
pub fn align_real_point(track: &TrackPath, real: [f32; 3]) -> ([f32; 3], f32, f32) {
    let px = real[0] - track.world_origin[0];
    let pz = real[2] - track.world_origin[1];
    align_local_point(track, [px, real[1], pz])
}

// --- Signal configuration (`sigcfg.dat`) ------------------------------------

/// One lamp definition of a signal type.
#[derive(Debug, Clone, Default)]
pub struct SigLightCfg {
    pub name: String,
    pub colour: [f32; 3],
    pub radius: f32,
}

/// A signal type from `SignalTypes` (for example `H1_PERM`).
#[derive(Debug, Clone, Default)]
pub struct SigTypeCfg {
    pub name: String,
    pub lights: Vec<SigLightCfg>,
    pub draw_states: usize,
    pub aspects: usize,
}

/// One head/sub-object of a signal shape.
#[derive(Debug, Clone, Default)]
pub struct SigHeadCfg {
    pub index: usize,
    pub name: String,
    pub signal_type: String,
}

/// A signal shape from `SignalShapes` with its heads.
#[derive(Debug, Clone, Default)]
pub struct SigShapeCfg {
    pub name: String,
    pub description: String,
    pub heads: Vec<SigHeadCfg>,
}

/// Parsed `sigcfg.dat`: signal shapes (models and heads) and signal types
/// (lamps, draw states, aspects).
#[derive(Debug, Clone, Default)]
pub struct SigConfig {
    pub shapes: HashMap<String, SigShapeCfg>,
    pub types: HashMap<String, SigTypeCfg>,
}

impl SigConfig {
    pub fn shape(&self, name: &str) -> Option<&SigShapeCfg> {
        self.shapes.get(&name.to_ascii_lowercase())
    }

    pub fn signal_type(&self, name: &str) -> Option<&SigTypeCfg> {
        self.types.get(&name.to_ascii_lowercase())
    }
}

/// Read the colour and radius of a lamp by its 0-based slot in a signal type.
pub fn lamp_colour(cfg: &SigConfig, type_name: &str, slot: usize) -> Option<([f32; 3], f32)> {
    let ty = cfg.signal_type(type_name)?;
    let light = ty.lights.get(slot)?;
    Some((light.colour, light.radius))
}

fn rgb01(values: &[f32]) -> Option<[f32; 3]> {
    if values.len() < 3 {
        return None;
    }
    // LightsTab colour is stored as RGBA (or RGB) bytes, 0..255.
    Some([values[0] / 255.0, values[1] / 255.0, values[2] / 255.0])
}

/// Parse `sigcfg.dat` of a route. Returns `None` when the file is missing or
/// cannot be read. The parser reads the standard MSTS/OpenRails text blocks
/// (UTF-16 or plain text) with the same `_Skip` handling as the other loaders.
pub fn load_sigcfg(folder: &Path) -> Option<SigConfig> {
    let path = folder.join("sigcfg.dat");
    if !path.exists() {
        return None;
    }
    let nodes = match parse_file(&path) {
        Ok(nodes) => nodes,
        Err(error) => {
            bevy::log::warn!("sigcfg.dat could not be read: {error}");
            return None;
        }
    };
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let mut cfg = SigConfig::default();

    // LightsTab: names to colours.
    let mut lamp_colours: HashMap<String, [f32; 3]> = HashMap::new();
    if let Some(tab) = root.child("LightsTab") {
        for entry in &tab.children {
            if !entry.name.eq_ignore_ascii_case("LightsTabEntry") {
                continue;
            }
            let Some(name) = entry.first_arg() else {
                continue;
            };
            if let Some(colour) = entry
                .child("colour")
                .or_else(|| entry.child("Color"))
                .and_then(|node| rgb01(&node.numbers()))
            {
                lamp_colours.insert(name.to_ascii_lowercase(), colour);
            }
        }
    }

    // SignalTypes: lamps, draw states and aspects.
    if let Some(types) = root.child("SignalTypes") {
        for node in &types.children {
            if !node.name.eq_ignore_ascii_case("SignalType") {
                continue;
            }
            let Some(name) = node.first_arg() else {
                continue;
            };
            let mut ty = SigTypeCfg {
                name: name.to_string(),
                ..Default::default()
            };
            if let Some(lights) = node.child("SignalLights") {
                for light in &lights.children {
                    if !light.name.eq_ignore_ascii_case("SignalLight") {
                        continue;
                    }
                    let light_name = light.args.get(1).cloned().unwrap_or_default();
                    let radius = light
                        .child("Radius")
                        .and_then(|r| r.numbers().first().copied())
                        .unwrap_or(0.112);
                    let colour = lamp_colours
                        .get(&light_name.to_ascii_lowercase())
                        .copied()
                        .unwrap_or([1.0, 0.8, 0.2]);
                    ty.lights.push(SigLightCfg {
                        name: light_name,
                        colour,
                        radius,
                    });
                }
            }
            ty.draw_states = node
                .child("SignalDrawStates")
                .map(|n| {
                    n.children
                        .iter()
                        .filter(|c| c.name.eq_ignore_ascii_case("SignalDrawState"))
                        .count()
                })
                .unwrap_or(0);
            ty.aspects = node
                .child("SignalAspects")
                .map(|n| {
                    n.children
                        .iter()
                        .filter(|c| c.name.eq_ignore_ascii_case("SignalAspect"))
                        .count()
                })
                .unwrap_or(0);
            cfg.types.insert(name.to_ascii_lowercase(), ty);
        }
    }

    // SignalShapes: model file names and their active heads.
    if let Some(shapes) = root.child("SignalShapes") {
        for node in &shapes.children {
            if !node.name.eq_ignore_ascii_case("SignalShape") {
                continue;
            }
            let Some(name) = node.first_arg() else {
                continue;
            };
            let mut shape = SigShapeCfg {
                name: name.to_string(),
                description: node.args.get(1).cloned().unwrap_or_default(),
                heads: Vec::new(),
            };
            if let Some(subobjs) = node.child("SignalSubObjs") {
                for head in &subobjs.children {
                    if !head.name.eq_ignore_ascii_case("SignalSubObj") {
                        continue;
                    }
                    let index = head
                        .args
                        .first()
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    let sub_type = head
                        .child("SigSubType")
                        .and_then(|n| n.first_arg())
                        .unwrap_or("")
                        .to_ascii_uppercase();
                    if sub_type != "SIGNAL_HEAD" {
                        continue;
                    }
                    let signal_type = head
                        .child("SigSubSType")
                        .and_then(|n| n.first_arg())
                        .unwrap_or("")
                        .to_string();
                    shape.heads.push(SigHeadCfg {
                        index,
                        name: head
                            .args
                            .get(1)
                            .cloned()
                            .or_else(|| head.first_arg().map(str::to_string))
                            .unwrap_or_default(),
                        signal_type,
                    });
                }
            }
            cfg.shapes.insert(name.to_ascii_lowercase(), shape);
        }
    }
    Some(cfg)
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    fn floats(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn water_corners_use_sw_when_zero_like_openrails() {
        // OpenRails Tiles.cs WaterNE/NW/SE fall back to SW when zero.
        assert_eq!(
            terrain_water_levels(&floats(&[2.0, 2.0, 0.0, 0.0])),
            Some([2.0, 2.0, 2.0, 2.0])
        );
        // A block with only SW still yields a flat level, not missing water.
        assert_eq!(terrain_water_levels(&floats(&[20.0])), Some([20.0; 4]));
        assert_eq!(
            terrain_water_levels(&floats(&[1.0, 2.0, 3.0, 4.0])),
            Some([1.0, 2.0, 3.0, 4.0])
        );
        assert!(terrain_water_levels(&[0, 0, 0]).is_none());
    }

    #[test]
    fn scenery_rotation_keeps_grade_and_matches_track_frame() {
        // A graded/tilted piece: raw frame matches the track piece rule and
        // keeps the stored tilt, while the old yaw-only path lost it and
        // turned the opposite way.
        let q = [0.1, 0.0, 0.0, 0.99499];
        let rot = world_rotation(q);
        let track = crate::world::track_piece_rotation(q);
        assert!(rot.abs_diff_eq(track, 1e-5));
        // A vector along local +Z must lean after the tilt around X.
        let axis = rot * bevy::prelude::Vec3::Z;
        assert!(axis.y.abs() > 0.15, "tilt lost: {axis:?}");
        let yaw_q = [0.0, -0.1837, 0.0, 0.983];
        assert!(scenery_yaw(yaw_q) > 0.3, "yaw sign");
        let forward = world_rotation(yaw_q) * bevy::prelude::Vec3::Z;
        assert!(forward.x > 0.3 && forward.z > 0.9, "forward {forward:?}");
    }
}
