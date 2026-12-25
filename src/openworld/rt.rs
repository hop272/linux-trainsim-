//! Open World ray-traced reflections and refraction (compute pass).
//!
//! A compute shader traces one ray per pixel of a fixed tile atlas that
//! covers the whole camera view (see `assets/shaders/ow_rt.wgsl`). Primary
//! rays test the water and glass receivers (planes). When one is hit, the
//! shader traces a reflected ray and a refracted ray against a BVH built from
//! the triangles of the chunks that are already spawned. The results land in
//! two atlases:
//!
//! * reflection atlas: rgb = reflected radiance, a = 1 when traced;
//! * refraction atlas: rgb = radiance under the surface, a = depth / 32 m.
//!
//! The water and glass material samples these atlases at the fragment's
//! screen tile. When the pass is off (`OW_RT=0`), no geometry is ready, or a
//! tile holds no traced data, the material falls back to its analytic sky
//! reflection. The BVH is rebuilt when the set of spawned chunks changes or
//! when the camera moves more than `REBUILD_DIST_M` metres.
//!
//! Cost knobs for tests and for slow software Vulkan:
//! `OW_RT=0` turns the pass off, `OW_RT_TILES=4|8|16` sets tiles per axis
//! and `OW_RT_PX=64` sets pixels per tile (atlas is `tiles * px` square).

use std::sync::atomic::{AtomicBool, Ordering};

use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    BindGroup, BindGroupEntry, BindGroupLayout, BindGroupLayoutEntry, BindingResource, BindingType,
    Buffer, BufferBinding, BufferBindingType, BufferInitDescriptor, BufferUsages,
    ComputePassDescriptor, ComputePipeline, PipelineLayout, PipelineLayoutDescriptor,
    ShaderModuleDescriptor, ShaderSource, ShaderStages, StorageTextureAccess, TextureFormat,
    TextureViewDimension,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp};
use bevy::window::PrimaryWindow;
use std::sync::Arc;

use super::SessionKind;
use super::builder::{PhotoChunk, PhotoMesh, Receiver};
use super::materials::Surface;
use super::sky::{OwSkyState, sky_look, solar_position};
use super::weather::{OwWeather, weather_look};
use super::world::OwData;
use crate::world::MainCamera;

const SHADER: &str = include_str!("../../assets/shaders/ow_rt.wgsl");
/// Rebuild the BVH when the camera moves this far from the build point.
pub const REBUILD_DIST_M: f32 = 180.0;
/// Water receivers farther than this are left out of the pass.
pub const RECEIVER_RANGE_M: f32 = 450.0;
/// Upper limit on receivers passed to the shader per frame.
pub const MAX_RECEIVERS: usize = 320;
/// Upper limit on triangles in the BVH, nearest chunks to the camera first.
pub const MAX_RT_TRIS: usize = 400_000;
/// Upper limit on source triangles kept per installed chunk for the BVH.
pub const MAX_RT_SOURCE_TRIS_PER_CHUNK: usize = 200_000;
/// Water receivers are always kept up to this count.
pub const WATER_CAP: usize = 160;
/// Glass receivers are kept within this distance of the camera.
pub const GLASS_RANGE_M: f32 = 140.0;

/// One triangle of the ray-tracing scene (position + linear albedo).
#[derive(Clone, Copy, Debug)]
pub struct RtTri {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub col: [f32; 3],
}

/// Atlas configuration, created once from the environment.
#[derive(Resource, Clone, Copy, Debug)]
pub struct RtConfig {
    /// The pass is on (OW_RT != 0).
    pub enabled: bool,
    /// Tiles per axis (OW_RT_TILES, default 16).
    pub tiles: u32,
    /// Pixels per tile edge (OW_RT_PX, default 64).
    pub tile_px: u32,
}

impl Default for RtConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl RtConfig {
    pub fn from_env() -> Self {
        // OW_RT=0 / OW_RT=1 override the options; without it the pass follows
        // the Options menu quality level, where Low turns ray tracing off.
        let enabled = match std::env::var("OW_RT").as_deref() {
            Ok("0") => false,
            Ok(_) => true,
            Err(_) => crate::settings::Settings::load().quality != crate::settings::Quality::Low,
        };
        let tiles = std::env::var("OW_RT_TILES")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| matches!(v, 4 | 8 | 16))
            .unwrap_or(16);
        let tile_px = std::env::var("OW_RT_PX")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v >= 8 && *v <= 128)
            .unwrap_or(64);
        Self {
            enabled,
            tiles,
            tile_px,
        }
    }

    pub fn atlas_px(&self) -> u32 {
        self.tiles * self.tile_px
    }
}

/// Main-world handles and settings for the pass (copied to the render world).
#[derive(Resource, Clone, Debug)]
pub struct OwRtAtlas {
    pub reflection: Handle<Image>,
    pub refraction: Handle<Image>,
    pub config: RtConfig,
}

/// Scene data that moves from the main world to the render world when the
/// BVH or the receivers change. The big triangle and node arrays are moved
/// with `std::mem::take`, not cloned.
#[derive(Resource, Default)]
pub struct OwRtScene {
    pub version: u64,
    /// Flat node array (two vec4 per node), shared with the render world.
    pub nodes: Arc<Vec<[f32; 4]>>,
    /// Flat triangle array (three vec4 per triangle), shared with the render world.
    pub tris: Arc<Vec<[f32; 4]>>,
    /// Flat receiver array (four vec4 per receiver).
    pub receivers: Vec<[f32; 4]>,
    /// Active flag per atlas tile (1 = trace, 0 = skip).
    pub tiles: Vec<f32>,
    pub active_tiles: u32,
    pub tri_count: u32,
    pub node_count: u32,
    pub receiver_count: u32,
    // Per-frame camera and light state.
    pub inv_clip: Mat4,
    pub sun_to: Vec3,
    pub sun_radiance: [f32; 3],
    pub ambient_scale: f32,
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    pub viewport: [f32; 2],
    // Rebuild bookkeeping.
    last_pos: Vec3,
    last_chunks: Vec<i32>,
    built: bool,
}

/// What the extract step moves into the render world each frame.
#[derive(Resource, Default)]
pub struct OwRtFrame {
    pub version: u64,
    pub nodes: Arc<Vec<[f32; 4]>>,
    pub tris: Arc<Vec<[f32; 4]>>,
    pub receivers: Vec<[f32; 4]>,
    pub tiles: Vec<f32>,
    pub active_tiles: u32,
    pub tri_count: u32,
    pub node_count: u32,
    pub receiver_count: u32,
    pub inv_clip: Mat4,
    pub sun_to: Vec3,
    pub sun_radiance: [f32; 3],
    pub ambient_scale: f32,
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    pub viewport: [f32; 2],
}

/// Render-world state of the pass.
#[derive(Resource, Default)]
pub struct OwRtGpu {
    pub version: u64,
    pub receiver_capacity: usize,
    pub pipeline: Option<ComputePipeline>,
    pub layout: Option<PipelineLayout>,
    pub bgl: Option<BindGroupLayout>,
    pub node_buf: Option<Buffer>,
    pub tri_buf: Option<Buffer>,
    pub recv_buf: Option<Buffer>,
    pub tile_buf: Option<Buffer>,
    pub params_buf: Option<Buffer>,
    pub bind_group: Option<BindGroup>,
    pub failed: bool,
    pub logged: bool,
    pub frames: u64,
}

/// Linear albedo for a solid surface (approximate, for reflections only).
pub fn surface_albedo(s: Surface) -> [f32; 3] {
    let t = s.spec().1;
    // sRGB tint to linear, capped at a physical diffuse albedo.
    let l = |c: f32| (c.min(1.25).powf(2.2) * 0.52).min(0.85);
    [l(t[0]), l(t[1]), l(t[2])]
}

const GRASS: [f32; 3] = [0.10, 0.16, 0.055];
const MEADOW: [f32; 3] = [0.20, 0.24, 0.08];
const SOIL: [f32; 3] = [0.13, 0.10, 0.07];
const ROCK: [f32; 3] = [0.24, 0.23, 0.22];
const GRAVEL: [f32; 3] = [0.30, 0.27, 0.23];
const FOLIAGE_BROAD: [f32; 3] = [0.075, 0.17, 0.045];
const FOLIAGE_CONIFER: [f32; 3] = [0.035, 0.10, 0.045];
const FOLIAGE_BUSH: [f32; 3] = [0.08, 0.15, 0.05];

/// Append the triangles of one mesh with a fixed colour.
pub fn push_mesh_tris(out: &mut Vec<RtTri>, m: &PhotoMesh, col: [f32; 3]) {
    for t in m.indices.chunks_exact(3) {
        let (ia, ib, ic) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if ia >= m.positions.len() || ib >= m.positions.len() || ic >= m.positions.len() {
            continue;
        }
        let p = |i: usize| {
            let v = m.positions[i];
            Vec3::new(v[0], v[1], v[2])
        };
        out.push(RtTri {
            a: p(ia),
            b: p(ib),
            c: p(ic),
            col,
        });
    }
}

/// Append terrain triangles; the colour comes from the land-cover weights
/// stored in the vertex colour.
pub fn push_ground_tris(out: &mut Vec<RtTri>, m: &PhotoMesh) {
    for t in m.indices.chunks_exact(3) {
        let idx = [t[0] as usize, t[1] as usize, t[2] as usize];
        if idx.iter().any(|&i| i >= m.positions.len()) {
            continue;
        }
        let mut w = [0.0f32; 4];
        for &i in &idx {
            if i < m.colors.len() {
                let c = m.colors[i];
                for k in 0..4 {
                    w[k] += c[k] / 3.0;
                }
            }
        }
        let gravel = (1.0 - (w[0] + w[1] + w[2] + w[3])).clamp(0.0, 1.0);
        let mut col = [0.0f32; 3];
        for k in 0..3 {
            col[k] = w[0] * GRASS[k]
                + w[1] * MEADOW[k]
                + w[2] * SOIL[k]
                + w[3] * ROCK[k]
                + gravel * GRAVEL[k];
        }
        let p = |i: usize| {
            let v = m.positions[i];
            Vec3::new(v[0], v[1], v[2])
        };
        out.push(RtTri {
            a: p(idx[0]),
            b: p(idx[1]),
            c: p(idx[2]),
            col,
        });
    }
}

/// Append the ray-tracing triangles of one chunk (terrain, solid surfaces,
/// trees and bushes; grass tufts, wires and glass panes are left out).
pub fn collect_chunk_tris(chunk: &PhotoChunk, out: &mut Vec<RtTri>) {
    push_ground_tris(out, &chunk.ground);
    for (surface, mesh) in &chunk.solid {
        if matches!(
            surface,
            Surface::Glass | Surface::Wire | Surface::PlatformLine
        ) {
            continue;
        }
        push_mesh_tris(out, mesh, surface_albedo(*surface));
    }
    push_mesh_tris(out, &chunk.broad, FOLIAGE_BROAD);
    push_mesh_tris(out, &chunk.conifer, FOLIAGE_CONIFER);
    push_mesh_tris(out, &chunk.bush, FOLIAGE_BUSH);
}

fn tri_centroid(t: &RtTri) -> Vec3 {
    (t.a + t.b + t.c) / 3.0
}

/// Median-split BVH over the triangle soup. Returns the flat node array
/// (two vec4 per node) and the flat triangle array (three vec4 per triangle,
/// reordered so leaf ranges are contiguous).
pub fn build_bvh(tris: &[RtTri]) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
    build_bvh_owned(tris.to_vec())
}

/// Same as `build_bvh`, but consumes the source vector instead of cloning it.
/// The caller takes triangles out of the saved chunk arrays into this vector,
/// so cloning it would double the transient BVH rebuild buffer.
pub fn build_bvh_owned(mut work: Vec<RtTri>) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
    let mut nodes: Vec<[f32; 4]> = Vec::with_capacity(work.len());
    let mut flat: Vec<[f32; 4]> = Vec::with_capacity(work.len() * 6);
    if work.is_empty() {
        return (nodes, flat);
    }
    fn build(
        slice: &mut [RtTri],
        nodes: &mut Vec<[f32; 4]>,
        flat: &mut Vec<[f32; 4]>,
        depth: u32,
    ) -> usize {
        let idx = nodes.len() / 2;
        nodes.push([0.0; 4]);
        nodes.push([0.0; 4]);
        let mut mn = Vec3::splat(f32::INFINITY);
        let mut mx = Vec3::splat(f32::NEG_INFINITY);
        let mut cmn = Vec3::splat(f32::INFINITY);
        let mut cmx = Vec3::splat(f32::NEG_INFINITY);
        for t in slice.iter() {
            for p in [t.a, t.b, t.c] {
                mn = mn.min(p);
                mx = mx.max(p);
            }
            let c = tri_centroid(t);
            cmn = cmn.min(c);
            cmx = cmx.max(c);
        }
        let count = slice.len();
        if count <= 4 || depth >= 44 {
            let first = flat.len() / 3;
            for t in slice.iter() {
                flat.push([t.a.x, t.a.y, t.a.z, t.b.x]);
                flat.push([t.b.y, t.b.z, t.c.x, t.c.y]);
                flat.push([t.c.z, t.col[0], t.col[1], t.col[2]]);
            }
            nodes[idx * 2] = [mn.x, mn.y, mn.z, first as f32];
            nodes[idx * 2 + 1] = [mx.x, mx.y, mx.z, -(count as f32)];
            return idx;
        }
        let ext = cmx - cmn;
        let axis = if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        };
        let mid = count / 2;
        slice.select_nth_unstable_by(mid, |a, b| {
            let ca = tri_centroid(a);
            let cb = tri_centroid(b);
            let (va, vb) = match axis {
                0 => (ca.x, cb.x),
                1 => (ca.y, cb.y),
                _ => (ca.z, cb.z),
            };
            va.total_cmp(&vb)
        });
        let (left, right) = slice.split_at_mut(mid);
        let li = build(left, nodes, flat, depth + 1);
        let ri = build(right, nodes, flat, depth + 1);
        nodes[idx * 2] = [mn.x, mn.y, mn.z, li as f32];
        nodes[idx * 2 + 1] = [mx.x, mx.y, mx.z, ri as f32];
        idx
    }
    build(&mut work, &mut nodes, &mut flat, 0);
    (nodes, flat)
}

/// Pack one receiver into four vec4 for the shader.
pub fn pack_receiver(r: &Receiver) -> Option<[[f32; 4]; 4]> {
    let u = r.right.normalize_or_zero();
    let v = r.up.normalize_or_zero();
    if u.length_squared() < 0.5 || v.length_squared() < 0.5 {
        return None;
    }
    let mut n = u.cross(v).normalize_or_zero();
    if n.length_squared() < 0.5 {
        return None;
    }
    if r.kind == 0 && n.y < 0.0 {
        n = -n;
    }
    Some([
        [r.centre.x, r.centre.y, r.centre.z, r.kind as f32],
        [u.x, u.y, u.z, r.half_w],
        [v.x, v.y, v.z, r.half_h],
        [n.x, n.y, n.z, 0.0],
    ])
}

/// Atlas image: `atlas_px` square, Rgba16Float, written by the compute pass
/// and sampled by the water and glass material.
pub fn atlas_image(cfg: &RtConfig) -> Image {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureUsages};
    let n = cfg.atlas_px().max(8);
    let mut image = Image::new_uninit(
        Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage |=
        TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING;
    let mut sampler = ImageSamplerDescriptor::linear();
    sampler.address_mode_u = ImageAddressMode::ClampToEdge;
    sampler.address_mode_v = ImageAddressMode::ClampToEdge;
    sampler.mag_filter = ImageFilterMode::Linear;
    sampler.min_filter = ImageFilterMode::Linear;
    sampler.mipmap_filter = ImageFilterMode::Nearest;
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

/// Mark the atlas tiles that any receiver rectangle touches on screen.
fn mark_tiles(
    tiles: &mut [f32],
    cfg: &RtConfig,
    clip_from_world: &Mat4,
    viewport: [f32; 2],
    receivers: &[[[f32; 4]; 4]],
) {
    tiles.fill(0.0);
    let t = cfg.tiles.max(1) as f32;
    let vw = viewport[0].max(1.0);
    let vh = viewport[1].max(1.0);
    for r in receivers {
        let c = Vec3::new(r[0][0], r[0][1], r[0][2]);
        let u = Vec3::new(r[1][0], r[1][1], r[1][2]) * r[1][3];
        let v = Vec3::new(r[2][0], r[2][1], r[2][2]) * r[2][3];
        let (mut u0, mut u1, mut v0, mut v1) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        let mut any = false;
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let p = c + u * su + v * sv;
            let clip = *clip_from_world * p.extend(1.0);
            if clip.w <= 0.02 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let sx = (ndc.x * 0.5 + 0.5) * vw;
            let sy = (0.5 - ndc.y * 0.5) * vh;
            u0 = u0.min(sx);
            u1 = u1.max(sx);
            v0 = v0.min(sy);
            v1 = v1.max(sy);
            any = true;
        }
        if !any {
            continue;
        }
        let x0 = ((u0 / vw * t).floor().clamp(0.0, t - 1.0)) as usize;
        let x1 = ((u1 / vw * t).floor().clamp(0.0, t - 1.0)) as usize;
        let y0 = ((v0 / vh * t).floor().clamp(0.0, t - 1.0)) as usize;
        let y1 = ((v1 / vh * t).floor().clamp(0.0, t - 1.0)) as usize;
        if u1 < 0.0 || v1 < 0.0 || u0 > vw || v0 > vh {
            continue;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                tiles[y * cfg.tiles as usize + x] = 1.0;
            }
        }
    }
}

/// Main world, every frame: rebuild the BVH when the chunks or the camera
/// moved, pick the receivers near the camera and mark the active tiles.
#[allow(clippy::too_many_arguments)]
pub fn update_ow_rt(
    kind: Res<SessionKind>,
    mut data: ResMut<OwData>,
    atlas: Option<Res<OwRtAtlas>>,
    sky: Option<Res<OwSkyState>>,
    weather: Option<Res<OwWeather>>,
    mut scene: ResMut<OwRtScene>,
    cameras: Query<(&GlobalTransform, &bevy::camera::Projection), With<MainCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let Some(atlas) = atlas else {
        return;
    };
    if *kind != SessionKind::OpenWorld {
        scene.built = false;
        return;
    }
    let cfg = atlas.config;
    let Ok((cam_tf, cam_proj)) = cameras.single() else {
        return;
    };
    let cam_pos = cam_tf.translation();
    let cam_forward = cam_tf.forward().as_vec3();

    // Rebuild the BVH when chunks came or went, or the camera moved far.
    let mut keys: Vec<i32> = data.rt_tris.keys().copied().collect();
    keys.sort_unstable();
    let chunks_changed = keys != scene.last_chunks;
    let moved = cam_pos.distance(scene.last_pos) > REBUILD_DIST_M;
    if !scene.built || chunks_changed || moved {
        // The GPU storage binding for the triangle array is limited to
        // 128 MB (6 vec4 per triangle, 96 bytes each). A dense junction can
        // hold over a million triangles per chunk, so pick the chunks nearest
        // the camera first and stop at the cap. Without this a city throat
        // with four active chunks fails validation at startup.
        let total: usize = data.rt_tris.values().map(|v| v.len()).sum();
        let mut order: Vec<(f32, i32)> = keys
            .iter()
            .filter_map(|k| {
                let tris = data.rt_tris.get(k)?;
                if tris.is_empty() {
                    return None;
                }
                let mut c = Vec3::ZERO;
                let n = tris.len().min(4096);
                for t in tris.iter().step_by((tris.len() / n).max(1)) {
                    c += (t.a + t.b + t.c) / 3.0;
                }
                let c = c / (n as f32).max(1.0);
                Some((c.distance(cam_pos), *k))
            })
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut all: Vec<RtTri> = Vec::with_capacity(total.min(MAX_RT_TRIS));
        let mut used_chunks = 0usize;
        for (_, k) in &order {
            if all.len() >= MAX_RT_TRIS {
                break;
            }
            if let Some(v) = data.rt_tris.get(k) {
                let take = v.len().min(MAX_RT_TRIS - all.len());
                all.extend_from_slice(&v[..take]);
                used_chunks += 1;
            }
        }
        if all.len() < total {
            info!(
                "Open World RT BVH: capped at {} of {} triangles ({} of {} chunk(s))",
                all.len(),
                total,
                used_chunks,
                keys.len()
            );
        }
        let (nodes, flat) = build_bvh_owned(all);
        scene.version += 1;
        scene.node_count = (nodes.len() / 2) as u32;
        scene.tri_count = flat.len() as u32 / 3;
        scene.nodes = Arc::new(nodes);
        scene.tris = Arc::new(flat);
        scene.last_chunks = keys;
        scene.last_pos = cam_pos;
        scene.built = true;
        if scene.tri_count > 0 {
            info!(
                "Open World RT BVH: {} triangles, {} nodes ({} chunk(s))",
                scene.tri_count,
                scene.node_count,
                scene.last_chunks.len()
            );
        }
    }

    // Receivers near the camera: water planes first (nearest first, up to
    // WATER_CAP), then window glass (nearest first) up to MAX_RECEIVERS.
    // Water is never pushed out by a crowd of nearby windows.
    let mut water_cand: Vec<(f32, [[f32; 4]; 4])> = Vec::new();
    let mut glass_cand: Vec<(f32, [[f32; 4]; 4])> = Vec::new();
    for recs in data.receivers.values() {
        for r in recs {
            let d = r.centre.distance(cam_pos);
            if r.kind == 0 {
                if d > RECEIVER_RANGE_M {
                    continue;
                }
                if let Some(p) = pack_receiver(r) {
                    water_cand.push((d, p));
                }
            } else {
                if d > GLASS_RANGE_M {
                    continue;
                }
                if r.centre.dot(cam_forward) < 0.0 && d > 4.0 {
                    let to = (r.centre - cam_pos).normalize_or_zero();
                    if to.dot(cam_forward) < -0.25 {
                        continue;
                    }
                }
                if let Some(p) = pack_receiver(r) {
                    glass_cand.push((d, p));
                }
            }
        }
    }
    water_cand.sort_by(|a, b| a.0.total_cmp(&b.0));
    glass_cand.sort_by(|a, b| a.0.total_cmp(&b.0));
    water_cand.truncate(WATER_CAP);
    glass_cand.truncate(MAX_RECEIVERS.saturating_sub(water_cand.len()));
    scene.receivers.clear();
    for (_, p) in water_cand.iter().chain(glass_cand.iter()) {
        scene.receivers.extend_from_slice(p);
    }
    scene.receiver_count = (water_cand.len() + glass_cand.len()) as u32;

    let vw = windows
        .single()
        .map(|w| w.resolution.physical_width() as f32)
        .unwrap_or(1280.0);
    let vh = windows
        .single()
        .map(|w| w.resolution.physical_height() as f32)
        .unwrap_or(720.0);
    scene.viewport = [vw.max(1.0), vh.max(1.0)];

    let tiles = cfg.tiles as usize;
    scene.tiles.resize(tiles * tiles, 0.0);
    let base_look = if let Some(sky) = &sky {
        sky_look(solar_position(sky.doy, sky.hour_utc, sky.lat, sky.lon))
    } else {
        sky_look(solar_position(172.0, 13.0, 56.1195, -3.9368))
    };
    let wstate = weather.as_ref().map(|w| w.shown).unwrap_or_default();
    let wl = weather_look(base_look, &wstate);
    let look = wl.sky;
    let day_ev = 12.1 - 1.15 * (1.0 - look.day) + wl.ev_adjust;
    let exposure = 1.2 * 2f32.powf(day_ev);
    let sun_radiance = look.sun_colour * (look.sun_illuminance / std::f32::consts::PI) / exposure;
    scene.sun_to = look.sun_to;
    scene.sun_radiance = sun_radiance.to_array();
    scene.ambient_scale = 0.40;
    scene.zenith = look.zenith.to_array();
    scene.horizon = look.horizon.to_array();
    scene.ground = look.ground.to_array();

    // The camera's clip-from-world matrix. `Projection` carries the custom
    // mirrored rail projection, so the rays match the raster image exactly.
    let view_from_world = Mat4::from(cam_tf.affine().inverse());
    let clip_from_world = cam_proj.get_clip_from_view() * view_from_world;
    scene.inv_clip = clip_from_world.inverse();
    let packed: Vec<[[f32; 4]; 4]> = scene
        .receivers
        .chunks_exact(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();
    let viewport = scene.viewport;
    mark_tiles(&mut scene.tiles, &cfg, &clip_from_world, viewport, &packed);
    scene.active_tiles = scene.tiles.iter().filter(|v| **v > 0.5).count() as u32;
}

/// Render-world copy of the atlas handles and config (extracted each frame).
#[derive(Resource, Default)]
pub struct RenderRtAtlas(pub Option<OwRtAtlas>);

/// Extract: copy the scene into the render world when the version changed,
/// and copy the small per-frame data every frame. (Extract systems can only
/// read the main world, so the big arrays are copied here and the copy is
/// kept in the render-world frame until a new version replaces it.)
pub fn extract_ow_rt(
    main_scene: Extract<Res<OwRtScene>>,
    main_atlas: Extract<Option<Res<OwRtAtlas>>>,
    mut frame: ResMut<OwRtFrame>,
    mut atlas: ResMut<RenderRtAtlas>,
) {
    atlas.0 = main_atlas.as_ref().map(|a| (**a).clone());
    let Some(a) = atlas.0.as_ref() else {
        return;
    };
    if !a.config.enabled {
        return;
    }
    if frame.version != main_scene.version {
        frame.version = main_scene.version;
        frame.nodes = Arc::clone(&main_scene.nodes);
        frame.tris = Arc::clone(&main_scene.tris);
        frame.tri_count = main_scene.tri_count;
        frame.node_count = main_scene.node_count;
    }
    frame.receivers = main_scene.receivers.clone();
    frame.tiles = main_scene.tiles.clone();
    frame.active_tiles = main_scene.active_tiles;
    frame.receiver_count = main_scene.receiver_count;
    frame.inv_clip = main_scene.inv_clip;
    frame.sun_to = main_scene.sun_to;
    frame.sun_radiance = main_scene.sun_radiance;
    frame.ambient_scale = main_scene.ambient_scale;
    frame.zenith = main_scene.zenith;
    frame.horizon = main_scene.horizon;
    frame.ground = main_scene.ground;
    frame.viewport = main_scene.viewport;
}

fn as_bytes<T>(v: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

/// Render world: upload buffers when the scene changed, write the uniform,
/// then run the compute pass before the cameras draw.
#[allow(clippy::too_many_arguments)]
pub fn render_ow_rt(
    mut gpu: ResMut<OwRtGpu>,
    frame: Res<OwRtFrame>,
    atlas: Res<RenderRtAtlas>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    gpu_images: Res<RenderAssets<GpuImage>>,
    mut ctx: RenderContext,
) {
    let Some(atlas) = atlas.0.as_ref() else {
        return;
    };
    let cfg = atlas.config;
    if !cfg.enabled || gpu.failed {
        return;
    }
    let Some(refl_img) = gpu_images.get(&atlas.reflection) else {
        return;
    };
    let Some(refr_img) = gpu_images.get(&atlas.refraction) else {
        return;
    };
    let atlas_px = cfg.atlas_px();

    // Pipeline and bind group layout, created once.
    if gpu.pipeline.is_none() {
        let entries = [
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 4,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 5,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::StorageTexture {
                    access: StorageTextureAccess::WriteOnly,
                    format: TextureFormat::Rgba16Float,
                    view_dimension: TextureViewDimension::D2,
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 6,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::StorageTexture {
                    access: StorageTextureAccess::WriteOnly,
                    format: TextureFormat::Rgba16Float,
                    view_dimension: TextureViewDimension::D2,
                },
                count: None,
            },
        ];
        let bgl = device.create_bind_group_layout("ow_rt_bgl", &entries);
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("ow_rt_layout"),
            bind_group_layouts: &[Some(&*bgl)],
            immediate_size: 0,
        });
        let module = device.create_and_validate_shader_module(ShaderModuleDescriptor {
            label: Some("ow_rt_shader"),
            source: ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(
            &bevy::render::render_resource::RawComputePipelineDescriptor {
                label: Some("ow_rt_pipeline".into()),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("main".into()),
                compilation_options: Default::default(),
                cache: None,
            },
        );
        info!(
            "Open World RT pass ready: {}x{} tiles, {} px/tile, atlas {} px",
            cfg.tiles, cfg.tiles, cfg.tile_px, atlas_px
        );
        gpu.bgl = Some(bgl);
        gpu.layout = Some(layout);
        gpu.pipeline = Some(pipeline);
    }

    // Upload the scene when it changed (or the first time).
    let need_scene = gpu.version != frame.version || gpu.bind_group.is_none();
    if need_scene {
        let empty_nodes = [[0.0f32; 4]; 2];
        let empty_tris = [[0.0f32; 4]; 3];
        let nodes: &[[f32; 4]] = if frame.nodes.is_empty() {
            &empty_nodes
        } else {
            &frame.nodes
        };
        let tris: &[[f32; 4]] = if frame.tris.is_empty() {
            &empty_tris
        } else {
            &frame.tris
        };
        gpu.node_buf = Some(device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("ow_rt_nodes"),
            contents: as_bytes(nodes),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        }));
        gpu.tri_buf = Some(device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("ow_rt_tris"),
            contents: as_bytes(tris),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        }));
        gpu.version = frame.version;
        gpu.receiver_capacity = 0;
        gpu.bind_group = None;
    }

    // Receiver and tile buffers (small, rewritten when they grow).
    let recv_cap = frame.receivers.len().max(4).next_power_of_two();
    if gpu.receiver_capacity < frame.receivers.len() || gpu.recv_buf.is_none() {
        let mut v = frame.receivers.clone();
        v.resize(recv_cap, [0.0; 4]);
        gpu.recv_buf = Some(device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("ow_rt_receivers"),
            contents: as_bytes(&v),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        }));
        gpu.receiver_capacity = recv_cap;
        gpu.bind_group = None;
    } else if let Some(buf) = &gpu.recv_buf {
        if !frame.receivers.is_empty() {
            queue.write_buffer(buf, 0, as_bytes(&frame.receivers));
        }
    }
    let tile_len = (cfg.tiles * cfg.tiles) as usize;
    if gpu.tile_buf.is_none() {
        let v = vec![0.0f32; tile_len];
        gpu.tile_buf = Some(device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("ow_rt_tiles"),
            contents: as_bytes(&v),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        }));
        gpu.bind_group = None;
    } else if let Some(buf) = &gpu.tile_buf {
        let mut v = frame.tiles.clone();
        v.resize(tile_len, 0.0);
        queue.write_buffer(buf, 0, as_bytes(&v));
    }

    // Uniforms: inverse clip matrix + light + grid.
    let mut params = [0.0f32; 64];
    let cols = frame.inv_clip.to_cols_array();
    params[0..16].copy_from_slice(&cols);
    let mut put = |slot: usize, v: [f32; 4]| {
        params[slot * 4..slot * 4 + 4].copy_from_slice(&v);
    };
    put(
        4,
        [
            frame.sun_to.x,
            frame.sun_to.y,
            frame.sun_to.z,
            frame.ambient_scale,
        ],
    );
    put(
        5,
        [
            frame.sun_radiance[0],
            frame.sun_radiance[1],
            frame.sun_radiance[2],
            1.0,
        ],
    );
    put(6, [frame.zenith[0], frame.zenith[1], frame.zenith[2], 0.0]);
    put(
        7,
        [frame.horizon[0], frame.horizon[1], frame.horizon[2], 0.0],
    );
    put(8, [frame.ground[0], frame.ground[1], frame.ground[2], 0.0]);
    put(
        9,
        [
            cfg.tiles as f32,
            cfg.tiles as f32,
            cfg.tile_px as f32,
            atlas_px as f32,
        ],
    );
    put(
        10,
        [
            frame.receiver_count as f32,
            frame.viewport[0],
            frame.viewport[1],
            frame.active_tiles as f32,
        ],
    );
    if gpu.params_buf.is_none() {
        gpu.params_buf = Some(device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("ow_rt_params"),
            contents: as_bytes(&params),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        }));
        gpu.bind_group = None;
    } else if let Some(buf) = &gpu.params_buf {
        queue.write_buffer(buf, 0, as_bytes(&params));
    }

    // Bind group (only rebuilt when buffers or atlas textures change).
    if gpu.bind_group.is_none() {
        let (
            Some(node_buf),
            Some(tri_buf),
            Some(recv_buf),
            Some(tile_buf),
            Some(params_buf),
            Some(bgl),
        ) = (
            &gpu.node_buf,
            &gpu.tri_buf,
            &gpu.recv_buf,
            &gpu.tile_buf,
            &gpu.params_buf,
            &gpu.bgl,
        )
        else {
            return;
        };
        let entries = [
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &**params_buf,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &**node_buf,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &**tri_buf,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 3,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &**recv_buf,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 4,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &**tile_buf,
                    offset: 0,
                    size: None,
                }),
            },
            BindGroupEntry {
                binding: 5,
                resource: BindingResource::TextureView(&refl_img.texture_view),
            },
            BindGroupEntry {
                binding: 6,
                resource: BindingResource::TextureView(&refr_img.texture_view),
            },
        ];
        gpu.bind_group = Some(device.create_bind_group("ow_rt_bind_group", bgl, &entries));
    }

    // Nothing to trace (no receivers on screen, no scene yet, or pass off).
    if frame.version == 0 || frame.active_tiles == 0 || frame.receiver_count == 0 {
        return;
    }
    let Some(pipeline) = &gpu.pipeline else {
        return;
    };
    let Some(bg) = &gpu.bind_group else {
        return;
    };
    let groups = (atlas_px.div_ceil(8)).max(1);
    let encoder = ctx.command_encoder();
    let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
        label: Some("ow_rt_pass"),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, Some(&**bg), &[]);
    pass.dispatch_workgroups(groups, groups, 1);
    drop(pass);
    gpu.frames += 1;
    if !gpu.logged {
        gpu.logged = true;
        info!(
            "Open World RT pass: first dispatch, {} active tile(s), {} receiver(s), {} tri(s), {} node(s)",
            frame.active_tiles, frame.receiver_count, frame.tri_count, frame.node_count
        );
    }
}

/// Marker to keep the failure flag available for the fallback path.
pub static RT_FAILED: AtomicBool = AtomicBool::new(false);

/// One-time logging of a failed pass, then disable it.
pub fn note_rt_failure(gpu: &mut OwRtGpu, err: &str) {
    if !gpu.failed {
        gpu.failed = true;
        RT_FAILED.store(true, Ordering::Relaxed);
        warn!("Open World RT pass disabled: {err}");
    }
}

/// Publish the render-world mesh slab bytes for the Open World memory report.
fn sample_render_mesh_slabs(allocator: Res<bevy::render::mesh::allocator::MeshAllocator>) {
    super::memory::RENDER_MESH_BYTES.store(
        allocator.slabs_size() as usize,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Register the main-world systems and the render-world pass.
pub fn ow_rt_plugins(app: &mut App) {
    let cfg = RtConfig::from_env();
    app.insert_resource(cfg);
    app.insert_resource(OwRtScene::default())
        .insert_resource(OwRtFrame::default())
        .add_systems(Update, update_ow_rt);
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render_app
        .add_systems(Render, sample_render_mesh_slabs)
        .init_resource::<OwRtGpu>()
        .init_resource::<OwRtFrame>()
        .init_resource::<OwRtScene>()
        .init_resource::<RenderRtAtlas>()
        .add_systems(ExtractSchedule, extract_ow_rt)
        .add_systems(
            Render,
            render_ow_rt.before(bevy::render::renderer::RenderGraphSystems::Render),
        );
}

#[cfg(test)]
mod tests {
    use super::super::builder::Receiver;
    use super::*;

    fn tri(x: f32, col: [f32; 3]) -> RtTri {
        RtTri {
            a: Vec3::new(x, 0.0, 0.0),
            b: Vec3::new(x + 1.0, 0.0, 0.0),
            c: Vec3::new(x, 0.0, 1.0),
            col,
        }
    }

    #[test]
    fn bvh_keeps_every_triangle_and_valid_ranges() {
        let tris: Vec<RtTri> = (0..64).map(|i| tri(i as f32, [1.0, 0.0, 0.0])).collect();
        let (nodes, flat) = build_bvh(&tris);
        assert_eq!(flat.len(), tris.len() * 3, "all triangles stored once");
        assert!(nodes.len() >= 4 && nodes.len() % 2 == 0);
        // Walk the tree: every leaf range is inside the triangle array and
        // the union covers every triangle exactly once.
        let mut covered = vec![0u32; tris.len()];
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let n0 = nodes[ni * 2];
            let n1 = nodes[ni * 2 + 1];
            assert!(
                n0[0] <= n1[0] && n0[1] <= n1[1] && n0[2] <= n1[2],
                "box order"
            );
            let b = n1[3];
            if b < 0.0 {
                let first = n0[3] as usize;
                let count = (-b) as usize;
                assert!(count >= 1 && first + count <= tris.len());
                for c in &mut covered[first..first + count] {
                    *c += 1;
                }
            } else {
                stack.push(n0[3] as usize);
                stack.push(b as usize);
                assert!((b as usize) < nodes.len() / 2);
            }
        }
        assert!(covered.iter().all(|&c| c == 1), "each triangle in one leaf");
    }

    #[test]
    fn empty_scene_builds_no_nodes() {
        let (nodes, flat) = build_bvh(&[]);
        assert!(nodes.is_empty() && flat.is_empty());
    }

    #[test]
    fn receivers_pack_with_unit_axes_and_up_normal_for_water() {
        let r = Receiver {
            centre: Vec3::new(1.0, 2.0, 3.0),
            right: Vec3::X,
            up: Vec3::Z * 5.0,
            half_w: 4.0,
            half_h: 2.0,
            kind: 0,
        };
        let p = pack_receiver(&r).expect("packed");
        assert_eq!(p[0], [1.0, 2.0, 3.0, 0.0]);
        assert!((p[1][3] - 4.0).abs() < 1e-6);
        assert!((p[2][3] - 2.0).abs() < 1e-6);
        assert!(p[3][1] > 0.99, "water normal points up");
        let g = Receiver { kind: 1, ..r };
        assert_eq!(pack_receiver(&g).unwrap()[0][3], 1.0);
    }

    #[test]
    fn tile_marking_covers_a_receiver_in_front_of_the_camera() {
        let cfg = RtConfig {
            enabled: true,
            tiles: 8,
            tile_px: 16,
        };
        let clip = Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0);
        let r = Receiver {
            centre: Vec3::new(0.0, 0.0, -10.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_w: 1.0,
            half_h: 1.0,
            kind: 0,
        };
        let p = pack_receiver(&r).unwrap();
        let mut tiles = vec![0.0f32; 64];
        mark_tiles(&mut tiles, &cfg, &clip, [640.0, 360.0], &[p]);
        let active = tiles.iter().filter(|v| **v > 0.5).count();
        assert!(active >= 1 && active < 64, "some tiles active: {active}");
        let behind = Receiver {
            centre: Vec3::new(0.0, 0.0, 10.0),
            ..r
        };
        let mut none = vec![0.0f32; 64];
        mark_tiles(
            &mut none,
            &cfg,
            &clip,
            [640.0, 360.0],
            &[pack_receiver(&behind).unwrap()],
        );
        assert!(none.iter().all(|v| *v < 0.5));
    }

    #[test]
    fn surface_albedo_is_linear_and_bounded() {
        for s in Surface::all() {
            let c = surface_albedo(s);
            assert!(c.iter().all(|v| *v >= 0.0 && *v < 1.0), "{s:?} {c:?}");
        }
    }
}
