//! MSTS `.s` shape reader for OpenRails scenery.
//!
//! Reads the text shape layout: `points ( n x y z ... )`,
//! `uv_points ( n u v ... )`, `normals ( n x y z ... )`,
//! `image_names` / `images ( n "name" ... )` and `primitives` holding
//! `indexed_trilist` blocks with `vertex_idxs`, `uv_idxs` and `tex_idxs`.
//! Where a shape is binary, has no points or no triangles, loading fails with
//! a reason and the caller keeps the simple stand-in.
//!
//! Textures: a shape image name such as `brick.ace` uses
//! `textures/brick.ppm` when the route folder marks that folder as CC0
//! (`textures/CC0.txt` or `CC0.txt` in the route folder). PPM (P6) is a
//! plain open format and needs no extra crate.

use crate::openrails::{Node, parse_text, read_text};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShapeData {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// One UV per vertex (zero when the shape has no UV points).
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Image names from the shape, in order.
    pub images: Vec<String>,
    /// Image index for each triangle, or None when the shape gave none.
    pub tri_material: Vec<Option<usize>>,
}

impl ShapeData {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

fn first_block<'a>(root: &'a Node, name: &str) -> Option<&'a Node> {
    let mut found = Vec::new();
    root.collect(name, &mut found);
    found.into_iter().next()
}

fn all_blocks(root: &Node, name: &str) -> Vec<Node> {
    let mut found = Vec::new();
    root.collect(name, &mut found);
    found.into_iter().cloned().collect()
}

/// Numbers of a block whose first number may be the count of the rest,
/// such as `vertex_idxs ( 36 0 1 5 ... )` or `tex_idxs ( 1 0 )`.
fn counted(node: &Node) -> Vec<f32> {
    let nums = node.numbers();
    if nums.len() >= 2 && nums[0] >= 0.0 && (nums[0] as usize) == nums.len() - 1 {
        nums[1..].to_vec()
    } else {
        nums
    }
}

fn triples(node: &Node) -> Vec<[f32; 3]> {
    let nums = node.numbers();
    // First number is the count when it matches the number of values left.
    let values = if nums.len() >= 4 && (nums.len() - 1) % 3 == 0 {
        &nums[1..]
    } else {
        &nums[..]
    };
    values.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
}

fn pairs(node: &Node) -> Vec<[f32; 2]> {
    let nums = node.numbers();
    let values = if nums.len() >= 3 && (nums.len() - 1) % 2 == 0 {
        &nums[1..]
    } else {
        &nums[..]
    };
    values.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
}

/// Parse the text of a shape file. `name` is used in messages.
pub fn parse_shape(text: &str, name: &str) -> Result<ShapeData, String> {
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: parse_text(text),
    };
    let positions = first_block(&root, "points")
        .map(triples)
        .unwrap_or_default();
    if positions.is_empty() {
        return Err("no points block with vertex positions".to_string());
    }
    let normals = first_block(&root, "normals")
        .map(triples)
        .unwrap_or_default();
    let uv_points = first_block(&root, "uv_points")
        .map(pairs)
        .unwrap_or_default();
    let mut images: Vec<String> = Vec::new();
    for block_name in ["image_names", "images"] {
        if let Some(block) = first_block(&root, block_name) {
            for arg in block.args.iter().skip(1) {
                if images.iter().all(|i| i != arg) {
                    images.push(arg.clone());
                }
            }
            if !images.is_empty() {
                break;
            }
        }
    }

    // Open Rails shapes list textures with `iImage`, where `tex_idxs` points
    // at the texture list, not straight at the image list. Build that map
    // when the shape has a `textures` block.
    let mut tex_to_image: Vec<usize> = Vec::new();
    for textures in all_blocks(&root, "textures") {
        for texture in textures.children.iter().filter(|c| {
            c.name.eq_ignore_ascii_case("texture") || c.name.eq_ignore_ascii_case("texture_node")
        }) {
            // `iImage` is usually a bare name followed by its number in
            // the same block, e.g. `texture ( iImage 1 FilterMode ( 0 ) )`.
            let mut image = texture
                .child("iImage")
                .and_then(|n| n.numbers().first().copied())
                .map(|v| v.max(0.0) as usize);
            if image.is_none() {
                if let Some(pos) = texture
                    .args
                    .iter()
                    .position(|a| a.eq_ignore_ascii_case("iImage"))
                {
                    image = texture
                        .args
                        .get(pos + 1)
                        .and_then(|v| v.parse::<f32>().ok())
                        .map(|v| v.max(0.0) as usize);
                }
            }
            let image = image.unwrap_or(tex_to_image.len());
            tex_to_image.push(image);
        }
    }

    let mut indices: Vec<u32> = Vec::new();
    let mut tri_material: Vec<Option<usize>> = Vec::new();
    let mut primitives = 0usize;
    for list in all_blocks(&root, "indexed_trilist") {
        primitives += 1;
        let raw: Vec<f32> = if let Some(child) = list.child("vertex_idxs") {
            counted(child)
        } else {
            // No child: args are flags, material, then indices.
            counted(&list).into_iter().skip(2).collect()
        };
        let material = list
            .child("tex_idxs")
            .and_then(|t| counted(t).first().copied())
            .map(|m| {
                let m = m.max(0.0) as usize;
                if tex_to_image.is_empty() {
                    m
                } else {
                    tex_to_image.get(m).copied().unwrap_or(0)
                }
            });
        let mut list_indices: Vec<u32> = Vec::new();
        for value in raw {
            if !value.is_finite() || value < 0.0 || value as usize >= positions.len() {
                return Err(format!(
                    "triangle index {value} is outside the {} points",
                    positions.len()
                ));
            }
            list_indices.push(value as usize as u32);
        }
        while list_indices.len() >= 3 {
            let tri: Vec<u32> = list_indices.drain(..3).collect();
            indices.extend_from_slice(&tri);
            tri_material.push(material);
        }
    }
    if indices.is_empty() {
        return Err(format!(
            "no triangles found ({primitives} primitive lists, {} points)",
            positions.len()
        ));
    }

    // Per-vertex UVs: uv_points if the shape has them, else a simple planar map.
    let uvs: Vec<[f32; 2]> = positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            uv_points
                .get(i)
                .copied()
                .unwrap_or([p[0] * 0.25, p[2] * 0.25])
        })
        .collect();

    Ok(ShapeData {
        name: name.to_string(),
        positions,
        normals,
        uvs,
        indices,
        images,
        tri_material,
    })
}

/// Triangle index lists grouped by image (material) index, in image order.
/// Shapes without material data give one group with all triangles.
pub fn material_groups(shape: &ShapeData) -> Vec<(usize, Vec<u32>)> {
    let image_count = shape.images.len().max(1);
    let mut out: Vec<(usize, Vec<u32>)> = Vec::new();
    for (tri_index, tri) in shape.indices.chunks_exact(3).enumerate() {
        let material = shape
            .tri_material
            .get(tri_index)
            .and_then(|m| *m)
            .unwrap_or(0);
        let material = if material < image_count { material } else { 0 };
        match out.iter_mut().find(|(index, _)| *index == material) {
            Some((_, list)) => list.extend_from_slice(tri),
            None => out.push((material, tri.to_vec())),
        }
    }
    out.sort_by_key(|(index, _)| *index);
    out
}

/// Find a shape file by name in a route folder or its `shapes` folder.
pub fn find_shape(folder: &Path, shape_name: &str) -> Option<PathBuf> {
    let direct = folder.join(shape_name);
    if direct.is_file() {
        return Some(direct);
    }
    for sub in ["shapes", "Shapes", "SHAPES"] {
        let candidate = folder.join(sub).join(shape_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let wanted = shape_name.to_ascii_lowercase();
    let mut dirs = vec![folder.to_path_buf()];
    dirs.push(folder.join("shapes"));
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase() == wanted)
                {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Load and parse a shape from a route folder.
pub fn load_shape(folder: &Path, shape_name: &str) -> Result<ShapeData, String> {
    let path = find_shape(folder, shape_name)
        .ok_or_else(|| format!("shape file {shape_name} not found"))?;
    let text = read_text(&path)?;
    parse_shape(&text, shape_name)
}

// --- CC0 PPM textures -------------------------------------------------------

/// Read a binary PPM (P6) image into RGBA8 pixels and its width and height.
pub fn parse_ppm(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut pos = 0usize;
    let mut tokens: Vec<String> = Vec::new();
    while tokens.len() < 4 && pos < bytes.len() {
        // Skip white space and comments.
        while pos < bytes.len() && (bytes[pos].is_ascii_whitespace() || bytes[pos] == b'#') {
            if bytes[pos] == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            } else {
                pos += 1;
            }
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            break;
        }
        tokens.push(String::from_utf8_lossy(&bytes[start..pos]).into_owned());
    }
    if tokens.len() < 4 || tokens[0] != "P6" || tokens[3] != "255" {
        return None;
    }
    let width: u32 = tokens[1].parse().ok()?;
    let height: u32 = tokens[2].parse().ok()?;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    // One white space character separates the header from the raw pixels.
    pos += 1;
    let count = (width as usize) * (height as usize);
    if bytes.len() < pos + count * 3 {
        return None;
    }
    let mut pixels = Vec::with_capacity(count * 4);
    for i in 0..count {
        let base = pos + i * 3;
        pixels.extend_from_slice(&[bytes[base], bytes[base + 1], bytes[base + 2], 255]);
    }
    Some((width, height, pixels))
}

// --- DDS and ACE textures ---------------------------------------------------

fn rgb565(value: u16) -> [u8; 3] {
    let r = ((value >> 11) & 0x1F) as u32;
    let g = ((value >> 5) & 0x3F) as u32;
    let b = (value & 0x1F) as u32;
    [
        ((r << 3) | (r >> 2)) as u8,
        ((g << 2) | (g >> 4)) as u8,
        ((b << 3) | (b >> 2)) as u8,
    ]
}

/// Colour palette (4 colours) of a DXT colour block. With `opaque`, colour 3
/// is the second colour instead of transparent black (DXT3 / DXT5).
fn dxt_palette(block: &[u8], opaque: bool) -> ([[u8; 3]; 4], [bool; 4]) {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let a = rgb565(c0);
    let b = rgb565(c1);
    let mix = |x: [u8; 3], y: [u8; 3], t: u32| -> [u8; 3] {
        [
            ((x[0] as u32 * (4 - t) + y[0] as u32 * t + 2) / 4) as u8,
            ((x[1] as u32 * (4 - t) + y[1] as u32 * t + 2) / 4) as u8,
            ((x[2] as u32 * (4 - t) + y[2] as u32 * t + 2) / 4) as u8,
        ]
    };
    let mut palette = [[0u8; 3]; 4];
    let mut alpha = [true; 4];
    palette[0] = a;
    palette[1] = b;
    if opaque || c0 > c1 {
        palette[2] = mix(a, b, 1);
        palette[3] = mix(a, b, 3);
    } else {
        palette[2] = mix(a, b, 1);
        palette[3] = [0, 0, 0];
        alpha[3] = false;
    }
    (palette, alpha)
}

fn write_dxt_block(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    bx: usize,
    by: usize,
    palette: &[[u8; 3]; 4],
    alpha: &[bool; 4],
    block_alpha: Option<[u8; 16]>,
    colour_bits: u32,
) {
    for row in 0..4 {
        for col in 0..4 {
            let index = (colour_bits >> (2 * (row * 4 + col))) & 3;
            let x = bx * 4 + col;
            let y = by * 4 + row;
            if x >= width || y >= height {
                continue;
            }
            let at = (y * width + x) * 4;
            let c = palette[index as usize];
            let a = match &block_alpha {
                Some(values) => values[row * 4 + col],
                None if alpha[index as usize] => 255,
                None => 0,
            };
            pixels[at] = c[0];
            pixels[at + 1] = c[1];
            pixels[at + 2] = c[2];
            pixels[at + 3] = a;
        }
    }
}

fn decode_dxt(data: &[u8], width: u32, height: u32, kind: u32) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let block_bytes = match kind {
        1 => 8,
        3 | 5 => 16,
        _ => return None,
    };
    let blocks_x = w.div_ceil(4);
    let blocks_y = h.div_ceil(4);
    if data.len() < blocks_x * blocks_y * block_bytes {
        return None;
    }
    let mut pixels = vec![0u8; w * h * 4];
    let mut offset = 0usize;
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[offset..offset + block_bytes];
            offset += block_bytes;
            let (alpha_bytes, colour) = match kind {
                1 => (None, block),
                3 => {
                    // DXT3: 64 bits of explicit 4-bit alpha, then the colour block.
                    let mut values = [0u8; 16];
                    for i in 0..16 {
                        let nibble = if i % 2 == 0 {
                            block[i / 2] & 0x0F
                        } else {
                            block[i / 2] >> 4
                        };
                        values[i] = nibble * 17;
                    }
                    (Some(values), &block[8..16])
                }
                _ => {
                    // DXT5: 2 alpha endpoints, 16 3-bit alpha indexes, colour block.
                    let a0 = block[0] as u32;
                    let a1 = block[1] as u32;
                    let mut table = [0u32; 8];
                    table[0] = a0;
                    table[1] = a1;
                    if a0 > a1 {
                        for i in 1..=6 {
                            table[i + 1] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
                        }
                    } else {
                        for i in 1..=4 {
                            table[i + 1] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
                        }
                        table[6] = 0;
                        table[7] = 255;
                    }
                    let mut bits = 0u64;
                    for i in 0..6 {
                        bits |= (block[2 + i] as u64) << (8 * i);
                    }
                    let mut values = [0u8; 16];
                    for i in 0..16 {
                        values[i] = table[((bits >> (3 * i)) & 7) as usize] as u8;
                    }
                    (Some(values), &block[8..16])
                }
            };
            let (palette, alpha) = dxt_palette(colour, kind != 1);
            let colour_bits = if kind == 1 {
                u32::from_le_bytes([block[4], block[5], block[6], block[7]])
            } else {
                u32::from_le_bytes([colour[4], colour[5], colour[6], colour[7]])
            };
            write_dxt_block(
                &mut pixels,
                w,
                h,
                bx,
                by,
                &palette,
                &alpha,
                alpha_bytes,
                colour_bits,
            );
        }
    }
    Some(pixels)
}

/// Read a simple DDS file: DXT1, DXT3 or DXT5 (one mip level), or 32-bit
/// uncompressed BGRA/RGBA with 8-bit channel masks.
pub fn parse_dds(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err("not a DDS file".to_string());
    }
    let u32_at = |offset: usize| -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    let height = u32_at(12);
    let width = u32_at(16);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("size {width}x{height} is out of range"));
    }
    let fourcc = &bytes[84..88];
    let data = &bytes[128..];
    match fourcc {
        b"DXT1" => decode_dxt(data, width, height, 1)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT1 data is too short".to_string()),
        b"DXT3" => decode_dxt(data, width, height, 3)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT3 data is too short".to_string()),
        b"DXT5" => decode_dxt(data, width, height, 5)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT5 data is too short".to_string()),
        _ => {
            let bit_count = u32_at(88);
            let masks = [u32_at(92), u32_at(96), u32_at(100), u32_at(104)];
            if bit_count != 32 || fourcc != b"\0\0\0\0" {
                return Err(format!(
                    "pixel format {:?} / {bit_count}-bit is not supported (DXT1, DXT3, DXT5 or 32-bit BGRA only)",
                    String::from_utf8_lossy(fourcc)
                ));
            }
            let shift = |mask: u32| -> Result<(u32, u32), String> {
                if mask == 0 {
                    return Ok((0, 0));
                }
                let low = mask.trailing_zeros();
                let bits = (mask >> low).count_ones();
                if bits == 0 || bits > 8 || (mask >> low) != ((1u32 << bits) - 1) {
                    return Err("channel mask is not a simple 8-bit field".to_string());
                }
                Ok((low, bits))
            };
            let fields = [
                shift(masks[0])?,
                shift(masks[1])?,
                shift(masks[2])?,
                shift(masks[3])?,
            ];
            let count = (width * height) as usize;
            if data.len() < count * 4 {
                return Err("pixel data is too short".to_string());
            }
            let mut pixels = Vec::with_capacity(count * 4);
            for i in 0..count {
                let texel = u32::from_le_bytes([
                    data[i * 4],
                    data[i * 4 + 1],
                    data[i * 4 + 2],
                    data[i * 4 + 3],
                ]);
                let mut out = [255u8; 4];
                for (channel, (low, bits)) in fields.iter().enumerate() {
                    if *bits == 8 {
                        out[channel] = ((texel >> low) & 0xFF) as u8;
                    } else if *bits == 2 || *bits == 1 {
                        // MSSSTS/DDS luminance+alpha style: treat as grey + alpha.
                        out[channel] = if channel == 3 { 255 } else { 220 };
                    }
                }
                pixels.extend_from_slice(&out);
            }
            Ok((width, height, pixels))
        }
    }
}

/// Read a simple ACE file: uncompressed `SIMISA@@` wrapper or raw header,
/// `RawData` flag, DXT1 / DXT3 / DXT5 surface formats. Compressed wrappers
/// (`SIMISA@F`) and structured channel data are not supported.
pub fn parse_ace(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let body: &[u8] = if bytes.starts_with(b"SIMISA@@") {
        if bytes.len() < 16 {
            return Err("short SIMISA header".to_string());
        }
        &bytes[16..]
    } else if bytes.starts_with(b"SIMISA@F") {
        return Err("compressed SIMISA ACE wrapper is not supported".to_string());
    } else {
        bytes
    };
    if body.len() < 160 {
        return Err("file is too short for an ACE header".to_string());
    }
    let u32_at = |offset: usize| -> u32 {
        u32::from_le_bytes([
            body[offset],
            body[offset + 1],
            body[offset + 2],
            body[offset + 3],
        ])
    };
    if u32_at(0) != 1 {
        return Err(format!("ACE header version {} is not supported", u32_at(0)));
    }
    let options = u32_at(4);
    let width = u32_at(8);
    let height = u32_at(12);
    let format = u32_at(16);
    let channels = u32_at(20) as usize;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("size {width}x{height} is out of range"));
    }
    if options & 0x10 == 0 {
        return Err("structured channel data is not supported (RawData flag is off)".to_string());
    }
    let kind = match format {
        0x12 => 1u32,
        0x14 => 3,
        0x16 => 5,
        other => return Err(format!("ACE surface format 0x{other:02X} is not supported")),
    };
    let blocks = width.div_ceil(4) * height.div_ceil(4);
    let expected = (blocks * if kind == 1 { 8 } else { 16 }) as u32;
    let start = 160 + 16 * channels;
    if start + 4 > body.len() {
        return Err("ACE channel table is too short".to_string());
    }
    // The raw mip payload is length-prefixed. The mip offset table size
    // varies with the mip count, so look for the full-size mip length in
    // the first few table entries.
    let limit = (start + 128).min(body.len().saturating_sub(4));
    let mut found = None;
    let mut p = start;
    while p <= limit {
        if u32_at(p) == expected && p + 4 + expected as usize <= body.len() {
            found = Some(p + 4);
            break;
        }
        p += 4;
    }
    let Some(data_start) = found else {
        return Err(format!(
            "no full-size DXT mip payload of {expected} bytes found after the ACE header"
        ));
    };
    decode_dxt(&body[data_start..], width, height, kind)
        .map(|pixels| (width, height, pixels))
        .ok_or_else(|| "ACE DXT data is too short".to_string())
}

/// Load a route texture for a shape image name such as `brick.ace`:
/// looks in the route `textures` folder (then the route folder) for the same
/// name with `.ppm`, `.dds` or `.ace`. PPM needs the CC0 marker; DDS and ACE
/// files are read as they are. An existing file that cannot be read gives a
/// reason.
pub fn load_route_texture(
    folder: &Path,
    texture_name: &str,
) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    let stem = Path::new(texture_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| texture_name.to_ascii_lowercase());
    let marker = folder.join("textures/CC0.txt").is_file() || folder.join("CC0.txt").is_file();
    let mut last_error = None;
    for ext in ["ppm", "dds", "ace"] {
        let wanted = format!("{stem}.{ext}");
        for dir in [folder.join("textures"), folder.to_path_buf()] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file()
                    || !path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase() == wanted)
                {
                    continue;
                }
                if ext == "ppm" && !marker {
                    return Err("PPM texture is only used in a CC0-marked folder".to_string());
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    last_error = Some(format!("cannot read {wanted}"));
                    continue;
                };
                let result = match ext {
                    "ppm" => parse_ppm(&bytes)
                        .map(Ok)
                        .unwrap_or_else(|| Err("PPM file is not valid P6".to_string())),
                    "dds" => parse_dds(&bytes),
                    _ => parse_ace(&bytes),
                };
                match result {
                    Ok(image) => return Ok(Some(image)),
                    Err(reason) => return Err(format!("{wanted}: {reason}")),
                }
            }
        }
    }
    if let Some(error) = last_error {
        return Err(error);
    }
    Ok(None)
}

/// Look for a CC0-marked PPM texture for a shape image name such as
/// `brick.ace`: `textures/brick.ppm`, or `brick.ppm` beside a `CC0.txt`
/// marker in the route folder.
pub fn load_cc0_texture(folder: &Path, texture_name: &str) -> Option<(u32, u32, Vec<u8>)> {
    let marker = folder.join("textures/CC0.txt").is_file() || folder.join("CC0.txt").is_file();
    if !marker {
        return None;
    }
    let stem = Path::new(texture_name)
        .file_stem()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    let wanted = format!("{stem}.ppm");
    for dir in [folder.join("textures"), folder.to_path_buf()] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase() == wanted)
            {
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Some(image) = parse_ppm(&bytes) {
                        return Some(image);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad_shape() -> String {
        "SIMISA@@@@@@@@@@JINX0T1t______\n\
shape ( \"Test box\"\n\
  points ( 4 0 0 0  2 0 0  2 1 0  0 1 0 )\n\
  image_names ( 1 \"brick.ace\" )\n\
  primitives ( 1\n\
    indexed_trilist ( 0 0 vertex_idxs ( 6 0 1 2 0 2 3 )             tex_idxs ( 1 0 ) )\n\
  )\n\
)\n"
        .to_string()
    }

    #[test]
    fn parses_points_images_and_triangles() {
        let shape = parse_shape(&quad_shape(), "test.s").unwrap();
        assert_eq!(shape.positions.len(), 4);
        assert_eq!(shape.triangle_count(), 2);
        assert_eq!(shape.indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(shape.images, vec!["brick.ace".to_string()]);
        assert_eq!(shape.tri_material, vec![Some(0), Some(0)]);
        assert_eq!(shape.uvs.len(), 4);
    }

    #[test]
    fn broken_shapes_give_a_reason() {
        assert!(parse_shape("shape ( \"empty\" )", "a.s").is_err());
        let bad = "shape ( points ( 3 0 0 0 1 0 0 1 1 0 ) primitives ( 1 indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 9 ) ) ) )";
        let error = parse_shape(bad, "bad.s").unwrap_err();
        assert!(error.contains("outside"), "{error}");
    }

    #[test]
    fn ppm_texture_is_decoded_only_when_marked_cc0() {
        let ppm = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";
        let (w, h, pixels) = parse_ppm(ppm).unwrap();
        assert_eq!((w, h, pixels.len()), (2, 1, 8));
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);

        let dir = std::env::temp_dir().join(format!("lts_shape_tex_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("textures")).unwrap();
        std::fs::write(dir.join("textures/brick.ppm"), ppm).unwrap();
        // Without the CC0 marker the texture is not used.
        assert!(load_cc0_texture(&dir, "brick.ace").is_none());
        std::fs::write(dir.join("textures/CC0.txt"), "CC0 1.0\n").unwrap();
        assert!(load_cc0_texture(&dir, "brick.ace").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dds_and_ace_textures_decode_and_report_unsupported_files() {
        // A 4x4 DXT1 DDS: white colour 0, black colour 1, all indexes 0.
        let mut dds = vec![0u8; 128];
        dds[0..4].copy_from_slice(b"DDS ");
        dds[12..16].copy_from_slice(&4u32.to_le_bytes());
        dds[16..20].copy_from_slice(&4u32.to_le_bytes());
        dds[84..88].copy_from_slice(b"DXT1");
        dds.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let (w, h, pixels) = parse_dds(&dds).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
        // DXT5 with alpha 0: a 4x4 block, alpha endpoints 0 and 0.
        let mut dds5 = vec![0u8; 128];
        dds5[0..4].copy_from_slice(b"DDS ");
        dds5[12..16].copy_from_slice(&4u32.to_le_bytes());
        dds5[16..20].copy_from_slice(&4u32.to_le_bytes());
        dds5[84..88].copy_from_slice(b"DXT5");
        dds5.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0]);
        let (_, _, pixels) = parse_dds(&dds5).unwrap();
        assert_eq!(pixels[3], 0);
        assert!(parse_dds(b"not a dds file at all").is_err());

        // A raw ACE header with RawData and one DXT1 block (F800 = red).
        let mut ace = vec![0u8; 160];
        ace[0..4].copy_from_slice(&1u32.to_le_bytes());
        ace[4..8].copy_from_slice(&0x10u32.to_le_bytes());
        ace[8..12].copy_from_slice(&4u32.to_le_bytes());
        ace[12..16].copy_from_slice(&4u32.to_le_bytes());
        ace[16..20].copy_from_slice(&0x12u32.to_le_bytes());
        ace.extend_from_slice(&8u32.to_le_bytes());
        ace.extend_from_slice(&[0x00, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let (w, h, pixels) = parse_ace(&ace).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
        // Compressed wrappers and other surface formats give a clear reason.
        let compressed = b"SIMISA@F\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(parse_ace(compressed).unwrap_err().contains("compressed"));
        let mut bad = ace.clone();
        bad[16..20].copy_from_slice(&0x99u32.to_le_bytes());
        assert!(parse_ace(&bad).unwrap_err().contains("not supported"));
    }

    #[test]
    fn shapes_can_have_more_than_one_material() {
        let text = "SIMISA@@@@@@JINX0T1t______\n\
shape ( \"Two\"\n\
  points ( 4 0 0 0  2 0 0  2 1 0  0 1 0 )\n\
  image_names ( 2 \"brick.ace\" \"roof.dds\" )\n\
  primitives ( 2\n\
    indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 2 ) tex_idxs ( 1 0 ) )\n\
    indexed_trilist ( 0 0 vertex_idxs ( 3 0 2 3 ) tex_idxs ( 1 1 ) )\n\
  )\n\
)\n";
        let shape = parse_shape(text, "two.s").unwrap();
        assert_eq!(shape.images.len(), 2);
        assert_eq!(shape.tri_material, vec![Some(0), Some(1)]);
        let groups = material_groups(&shape);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0], (0, vec![0, 1, 2]));
        assert_eq!(groups[1], (1, vec![0, 2, 3]));
        // tex_idxs points at textures, and iImage points at image_names.
        let mapped = "shape ( points ( 3 0 0 0 1 0 0 0 1 0 ) image_names ( 2 \"a.ace\" \"b.ace\" ) textures ( 2 texture ( iImage 1 ) texture ( iImage 0 ) ) primitives ( 1 indexed_trilist ( 0 0 vertex_idxs ( 3 0 1 2 ) tex_idxs ( 1 0 ) ) ) )";
        let shape = parse_shape(mapped, "mapped.s").unwrap();
        assert_eq!(shape.tri_material, vec![Some(1)]);
    }
}
