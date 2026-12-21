use super::*;

// --- Binary SIMISA shapes ---------------------------------------------------

// Token IDs from Open Rails `TokenID.cs` (enum order, starting at 0).
const TOK_POINT: u16 = 2;
const TOK_VECTOR: u16 = 3;
const TOK_NORMALS: u16 = 5;
const TOK_POINTS: u16 = 7;
const TOK_UV_POINTS: u16 = 9;
const TOK_IMAGE: u16 = 13;
const TOK_IMAGES: u16 = 14;
const TOK_TEXTURE: u16 = 15;
const TOK_TEXTURES: u16 = 16;
const TOK_LOD_CONTROLS: u16 = 31;
const TOK_LOD_CONTROL: u16 = 32;
const TOK_DISTANCE_LEVELS: u16 = 36;
const TOK_DISTANCE_LEVEL: u16 = 37;
const TOK_SUB_OBJECTS: u16 = 38;
const TOK_SUB_OBJECT: u16 = 39;
const TOK_SUB_OBJECT_HEADER: u16 = 40;
const TOK_GEOMETRY_INFO: u16 = 41;
const TOK_GEOMETRY_NODES: u16 = 42;
const TOK_GEOMETRY_NODE: u16 = 43;
const TOK_GEOMETRY_NODE_MAP: u16 = 44;
const TOK_VTX_STATE: u16 = 46;
const TOK_VTX_STATES: u16 = 47;
const TOK_VERTEX: u16 = 48;
const TOK_VERTEX_UVS: u16 = 49;
const TOK_VERTICES: u16 = 50;
const TOK_PRIMITIVES: u16 = 53;
const TOK_PRIM_STATE: u16 = 54;
const TOK_PRIM_STATES: u16 = 55;
const TOK_PRIM_STATE_IDX: u16 = 56;
const TOK_INDEXED_TRILIST: u16 = 60;
const TOK_TEX_IDXS: u16 = 61;
const TOK_VERTEX_IDXS: u16 = 63;
const TOK_MATRIX: u16 = 65;
const TOK_MATRICES: u16 = 66;
const TOK_HIERARCHY: u16 = 67;
const TOK_SHAPE: u16 = 71;
const TOK_DISTANCE_LEVEL_HEADER_T: u16 = 34;
const TOK_DLEVEL_SELECTION: u16 = 35;

fn utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// One block of a binary SIMISA file: token id, optional label, body bytes.
struct BinBlock<'a> {
    id: u16,
    #[allow(dead_code)]
    label: String,
    body: &'a [u8],
    /// Full block size on disk (header, label byte, label and body).
    wire_len: usize,
}

/// Reader for a byte range of a binary SIMISA file. `offset` is 0 for shapes
/// and trains, 300 for world files.
struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
    offset: u16,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8], offset: u16) -> Self {
        Self {
            data,
            pos: 0,
            offset,
        }
    }

    fn read_block(&mut self) -> Result<BinBlock<'a>, String> {
        if self.pos + 8 > self.data.len() {
            return Err(format!(
                "binary block header at byte {} is past the end of the data",
                self.pos
            ));
        }
        let block_start = self.pos;
        let raw_id = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        let id = raw_id.wrapping_add(self.offset);
        let record = u32::from_le_bytes([
            self.data[self.pos + 4],
            self.data[self.pos + 5],
            self.data[self.pos + 6],
            self.data[self.pos + 7],
        ]) as usize;
        let start = self.pos + 8;
        let end = start
            .checked_add(record)
            .ok_or_else(|| "binary block length overflows".to_string())?;
        if end > self.data.len() {
            return Err(format!(
                "binary block {id} at byte {} runs past the end of the data",
                self.pos
            ));
        }
        if start >= end {
            return Err(format!("binary block {id} has no label byte"));
        }
        let label_len = self.data[start] as usize;
        let body_start = start + 1 + label_len * 2;
        if body_start > end {
            return Err(format!(
                "binary block {id} label of {label_len} chars is too long"
            ));
        }
        let label = utf16le(&self.data[start + 1..body_start]);
        let body = &self.data[body_start..end];
        self.pos = end;
        Ok(BinBlock {
            id,
            label,
            body,
            wire_len: end - block_start,
        })
    }

    fn blocks(&mut self) -> Result<Vec<BinBlock<'a>>, String> {
        let mut out = Vec::new();
        while self.pos < self.data.len() {
            out.push(self.read_block()?);
        }
        Ok(out)
    }
}

/// Cursor over the scalar body of a binary block.
struct Body<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Body<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.data.len() {
            return Err(format!(
                "binary field of {n} bytes at byte {} is past the end of its block",
                self.pos
            ));
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i32(&mut self) -> Result<i32, String> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32, String> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// SBR ReadString: a 16-bit character count, then UTF-16LE characters.
    fn string(&mut self) -> Result<String, String> {
        let count = self.u16()? as usize;
        let bytes = self.take(count * 2)?;
        Ok(utf16le(bytes))
    }

    fn remaining(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }
}

fn read_points_like(block: &BinBlock, offset: u16, item: u16) -> Result<Vec<[f32; 3]>, String> {
    let mut reader = BinReader::new(block.body, offset);
    let mut b = Body::new(block.body);
    let count = b.i32()?;
    if count < 0 || count > 5_000_000 {
        return Err(format!("binary shape point count {count} is not valid"));
    }
    // Skip the count value, then read the item sub-blocks.
    reader.pos = 4;
    let items = reader.blocks()?;
    if items.len() < count as usize {
        return Err(format!(
            "binary shape lists {count} points but has {} sub-blocks",
            items.len()
        ));
    }
    let mut out = Vec::with_capacity(count as usize);
    for item_block in items.iter().take(count as usize) {
        if item_block.id != item && item_block.id != 0 {
            // Some files carry extra tokens; keep decoding the first three floats.
        }
        let mut item_body = Body::new(item_block.body);
        out.push([item_body.f32()?, item_body.f32()?, item_body.f32()?]);
    }
    Ok(out)
}

fn read_int_list(block: &BinBlock) -> Result<Vec<i32>, String> {
    let mut body = Body::new(block.body);
    let count = body.i32()?;
    if count < 0 || count > 5_000_000 {
        return Err(format!("binary shape list count {count} is not valid"));
    }
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        out.push(body.i32()?);
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Mat4([[f32; 4]; 4]);

impl Mat4 {
    fn identity() -> Self {
        let mut m = [[0.0f32; 4]; 4];
        for (i, row) in m.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        Self(m)
    }

    /// MSTS matrix values: rows A, B, C and translation row D.
    fn from_msts(v: &[f32; 12]) -> Self {
        Self([
            [v[0], v[1], v[2], 0.0],
            [v[3], v[4], v[5], 0.0],
            [v[6], v[7], v[8], 0.0],
            [v[9], v[10], v[11], 1.0],
        ])
    }

    /// Row-vector multiply: `p * (a * b) = (p * a) * b`, as in XNA.
    fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..4).map(|k| a.0[i][k] * b.0[k][j]).sum();
            }
        }
        Mat4(out)
    }

    fn point(&self, p: [f32; 3]) -> [f32; 3] {
        let m = &self.0;
        [
            p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
            p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
            p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
        ]
    }

    fn normal(&self, n: [f32; 3]) -> [f32; 3] {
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
}

fn world_matrices(matrices: &[Mat4], hierarchy: &[i32]) -> Vec<Mat4> {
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

#[derive(Debug, Clone, Copy)]
struct PrimState {
    texture: Option<usize>,
    vtx_state: i32,
}

pub(super) fn parse_binary_shape(
    data: &[u8],
    name: &str,
    offset: u16,
) -> Result<ShapeData, String> {
    let mut top = BinReader::new(data, offset);
    let root = top.read_block()?;
    if root.id != TOK_SHAPE {
        return Err(format!(
            "binary shape starts with block {} instead of shape ({TOK_SHAPE})",
            root.id
        ));
    }
    let mut points: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uv_points: Vec<[f32; 2]> = Vec::new();
    let mut matrices: Vec<Mat4> = Vec::new();
    let mut matrix_names: Vec<Option<String>> = Vec::new();
    let mut images: Vec<String> = Vec::new();
    let mut textures: Vec<usize> = Vec::new();
    let mut prim_states: Vec<PrimState> = Vec::new();
    let mut vtx_matrices: Vec<i32> = Vec::new();
    let mut lod_controls: Option<BinBlock> = None;

    let mut children = BinReader::new(root.body, offset);
    while children.pos < root.body.len() {
        let child = children.read_block()?;
        match child.id {
            TOK_POINTS => points = read_points_like(&child, offset, TOK_POINT)?,
            TOK_NORMALS => normals = read_points_like(&child, offset, TOK_VECTOR)?,
            TOK_UV_POINTS => {
                let mut r = BinReader::new(child.body, offset);
                let count = Body::new(child.body).i32()?;
                r.pos = 4;
                for item in r.blocks()?.into_iter().take(count.max(0) as usize) {
                    let mut b = Body::new(item.body);
                    uv_points.push([b.f32()?, b.f32()?]);
                }
            }
            TOK_MATRICES => {
                let mut r = BinReader::new(child.body, offset);
                r.pos = 4;
                for item in r.blocks()? {
                    if item.id != TOK_MATRIX {
                        continue;
                    }
                    let mut b = Body::new(item.body);
                    let mut v = [0.0f32; 12];
                    for value in &mut v {
                        *value = b.f32()?;
                    }
                    matrices.push(Mat4::from_msts(&v));
                    let name = item.label.trim();
                    matrix_names.push(if name.is_empty() {
                        None
                    } else {
                        Some(name.to_string())
                    });
                }
            }
            TOK_IMAGES => {
                let mut r = BinReader::new(child.body, offset);
                r.pos = 4;
                for item in r.blocks()? {
                    if item.id == TOK_IMAGE || item.id == 0 {
                        images.push(Body::new(item.body).string()?);
                    }
                }
            }
            TOK_TEXTURES => {
                let mut r = BinReader::new(child.body, offset);
                r.pos = 4;
                for item in r.blocks()? {
                    if item.id != TOK_TEXTURE {
                        continue;
                    }
                    let mut b = Body::new(item.body);
                    let image = b.i32()?.max(0) as usize;
                    textures.push(image);
                }
            }
            TOK_PRIM_STATES => {
                let mut r = BinReader::new(child.body, offset);
                r.pos = 4;
                for item in r.blocks()? {
                    if item.id != TOK_PRIM_STATE {
                        continue;
                    }
                    let mut b = Body::new(item.body);
                    let _flags = b.u32()?;
                    let _shader = b.i32()?;
                    // sub-block tex_idxs follows the two scalars.
                    let mut rb = BinReader::new(b.remaining(), offset);
                    let tex_block = rb.read_block()?;
                    let tex_idxs = if tex_block.id == TOK_TEX_IDXS {
                        read_int_list(&tex_block)?
                    } else {
                        Vec::new()
                    };
                    let consumed = (4 + 4 + tex_block.wire_len).min(item.body.len());
                    let mut rest = Body::new(&item.body[consumed..]);
                    let _zbias = rest.f32()?;
                    let vtx_state = rest.i32()?;
                    let _alphatest = rest.i32().unwrap_or(0);
                    let _lightcfg = rest.i32().unwrap_or(0);
                    let _zbuf = rest.i32().unwrap_or(1);
                    prim_states.push(PrimState {
                        texture: tex_idxs
                            .first()
                            .copied()
                            .filter(|t| *t >= 0)
                            .map(|t| t as usize),
                        vtx_state,
                    });
                }
            }
            TOK_VTX_STATES => {
                let mut r = BinReader::new(child.body, offset);
                r.pos = 4;
                for item in r.blocks()? {
                    if item.id != TOK_VTX_STATE {
                        continue;
                    }
                    let mut b = Body::new(item.body);
                    let _flags = b.u32()?;
                    vtx_matrices.push(b.i32()?);
                }
            }
            TOK_LOD_CONTROLS => lod_controls = Some(child),
            _ => {}
        }
    }
    if points.is_empty() {
        return Err("binary shape has no points block".to_string());
    }
    let Some(lod_controls) = lod_controls else {
        return Err("binary shape has no lod_controls block".to_string());
    };

    // lod_controls -> first lod_control -> distance_levels -> first level.
    let mut lod_r = BinReader::new(lod_controls.body, offset);
    lod_r.pos = 4;
    let mut distance_levels: Option<BinBlock> = None;
    let first_lod = lod_r
        .blocks()?
        .into_iter()
        .find(|b| b.id == TOK_LOD_CONTROL);
    if let Some(lod) = first_lod {
        let mut r = BinReader::new(lod.body, offset);
        while r.pos < lod.body.len() {
            let b = r.read_block()?;
            if b.id == TOK_DISTANCE_LEVELS {
                distance_levels = Some(b);
                break;
            }
        }
    }
    let Some(distance_levels) = distance_levels else {
        return Err("binary shape has no distance_levels block".to_string());
    };
    let mut dl_r = BinReader::new(distance_levels.body, offset);
    dl_r.pos = 4;
    let Some(level) = dl_r
        .blocks()?
        .into_iter()
        .find(|b| b.id == TOK_DISTANCE_LEVEL)
    else {
        return Err("binary shape has no distance level".to_string());
    };
    let mut hierarchy: Vec<i32> = Vec::new();
    let mut sub_objects: Option<BinBlock> = None;
    {
        let mut r = BinReader::new(level.body, offset);
        while r.pos < level.body.len() {
            let b = r.read_block()?;
            match b.id {
                TOK_DISTANCE_LEVEL_HEADER_T => {
                    let mut hr = BinReader::new(b.body, offset);
                    while hr.pos < b.body.len() {
                        let hb = hr.read_block()?;
                        if hb.id == TOK_HIERARCHY {
                            hierarchy = read_int_list(&hb)?;
                        } else if hb.id == TOK_DLEVEL_SELECTION {
                            // selection distance, not needed
                        }
                    }
                }
                TOK_SUB_OBJECTS => sub_objects = Some(b),
                _ => {}
            }
        }
    }
    let Some(sub_objects) = sub_objects else {
        return Err("binary shape has no sub_objects block".to_string());
    };

    let worlds = world_matrices(&matrices, &hierarchy);
    let mut out_positions: Vec<[f32; 3]> = Vec::new();
    let mut out_normals: Vec<[f32; 3]> = Vec::new();
    let mut out_uvs: Vec<[f32; 2]> = Vec::new();
    let mut out_indices: Vec<u32> = Vec::new();
    let mut out_materials: Vec<Option<usize>> = Vec::new();
    let mut out_tri_matrix: Vec<usize> = Vec::new();

    let mut so_r = BinReader::new(sub_objects.body, offset);
    so_r.pos = 4;
    for sub in so_r
        .blocks()?
        .into_iter()
        .filter(|b| b.id == TOK_SUB_OBJECT)
    {
        // Sub-object children: header, vertices, vertex_sets, primitives.
        let mut vertices: Vec<(i32, i32, i32)> = Vec::new();
        let mut primitives: Vec<(i32, Vec<[i32; 3]>)> = Vec::new();
        let mut r = BinReader::new(sub.body, offset);
        while r.pos < sub.body.len() {
            let b = r.read_block()?;
            match b.id {
                TOK_VERTICES => {
                    let count = Body::new(b.body).i32()?.max(0) as usize;
                    let mut vr = BinReader::new(b.body, offset);
                    vr.pos = 4;
                    for v in vr.blocks()?.into_iter().take(count) {
                        if v.id != TOK_VERTEX && v.id != 0 {
                            continue;
                        }
                        let mut vb = Body::new(v.body);
                        let _flags = vb.u32()?;
                        let ipoint = vb.i32()?;
                        let inormal = vb.i32()?;
                        let _c1 = vb.u32().unwrap_or(0);
                        let _c2 = vb.u32().unwrap_or(0);
                        // vertex_uvs sub-block follows the 20 scalar bytes.
                        let mut uv_index = 0i32;
                        if vb.pos < v.body.len() {
                            let mut vbr = BinReader::new(&v.body[vb.pos..], offset);
                            while vbr.pos < v.body.len().saturating_sub(vb.pos) {
                                let ub = vbr.read_block()?;
                                if ub.id == TOK_VERTEX_UVS {
                                    let list = read_int_list(&ub)?;
                                    uv_index = list.first().copied().unwrap_or(0);
                                    break;
                                }
                            }
                        }
                        vertices.push((ipoint, inormal, uv_index));
                    }
                }
                TOK_PRIMITIVES => {
                    let mut pr = BinReader::new(b.body, offset);
                    pr.pos = 4;
                    let mut last_state = 0i32;
                    for p in pr.blocks()? {
                        match p.id {
                            TOK_PRIM_STATE_IDX => {
                                last_state = Body::new(p.body).i32().unwrap_or(0);
                            }
                            TOK_INDEXED_TRILIST => {
                                let mut tr = BinReader::new(p.body, offset);
                                let mut tris: Vec<[i32; 3]> = Vec::new();
                                while tr.pos < p.body.len() {
                                    let tb = tr.read_block()?;
                                    if tb.id == TOK_VERTEX_IDXS {
                                        let raw = read_int_list(&tb)?;
                                        for chunk in raw.chunks_exact(3) {
                                            tris.push([chunk[0], chunk[1], chunk[2]]);
                                        }
                                    }
                                }
                                primitives.push((last_state, tris));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        for (state_index, tris) in primitives {
            if tris.is_empty() {
                continue;
            }
            let state = prim_states
                .get(state_index.max(0) as usize)
                .copied()
                .or_else(|| prim_states.first().copied())
                .unwrap_or(PrimState {
                    texture: None,
                    vtx_state: 0,
                });
            let matrix_index = vtx_matrices
                .get(state.vtx_state.max(0) as usize)
                .copied()
                .unwrap_or(0)
                .max(0) as usize;
            let world = worlds
                .get(matrix_index)
                .copied()
                .unwrap_or_else(Mat4::identity);
            let material: Option<usize> = state
                .texture
                .and_then(|t| textures.get(t).copied())
                .and_then(|img| {
                    if images.is_empty() {
                        None
                    } else {
                        Some(img.min(images.len().saturating_sub(1)))
                    }
                });
            for tri in tris {
                let mut tri_points = [[0.0f32; 3]; 3];
                let mut valid = true;
                for (corner, raw_index) in tri.iter().enumerate() {
                    let Some(vertex) = vertices.get(*raw_index as usize) else {
                        valid = false;
                        break;
                    };
                    if *raw_index < 0 {
                        valid = false;
                        break;
                    }
                    let Some(&point) = points.get(vertex.0 as usize) else {
                        valid = false;
                        break;
                    };
                    tri_points[corner] = world.point(point);
                }
                if !valid {
                    continue;
                }
                // Face normal as a fallback when the vertex normal is missing.
                let face = {
                    let a = tri_points[0];
                    let b = tri_points[1];
                    let c = tri_points[2];
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let n = [
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ];
                    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if len > 1e-12 && len.is_finite() {
                        [n[0] / len, n[1] / len, n[2] / len]
                    } else {
                        [0.0, 1.0, 0.0]
                    }
                };
                for (corner, raw_index) in tri.iter().enumerate() {
                    let vertex = &vertices[*raw_index as usize];
                    let base_index = out_positions.len() as u32;
                    out_positions.push(tri_points[corner]);
                    let normal = normals
                        .get(vertex.1 as usize)
                        .map(|n| world.normal(*n))
                        .unwrap_or(face);
                    out_normals.push(normal);
                    let uv = if vertex.2 >= 0 {
                        uv_points
                            .get(vertex.2 as usize)
                            .copied()
                            .unwrap_or([0.0, 0.0])
                    } else {
                        [0.0, 0.0]
                    };
                    out_uvs.push(uv);
                    let _ = base_index;
                }
                out_indices.extend_from_slice(&[
                    out_positions.len() as u32 - 3,
                    out_positions.len() as u32 - 2,
                    out_positions.len() as u32 - 1,
                ]);
                out_materials.push(material);
                out_tri_matrix.push(matrix_index.min(matrices.len().saturating_sub(1)));
            }
        }
    }
    if out_indices.is_empty() {
        return Err("binary shape has no triangles".to_string());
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
        tri_matrix: out_tri_matrix,
    })
}
