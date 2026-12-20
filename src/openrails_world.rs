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

// --- Binary world files -----------------------------------------------------

/// Token of the `RoadObj` block in the binary world token table.
const ROAD_OBJ_TOKEN: u32 = 9999;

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
    let (root, _) = parse_bin_block(&data, 16, data.len())?;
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
fn parse_bin_block(data: &[u8], pos: usize, limit: usize) -> Option<(BinBlock, usize)> {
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
        match parse_bin_block(data, p, end) {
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
            token: raw + 300,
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
    if let Some((p0, p1)) = track.world_anchor {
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
        item.s = best_s;
        item.lateral = lateral;
    }
}
