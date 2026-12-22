//! Chunk mesh building for the Open World world builder.
//!
//! Everything here is pure geometry: terrain, ballast, sleepers, rails,
//! catenary masts and wires, station platforms, buildings with roofs, roads,
//! water, and trees. Output is a few vertex-coloured mesh buffers in the
//! local track frame (x east, y up, z north, origin at the route start).

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::corridor::{AreaKind, RoadKind, TreeKind, WaterKind};
use super::dem::DemCache;
use super::route_build::{Alignment, from_local};
use super::world::{
    BALLAST_DEPTH_M, BALLAST_HALF_W, CONTACT_WIRE_HEIGHT_M, MESSENGER_WIRE_HEIGHT_M, OwFeatures,
    RAIL_HALF_SPACING_M, SLEEPER_LEN_M, SLEEPER_SPACING_M, TERRAIN_HALF_WIDTH_M,
};
use crate::route::TrackPath;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MatKind {
    Matte,
    Steel,
    Water,
}

/// Linear RGBA vertex colour from sRGB components.
pub fn linear(colour: [f32; 3]) -> [f32; 4] {
    let c = Color::srgb(colour[0], colour[1], colour[2]).to_linear();
    [c.red, c.green, c.blue, 1.0]
}

pub fn hash01(ix: i32, iz: i32, seed: u32) -> f32 {
    let mut h =
        (ix as u32).wrapping_mul(0x9E37_79B1) ^ (iz as u32).wrapping_mul(0x85EB_CA77) ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

/// Accumulates vertices and triangles for one material, with per-vertex
/// colour so one material covers many surfaces in the first world build.
#[derive(Default)]
pub struct MeshBuf {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl MeshBuf {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn vertex(&mut self, pos: Vec3, normal: Vec3, colour: [f32; 4]) -> u32 {
        let i = self.positions.len() as u32;
        self.positions.push([pos.x, pos.y, pos.z]);
        self.normals.push([normal.x, normal.y, normal.z]);
        self.colors.push(colour);
        i
    }

    /// Add a triangle with a flat normal computed from the winding.
    pub fn triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, colour: [f32; 4]) {
        let n = (b - a).cross(c - a);
        if n.length_squared() < 1e-12 {
            return;
        }
        let n = n.normalize();
        let i = self.vertex(a, n, colour);
        self.vertex(b, n, colour);
        self.vertex(c, n, colour);
        self.indices.extend_from_slice(&[i, i + 1, i + 2]);
    }

    /// Add a quad (a, b, c, d in counter-clockwise order seen from outside).
    pub fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, colour: [f32; 4]) {
        let n = (b - a).cross(c - a);
        if n.length_squared() < 1e-12 {
            return;
        }
        let n = n.normalize();
        let i = self.vertex(a, n, colour);
        self.vertex(b, n, colour);
        self.vertex(c, n, colour);
        self.vertex(d, n, colour);
        self.indices
            .extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    }

    /// Add a quad with both sides drawn.
    pub fn quad_two_sided(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, colour: [f32; 4]) {
        self.quad(a, b, c, d, colour);
        self.quad(d, c, b, a, colour);
    }

    /// Box given centre, half extents and a track heading (radians). Local
    /// x runs along the track's right vector, local z along its forward.
    pub fn box_yaw(&mut self, centre: Vec3, half: Vec3, yaw: f32, colour: [f32; 4]) {
        let (s, c) = yaw.sin_cos();
        let rot = |x: f32, y: f32, z: f32| -> Vec3 {
            Vec3::new(
                centre.x - x * c + z * s,
                centre.y + y,
                centre.z + x * s + z * c,
            )
        };
        let (hx, hy, hz) = (half.x, half.y, half.z);
        let p = [
            rot(-hx, -hy, -hz),
            rot(hx, -hy, -hz),
            rot(hx, -hy, hz),
            rot(-hx, -hy, hz),
            rot(-hx, hy, -hz),
            rot(hx, hy, -hz),
            rot(hx, hy, hz),
            rot(-hx, hy, hz),
        ];
        self.quad(p[7], p[6], p[5], p[4], colour); // top
        self.quad(p[0], p[1], p[2], p[3], colour); // bottom
        self.quad(p[3], p[2], p[6], p[7], colour); // +z
        self.quad(p[1], p[0], p[4], p[5], colour); // -z
        self.quad(p[2], p[1], p[5], p[6], colour); // +x
        self.quad(p[0], p[3], p[7], p[4], colour); // -x
    }

    pub fn into_mesh(self) -> Option<Mesh> {
        if self.indices.is_empty() {
            return None;
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(Indices::U32(self.indices));
        Some(mesh)
    }
}

/// Ear clipping triangulation of a simple polygon given in local metres.
/// Returns triangles as indices into `poly`.
pub fn triangulate(poly: &[Vec2]) -> Vec<[u32; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let area: f32 = (0..n)
        .map(|i| {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            a.x * b.y - b.x * a.y
        })
        .sum();
    let mut idx: Vec<usize> = (0..n).collect();
    if area < 0.0 {
        idx.reverse();
    }
    let cross = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
    let inside = |p: Vec2, a: Vec2, b: Vec2, c: Vec2| {
        cross(a, b, p) >= -1e-6 && cross(b, c, p) >= -1e-6 && cross(c, a, p) >= -1e-6
    };
    let mut tris = Vec::with_capacity(n.saturating_sub(2));
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n + 16 {
        guard += 1;
        let m = idx.len();
        let mut cut = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            if cross(a, b, c) <= 1e-7 {
                continue;
            }
            let mut ear = true;
            for &j in &idx {
                if j == ia || j == ib || j == ic {
                    continue;
                }
                if inside(poly[j], a, b, c) {
                    ear = false;
                    break;
                }
            }
            if ear {
                tris.push([ia as u32, ib as u32, ic as u32]);
                idx.remove(i);
                cut = true;
                break;
            }
        }
        if !cut {
            break;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0] as u32, idx[1] as u32, idx[2] as u32]);
    }
    tris
}

/// True when a point lies inside a polygon (ray casting).
pub fn point_in_poly(p: Vec2, poly: &[Vec2]) -> bool {
    let n = poly.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn centroid(points: &[Vec2]) -> Vec2 {
    if points.is_empty() {
        return Vec2::ZERO;
    }
    let mut c = Vec2::ZERO;
    for p in points {
        c += *p;
    }
    c / points.len() as f32
}

fn nearest_s(alignment: &Alignment, p: Vec2) -> f32 {
    let mut best = (f32::INFINITY, 0.0f32);
    for sm in &alignment.samples {
        let d = sm.local.distance_squared(p);
        if d < best.0 {
            best = (d, sm.s_m);
        }
    }
    best.1
}

fn terrain_height(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> f32 {
    let ll = from_local(alignment.origin, p);
    dem.height(ll.lat, ll.lon)
        .map(|h| h - alignment.base_elev_m)
        .unwrap_or(0.0)
}

/// Shift from the alignment-local frame to the track sample frame near `s`.
/// Both frames share the same axes; the track path is baked in f32 and can
/// differ from the alignment by a few centimetres over long routes.
fn frame_shift(alignment: &Alignment, track: &TrackPath, s: f32) -> Vec2 {
    let s = s.clamp(0.0, alignment.length_m);
    let smp = track.sample(s);
    let (c_loc, _) = alignment.local_at(s);
    Vec2::new(smp.position.x - c_loc.x, smp.position.z - c_loc.y)
}

fn area_colour(kind: AreaKind, base: [f32; 3]) -> [f32; 3] {
    match kind {
        AreaKind::Wood => [0.15, 0.25, 0.11],
        AreaKind::Scrub => [0.31, 0.36, 0.19],
        AreaKind::Grass => [0.33, 0.45, 0.21],
        AreaKind::Farmland => [0.42, 0.43, 0.25],
        AreaKind::Residential => [0.35, 0.39, 0.27],
        AreaKind::Industrial => [0.40, 0.41, 0.41],
        AreaKind::Park => [0.28, 0.42, 0.20],
        AreaKind::Wetland => [0.27, 0.35, 0.25],
        AreaKind::Heath => [0.39, 0.35, 0.22],
        AreaKind::Orchard => [0.32, 0.42, 0.21],
        AreaKind::Cemetery => [0.29, 0.37, 0.25],
        AreaKind::Other => base,
    }
}

fn wall_colour(kind: &str, h: f32) -> [f32; 3] {
    let base = match kind {
        "house" | "detached" | "semidetached_house" | "bungalow" | "terrace" | "farmhouse"
        | "residential" => [0.74, 0.67, 0.57],
        "apartments" | "dormitory" => [0.62, 0.59, 0.55],
        "station" | "train_station" | "transportation" => [0.70, 0.60, 0.46],
        "church" | "cathedral" | "chapel" => [0.60, 0.59, 0.55],
        "industrial" | "warehouse" | "factory" | "hangar" => [0.55, 0.58, 0.60],
        "commercial" | "retail" | "office" | "supermarket" => [0.58, 0.62, 0.66],
        "school" | "university" | "college" | "hospital" => [0.68, 0.62, 0.52],
        "garage" | "garages" | "shed" | "hut" | "roof" | "carport" => [0.48, 0.44, 0.38],
        "greenhouse" | "glasshouse" => [0.75, 0.82, 0.82],
        _ => [0.66, 0.62, 0.56],
    };
    let v = 0.92 + (hash01((h * 10.0) as i32, 7, 3) - 0.5) * 0.14;
    [base[0] * v, base[1] * v, base[2] * v]
}

fn roof_colour(seed: i32) -> [f32; 3] {
    if hash01(seed, 11, 5) > 0.78 {
        [0.46, 0.24, 0.17]
    } else {
        [0.20, 0.21, 0.24]
    }
}

fn add_tree(buf: &mut MeshBuf, pos: Vec2, ground: f32, height: f32, kind: TreeKind, seed: i32) {
    let (canopy, base_r, trunk_top, tip, mid): ([f32; 3], f32, f32, f32, f32) = match kind {
        TreeKind::Conifer => (
            [0.09, 0.22, 0.13],
            height * 0.20,
            height * 0.16,
            height * 1.0,
            height * 0.45,
        ),
        TreeKind::Broadleaf => (
            [0.17, 0.33, 0.13],
            height * 0.30,
            height * 0.34,
            height * 1.0,
            height * 0.62,
        ),
        TreeKind::Unknown => (
            [0.14, 0.28, 0.13],
            height * 0.25,
            height * 0.25,
            height * 1.0,
            height * 0.55,
        ),
    };
    let v = 0.86 + hash01(seed, 3, 9) * 0.28;
    let colour = linear([canopy[0] * v, canopy[1] * v, canopy[2] * v]);
    let centre = Vec3::new(pos.x, ground, pos.y);
    buf.box_yaw(
        centre + Vec3::Y * (trunk_top * 0.5),
        Vec3::new(height * 0.028, trunk_top * 0.5, height * 0.028),
        hash01(seed, 5, 1) * 3.0,
        linear([0.24, 0.18, 0.13]),
    );
    let sides = 6usize;
    let apex = centre + Vec3::Y * tip;
    let ring = |y: f32, r: f32| -> Vec<Vec3> {
        (0..sides)
            .map(|k| {
                let a = k as f32 / sides as f32 * std::f32::consts::TAU + seed as f32 * 0.7;
                centre + Vec3::new(a.cos() * r, y, a.sin() * r)
            })
            .collect()
    };
    match kind {
        TreeKind::Conifer => {
            for (lo_y, lo_r, hi_y, hi_r) in [
                (trunk_top, base_r, mid + height * 0.18, base_r * 0.55),
                (mid, base_r * 0.62, tip, 0.02),
            ] {
                let lo = ring(lo_y, lo_r);
                let hi = ring(hi_y, hi_r);
                for k in 0..sides {
                    let n = (k + 1) % sides;
                    buf.quad_two_sided(lo[k], lo[n], hi[n], hi[k], colour);
                }
            }
        }
        _ => {
            let lo = ring(trunk_top, base_r * 0.72);
            let wide = ring(mid, base_r);
            let top = ring(tip - height * 0.08, base_r * 0.30);
            for k in 0..sides {
                let n = (k + 1) % sides;
                buf.quad_two_sided(lo[k], lo[n], wide[n], wide[k], colour);
                buf.quad_two_sided(wide[k], wide[n], top[n], top[k], colour);
                buf.triangle(top[k], top[n], apex - Vec3::Y * height * 0.02, colour);
            }
        }
    }
}

/// Build all mesh buffers of one chunk between `s0` and `s1` metres along
/// the route. Returns one buffer per material in use.
pub fn build_chunk_meshes(
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) -> Vec<(MatKind, MeshBuf)> {
    let mut matte = MeshBuf::default();
    let mut steel = MeshBuf::default();
    let mut water = MeshBuf::default();
    let in_chunk = |s: f32, radius: f32| s + radius >= s0 - 1.0 && s - radius <= s1 + 1.0;

    // --- Terrain -----------------------------------------------------------
    let cols = (((s1 - s0) / 12.5).ceil() as usize).max(1) + 1;
    let rows = ((2.0 * TERRAIN_HALF_WIDTH_M) / 12.5).ceil() as usize + 1;
    let mut grid: Vec<Vec3> = Vec::with_capacity(cols * rows);
    let mut colours: Vec<[f32; 4]> = Vec::with_capacity(cols * rows);
    for c in 0..cols {
        let s = s0 + (s1 - s0) * c as f32 / (cols - 1) as f32;
        let smp = track.sample(s);
        let right = smp.right();
        for r in 0..rows {
            let off =
                -TERRAIN_HALF_WIDTH_M + 2.0 * TERRAIN_HALF_WIDTH_M * r as f32 / (rows - 1) as f32;
            let x = smp.position.x + right.x * off;
            let z = smp.position.z + right.z * off;
            let mut y = terrain_height(alignment, dem, Vec2::new(x, z));
            let rail_bottom = smp.position.y - BALLAST_DEPTH_M - 0.55;
            let blend = (off.abs() / 16.0).clamp(0.0, 1.0);
            let blend = blend * blend * (3.0 - 2.0 * blend);
            y = rail_bottom + (y - rail_bottom) * blend;
            grid.push(Vec3::new(x, y, z));
            let v = 0.88 + hash01((x * 0.07) as i32, (z * 0.07) as i32, 17) * 0.24;
            let mut col = [0.33 * v, 0.44 * v, 0.21 * v];
            let p = Vec2::new(x, z);
            for area in &features.areas {
                if p.x >= area.bbox.0
                    && p.x <= area.bbox.2
                    && p.y >= area.bbox.1
                    && p.y <= area.bbox.3
                    && point_in_poly(p, &area.outline)
                {
                    let a = area_colour(area.kind, [0.33, 0.44, 0.21]);
                    col = [a[0] * v, a[1] * v, a[2] * v];
                }
            }
            colours.push(linear(col));
        }
    }
    for c in 0..cols {
        for r in 0..rows {
            let i = c * rows + r;
            let left = grid[c.saturating_sub(1) * rows + r];
            let right_n = grid[(c + 1).min(cols - 1) * rows + r];
            let down = grid[c * rows + r.saturating_sub(1)];
            let up = grid[c * rows + (r + 1).min(rows - 1)];
            let a = right_n - left;
            let b = up - down;
            let mut n = b.cross(a).normalize_or_zero();
            if n.y < 0.0 {
                n = -n;
            }
            let vi = matte.vertex(grid[i], n, colours[i]);
            debug_assert_eq!(vi as usize, i);
        }
    }
    for c in 0..cols - 1 {
        for r in 0..rows - 1 {
            let a = (c * rows + r) as u32;
            let b = a + 1;
            let d = ((c + 1) * rows + r) as u32;
            let e = d + 1;
            matte.indices.extend_from_slice(&[a, d, b, b, d, e]);
        }
    }

    // --- Ballast, rails, sleepers -----------------------------------------
    let step = 4.0f32;
    let samples_n = (((s1 - s0) / step).ceil() as usize).max(1);
    let ballast_col = linear([0.40, 0.36, 0.32]);
    let ballast_side = linear([0.34, 0.31, 0.28]);
    let rail_top = linear([0.62, 0.63, 0.66]);
    let rail_side = linear([0.30, 0.24, 0.20]);
    let sleeper_col = linear([0.23, 0.18, 0.14]);
    let drop = Vec3::new(0.0, -BALLAST_DEPTH_M, 0.0);
    let mut prev: Option<(Vec3, Vec3)> = None;
    for k in 0..=samples_n {
        let s = s0 + (s1 - s0) * k as f32 / samples_n as f32;
        let smp = track.sample(s);
        let right = smp.right();
        let p = smp.position;
        if let Some((pp, pr)) = prev {
            let a_lo = p + right * -3.1 + drop + Vec3::new(0.0, -0.5, 0.0);
            let a_hi = p + right * -BALLAST_HALF_W + drop;
            let b_lo = pp + pr * -3.1 + drop + Vec3::new(0.0, -0.5, 0.0);
            let b_hi = pp + pr * -BALLAST_HALF_W + drop;
            matte.quad_two_sided(a_hi, a_lo, b_lo, b_hi, ballast_side);
            let c_hi = p + right * BALLAST_HALF_W + drop;
            let c_lo = p + right * 3.1 + drop + Vec3::new(0.0, -0.5, 0.0);
            let d_hi = pp + pr * BALLAST_HALF_W + drop;
            let d_lo = pp + pr * 3.1 + drop + Vec3::new(0.0, -0.5, 0.0);
            matte.quad_two_sided(d_hi, d_lo, c_lo, c_hi, ballast_side);
            let e0 = p + right * -BALLAST_HALF_W + drop;
            let e1 = p + right * BALLAST_HALF_W + drop;
            let f0 = pp + pr * -BALLAST_HALF_W + drop;
            let f1 = pp + pr * BALLAST_HALF_W + drop;
            matte.quad_two_sided(f0, f1, e1, e0, ballast_col);

            for side in [-RAIL_HALF_SPACING_M, RAIL_HALF_SPACING_M] {
                let r0 = right * side;
                let pr0 = pr * side;
                let w = 0.036;
                let rt0 = p + r0 + right * -w;
                let rt1 = p + r0 + right * w;
                let prt0 = pp + pr0 + pr * -w;
                let prt1 = pp + pr0 + pr * w;
                steel.quad_two_sided(prt0, prt1, rt1, rt0, rail_top);
                let rail_drop = Vec3::new(0.0, -0.16, 0.0);
                steel.quad_two_sided(rt0 + rail_drop, rt1 + rail_drop, rt1, rt0, rail_side);
                steel.quad_two_sided(prt1 + rail_drop, prt0 + rail_drop, prt0, prt1, rail_side);
            }
        }
        prev = Some((p, right));
    }
    let first_sleeper = (s0 / SLEEPER_SPACING_M).ceil() as i64;
    let mut k = first_sleeper;
    while (k as f32) * SLEEPER_SPACING_M < s1 {
        let s = k as f32 * SLEEPER_SPACING_M;
        let smp = track.sample(s);
        matte.box_yaw(
            smp.position + Vec3::new(0.0, -0.18 - 0.075, 0.0),
            Vec3::new(SLEEPER_LEN_M * 0.5, 0.075, 0.13),
            smp.heading,
            sleeper_col,
        );
        k += 1;
    }

    // --- Electrification: masts and wires where the ways are tagged -------
    if alignment.electrified {
        let pole_col = linear([0.34, 0.36, 0.38]);
        let wire_col = linear([0.20, 0.20, 0.22]);
        let mut mast_s: Vec<f32> = Vec::new();
        for m in &features.masts {
            let s = nearest_s(alignment, *m);
            if s >= s0 - 30.0 && s <= s1 + 30.0 && s <= alignment.length_m {
                mast_s.push(s);
            }
        }
        let mut s = (s0 / 55.0).ceil() * 55.0;
        while s < s1 {
            if !mast_s.iter().any(|m| (m - s).abs() < 27.0) {
                mast_s.push(s);
            }
            s += 55.0;
        }
        mast_s.sort_by(f32::total_cmp);
        for (i, s) in mast_s.iter().enumerate() {
            let s = s.clamp(0.0, alignment.length_m);
            let smp = track.sample(s);
            let right = smp.right();
            let side = if i % 2 == 0 { -1.0 } else { 1.0 };
            let base = smp.position + right * (side * 3.35);
            let ground = terrain_height(alignment, dem, Vec2::new(base.x, base.z));
            let top_y = smp.position.y + MESSENGER_WIRE_HEIGHT_M + 0.5;
            let height = (top_y - ground).clamp(4.0, 12.0);
            matte.box_yaw(
                Vec3::new(base.x, ground + height * 0.5, base.z),
                Vec3::new(0.12, height * 0.5, 0.12),
                smp.heading,
                pole_col,
            );
            let arm_y = smp.position.y + MESSENGER_WIRE_HEIGHT_M;
            let mid = (base + smp.position) * 0.5;
            matte.box_yaw(
                Vec3::new(mid.x, arm_y, mid.z),
                Vec3::new(1.75, 0.05, 0.05),
                smp.heading,
                pole_col,
            );
            let mid2 = (base + smp.position) * 0.5 + Vec3::Y * (CONTACT_WIRE_HEIGHT_M - arm_y);
            matte.box_yaw(
                Vec3::new(mid2.x, mid2.y, mid2.z),
                Vec3::new(1.75, 0.035, 0.035),
                smp.heading,
                pole_col,
            );
        }
        let mut prev_wire: Option<(Vec3, Vec3, f32)> = None;
        for k in 0..=samples_n {
            let s = s0 + (s1 - s0) * k as f32 / samples_n as f32;
            let smp = track.sample(s);
            let contact = smp.position + Vec3::Y * CONTACT_WIRE_HEIGHT_M;
            let messenger = smp.position + Vec3::Y * MESSENGER_WIRE_HEIGHT_M;
            if let Some((pc, pm, ph)) = prev_wire {
                let across = smp.right() * 0.014;
                let across_m = smp.right() * 0.016;
                steel.quad_two_sided(
                    pc - across,
                    pc + across,
                    contact + across,
                    contact - across,
                    wire_col,
                );
                steel.quad_two_sided(
                    pm - across_m,
                    pm + across_m,
                    messenger + across_m,
                    messenger - across_m,
                    wire_col,
                );
                if k % 3 == 0 {
                    let m = (pm + messenger) * 0.5;
                    matte.box_yaw(
                        m,
                        Vec3::new(
                            0.012,
                            (MESSENGER_WIRE_HEIGHT_M - CONTACT_WIRE_HEIGHT_M) * 0.5,
                            0.012,
                        ),
                        (smp.heading + ph) * 0.5,
                        wire_col,
                    );
                }
            }
            prev_wire = Some((contact, messenger, smp.heading));
        }
    }

    // --- Station platforms -------------------------------------------------
    let platform_top_col = linear([0.62, 0.60, 0.56]);
    let platform_edge_col = linear([0.82, 0.80, 0.74]);
    for pf in &features.platforms {
        if !in_chunk(pf.s, pf.radius + 10.0) {
            continue;
        }
        let s_ref = pf.s.clamp(0.0, alignment.length_m);
        let shift = frame_shift(alignment, track, s_ref);
        let (_, y_rail) = alignment.local_at(s_ref);
        let y_top = y_rail + 0.25;
        if pf.area && pf.outline.len() >= 3 {
            let pts: Vec<Vec2> = pf.outline.iter().map(|p| *p + shift).collect();
            for tri in triangulate(&pf.outline) {
                let a = pts[tri[0] as usize];
                let b = pts[tri[1] as usize];
                let c = pts[tri[2] as usize];
                matte.triangle(
                    Vec3::new(a.x, y_top, a.y),
                    Vec3::new(c.x, y_top, c.y),
                    Vec3::new(b.x, y_top, b.y),
                    platform_top_col,
                );
            }
            let n = pts.len();
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                let y_low = y_top - 0.85;
                matte.quad_two_sided(
                    Vec3::new(a.x, y_low, a.y),
                    Vec3::new(b.x, y_low, b.y),
                    Vec3::new(b.x, y_top, b.y),
                    Vec3::new(a.x, y_top, a.y),
                    platform_top_col,
                );
            }
        } else if pf.outline.len() >= 2 {
            for pair in pf.outline.windows(2) {
                let a = pair[0] + shift;
                let b = pair[1] + shift;
                let dir = (b - a).normalize_or_zero();
                let nrm = Vec2::new(-dir.y, dir.x);
                let hw = 1.6;
                let y_low = y_top - 0.85;
                let a0 = a + nrm * hw;
                let a1 = a - nrm * hw;
                let b0 = b + nrm * hw;
                let b1 = b - nrm * hw;
                matte.quad_two_sided(
                    Vec3::new(a0.x, y_top + 0.08, a0.y),
                    Vec3::new(b0.x, y_top + 0.08, b0.y),
                    Vec3::new(b1.x, y_top + 0.08, b1.y),
                    Vec3::new(a1.x, y_top + 0.08, a1.y),
                    platform_edge_col,
                );
                for (p, q) in [(a0, b0), (a1, b1)] {
                    matte.quad_two_sided(
                        Vec3::new(p.x, y_low, p.y),
                        Vec3::new(q.x, y_low, q.y),
                        Vec3::new(q.x, y_top + 0.08, q.y),
                        Vec3::new(p.x, y_top + 0.08, p.y),
                        platform_top_col,
                    );
                }
            }
        }
    }

    // --- Buildings ---------------------------------------------------------
    for b in &features.buildings {
        if !in_chunk(b.s, b.radius + 2.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, b.s);
        let mut poly: Vec<Vec2> = b.outline.iter().map(|p| *p + shift).collect();
        let centre = centroid(&poly);
        let mut g_min = f32::INFINITY;
        let mut g_max = f32::NEG_INFINITY;
        for p in &poly {
            let g = terrain_height(alignment, dem, *p);
            g_min = g_min.min(g);
            g_max = g_max.max(g);
        }
        let base = g_min - 1.2;
        let top = g_max.max(base).max(0.0) + b.height;
        let area: f32 = (0..poly.len())
            .map(|i| {
                let a = poly[i];
                let c = poly[(i + 1) % poly.len()];
                a.x * c.y - c.x * a.y
            })
            .sum();
        if area < 0.0 {
            poly.reverse();
        }
        let wall = linear(wall_colour(&b.kind, b.height));
        let n = poly.len();
        for i in 0..n {
            let a = poly[i];
            let c = poly[(i + 1) % n];
            matte.quad_two_sided(
                Vec3::new(a.x, base, a.y),
                Vec3::new(c.x, base, c.y),
                Vec3::new(c.x, top, c.y),
                Vec3::new(a.x, top, a.y),
                wall,
            );
        }
        let roof = roof_colour((centre.x * 13.0) as i32 + (centre.y * 7.0) as i32);
        if b.roof > 0.4 && poly.len() >= 3 {
            let apex = Vec3::new(centre.x, top + b.roof, centre.y);
            for i in 0..n {
                let a = poly[i];
                let c = poly[(i + 1) % n];
                matte.quad_two_sided(
                    Vec3::new(a.x, top, a.y),
                    Vec3::new(c.x, top, c.y),
                    apex,
                    apex - Vec3::Y * 0.001,
                    linear(roof),
                );
            }
        } else if poly.len() >= 3 {
            let y = top + 0.18;
            for tri in triangulate(&poly) {
                let a = poly[tri[0] as usize];
                let c = poly[tri[1] as usize];
                let d = poly[tri[2] as usize];
                matte.quad_two_sided(
                    Vec3::new(a.x, y, a.y),
                    Vec3::new(c.x, y, c.y),
                    Vec3::new(d.x, y, d.y),
                    Vec3::new(d.x, y, d.y),
                    linear(roof),
                );
            }
        }
    }

    // --- Roads and paths ---------------------------------------------------
    for road in &features.roads {
        if !in_chunk(road.s, road.radius + 2.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, road.s);
        let col = match road.kind {
            RoadKind::Motorway => [0.24, 0.24, 0.26],
            RoadKind::Primary => [0.26, 0.26, 0.28],
            RoadKind::Secondary => [0.29, 0.29, 0.31],
            RoadKind::Tertiary => [0.31, 0.31, 0.32],
            RoadKind::Residential => [0.33, 0.33, 0.34],
            RoadKind::Service => [0.41, 0.39, 0.35],
            RoadKind::Track => [0.44, 0.39, 0.31],
            RoadKind::Path => [0.52, 0.48, 0.40],
            RoadKind::Other => [0.36, 0.35, 0.34],
        };
        let colour = linear(col);
        let hw = road.width * 0.5;
        let lift = if road.kind.is_path() { 0.05 } else { 0.08 };
        let pts: Vec<Vec2> = road.points.iter().map(|p| *p + shift).collect();
        for pair in pts.windows(2) {
            let (a, c) = (pair[0], pair[1]);
            let dir = (c - a).normalize_or_zero();
            if dir == Vec2::ZERO {
                continue;
            }
            let nrm = Vec2::new(-dir.y, dir.x);
            let a0 = a + nrm * hw;
            let a1 = a - nrm * hw;
            let c0 = c + nrm * hw;
            let c1 = c - nrm * hw;
            let ya = terrain_height(alignment, dem, a) + lift;
            let yc = terrain_height(alignment, dem, c) + lift;
            matte.quad_two_sided(
                Vec3::new(a0.x, ya, a0.y),
                Vec3::new(a1.x, ya, a1.y),
                Vec3::new(c1.x, yc, c1.y),
                Vec3::new(c0.x, yc, c0.y),
                colour,
            );
        }
    }

    // --- Water -------------------------------------------------------------
    let water_col = linear([0.08, 0.20, 0.28]);
    for w in &features.water_areas {
        if !in_chunk(w.s, w.radius + 2.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, w.s);
        let pts: Vec<Vec2> = w.outline.iter().map(|p| *p + shift).collect();
        for tri in triangulate(&w.outline) {
            let a = pts[tri[0] as usize];
            let c = pts[tri[1] as usize];
            let d = pts[tri[2] as usize];
            let y = w.level;
            water.quad_two_sided(
                Vec3::new(a.x, y, a.y),
                Vec3::new(c.x, y, c.y),
                Vec3::new(d.x, y, d.y),
                Vec3::new(d.x, y, d.y),
                water_col,
            );
        }
    }
    for w in &features.water_lines {
        if !in_chunk(w.s, w.radius + 2.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, w.s);
        let hw = match w.kind {
            WaterKind::River => 7.0,
            WaterKind::Canal => 4.0,
            WaterKind::Stream => 1.6,
            WaterKind::Drain => 0.8,
            _ => 2.0,
        };
        let pts: Vec<Vec2> = w.points.iter().map(|p| *p + shift).collect();
        for pair in pts.windows(2) {
            let (a, c) = (pair[0], pair[1]);
            let dir = (c - a).normalize_or_zero();
            if dir == Vec2::ZERO {
                continue;
            }
            let nrm = Vec2::new(-dir.y, dir.x);
            let a0 = a + nrm * hw;
            let a1 = a - nrm * hw;
            let c0 = c + nrm * hw;
            let c1 = c - nrm * hw;
            let ya = terrain_height(alignment, dem, a) + 0.03;
            let yc = terrain_height(alignment, dem, c) + 0.03;
            water.quad_two_sided(
                Vec3::new(a0.x, ya, a0.y),
                Vec3::new(a1.x, ya, a1.y),
                Vec3::new(c1.x, yc, c1.y),
                Vec3::new(c0.x, yc, c0.y),
                water_col,
            );
        }
    }

    // --- Trees -------------------------------------------------------------
    let mut tree_budget = 420usize;
    let mut seed = 1000i32;
    for t in &features.trees {
        if tree_budget == 0 {
            break;
        }
        if t.s < s0 - 3.0 || t.s > s1 + 3.0 {
            continue;
        }
        let shift = frame_shift(alignment, track, t.s);
        let p = t.pos + shift;
        let ground = terrain_height(alignment, dem, p);
        add_tree(&mut matte, p, ground, t.height, t.kind, seed);
        seed += 1;
        tree_budget -= 1;
    }
    for area in &features.areas {
        if tree_budget == 0 {
            break;
        }
        if !matches!(area.kind, AreaKind::Wood | AreaKind::Orchard)
            || !in_chunk(area.s, area.radius)
        {
            continue;
        }
        let shift = frame_shift(alignment, track, area.s);
        let outline: Vec<Vec2> = area.outline.iter().map(|p| *p + shift).collect();
        let (x0, z0, x1, z1) = area.bbox;
        let step = 9.0f32;
        let mut zi = z0;
        while zi <= z1 && tree_budget > 0 {
            let mut xi = x0;
            while xi <= x1 && tree_budget > 0 {
                let ix = (xi / step) as i32;
                let iz = (zi / step) as i32;
                let jx = ix * 31 + iz * 17;
                let p = Vec2::new(
                    xi + (hash01(ix, iz, 21) - 0.5) * step * 0.9,
                    zi + (hash01(ix, iz, 22) - 0.5) * step * 0.9,
                );
                if p.x >= x0 && p.x <= x1 && p.y >= z0 && p.y <= z1 && point_in_poly(p, &outline) {
                    let ground = terrain_height(alignment, dem, p);
                    let kind = match area.leaf_type.as_str() {
                        "needleleaved" | "needleleaf" => TreeKind::Conifer,
                        "broadleaved" | "broadleaf" => TreeKind::Broadleaf,
                        _ => {
                            if hash01(ix, iz, 23) > 0.35 {
                                TreeKind::Broadleaf
                            } else {
                                TreeKind::Conifer
                            }
                        }
                    };
                    let height = 9.0 + hash01(ix, iz, 24) * 8.0;
                    add_tree(&mut matte, p, ground, height, kind, jx);
                    tree_budget -= 1;
                }
                xi += step;
            }
            zi += step;
        }
    }

    vec![
        (MatKind::Matte, matte),
        (MatKind::Steel, steel),
        (MatKind::Water, water),
    ]
}
