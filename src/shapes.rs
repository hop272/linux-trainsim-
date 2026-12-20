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
            .map(|m| m.max(0.0) as usize);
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
}
