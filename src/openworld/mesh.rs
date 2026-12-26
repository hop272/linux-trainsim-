//! Chunk mesh building for the Open World world builder.
//!
//! Everything here is pure geometry: terrain, ballast, sleepers, rails,
//! catenary masts and wires, station platforms, buildings with roofs, roads,
//! water, and trees. Output is a few vertex-coloured mesh buffers in the
//! local track frame (x east, y up, z north, origin at the route start).

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::clearance;
use super::corridor::{AreaKind, RoadKind, TreeKind, WaterKind};
use super::dem::DemCache;
use super::route_build::{
    AlignStructureKind, Alignment, RoadCrossingKind, TUNNEL_BORE_APEX, TUNNEL_BORE_HALF_W,
    TUNNEL_ROOF_COVER_M, from_local,
};
use super::track_look::bed_from_rail_top;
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
                // A bridged hole repeats a bridge vertex: a point at the same
                // place as a triangle corner is not inside the ear.
                let q = poly[j];
                if q.distance_squared(a) < 1e-10
                    || q.distance_squared(b) < 1e-10
                    || q.distance_squared(c) < 1e-10
                {
                    continue;
                }
                if inside(q, a, b, c) {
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

pub(crate) fn centroid(points: &[Vec2]) -> Vec2 {
    if points.is_empty() {
        return Vec2::ZERO;
    }
    let mut c = Vec2::ZERO;
    for p in points {
        c += *p;
    }
    c / points.len() as f32
}

pub(crate) fn nearest_s(alignment: &Alignment, p: Vec2) -> f32 {
    let mut best = (f32::INFINITY, 0.0f32);
    for sm in &alignment.samples {
        let d = sm.local.distance_squared(p);
        if d < best.0 {
            best = (d, sm.s_m);
        }
    }
    best.1
}

/// Ground height from the real DEM as a smooth local mean. The Copernicus
/// surface model includes roofs and tree canopy, so samples far above the
/// local mean are down-weighted. A symmetric weighted mean keeps a uniform
/// slope exact and is continuous from point to point, so hills stay smooth
/// instead of becoming flat plates or terraces.
fn local_ground(dem: &mut DemCache, lat: f64, lon: f64) -> Option<f32> {
    let (mx, mz) = super::route_build::metres_per_deg(lat);
    let center = dem.height(lat, lon).ok()?;
    let mut pts: Vec<(f64, f64)> = Vec::with_capacity(25);
    let mut base: Vec<f64> = Vec::with_capacity(25);
    pts.push((center as f64, 2.0));
    base.push(2.0);
    for (radius, count, weight) in [(45.0f64, 8usize, 1.0f64), (85.0f64, 16usize, 0.7f64)] {
        for j in 0..count {
            let a = j as f64 * std::f64::consts::TAU / count as f64;
            let dz = a.cos() * radius;
            let dx = a.sin() * radius;
            let la = lat + dz / mz.max(1.0);
            let lo = lon + dx / mx.max(1.0);
            if let Ok(h) = dem.height(la, lo) {
                pts.push((h as f64, weight));
                base.push(weight);
            }
        }
    }
    let mut weights = base.clone();
    let mut mean = center as f64;
    for pass in 0..3 {
        let mut sum = 0.0f64;
        let mut weight_sum = 0.0f64;
        for (&(h, _), &w) in pts.iter().zip(weights.iter()) {
            sum += h * w;
            weight_sum += w;
        }
        if weight_sum <= 0.0 {
            return Some(center);
        }
        mean = sum / weight_sum;
        if pass == 2 {
            break;
        }
        for (i, &(h, _)) in pts.iter().enumerate() {
            let over = ((h - mean).abs() - 6.0).max(0.0);
            weights[i] = base[i] / (1.0 + (over / 8.0).powi(2));
        }
    }
    Some(mean as f32)
}

/// Ground height from the DEM, smoothed. The ring filter above is noisy:
/// whether a ring hits a gap in the canopy or a street changes its value
/// by several metres from one place to the next, and that noise looks like
/// pits and cliffs at the shore of a lake. The mean of three ring estimates
/// 70 m apart is used, so the ground changes smoothly.
/// Proof-only made-up height grid. It is read only when the harness sets
/// `OW_PROOF_GROUND_GRID`; normal runs have no grid and use the DEM.
struct ProofGrid {
    south: f64,
    north: f64,
    west: f64,
    east: f64,
    rows: usize,
    cols: usize,
    heights: Vec<f32>,
}

fn grid_sample(g: &ProofGrid, lat: f64, lon: f64) -> Option<f32> {
    if lat < g.south || lat > g.north || lon < g.west || lon > g.east {
        return None;
    }
    if g.rows < 2 || g.cols < 2 || g.heights.len() < g.rows * g.cols {
        return None;
    }
    let fy = ((lat - g.south) / (g.north - g.south)).clamp(0.0, 1.0) * (g.rows - 1) as f64;
    let fx = ((lon - g.west) / (g.east - g.west)).clamp(0.0, 1.0) * (g.cols - 1) as f64;
    let r0 = (fy.floor() as usize).min(g.rows - 2);
    let c0 = (fx.floor() as usize).min(g.cols - 2);
    let ty = (fy - r0 as f64) as f32;
    let tx = (fx - c0 as f64) as f32;
    let at = |r: usize, c: usize| g.heights[r * g.cols + c];
    let top = at(r0, c0) + (at(r0, c0 + 1) - at(r0, c0)) * tx;
    let bot = at(r0 + 1, c0) + (at(r0 + 1, c0 + 1) - at(r0 + 1, c0)) * tx;
    Some(top + (bot - top) * ty)
}

fn proof_ground(lat: f64, lon: f64) -> Option<f32> {
    use std::sync::OnceLock;
    static GRID: OnceLock<Option<ProofGrid>> = OnceLock::new();
    let g = GRID.get_or_init(|| {
        let path = std::env::var("OW_PROOF_GROUND_GRID").ok()?;
        let text = std::fs::read_to_string(path).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let heights = v
            .get("heights")?
            .as_array()?
            .iter()
            .filter_map(|x| x.as_f64().map(|n| n as f32))
            .collect::<Vec<f32>>();
        Some(ProofGrid {
            south: v.get("south")?.as_f64()?,
            north: v.get("north")?.as_f64()?,
            west: v.get("west")?.as_f64()?,
            east: v.get("east")?.as_f64()?,
            rows: v.get("rows")?.as_u64()? as usize,
            cols: v.get("cols")?.as_u64()? as usize,
            heights,
        })
    });
    g.as_ref().and_then(|grid| grid_sample(grid, lat, lon))
}

pub(crate) fn dem_ground(dem: &mut DemCache, lat: f64, lon: f64) -> Option<f32> {
    let ground = if let Some(h) = proof_ground(lat, lon) {
        Some(h)
    } else {
        local_ground(dem, lat, lon)
    };
    if let Some(h) = ground {
        dem.remember_ground(lat, lon, h);
        DEM_HITS.with(|c| c.set(c.get() + 1));
    }
    ground
}

/// Natural ground height relative to the alignment datum. A valid DEM value
/// wins. If the DEM is missing or failed, use the last good natural ground
/// along the route, blended toward nearby known real ground at the edge of
/// the data. Never use the rail height: fallback ground then becomes a flat
/// sheet in the air above the town.
thread_local! {
    static GROUND_FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static DEM_HITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Reset the count of ground lookups that had to use fallback heights.
pub(crate) fn reset_ground_fallbacks() {
    GROUND_FALLBACKS.with(|c| c.set(0));
    DEM_HITS.with(|c| c.set(0));
}

/// Number of ground lookups in the current build that used a fallback height
/// because the real DEM height was not available.
pub(crate) fn ground_fallbacks() -> u64 {
    GROUND_FALLBACKS.with(|c| c.get())
}

/// Number of ground lookups in the current build that got a real DEM height.
pub(crate) fn dem_hits() -> u64 {
    DEM_HITS.with(|c| c.get())
}

/// Real DEM ground height relative to the alignment datum, with no fallback.
/// Returns `None` when the DEM height at this point is not available.
pub(crate) fn real_ground(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> Option<f32> {
    let ll = from_local(alignment.origin, p);
    dem_ground(dem, ll.lat, ll.lon).map(|h| h - alignment.base_elev_m)
}

/// Unsmoothed DEM height at one point relative to the alignment datum.
/// Water beds, banks and bed carving use this so a ring average over the
/// surrounding land cannot lift a river surface above its real channel.
pub(crate) fn raw_real_ground(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> Option<f32> {
    let ll = from_local(alignment.origin, p);
    let h = match proof_ground(ll.lat, ll.lon) {
        Some(h) => Some(h),
        None => dem.height(ll.lat, ll.lon).ok(),
    }?;
    Some(h - alignment.base_elev_m)
}

fn raw_ground_at(
    alignment: &Alignment,
    dem: &mut DemCache,
    p: Vec2,
    ll: super::LatLon,
    sample_i: Option<usize>,
) -> f32 {
    if let Some(h) = dem_ground(dem, ll.lat, ll.lon) {
        return h - alignment.base_elev_m;
    }
    GROUND_FALLBACKS.with(|c| c.set(c.get() + 1));
    let fb = if alignment.ground_profile_m.is_empty() {
        0.0
    } else {
        let i = sample_i.unwrap_or_else(|| {
            alignment
                .samples
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    p.distance_squared(a.1.local)
                        .total_cmp(&p.distance_squared(b.1.local))
                })
                .map(|(i, _)| i)
                .unwrap_or(0)
        });
        alignment
            .ground_profile_m
            .get(i)
            .or_else(|| alignment.ground_profile_m.last())
            .copied()
            .unwrap_or(0.0)
    };
    const BLEND_M: f32 = 400.0;
    if let Some((edge_h, dist)) = dem.known_ground_near(ll.lat, ll.lon, BLEND_M) {
        let edge = edge_h - alignment.base_elev_m;
        let t = (1.0 - dist / BLEND_M).clamp(0.0, 1.0);
        let w = t * t * (3.0 - 2.0 * t);
        return fb + (edge - fb) * w;
    }
    fb
}

/// Natural ground relative to the alignment datum, with fallback when the DEM
/// is missing. Flowing water and other features use this so they follow real
/// terrain rather than the rail bench.
pub(crate) fn natural_ground(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> f32 {
    let ll = from_local(alignment.origin, p);
    raw_ground_at(alignment, dem, p, ll, None)
}

pub(crate) fn terrain_height(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> f32 {
    let ll = from_local(alignment.origin, p);
    let n = alignment.samples.len();
    if n == 0 {
        return raw_ground_at(alignment, dem, p, ll, None);
    }
    // Distance to the nearest point on the rail alignment, and the rail
    // height there. Coarse scan, then a refine around the best sample.
    let step = (n / 128).max(1);
    let mut best_i = 0usize;
    let mut best_d2 = f32::INFINITY;
    let mut i = 0usize;
    while i < n {
        let d = alignment.samples[i].local.distance_squared(p);
        if d < best_d2 {
            best_d2 = d;
            best_i = i;
        }
        i += step;
    }
    let lo = best_i.saturating_sub(step);
    let hi = (best_i + step + 1).min(n);
    for k in lo..hi {
        let d = alignment.samples[k].local.distance_squared(p);
        if d < best_d2 {
            best_d2 = d;
            best_i = k;
        }
    }
    // Start from the nearest sample's own rail height. Starting at 0.0 left
    // every point whose nearest spot is a sample on the datum, giving deep
    // alternating pits and cliffs beside the line.
    let mut best = (
        best_d2.sqrt(),
        alignment.samples[best_i].elev_m - alignment.base_elev_m,
        alignment.samples[best_i].s_m,
    );
    for (a, b) in [
        (best_i.saturating_sub(1), best_i),
        (best_i, (best_i + 1).min(n - 1)),
    ] {
        if a == b {
            best = (
                p.distance(alignment.samples[a].local),
                alignment.samples[a].elev_m - alignment.base_elev_m,
                alignment.samples[a].s_m,
            );
            break;
        }
        let pa = alignment.samples[a].local;
        let pb = alignment.samples[b].local;
        let ab = pb - pa;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-9 {
            ((p - pa).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = p.distance(pa + ab * t);
        if d < best.0 {
            let ya = alignment.samples[a].elev_m - alignment.base_elev_m;
            let yb = alignment.samples[b].elev_m - alignment.base_elev_m;
            let sa = alignment.samples[a].s_m;
            let sb = alignment.samples[b].s_m;
            best = (d, ya + (yb - ya) * t, sa + (sb - sa) * t);
        }
    }
    let (d, rail, s) = best;
    let raw = raw_ground_at(alignment, dem, p, ll, Some(best_i));
    // Structures from the OSM tags. On a bridge the ground stays as the DEM
    // says, so the deck spans the valley and no embankment cone fills it. A
    // tunnel keeps the natural hill, and where the hill is lower than the
    // bore roof plus soil the terrain is raised over the bore so the roof
    // never shows and the track stays hidden. A cutting or an embankment has
    // steep sides from the trackbed up or down to the natural ground. The
    // open approaches to a tunnel are cut steeply back to the portal face.
    let mut slope_div = 1.6f32;
    let mut min_width = 8.0f32;
    let mut flat_half = 3.4f32;
    if let Some(st) = alignment.structure_at(s) {
        match st.kind {
            AlignStructureKind::Bridge => return raw,
            AlignStructureKind::Tunnel => {
                let cover = rail + TUNNEL_BORE_APEX + TUNNEL_ROOF_COVER_M;
                let cap = raw.max(cover);
                let bore_edge = TUNNEL_BORE_HALF_W + 1.0;
                if d <= bore_edge {
                    return cap;
                }
                // Blend the raised cap back to the natural hillside.
                let t = ((d - bore_edge) / 5.0).clamp(0.0, 1.0);
                let smooth = t * t * (3.0 - 2.0 * t);
                return cap + (raw - cap) * smooth;
            }
            AlignStructureKind::Cutting => {
                slope_div = 0.9;
                min_width = 4.5;
                flat_half = 3.6;
            }
            AlignStructureKind::Embankment => {
                slope_div = 0.8;
                min_width = 4.5;
                flat_half = 3.6;
            }
        }
    }
    if alignment.structure_at(s).is_none() {
        // Near a tunnel portal the approach is a cutting with a flat floor
        // as wide as the portal wall, so the ground never covers the mouth.
        let mut gap = f32::INFINITY;
        for st in &alignment.structures {
            if st.kind == AlignStructureKind::Tunnel {
                let g = if s < st.s0 {
                    st.s0 - s
                } else if s > st.s1 {
                    s - st.s1
                } else {
                    0.0
                };
                gap = gap.min(g);
            }
        }
        if gap < 45.0 {
            let near = (1.0 - gap / 45.0).clamp(0.0, 1.0);
            slope_div = 0.9;
            min_width = 4.5;
            flat_half = flat_half.max(3.6 + 1.3 * near);
        }
    }
    // Top of the trackbed soil, just below the ballast.
    let bed = bed_from_rail_top(rail);
    let delta = raw - bed;
    // The ground leaves the trackbed at a steep side slope for a cutting or
    // an embankment (about 1:0.9 down and 1:0.8 up), and at about 1:1.6
    // everywhere else. The width is set by the real height difference, with
    // no fixed cutoff radius, so the bench stays close to the corridor and
    // never forms a flat sheet or terrace across the town beside the line.
    let width = (delta.abs() * slope_div).max(min_width);
    let t = ((d - flat_half) / width).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    let mut y = bed + delta * smooth;
    // Road underpasses: the ground over the tunnel stays in place so the
    // track, ballast and embankment remain unbroken. Outside each portal the
    // road ramp is cut into the ground where it runs below the natural level.
    for cr in &alignment.road_crossings {
        if cr.kind != RoadCrossingKind::Under {
            continue;
        }
        let rel = p - cr.pos;
        let along = rel.dot(cr.dir).abs();
        if along <= cr.half_span_m {
            continue;
        }
        let across = (rel - cr.dir * rel.dot(cr.dir)).length();
        let half_w = cr.road_half_width + 1.0;
        if across >= half_w + 1.5 {
            continue;
        }
        let ramp_y = cr.floor_y + (along - cr.half_span_m) * clearance::ROAD_RAMP_GRADE - 0.08;
        if ramp_y >= y {
            continue;
        }
        let blend = if across <= half_w {
            1.0
        } else {
            1.0 - (across - half_w) / 1.5
        };
        y += (ramp_y - y) * blend;
    }
    // Road bridges: the ramps on both approaches stand on a raised road
    // embankment, so no road surface hangs in the air beside the bridge.
    for cr in &alignment.road_crossings {
        if cr.kind != RoadCrossingKind::Over {
            continue;
        }
        let rel = p - cr.pos;
        let along = rel.dot(cr.dir).abs();
        if along <= cr.half_span_m {
            continue;
        }
        let across = (rel - cr.dir * rel.dot(cr.dir)).length();
        let half_w = cr.road_half_width + 0.8;
        if across >= half_w + 1.5 {
            continue;
        }
        let deck_top = cr.rail_y + cr.clearance_m + clearance::ROAD_DECK_SLAB_M;
        let ramp_y = deck_top - (along - cr.half_span_m) * clearance::ROAD_RAMP_GRADE - 0.10;
        if ramp_y <= y {
            continue;
        }
        let blend = if across <= half_w {
            1.0
        } else {
            1.0 - (across - half_w) / 1.5
        };
        y += (ramp_y - y) * blend;
    }
    y
}

/// Shift from the alignment-local frame to the track sample frame near `s`.
/// Both frames share the same axes; the track path is baked in f32 and can
/// differ from the alignment by a few centimetres over long routes.
pub(crate) fn frame_shift(alignment: &Alignment, track: &TrackPath, s: f32) -> Vec2 {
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
        AreaKind::Sand => [0.62, 0.55, 0.40],
        AreaKind::Rock => [0.42, 0.41, 0.40],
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

/// One tree of a chunk: placed at its base in the local track frame.
pub struct TreeInst {
    pub pos: Vec2,
    pub ground: f32,
    pub height: f32,
    pub kind: TreeKind,
    pub seed: i32,
}

/// One grass tuft of a chunk.
pub struct GrassInst {
    pub pos: Vec2,
    pub ground: f32,
    pub height: f32,
    pub seed: i32,
}

/// Build all mesh buffers of one chunk between `s0` and `s1` metres along
/// the route. Returns one buffer per material in use, plus the trees and
/// grass tufts of the chunk (placed as separate entities so they can sway).
pub fn build_chunk_meshes(
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) -> (Vec<(MatKind, MeshBuf)>, Vec<TreeInst>, Vec<GrassInst>) {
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
            let rail_bottom = bed_from_rail_top(smp.rail_top().y);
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

    // --- Trees and grass tufts ---------------------------------------------
    let mut trees: Vec<TreeInst> = Vec::new();
    let mut grass: Vec<GrassInst> = Vec::new();
    let mut tree_budget = 420usize;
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
        trees.push(TreeInst {
            pos: p,
            ground,
            height: t.height,
            kind: t.kind,
            seed: tree_budget as i32 * 37 + 11,
        });
        tree_budget -= 1;
    }
    let mut grass_budget = 260usize;
    for area in &features.areas {
        if !in_chunk(area.s, area.radius) {
            continue;
        }
        let shift = frame_shift(alignment, track, area.s);
        let outline: Vec<Vec2> = area.outline.iter().map(|p| *p + shift).collect();
        let (x0, z0, x1, z1) = area.bbox;
        let is_wood = matches!(area.kind, AreaKind::Wood | AreaKind::Orchard);
        if !is_wood && grass_budget == 0 {
            continue;
        }
        let step = if is_wood { 9.0f32 } else { 5.5 };
        let mut zi = z0;
        while zi <= z1 {
            let mut xi = x0;
            while xi <= x1 {
                let ix = (xi / step) as i32;
                let iz = (zi / step) as i32;
                let jx = ix * 31 + iz * 17;
                let p = Vec2::new(
                    xi + (hash01(ix, iz, 21) - 0.5) * step * 0.9,
                    zi + (hash01(ix, iz, 22) - 0.5) * step * 0.9,
                );
                if p.x >= x0 && p.x <= x1 && p.y >= z0 && p.y <= z1 && point_in_poly(p, &outline) {
                    let ground = terrain_height(alignment, dem, p);
                    if is_wood {
                        if tree_budget > 0 {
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
                            trees.push(TreeInst {
                                pos: p,
                                ground,
                                height,
                                kind,
                                seed: jx,
                            });
                            tree_budget -= 1;
                        }
                    } else if grass_budget > 0 && hash01(ix, iz, 27) > 0.30 {
                        grass.push(GrassInst {
                            pos: p,
                            ground,
                            height: 0.35 + hash01(ix, iz, 25) * 0.45,
                            seed: jx,
                        });
                        grass_budget -= 1;
                    }
                }
                xi += step;
            }
            zi += step;
        }
    }
    // Grass tufts along the lineside where there is no tagged land cover.
    let s = s0;
    let mut gs = s;
    while gs < s1 && grass_budget > 0 {
        let smp = track.sample(gs);
        let right = smp.right();
        for side in [-1.0f32, 1.0f32] {
            for k in 0..3 {
                if grass_budget == 0 {
                    break;
                }
                let gi = (gs / 2.5) as i32 * 13 + k * 7 + if side > 0.0 { 3 } else { 0 };
                if hash01(gi, 5, 31) < 0.35 {
                    continue;
                }
                let off = side * (3.4 + hash01(gi, 1, 33) * 22.0);
                let along = (hash01(gi, 2, 34) - 0.5) * 2.2;
                let fwd = Vec2::new(smp.heading.sin(), smp.heading.cos());
                let p = Vec2::new(
                    smp.position.x + right.x * off,
                    smp.position.z + right.z * off,
                ) + Vec2::new(right.x, right.z) * 0.0
                    + Vec2::new(fwd.x, fwd.y) * along;
                let ground = terrain_height(alignment, dem, p);
                grass.push(GrassInst {
                    pos: p,
                    ground,
                    height: 0.28 + hash01(gi, 4, 35) * 0.42,
                    seed: gi,
                });
                grass_budget -= 1;
            }
        }
        gs += 2.5;
    }

    (
        vec![
            (MatKind::Matte, matte),
            (MatKind::Steel, steel),
            (MatKind::Water, water),
        ],
        trees,
        grass,
    )
}

fn unit_tree_vertex(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    colors: &mut Vec<[f32; 4]>,
    indices: &mut Vec<u32>,
    pos: Vec3,
    normal: Vec3,
    colour: [f32; 4],
) -> u32 {
    let i = positions.len() as u32;
    positions.push([pos.x, pos.y, pos.z]);
    normals.push([normal.x, normal.y, normal.z]);
    colors.push(colour);
    i
}

/// Shared unit-height mesh of one tree kind (base at the origin, top at
/// y = 1). Vertex colours give the trunk and canopy; instances scale it.
pub fn tree_mesh(kind: TreeKind) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut colors: Vec<[f32; 4]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let trunk = linear([0.24, 0.17, 0.12]);
    let (canopy, base_r, trunk_top, tip, mid): ([f32; 3], f32, f32, f32, f32) = match kind {
        TreeKind::Conifer => ([0.085, 0.20, 0.12], 0.20, 0.10, 1.0, 0.42),
        TreeKind::Broadleaf => ([0.16, 0.31, 0.12], 0.30, 0.32, 1.0, 0.62),
        TreeKind::Unknown => ([0.13, 0.26, 0.12], 0.25, 0.24, 1.0, 0.55),
    };
    let leaf = linear(canopy);
    let leaf_dark = linear([canopy[0] * 0.72, canopy[1] * 0.74, canopy[2] * 0.72]);
    let sides = 7usize;
    let mut tri = |a: Vec3, b: Vec3, c: Vec3, col: [f32; 4]| {
        let n = (b - a).cross(c - a);
        let n = if n.length_squared() > 1e-12 {
            n.normalize()
        } else {
            Vec3::Y
        };
        let i0 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            a,
            n,
            col,
        );
        let i1 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            b,
            n,
            col,
        );
        let i2 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            c,
            n,
            col,
        );
        indices.extend_from_slice(&[i0, i1, i2]);
    };
    // Trunk: a tapered square post, slightly conical.
    let tw = 0.030;
    let corners = [(-tw, -tw), (tw, -tw), (tw, tw), (-tw, tw)];
    for k in 0..4 {
        let (x0, z0) = corners[k];
        let (x1, z1) = corners[(k + 1) % 4];
        let bt = 0.018;
        let b0 = Vec3::new(x0, 0.0, z0);
        let b1 = Vec3::new(x1, 0.0, z1);
        let t0 = Vec3::new(x0 * 0.6, trunk_top, z0 * 0.6);
        let t1 = Vec3::new(x1 * 0.6, trunk_top, z1 * 0.6);
        tri(b0, b1, t1, trunk);
        tri(b0, t1, t0, trunk);
        let _ = bt;
    }
    let ring = |y: f32, r: f32| -> Vec<Vec3> {
        (0..sides)
            .map(|k| {
                let a = k as f32 / sides as f32 * std::f32::consts::TAU;
                Vec3::new(a.cos() * r, y, a.sin() * r)
            })
            .collect()
    };
    match kind {
        TreeKind::Conifer => {
            // Two stacked cones with dark gaps between the tiers.
            for (lo_y, lo_r, hi_y, hi_r, col) in [
                (trunk_top, base_r, mid + 0.10, base_r * 0.52, leaf_dark),
                (mid, base_r * 0.66, tip, 0.015, leaf),
            ] {
                let lo = ring(lo_y, lo_r);
                let hi = ring(hi_y, hi_r);
                for k in 0..sides {
                    let n = (k + 1) % sides;
                    tri(lo[k], lo[n], hi[n], col);
                    tri(lo[k], hi[n], hi[k], col);
                }
            }
        }
        _ => {
            let lo = ring(trunk_top, base_r * 0.68);
            let wide = ring(mid, base_r);
            let top = ring(tip - 0.07, base_r * 0.30);
            let apex = Vec3::new(0.0, tip, 0.0);
            for k in 0..sides {
                let n = (k + 1) % sides;
                tri(lo[k], lo[n], wide[n], leaf_dark);
                tri(lo[k], wide[n], wide[k], leaf_dark);
                tri(wide[k], wide[n], top[n], leaf);
                tri(wide[k], top[n], top[k], leaf);
                tri(top[k], top[n], apex, leaf);
            }
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Shared unit-height grass tuft: three crossed blades, base at y = 0.
pub fn tuft_mesh() -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut colors: Vec<[f32; 4]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let base = linear([0.16, 0.24, 0.09]);
    let tipc = linear([0.42, 0.52, 0.20]);
    for k in 0..3 {
        let a = k as f32 * std::f32::consts::PI / 3.0;
        let (s, c) = a.sin_cos();
        let dir = Vec3::new(c, 0.0, s);
        let side = Vec3::new(-s, 0.0, c) * 0.16;
        let lean = Vec3::new(-c, 0.0, -s) * 0.10;
        let bl = -side;
        let br = side;
        let tl = -side * 0.25 + Vec3::Y + lean;
        let tr = side * 0.25 + Vec3::Y + lean;
        let _ = dir;
        let n = Vec3::new(-s, 0.6, c).normalize();
        let i0 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            bl,
            n,
            base,
        );
        let i1 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            br,
            n,
            base,
        );
        let i2 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            tr,
            n,
            tipc,
        );
        let i3 = unit_tree_vertex(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            tl,
            n,
            tipc,
        );
        indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

#[cfg(test)]
mod proof_ground_tests {
    use super::{ProofGrid, grid_sample};

    #[test]
    fn made_up_ground_grid_samples_bilinear_and_bounds() {
        let g = ProofGrid {
            south: 0.0,
            north: 10.0,
            west: 0.0,
            east: 10.0,
            rows: 2,
            cols: 2,
            heights: vec![10.0, 20.0, 30.0, 40.0],
        };
        assert_eq!(grid_sample(&g, 0.0, 0.0), Some(10.0));
        assert_eq!(grid_sample(&g, 10.0, 10.0), Some(40.0));
        assert_eq!(grid_sample(&g, 5.0, 5.0), Some(25.0));
        assert_eq!(grid_sample(&g, -1.0, 5.0), None);
    }
}
