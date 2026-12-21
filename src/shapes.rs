//! MSTS / OpenRails `.s` shape and texture readers.
//!
//! Shapes:
//! - Text shapes: `points`, `uv_points`, `normals`, `image_names` / `images`
//!   and `indexed_trilist` primitives (`vertex_idxs`, `tex_idxs`).
//! - Binary SIMISA shapes (`SIMISA@F` compressed or `SIMISA@@` plain with a
//!   `b` sub-header): parsed following the Open Rails `ShapeFile.cs` layout:
//!   points, uv_points, normals, matrices + hierarchy, images, textures,
//!   prim_states, vtx_states, lod_controls -> distance level 0 -> sub_objects
//!   -> geometry nodes -> vertices -> indexed_trilist primitives. Each
//!   primitive is transformed by the matrix chain of its vertex state.
//! - Shapes with no points or no triangles fail with a reason.
//!
//! Textures: `.ace` (compressed or plain, raw DXT/565/5551/4444 or structured
//! channels), `.dds` (DXT1/3/5 or 32-bit), `.png` and CC0-marked `.ppm`.
//! Search is case-insensitive and recursive.

use crate::openrails::{Node, parse_text};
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
    /// Name of each matrix block (OpenRails `BOGIE`, `WHEELS11`, ...).
    pub matrix_names: Vec<Option<String>>,
    /// Parent index of each matrix block.
    pub matrix_parents: Vec<i32>,
    /// World-space translation of each matrix block (for placing parts).
    pub matrix_translations: Vec<[f32; 3]>,
    /// Matrix index used by each triangle.
    pub tri_matrix: Vec<usize>,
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
        matrix_names: Vec::new(),
        matrix_parents: Vec::new(),
        matrix_translations: Vec::new(),
        tri_matrix: Vec::new(),
    })
}

/// Parse a shape from its raw file bytes: text (UTF-8 / UTF-16LE) or binary
/// SIMISA (`SIMISA@F` compressed or `SIMISA@@` plain with a `b` sub-header).
pub fn parse_shape_bytes(bytes: &[u8], name: &str) -> Result<ShapeData, String> {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return parse_shape(&String::from_utf16_lossy(&units), name);
    }
    if bytes.len() >= 16 && &bytes[0..6] == b"SIMISA" {
        let payload = crate::simisa::decompress_simisa(bytes)?;
        if payload.len() >= 16 {
            let sub = &payload[0..16];
            if sub[7] == b'b' {
                let offset = if sub[5] == b'w' { 300 } else { 0 };
                return parse_binary_shape(&payload[16..], name, offset);
            }
            if sub[7] == b't' {
                // Keep the header words: the text parser ignores bare tokens
                // and this works even when the sub-header line is shorter
                // than 16 bytes.
                let text = String::from_utf8_lossy(&payload).into_owned();
                return parse_shape(&text, name);
            }
            // Uncompressed text without the text sub-header.
            if payload[0] == 0xFF && payload[1] == 0xFE {
                let units: Vec<u16> = payload[2..]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                return parse_shape(&String::from_utf16_lossy(&units), name);
            }
            let text = String::from_utf8_lossy(&payload).into_owned();
            if text.contains("shape") {
                return parse_shape(&text, name);
            }
            // A binary stream without a sub-header: try the raw binary layout.
            return parse_binary_shape(&payload, name, 0);
        }
        let text = String::from_utf8_lossy(&payload).into_owned();
        return parse_shape(&text, name);
    }
    // Uncompressed text shape with or without the SIMISA line.
    if bytes.iter().take(64).any(|&b| b == 0) {
        return parse_binary_shape(bytes, name, 0);
    }
    parse_shape(&String::from_utf8_lossy(bytes), name)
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

/// Look for a file in `dir` (and under it, depth 6) by name, ignoring case.
fn find_file_ci(dir: &Path, file_name: &str, depth: usize) -> Option<PathBuf> {
    let wanted = file_name.to_ascii_lowercase();
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase() == wanted)
            {
                files.push(path);
            }
        }
        files.sort();
        if let Some(found) = files.into_iter().next() {
            return Some(found);
        }
        if depth >= 6 {
            return None;
        }
        dirs.sort();
        for sub in dirs {
            if let Some(found) = find_file_ci(&sub, file_name, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

fn plain_shape_name(shape_name: &str) -> String {
    shape_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shape_name)
        .to_string()
}

/// Find a shape file by name in a route folder or any folder below it
/// (case-insensitive), e.g. `Shapes/`, `shapes/` or a nested folder.
pub fn find_shape(folder: &Path, shape_name: &str) -> Option<PathBuf> {
    find_shape_in(std::slice::from_ref(&folder.to_path_buf()), shape_name)
}

/// Find a shape file by name in one of several roots (for trains: the train
/// folder, its `Shapes` folder and the route folder).
pub fn find_shape_in(roots: &[PathBuf], shape_name: &str) -> Option<PathBuf> {
    let wanted = plain_shape_name(shape_name);
    for root in roots {
        let direct = root.join(&wanted);
        if direct.is_file() {
            return Some(direct);
        }
        for sub in ["shapes", "Shapes", "SHAPES"] {
            let candidate = root.join(sub).join(&wanted);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for root in roots {
        if let Some(found) = find_file_ci(root, &wanted, 0) {
            return Some(found);
        }
        // OpenRails also looks in <base>/GLOBAL/Shapes for shared shapes.
        let mut ancestor = root.parent();
        for _ in 0..4 {
            if let Some(dir) = ancestor {
                // The folder is `GLOBAL/SHAPES` on some content and
                // `GLOBAL/Shapes` on others; file names can be lower-case.
                for sub in ["GLOBAL", "Global", "global"] {
                    let global = dir.join(sub);
                    if global.is_dir() {
                        if let Some(found) = find_file_ci(&global, &wanted, 0) {
                            return Some(found);
                        }
                    }
                }
                ancestor = dir.parent();
            }
        }
    }
    None
}

/// Load and parse a shape from a route folder.
pub fn load_shape(folder: &Path, shape_name: &str) -> Result<ShapeData, String> {
    load_shape_in(std::slice::from_ref(&folder.to_path_buf()), shape_name)
}

/// Load and parse a shape found under one of `roots`.
pub fn load_shape_in(roots: &[PathBuf], shape_name: &str) -> Result<ShapeData, String> {
    let path = find_shape_in(roots, shape_name)
        .ok_or_else(|| format!("shape file {shape_name} not found"))?;
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse_shape_bytes(&bytes, shape_name)
}

#[path = "shapes_ace.rs"]
mod ace;
#[path = "shapes_binary.rs"]
mod binary;
#[path = "shapes_png.rs"]
mod png;
#[path = "shapes_texfind.rs"]
mod texfind;

use binary::parse_binary_shape;

#[allow(unused_imports)]
pub use ace::{parse_ace, parse_bmp, parse_dds, parse_ppm, parse_tga};
#[allow(unused_imports)]
pub use png::{parse_png, placeholder_texture};
#[allow(unused_imports)]
pub use texfind::{load_cc0_texture, load_route_texture, load_route_texture_in};

#[cfg(test)]
#[path = "shapes_tests.rs"]
mod tests;
