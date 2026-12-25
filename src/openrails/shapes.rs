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
    /// World-space rotation of each matrix block as a quaternion (x, y, z, w)
    /// in the column-vector convention used by Bevy.
    pub matrix_rotations: Vec<[f32; 4]>,
    /// Matrix index used by each triangle.
    pub tri_matrix: Vec<usize>,
}

/// MSTS matrix values: rows A, B, C and translation row D.
#[derive(Clone, Copy)]
pub(super) struct Mat4(pub(super) [[f32; 4]; 4]);

impl Mat4 {
    pub(super) fn identity() -> Self {
        let mut m = [[0.0f32; 4]; 4];
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        Self(m)
    }

    pub(super) fn from_msts(v: &[f32; 12]) -> Self {
        Self([
            [v[0], v[1], v[2], 0.0],
            [v[3], v[4], v[5], 0.0],
            [v[6], v[7], v[8], 0.0],
            [v[9], v[10], v[11], 1.0],
        ])
    }

    /// Row-vector multiply: `p * (a * b) = (p * a) * b`, as in XNA.
    pub(super) fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..4).map(|k| a.0[i][k] * b.0[k][j]).sum();
            }
        }
        Mat4(out)
    }

    pub(super) fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        [
            p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
            p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
            p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
        ]
    }

    pub(super) fn normal(&self, n: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        let x = n[0] * m[0][0] + n[1] * m[1][0] + n[2] * m[2][0];
        let y = n[0] * m[0][1] + n[1] * m[1][1] + n[2] * m[2][1];
        let z = n[0] * m[0][2] + n[1] * m[1][2] + n[2] * m[2][2];
        let len = (x * x + y * y + z * z).sqrt();
        if len > 1e-8 && len.is_finite() {
            [x / len, y / len, z / len]
        } else {
            [0.0, 1.0, 0.0]
        }
    }

    /// Rotation quaternion (x, y, z, w) for the column-vector convention.
    pub(super) fn rotation_quat(&self) -> [f32; 4] {
        use bevy::math::{Mat4 as BMat4, Quat, Vec3 as BVec3, Vec4 as BVec4};
        let m = &self.0;
        // Local X, Y and Z map to matrix rows A, B and C with row vectors.
        let x = BVec3::new(m[0][0], m[0][1], m[0][2]).normalize_or_zero();
        let y = BVec3::new(m[1][0], m[1][1], m[1][2]).normalize_or_zero();
        let z = BVec3::new(m[2][0], m[2][1], m[2][2]).normalize_or_zero();
        if x == BVec3::ZERO || y == BVec3::ZERO || z == BVec3::ZERO {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let q = Quat::from_mat4(&BMat4::from_cols(
            x.extend(0.0),
            y.extend(0.0),
            z.extend(0.0),
            BVec4::W,
        ));
        [q.x, q.y, q.z, q.w]
    }
}

/// World matrix of every matrix block, following OpenRails
/// `SharedShape.GetMatrixProduct`: child local transform times parent world.
pub(super) fn world_matrices(matrices: &[Mat4], hierarchy: &[i32]) -> Vec<Mat4> {
    fn resolve(
        i: usize,
        matrices: &[Mat4],
        hierarchy: &[i32],
        memo: &mut Vec<Option<Mat4>>,
    ) -> Mat4 {
        if let Some(m) = memo[i] {
            return m;
        }
        let parent = hierarchy.get(i).copied().unwrap_or(-1);
        let m = if parent >= 0 && (parent as usize) < matrices.len() && parent as usize != i {
            let pm = resolve(parent as usize, matrices, hierarchy, memo);
            Mat4::mul(&matrices[i], &pm)
        } else {
            matrices[i]
        };
        memo[i] = Some(m);
        m
    }
    let mut memo = vec![None; matrices.len()];
    for i in 0..matrices.len() {
        resolve(i, matrices, hierarchy, &mut memo);
    }
    memo.into_iter()
        .map(|m| m.unwrap_or_else(Mat4::identity))
        .collect()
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

fn parse_i32_arg(text: &str) -> Option<i32> {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return i32::from_str_radix(hex, 16).ok();
    }
    t.parse::<i32>().ok()
}

/// Full structured text shapes use the same blocks as binary shapes. Read
/// matrices, hierarchy, vtx_states, prim_states and sub_objects and apply the
/// matrix chain to every primitive, as OpenRails `ShapeFile` does.
fn parse_text_structured_shape(root: &Node, name: &str) -> Result<ShapeData, String> {
    let positions = first_block(root, "points").map(triples).unwrap_or_default();
    if positions.is_empty() {
        return Err("no points block with vertex positions".to_string());
    }
    let normals = first_block(root, "normals")
        .map(triples)
        .unwrap_or_default();
    let uv_points = first_block(root, "uv_points")
        .map(pairs)
        .unwrap_or_default();

    let mut matrices: Vec<Mat4> = Vec::new();
    let mut matrix_names: Vec<Option<String>> = Vec::new();
    if let Some(block) = first_block(root, "matrices") {
        for child in &block.children {
            let nums: Vec<f32> = child
                .args
                .iter()
                .filter_map(|a| a.parse::<f32>().ok())
                .collect();
            if nums.len() < 12 {
                continue;
            }
            let mut v = [0.0f32; 12];
            v.copy_from_slice(&nums[..12]);
            matrices.push(Mat4::from_msts(&v));
            let label = child.name.trim();
            matrix_names.push(
                if label.is_empty() || label.eq_ignore_ascii_case("matrix") {
                    None
                } else {
                    Some(label.to_string())
                },
            );
        }
    }
    let mut hierarchy: Vec<i32> = Vec::new();
    if let Some(block) = first_block(root, "hierarchy") {
        let mut nums: Vec<i32> = block.args.iter().filter_map(|a| parse_i32_arg(a)).collect();
        if !nums.is_empty() && nums[0] >= 0 && nums[0] as usize == nums.len() - 1 {
            nums.remove(0);
        }
        hierarchy = nums;
    }
    let worlds = world_matrices(&matrices, &hierarchy);

    let mut images: Vec<String> = Vec::new();
    if let Some(block) = first_block(root, "images") {
        for child in &block.children {
            if child.name.eq_ignore_ascii_case("image") {
                if let Some(arg) = child.first_arg() {
                    images.push(arg.trim().trim_matches('"').to_string());
                }
            }
        }
        if images.is_empty() {
            for arg in block.args.iter().skip(1) {
                let arg = arg.trim().trim_matches('"');
                if !arg.is_empty() && arg.parse::<f32>().is_err() {
                    images.push(arg.to_string());
                }
            }
        }
    }
    if images.is_empty() {
        if let Some(block) = first_block(root, "image_names") {
            for arg in block.args.iter().skip(1) {
                images.push(arg.trim().trim_matches('"').to_string());
            }
        }
    }

    // tex_idxs points at textures; texture entries give the image index.
    let mut tex_to_image: Vec<usize> = Vec::new();
    for textures in all_blocks(root, "textures") {
        for texture in textures.children.iter().filter(|c| {
            c.name.eq_ignore_ascii_case("texture") || c.name.eq_ignore_ascii_case("texture_node")
        }) {
            let mut image = texture
                .args
                .first()
                .and_then(|a| parse_i32_arg(a))
                .map(|v| v.max(0) as usize);
            if image.is_none() {
                image = texture
                    .child("iImage")
                    .and_then(|n| n.numbers().first().copied())
                    .map(|v| v.max(0.0) as usize);
            }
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
            tex_to_image.push(image.unwrap_or(tex_to_image.len()));
        }
    }

    // Each vtx_state holds the matrix index of its sub-object.
    let mut vtx_matrices: Vec<i32> = Vec::new();
    for vtx_states in all_blocks(root, "vtx_states") {
        for state in vtx_states
            .children
            .iter()
            .filter(|c| c.name.eq_ignore_ascii_case("vtx_state"))
        {
            let matrix = state
                .args
                .get(1)
                .and_then(|a| parse_i32_arg(a))
                .unwrap_or(0);
            vtx_matrices.push(matrix);
        }
    }

    // Each prim_state gives the texture and its vertex state.
    let mut prim_states: Vec<(Option<usize>, usize)> = Vec::new();
    for prim_states_block in all_blocks(root, "prim_states") {
        for state in prim_states_block
            .children
            .iter()
            .filter(|c| c.name.eq_ignore_ascii_case("prim_state"))
        {
            let tex_idx = state
                .child("tex_idxs")
                .and_then(|t| counted(t).first().copied())
                .filter(|v| *v >= 0.0)
                .map(|v| v as usize);
            let material = tex_idx.map(|t| {
                if tex_to_image.is_empty() {
                    t
                } else {
                    tex_to_image.get(t).copied().unwrap_or(0)
                }
            });
            let ivtx = state
                .args
                .get(3)
                .and_then(|a| parse_i32_arg(a))
                .unwrap_or(0)
                .max(0) as usize;
            prim_states.push((material, ivtx));
        }
    }

    let mut out_positions: Vec<[f32; 3]> = Vec::new();
    let mut out_normals: Vec<[f32; 3]> = Vec::new();
    let mut out_uvs: Vec<[f32; 2]> = Vec::new();
    let mut out_indices: Vec<u32> = Vec::new();
    let mut out_materials: Vec<Option<usize>> = Vec::new();
    let mut out_tri_matrix: Vec<usize> = Vec::new();

    let sub_objects = first_block(root, "sub_objects");
    if let Some(sub_objects) = sub_objects {
        for sub in sub_objects
            .children
            .iter()
            .filter(|c| c.name.eq_ignore_ascii_case("sub_object"))
        {
            let mut vertices: Vec<(i32, i32, i32)> = Vec::new();
            if let Some(vertices_block) = sub.child("vertices") {
                for vertex in vertices_block
                    .children
                    .iter()
                    .filter(|c| c.name.eq_ignore_ascii_case("vertex"))
                {
                    let ipoint = vertex
                        .args
                        .get(1)
                        .and_then(|a| parse_i32_arg(a))
                        .unwrap_or(0);
                    let inormal = vertex
                        .args
                        .get(2)
                        .and_then(|a| parse_i32_arg(a))
                        .unwrap_or(0);
                    let uv = vertex
                        .child("vertex_uvs")
                        .and_then(|u| counted(u).first().copied())
                        .map(|v| v as i32)
                        .unwrap_or(0);
                    vertices.push((ipoint, inormal, uv));
                }
            }
            let mut primitives: Vec<(usize, Option<usize>, Vec<u32>)> = Vec::new();
            if let Some(prims) = sub.child("primitives") {
                let mut last_state = 0usize;
                for p in &prims.children {
                    if p.name.eq_ignore_ascii_case("prim_state_idx") {
                        last_state = p
                            .args
                            .first()
                            .and_then(|a| parse_i32_arg(a))
                            .unwrap_or(0)
                            .max(0) as usize;
                    } else if p.name.eq_ignore_ascii_case("indexed_trilist") {
                        let raw: Vec<f32> = if let Some(child) = p.child("vertex_idxs") {
                            counted(child)
                        } else {
                            counted(p).into_iter().skip(2).collect()
                        };
                        // Old text primitives carry tex_idxs inside the list.
                        let list_material = p
                            .child("tex_idxs")
                            .and_then(|t| counted(t).first().copied())
                            .filter(|v| *v >= 0.0)
                            .map(|v| {
                                let m = v as usize;
                                if tex_to_image.is_empty() {
                                    m
                                } else {
                                    tex_to_image.get(m).copied().unwrap_or(0)
                                }
                            });
                        let mut tris = Vec::new();
                        for value in raw {
                            if !value.is_finite() || value < 0.0 {
                                continue;
                            }
                            tris.push(value as usize as u32);
                        }
                        primitives.push((last_state, list_material, tris));
                    }
                }
            }
            for (state_index, list_material, raw) in primitives {
                if raw.len() < 3 {
                    continue;
                }
                let state = prim_states.get(state_index).copied();
                let material = state.and_then(|s| s.0).or(list_material);
                let ivtx = state.map(|s| s.1).unwrap_or(0);
                let matrix_index = vtx_matrices.get(ivtx).copied().unwrap_or(0).max(0) as usize;
                let world = worlds
                    .get(matrix_index)
                    .copied()
                    .unwrap_or_else(Mat4::identity);
                for tri in raw.chunks_exact(3) {
                    let mut tri_points = [[0.0f32; 3]; 3];
                    let mut tri_normals = [[0.0f32; 3]; 3];
                    let mut tri_uvs = [[0.0f32; 2]; 3];
                    let mut valid = true;
                    for (corner, raw_index) in tri.iter().enumerate() {
                        let Some(vertex) = vertices.get(*raw_index as usize) else {
                            valid = false;
                            break;
                        };
                        let Some(&point) = positions.get(vertex.0.max(0) as usize) else {
                            valid = false;
                            break;
                        };
                        tri_points[corner] = world.point(point);
                        tri_normals[corner] = normals
                            .get(vertex.1.max(0) as usize)
                            .map(|n| world.normal(*n))
                            .unwrap_or([0.0, 1.0, 0.0]);
                        tri_uvs[corner] = if vertex.2 >= 0 {
                            uv_points
                                .get(vertex.2 as usize)
                                .copied()
                                .unwrap_or([0.0, 0.0])
                        } else {
                            [0.0, 0.0]
                        };
                    }
                    if !valid {
                        continue;
                    }
                    for corner in 0..3 {
                        out_positions.push(tri_points[corner]);
                        out_normals.push(tri_normals[corner]);
                        out_uvs.push(tri_uvs[corner]);
                    }
                    let base = out_positions.len() as u32 - 3;
                    out_indices.extend_from_slice(&[base, base + 1, base + 2]);
                    out_materials.push(material);
                    out_tri_matrix.push(matrix_index.min(matrices.len().saturating_sub(1)));
                }
            }
        }
    }
    if out_indices.is_empty() {
        return Err("no triangles found in structured text shape".to_string());
    }
    Ok(ShapeData {
        name: name.to_string(),
        positions: out_positions,
        normals: out_normals,
        uvs: out_uvs,
        indices: out_indices,
        images,
        tri_material: out_materials,
        matrix_names,
        matrix_parents: hierarchy,
        matrix_translations: worlds
            .iter()
            .map(|w| [w.0[3][0], w.0[3][1], w.0[3][2]])
            .collect(),
        matrix_rotations: worlds.iter().map(|w| w.rotation_quat()).collect(),
        tri_matrix: out_tri_matrix,
    })
}

/// Parse the text of a shape file. `name` is used in messages.
pub fn parse_shape(text: &str, name: &str) -> Result<ShapeData, String> {
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: parse_text(text),
    };
    if first_block(&root, "lod_controls").is_some() && first_block(&root, "matrices").is_some() {
        if let Ok(shape) = parse_text_structured_shape(&root, name) {
            return Ok(shape);
        }
    }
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
        matrix_rotations: Vec::new(),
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
        let payload = crate::openrails::simisa::decompress_simisa(bytes)?;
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
    let Some(path) = find_shape_in(roots, shape_name) else {
        let missing = roots
            .first()
            .map(|root| root.join(shape_name))
            .unwrap_or_else(|| PathBuf::from(shape_name));
        crate::content::missing_resource(
            "Shapes",
            missing,
            &format!(
                "shape file {shape_name} not found; caller uses a box or placeholder fallback"
            ),
        );
        return Err(format!("shape file {shape_name} not found"));
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            crate::content::missing_resource(
                "Shapes",
                &path,
                &format!(
                    "cannot read shape file ({error}); caller uses a box or placeholder fallback"
                ),
            );
            return Err(format!("cannot read {}: {error}", path.display()));
        }
    };
    parse_shape_bytes(&bytes, shape_name)
}

#[path = "ace.rs"]
mod ace;
#[path = "binary.rs"]
mod binary;
#[path = "png.rs"]
mod png;
#[path = "texfind.rs"]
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
