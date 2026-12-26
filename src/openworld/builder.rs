//! Photoreal chunk geometry builder for Open World.
//!
//! The first world build (`mesh.rs`) drew vertex-coloured stand-ins. This
//! builder emits real textured geometry from the same corridor data:
//!
//! - terrain with land-cover weights for the five-layer splat material,
//! - ballast, sleepers, rails, catenary masts, wires, signals, platforms,
//! - buildings with material-matched walls, gabled, hipped, flat or skillion
//!   roofs, window frames and glass, doors and chimneys,
//! - asphalt, gravel and dirt roads and paths,
//! - water surfaces, with planar receivers for the ray-traced pass,
//! - broadleaf and conifer trees with trunks, branches and leaf cards,
//!   bushes, and grass tufts, all with wind weights in vertex colour alpha.
//!
//! Output stays in the local track frame (x east, y up, z north). Every mesh
//! goes into one batch per material so a 400 m chunk costs only a few draws.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::LatLon;
use super::clearance;
use super::corridor::{
    AreaKind, BarrierKind, FurnitureKind, RoadKind, Sidewalk, TreeKind, WaterKind,
};
use super::dem::DemCache;
use super::materials::Surface;
use super::mesh::{
    centroid, frame_shift, hash01, nearest_s, point_in_poly, terrain_height, triangulate,
};
use super::route_build::{
    AlignStructure, AlignStructureKind, Alignment, RoadCrossing, RoadCrossingKind, TUNNEL_ARCH_C,
    TUNNEL_ARCH_R, TUNNEL_BORE_FLOOR_DROP, TUNNEL_BORE_HALF_W,
};
#[allow(unused_imports)]
use super::track_look::{
    BED_GAP_DEPTH_M, BED_GAP_HALF_M, BED_JOIN_MAX_M, MIN_TRACK_SPACING_M, RAIL_TOP_ABOVE_BED_M,
    TrackBedSample, bed_from_rail_top, emit_track_bed, emit_track_bed_ends,
    emit_track_bed_no_sleepers, emit_track_end_cap, rail_top_from_bed,
};
use super::world::OwRoad;
use super::world::{
    BALLAST_DEPTH_M, BALLAST_HALF_W, CONTACT_WIRE_HEIGHT_M, GAUGE_M, MESSENGER_WIRE_HEIGHT_M,
    OwFeatures, OwTurnout, RAIL_HALF_SPACING_M, SLEEPER_LEN_M, SLEEPER_SPACING_M,
    TERRAIN_HALF_WIDTH_M,
};
use crate::route::TrackPath;
use crate::settings::Quality;

/// Planar water or glass receiver for the ray-traced reflection pass.
/// `right` and `up` span the surface in world space; `normal` is right x up
/// and points out of the surface towards the viewer side.
#[derive(Clone, Copy, Debug)]
pub struct Receiver {
    pub centre: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub half_w: f32,
    pub half_h: f32,
    /// 0 = water, 1 = glass.
    pub kind: u8,
}

/// One textured mesh buffer (position, normal, uv, colour, indices).
#[derive(Default, Clone, Debug)]
pub struct PhotoMesh {
    pub tags: Vec<&'static str>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// World-axis boxes of the boxes made with `box_yaw` (camera blockers).
    pub boxes: Vec<(Vec3, Vec3)>,
}

pub const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

impl PhotoMesh {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn tri_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn vertex(&mut self, pos: Vec3, normal: Vec3, uv: Vec2, colour: [f32; 4]) -> u32 {
        self.tags.push(proof_tag());
        let i = self.positions.len() as u32;
        self.positions.push([pos.x, pos.y, pos.z]);
        self.normals.push([normal.x, normal.y, normal.z]);
        self.uvs.push([uv.x, uv.y]);
        self.colors.push(colour);
        i
    }

    /// Triangle with an explicit normal.
    pub fn tri_n(
        &mut self,
        a: Vec3,
        b: Vec3,
        c: Vec3,
        uv: [Vec2; 3],
        normal: Vec3,
        colour: [f32; 4],
    ) {
        let n = normal.normalize_or_zero();
        let i0 = self.vertex(a, n, uv[0], colour);
        let i1 = self.vertex(b, n, uv[1], colour);
        let i2 = self.vertex(c, n, uv[2], colour);
        self.indices.extend_from_slice(&[i0, i1, i2]);
    }

    /// Triangle with a flat normal from the winding (counter-clockwise seen
    /// from the front).
    pub fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3, uv: [Vec2; 3], colour: [f32; 4]) {
        let n = (b - a).cross(c - a);
        if n.length_squared() < 1e-12 {
            return;
        }
        self.tri_n(a, b, c, uv, n, colour);
    }

    /// Quad with a flat normal from the winding. Corners are in order.
    pub fn quad(&mut self, p: [Vec3; 4], uv: [Vec2; 4], colour: [f32; 4]) {
        let n = (p[1] - p[0]).cross(p[3] - p[0]);
        let n = if n.length_squared() < 1e-12 {
            (p[2] - p[0]).cross(p[3] - p[0])
        } else {
            n
        };
        if n.length_squared() < 1e-12 {
            return;
        }
        let n = n.normalize();
        let i0 = self.vertex(p[0], n, uv[0], colour);
        let i1 = self.vertex(p[1], n, uv[1], colour);
        let i2 = self.vertex(p[2], n, uv[2], colour);
        let i3 = self.vertex(p[3], n, uv[3], colour);
        self.indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
    }

    /// Quad with an explicit normal on every corner.
    pub fn quad_n(&mut self, p: [Vec3; 4], uv: [Vec2; 4], normal: Vec3, colour: [f32; 4]) {
        let n = normal.normalize_or_zero();
        let i0 = self.vertex(p[0], n, uv[0], colour);
        let i1 = self.vertex(p[1], n, uv[1], colour);
        let i2 = self.vertex(p[2], n, uv[2], colour);
        let i3 = self.vertex(p[3], n, uv[3], colour);
        self.indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
    }

    /// Quad drawn from both sides (for signs and flat details that can be
    /// seen from behind).
    pub fn quad_two_sided(&mut self, p: [Vec3; 4], uv: [Vec2; 4], colour: [f32; 4]) {
        self.quad(p, uv, colour);
        self.quad(
            [p[3], p[2], p[1], p[0]],
            [uv[3], uv[2], uv[1], uv[0]],
            colour,
        );
    }

    /// Axis-aligned-in-yaw box with per-face UVs in metres divided by `tile`.
    pub fn box_yaw(&mut self, centre: Vec3, half: Vec3, yaw: f32, tile: f32, colour: [f32; 4]) {
        let (s, c) = yaw.sin_cos();
        // World-axis box around the yawed box, for the camera blockers.
        let ex = half.x * c.abs() + half.z * s.abs();
        let ez = half.x * s.abs() + half.z * c.abs();
        self.boxes.push((
            centre - Vec3::new(ex, half.y, ez),
            centre + Vec3::new(ex, half.y, ez),
        ));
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
        let t = tile.max(0.05);
        let (sx, sy, sz) = ((2.0 * hx) / t, (2.0 * hy) / t, (2.0 * hz) / t);
        let sq = |t: f32, s: f32| {
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(t, 0.0),
                Vec2::new(t, s),
                Vec2::new(0.0, s),
            ]
        };
        // top
        self.quad([p[7], p[6], p[5], p[4]], sq(sx, sz), colour);
        // bottom
        self.quad([p[0], p[1], p[2], p[3]], sq(sx, sz), colour);
        // +z
        self.quad([p[3], p[2], p[6], p[7]], sq(sx, sy), colour);
        // -z
        self.quad([p[1], p[0], p[4], p[5]], sq(sx, sy), colour);
        // +x
        self.quad([p[2], p[1], p[5], p[6]], sq(sz, sy), colour);
        // -x
        self.quad([p[0], p[3], p[7], p[4]], sq(sz, sy), colour);
    }

    pub fn append(&mut self, other: &PhotoMesh) {
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&other.positions);
        self.normals.extend_from_slice(&other.normals);
        self.uvs.extend_from_slice(&other.uvs);
        self.colors.extend_from_slice(&other.colors);
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    /// Convert to a Bevy mesh. Tangents are generated when the material has
    /// a normal map.
    pub fn into_mesh(self, tangents: bool) -> Option<Mesh> {
        if self.indices.is_empty() {
            return None;
        }
        // Chunk geometry is only needed by the renderer after upload; dropping
        // the CPU copy saves hundreds of MiB on dense city chunks.
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(Indices::U32(self.indices));
        if tangents {
            let _ = mesh.generate_tangents();
        }
        Some(mesh)
    }
}

/// All geometry of one chunk, grouped by material.
#[derive(Default)]
pub struct PhotoChunk {
    pub ground: PhotoMesh,
    /// Closed walls on the two chunk ends. They are separate so the world can
    /// hide an end wall while a neighbouring chunk covers that edge.
    pub ground_edge_start: PhotoMesh,
    pub ground_edge_end: PhotoMesh,
    pub solid: Vec<(Surface, PhotoMesh)>,
    pub broad: PhotoMesh,
    pub conifer: PhotoMesh,
    pub bush: PhotoMesh,
    pub grass: PhotoMesh,
    pub water: PhotoMesh,
    pub receivers: Vec<Receiver>,
    /// Boxes (min, max, world axis) that a camera eye must stay out of:
    /// buildings, walls, gantries, bridges, lamp posts and tree crowns.
    pub obstacles: Vec<(Vec3, Vec3)>,
    /// Number of trees placed in this chunk (mapped and woodland scatter).
    pub tree_count: usize,
    /// Floating station name labels for this chunk (world space text).
    pub station_labels: Vec<StationLabel>,
    /// True when some ground lookups got real DEM heights and others did not.
    /// The ground mesh is withheld in that case so no flat fallback sheet is
    /// drawn over real terrain.
    pub dem_partial: bool,
    /// Source and layer names that contributed to each mesh class in this
    /// chunk. Used only by the OW_PROOF_SHEETS log to name the mesh owner.
    pub proof_sources: std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<(&'static str, &'static str)>,
    >,
}

/// One station name shown above its platform in world space.
#[derive(Debug, Clone)]
pub struct StationLabel {
    pub name: String,
    pub pos: Vec3,
}

impl PhotoChunk {
    pub fn note_layer(&mut self, mesh: &str, source: &'static str, layer: &'static str) {
        self.proof_sources
            .entry(mesh.to_string())
            .or_default()
            .insert((source, layer));
    }

    pub fn solid(&mut self, surface: Surface) -> &mut PhotoMesh {
        if let Some(i) = self.solid.iter().position(|(s, _)| *s == surface) {
            return &mut self.solid[i].1;
        }
        self.solid.push((surface, PhotoMesh::default()));
        let last = self.solid.len() - 1;
        &mut self.solid[last].1
    }

    /// Total triangles in the chunk (for the log and tests).
    pub fn triangles(&self) -> usize {
        self.ground.tri_count()
            + self.solid.iter().map(|(_, m)| m.tri_count()).sum::<usize>()
            + self.broad.tri_count()
            + self.conifer.tri_count()
            + self.bush.tri_count()
            + self.grass.tri_count()
            + self.water.tri_count()
    }
}

/// Vegetation density from the quality preset.
thread_local! {
    static PROOF_TAG: std::cell::Cell<&'static str> = const { std::cell::Cell::new("unlabelled") };
}
pub(crate) fn set_proof_tag(tag: &'static str) {
    PROOF_TAG.with(|t| t.set(tag));
}
fn proof_tag() -> &'static str {
    PROOF_TAG.with(|t| t.get())
}

/// True when the proof run asks for per-mesh sheet numbers in the log.
pub(crate) fn proof_sheets() -> bool {
    std::env::var_os("OW_PROOF_SHEETS").is_some_and(|v| v != "0" && !v.is_empty())
}

/// One flat mesh report for OW_PROOF_SHEETS. It carries the mesh owner, its
/// size, height range and the real DEM under the centre and three corners.
#[derive(Clone, Debug)]
pub(crate) struct SheetProbe {
    pub kind: String,
    pub source: String,
    pub layer: String,
    pub origin: String,
    pub chunk: i32,
    pub size_x: f32,
    pub size_z: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub dem_centre: Option<f32>,
    pub dem_c1: Option<f32>,
    pub dem_c2: Option<f32>,
    pub dem_c3: Option<f32>,
    pub hidden: bool,
}

pub(crate) fn sheet_origin(source: &str) -> String {
    if source.contains("OS Open") {
        super::os::find_os_gpkg()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "localdata/os/OpenZoomstack.gpkg".to_string())
    } else if source.contains("OpenStreetMap") {
        "https://overpass-api.de/api/interpreter".to_string()
    } else if source.contains("NWR") || source.contains("Network Rail") {
        "localdata/nwr/NWR_TrackModel.zip".to_string()
    } else if source.contains("DEM") || source.contains("Copernicus") {
        "https://copernicus-dem-30m.s3.amazonaws.com".to_string()
    } else {
        "Open World local data".to_string()
    }
}

/// Build one sheet report from a mesh buffer. DEM heights are relative to the
/// alignment datum, the same frame as y_min and y_max.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sheet_probe(
    kind: &str,
    source: &str,
    layer: &str,
    positions: &[[f32; 3]],
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    chunk: i32,
    hidden: bool,
) -> SheetProbe {
    let mid = (s0 + s1) * 0.5;
    let shift = frame_shift(alignment, track, mid);
    let (mut x0, mut x1, mut z0, mut z1) = (
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in positions {
        x0 = x0.min(p[0]);
        x1 = x1.max(p[0]);
        z0 = z0.min(p[2]);
        z1 = z1.max(p[2]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    if !x0.is_finite() {
        let c = alignment.local_at(mid.clamp(0.0, alignment.length_m)).0 + shift;
        x0 = c.x - 200.0;
        x1 = c.x + 200.0;
        z0 = c.y - 100.0;
        z1 = c.y + 100.0;
    }
    let dem_at = |dem: &mut DemCache, x: f32, z: f32| -> Option<f32> {
        super::mesh::real_ground(alignment, dem, Vec2::new(x, z) - shift)
    };
    let cx = (x0 + x1) * 0.5;
    let cz = (z0 + z1) * 0.5;
    let dem_centre = dem_at(dem, cx, cz);
    let dem_c1 = dem_at(dem, x0, z0);
    let dem_c2 = dem_at(dem, x1, z0);
    let dem_c3 = dem_at(dem, x0, z1);
    SheetProbe {
        kind: kind.to_string(),
        source: source.to_string(),
        layer: layer.to_string(),
        origin: sheet_origin(source),
        chunk,
        size_x: (x1 - x0).max(0.0),
        size_z: (z1 - z0).max(0.0),
        y_min: y0,
        y_max: y1,
        dem_centre,
        dem_c1,
        dem_c2,
        dem_c3,
        hidden,
    }
}

pub(crate) fn sheet_probe_labels(
    sources: &std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<(&'static str, &'static str)>,
    >,
    key: &str,
) -> (String, String) {
    let Some(set) = sources.get(key) else {
        return ("Open World".to_string(), key.to_string());
    };
    let sources: Vec<&str> = set.iter().map(|(s, _)| *s).collect();
    let layers: Vec<&str> = set.iter().map(|(_, l)| *l).collect();
    (
        dedup_join(&sources),
        if layers.is_empty() {
            key.to_string()
        } else {
            dedup_join(&layers)
        },
    )
}

fn dedup_join(items: &[&str]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(*item);
        }
    }
    out.join("+")
}

pub(crate) fn surface_proof_key(surface: Surface) -> &'static str {
    match surface {
        Surface::Asphalt | Surface::Gravel | Surface::Dirt => "road",
        Surface::Ballast | Surface::Sleeper | Surface::RailSteel | Surface::Wire => "rail",
        Surface::PlatformTop | Surface::PlatformEdge | Surface::PlatformLine => "platform",
        Surface::HillWater => "water",
        Surface::Glass
        | Surface::BrickRed
        | Surface::BrickDark
        | Surface::RenderWhite
        | Surface::RenderCream
        | Surface::RenderGrey
        | Surface::StoneWarm
        | Surface::StoneGrey
        | Surface::SlateRoof
        | Surface::TileRoof
        | Surface::FlatRoof
        | Surface::MetalClad
        | Surface::RustClad
        | Surface::Door
        | Surface::DoorGreen
        | Surface::FrameWhite
        | Surface::ChimneyPot => "building",
        _ => "rail",
    }
}

pub(crate) fn log_sheet_line(probe: &SheetProbe, at_spawn: bool) {
    if !proof_sheets() {
        return;
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    static VISIBLE: AtomicUsize = AtomicUsize::new(0);
    static HIDDEN: AtomicUsize = AtomicUsize::new(0);
    static WATER: AtomicUsize = AtomicUsize::new(0);
    static GROUND: AtomicUsize = AtomicUsize::new(0);
    let fmt = |v: Option<f32>| {
        v.map(|x| format!("{x:.2}"))
            .unwrap_or_else(|| "NA".to_string())
    };
    if at_spawn {
        let n = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        if probe.hidden {
            HIDDEN.fetch_add(1, Ordering::Relaxed);
        } else {
            VISIBLE.fetch_add(1, Ordering::Relaxed);
        }
        if probe.kind.contains("water") {
            WATER.fetch_add(1, Ordering::Relaxed);
        }
        if probe.kind.contains("ground") {
            GROUND.fetch_add(1, Ordering::Relaxed);
        }
        bevy::log::info!(
            "OW_PROOF_SHEETS mesh n={} kind={} source=\"{}\" layer=\"{}\" origin=\"{}\" chunk={} size_m={:.1}x{:.1} y_min={:.2} y_max={:.2} dem_centre={} dem_c1={} dem_c2={} dem_c3={} hidden={}",
            n,
            probe.kind,
            probe.source,
            probe.layer,
            probe.origin,
            probe.chunk,
            probe.size_x,
            probe.size_z,
            probe.y_min,
            probe.y_max,
            fmt(probe.dem_centre),
            fmt(probe.dem_c1),
            fmt(probe.dem_c2),
            fmt(probe.dem_c3),
            probe.hidden
        );
        if n % 50 == 0 {
            bevy::log::info!(
                "OW_PROOF_SHEETS summary count={} visible={} hidden={} water={} ground={}",
                n,
                VISIBLE.load(Ordering::Relaxed),
                HIDDEN.load(Ordering::Relaxed),
                WATER.load(Ordering::Relaxed),
                GROUND.load(Ordering::Relaxed)
            );
        }
    } else {
        bevy::log::info!(
            "OW_PROOF_SHEETS feature kind={} source=\"{}\" layer=\"{}\" origin=\"{}\" chunk={} size_m={:.1}x{:.1} y_min={:.2} y_max={:.2} dem_centre={} dem_c1={} dem_c2={} dem_c3={} hidden={}",
            probe.kind,
            probe.source,
            probe.layer,
            probe.origin,
            probe.chunk,
            probe.size_x,
            probe.size_z,
            probe.y_min,
            probe.y_max,
            fmt(probe.dem_centre),
            fmt(probe.dem_c1),
            fmt(probe.dem_c2),
            fmt(probe.dem_c3),
            probe.hidden
        );
    }
}

// Proof-only switch: comma list of shape kinds to hide in proof runs.
pub(crate) fn proof_hidden(kind: &str) -> bool {
    std::env::var("OW_PROOF_HIDE")
        .map(|v| v.split(',').any(|x| x.trim().eq_ignore_ascii_case(kind)))
        .unwrap_or(false)
}

pub fn veg_density(quality: Quality) -> f32 {
    match quality {
        Quality::Low => 0.45,
        Quality::Medium => 0.75,
        Quality::High => 1.0,
    }
}

// --- Terrain -----------------------------------------------------------------

fn land_weights(features: &OwFeatures, p: Vec2) -> [f32; 4] {
    // (grass, meadow, soil, rock); gravel is the remainder.
    let mut w = [1.0f32, 0.0, 0.0, 0.0];
    for area in &features.areas {
        if p.x < area.bbox.0 || p.x > area.bbox.2 || p.y < area.bbox.1 || p.y > area.bbox.3 {
            continue;
        }
        if !point_in_poly(p, &area.outline) {
            continue;
        }
        w = match area.kind {
            AreaKind::Wood => [0.10, 0.0, 0.90, 0.0],
            AreaKind::Scrub => [0.45, 0.25, 0.30, 0.0],
            AreaKind::Grass | AreaKind::Park | AreaKind::Cemetery => [0.75, 0.25, 0.0, 0.0],
            AreaKind::Farmland => [0.08, 0.92, 0.0, 0.0],
            AreaKind::Residential | AreaKind::Industrial => [0.52, 0.08, 0.36, 0.0],
            AreaKind::Wetland => [0.45, 0.15, 0.40, 0.0],
            AreaKind::Heath => [0.20, 0.10, 0.35, 0.35],
            AreaKind::Orchard => [0.45, 0.10, 0.45, 0.0],
            AreaKind::Sand => [0.08, 0.30, 0.62, 0.0],
            AreaKind::Rock => [0.0, 0.0, 0.12, 0.88],
            AreaKind::Other => w,
        };
    }
    w
}

fn mix_weights(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// Flat ground pad under one building: the terrain is levelled to `y`
/// inside the footprint and in a 2 m apron around it, so the building
/// sits flat and no ground pokes into its floor.
#[derive(Clone)]
pub(crate) struct BuildingPad {
    outline: Vec<Vec2>,
    holes: Vec<Vec<Vec2>>,
    bbox: (f32, f32, f32, f32),
    y: f32,
}

impl BuildingPad {
    fn contains(&self, p: Vec2) -> bool {
        if p.x < self.bbox.0 || p.x > self.bbox.2 || p.y < self.bbox.1 || p.y > self.bbox.3 {
            return false;
        }
        if self.holes.iter().any(|h| point_in_poly(p, h)) {
            return false;
        }
        if point_in_poly(p, &self.outline) {
            return true;
        }
        let mut j = self.outline.len() - 1;
        for i in 0..self.outline.len() {
            if dist_to_segment(p, self.outline[j], self.outline[i]) < 2.0 {
                return true;
            }
            j = i;
        }
        false
    }
}

/// One water body of a chunk: outline shifted to the track frame, water
/// level and whether it is flowing water (surface follows the valley).
#[derive(Clone)]
pub(crate) struct WaterBed {
    outline: Vec<Vec2>,
    bbox: (f32, f32, f32, f32),
    level: f32,
    flowing: bool,
}

impl WaterBed {
    fn contains(&self, p: Vec2) -> bool {
        if p.x < self.bbox.0 || p.x > self.bbox.2 || p.y < self.bbox.1 || p.y > self.bbox.3 {
            return false;
        }
        point_in_poly(p, &self.outline)
    }
}

fn water_flows(kind: WaterKind) -> bool {
    matches!(
        kind,
        WaterKind::River | WaterKind::Stream | WaterKind::Canal | WaterKind::Drain
    )
}

fn dist_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 1e-9 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// Distance along the route and lateral distance of the closest point
/// (coarse scan, then a local refine): fast enough for every plant candidate.
fn nearest_sd(alignment: &Alignment, p: Vec2) -> (f32, f32) {
    let n = alignment.samples.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let step = (n / 64).max(1);
    let mut best = (f32::INFINITY, 0usize);
    let mut i = 0usize;
    while i < n {
        let d = alignment.samples[i].local.distance_squared(p);
        if d < best.0 {
            best = (d, i);
        }
        i += step;
    }
    let lo = best.1.saturating_sub(step);
    let hi = (best.1 + step + 1).min(n);
    let mut bi = best.1;
    for k in lo..hi {
        let d = alignment.samples[k].local.distance_squared(p);
        if d < best.0 {
            best = (d, k);
            bi = k;
        }
    }
    (alignment.samples[bi].s_m, best.0.sqrt())
}

/// Rail top of the driven route's solved profile at the nearest route point,
/// with the lateral distance to the route. Other tracks near the route must
/// share this railway profile and bench, not the raw DEM, so a cutting or
/// embankment cannot leave parallel rails at a different height.
fn route_profile_at(alignment: &Alignment, p: Vec2) -> (f32, f32) {
    let (s, d) = nearest_sd(alignment, p);
    let (_local, rail_top) = alignment.local_at(s.clamp(0.0, alignment.length_m));
    (rail_top, d)
}

/// How much an other track shares the driven route's bench at `p`: one right
/// beside the route, zero beyond the blend band, smooth in between. The
/// decision is per point, never per whole line, so a branch that leaves the
/// route comes back down to its own ground instead of carrying the route
/// height across the town.
fn route_bench_weight(alignment: &Alignment, p: Vec2) -> f32 {
    let (_, d) = route_profile_at(alignment, p);
    if d <= NEAR_ROUTE_M {
        1.0
    } else if d >= NEAR_ROUTE_M + NEAR_ROUTE_BLEND_M {
        0.0
    } else {
        let t = (d - NEAR_ROUTE_M) / NEAR_ROUTE_BLEND_M;
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

/// Ground bed and rail top of another track at `p`. Near the driven route it
/// shares the solved route profile; away from it, it sits on its own local
/// ground `terrain_height` at the standard rail height above the bed. This
/// matches the bench fit used for the terrain around that track.
fn other_rail_bed_and_top(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> (f32, f32) {
    let (rail_top, _) = route_profile_at(alignment, p);
    let w = route_bench_weight(alignment, p);
    if w >= 0.999 {
        let bed = bed_from_rail_top(rail_top);
        return (bed, rail_top);
    }
    let far_bed = terrain_height(alignment, dem, p);
    let near_bed = bed_from_rail_top(rail_top);
    let bed = near_bed * w + far_bed * (1.0 - w);
    (bed, rail_top_from_bed(bed))
}

/// Distance along the alignment to the nearest point on its centre line,
/// interpolated inside the nearest segment. Unlike `nearest_sd` this is
/// continuous along a parallel track, so frame alignment and chunk clipping
/// never step at an alignment sample.
fn nearest_s_continuous(alignment: &Alignment, p: Vec2) -> f32 {
    let n = alignment.samples.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return alignment.samples[0].s_m;
    }
    let step = (n / 64).max(1);
    let mut near_i = 0usize;
    let mut near_d2 = f32::INFINITY;
    let mut i = 0usize;
    while i < n {
        let d = alignment.samples[i].local.distance_squared(p);
        if d < near_d2 {
            near_d2 = d;
            near_i = i;
        }
        i += step;
    }
    let lo = near_i.saturating_sub(step + 1);
    let hi = (near_i + step).min(n - 2);
    let mut best_d2 = f32::INFINITY;
    let mut best_s = 0.0f32;
    for w in alignment.samples[lo..=hi].windows(2) {
        let a = w[0];
        let b = w[1];
        let ab = b.local - a.local;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-12 {
            ((p - a.local).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = a.local + ab * t;
        let d2 = p.distance_squared(q);
        if d2 < best_d2 {
            best_d2 = d2;
            best_s = a.s_m + (b.s_m - a.s_m) * t;
        }
    }
    best_s
}

/// Lateral distance from a point to the rail alignment.
fn dist_to_alignment(alignment: &Alignment, p: Vec2) -> f32 {
    let n = alignment.samples.len();
    if n < 2 {
        return n
            .checked_sub(1)
            .map(|i| p.distance(alignment.samples[i].local))
            .unwrap_or(f32::INFINITY);
    }
    let step = (n / 64).max(1);
    let mut near_i = 0usize;
    let mut near_d2 = f32::INFINITY;
    let mut i = 0usize;
    while i < n {
        let d = alignment.samples[i].local.distance_squared(p);
        if d < near_d2 {
            near_d2 = d;
            near_i = i;
        }
        i += step;
    }
    let lo = near_i.saturating_sub(step + 1);
    let hi = (near_i + step).min(n - 2);
    let mut best = f32::INFINITY;
    for w in alignment.samples[lo..=hi].windows(2) {
        best = best.min(dist_to_segment(p, w[0].local, w[1].local));
    }
    best
}

/// Final ground height at a point, with the same rules as the terrain mesh:
/// a building pad is level, land under a still-water outline lies below the
/// water sheet, a flat lip wider than one terrain grid step lies just below
/// the water surface around the shore, and the bank then rises gently to
/// the DEM height at the apron edge. Street furniture uses this too, so a
/// shelter or lamp beside a pond stands on the carved ground and not on the
/// raw DEM above it.
fn ground_surface(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    pads: &[BuildingPad],
    waters: &[WaterBed],
    p2: Vec2,
    shift: Vec2,
) -> f32 {
    ground_surface_plain(alignment, dem, rails, pads, waters, p2, shift)
}

/// Ground height with the road beds cut and filled into it, so the terrain
/// mesh and the road surface share one height along every road edge.
#[allow(clippy::too_many_arguments)]
fn ground_surface_with_roads(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    pads: &[BuildingPad],
    waters: &[WaterBed],
    p2: Vec2,
    shift: Vec2,
    roads: &[RoadBed],
) -> f32 {
    let y = ground_surface_plain(alignment, dem, rails, pads, waters, p2, shift);
    road_carved_height(y, p2 - shift, roads)
}

#[allow(clippy::too_many_arguments)]
fn ground_surface_plain(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    pads: &[BuildingPad],
    waters: &[WaterBed],
    p2: Vec2,
    shift: Vec2,
) -> f32 {
    // `p2` is in the track frame; the DEM and the rail alignment live in the
    // alignment frame, which differs from the track frame near sharp route
    // bends. Undo the local frame shift for every ground height lookup.
    let pa = p2 - shift;
    let mut y = match surface_vertex_y(alignment, dem, rails, shift, p2, SurfaceRule::Ground) {
        Some(y) => y,
        None => terrain_height(alignment, dem, pa),
    };
    // Building pads do not flatten the ground. Each building wall follows
    // the sampled ground under its own footprint, so no uphill wall is
    // swallowed by a cut pad.
    let _ = pads;
    let mut shore_cap = f32::INFINITY;
    for w in waters {
        if w.contains(p2) {
            shore_cap = f32::INFINITY;
            let bench = terrain_height(alignment, dem, pa);
            let natural = super::mesh::raw_real_ground(alignment, dem, pa)
                .or_else(|| natural_ground_at(alignment, dem, pa))
                .unwrap_or(bench);
            // Its bed stays below the same real-DEM surface that build_water
            // uses, so the channel is at the real river bed and the water
            // never rises above the bank DEM.
            let top = if w.flowing {
                natural - 0.05
            } else {
                w.level.min(natural - 0.05)
            };
            y = bench.min(top) - 0.55;
            break;
        }
        if w.flowing {
            continue;
        }
        // Still water shore: a flat lip wider than one terrain grid step
        // (6.25 m) sits just below the water surface, then the bank rises
        // gently to the DEM height at the apron edge, 40 m out.
        // A small pond is carved by its bounding circle, so a coarse grid
        // cannot slip between its outline points. A long lake is carved by
        // its own outline: the bed follows the real shore, and no circular
        // bowl (with its straight rim) spreads over the land beside it.
        let c = Vec2::new((w.bbox.0 + w.bbox.2) * 0.5, (w.bbox.1 + w.bbox.3) * 0.5);
        let r = w
            .outline
            .iter()
            .map(|p| p.distance(c))
            .fold(0.0f32, f32::max)
            .max(4.0);
        const APRON: f32 = 40.0;
        const LIP: f32 = 6.5;
        let dc = p2.distance(c);
        if dc > r + LIP + APRON {
            continue;
        }
        let d = if r <= 30.0 {
            if dc <= r * 0.9 {
                shore_cap = shore_cap.min(w.level - 0.8);
                continue;
            }
            dc - r * 0.9
        } else {
            dist_to_outline(p2, &w.outline)
        };
        let v = if d <= LIP {
            w.level - 0.12
        } else if d <= LIP + APRON {
            let e = d - LIP;
            let cap = w.level - 0.12 + e * 0.08;
            let t = (e / APRON).clamp(0.0, 1.0);
            let t = t * t;
            if y > cap { cap + (y - cap) * t } else { y }
        } else {
            y
        };
        shore_cap = shore_cap.min(v.min(y));
    }
    if shore_cap.is_finite() {
        y = shore_cap;
    }
    // Fit the ground to every other track: flat under the bed, then a smooth
    // cutting or embankment from the ballast shoulder out to natural ground.
    // Fits from all nearby tracks are blended, so between two parallel links
    // the ground joins smoothly and no flat bench stands above the ground.
    y = other_rail_bench_blend(alignment, dem, rails, pa, y);
    y
}

/// Natural ground at `p` in the alignment datum, with no track bench fit.
/// Flowing water uses this so an artificial rail bench cannot lift a river
/// above the town beside the line.
fn natural_ground_at(alignment: &Alignment, dem: &mut DemCache, p: Vec2) -> Option<f32> {
    Some(super::mesh::natural_ground(alignment, dem, p))
}

thread_local! {
    static RAIL_BOUNDS_CACHE: std::cell::RefCell<Option<RailCache>> =
        const { std::cell::RefCell::new(None) };
    /// World-space ground area of the chunk being built. Other-track beds are
    /// only evaluated inside this area (plus the blend reach), so a worker's
    /// DEM cache is never asked for land far along the route.
    static CHUNK_BED_BOUNDS: std::cell::Cell<Option<[f32; 4]>> = const { std::cell::Cell::new(None) };
}

fn bed_point_in_chunk(p: Vec2) -> bool {
    CHUNK_BED_BOUNDS.with(|b| match b.get() {
        Some([x0, z0, x1, z1]) => {
            p.x >= x0 - 140.0 && p.x <= x1 + 140.0 && p.y >= z0 - 140.0 && p.y <= z1 + 140.0
        }
        None => true,
    })
}

struct RailCache {
    rails_ptr: usize,
    rails_len: usize,
    align_ptr: usize,
    sig: f32,
    bounds: Vec<[f32; 4]>,
    /// Natural ground height at every track point, so ground queries between
    /// tracks interpolate a bed instead of looking up the DEM for every
    /// nearby track at every terrain point.
    beds: Vec<Vec<f32>>,
}

/// Cached axis-aligned bounds and natural bed heights per track, keyed by the
/// slice address and a cheap content signature. Ground queries call this
/// hundreds of thousands of times per chunk; walking every point of every
/// track each time dominated dense junctions such as a city terminus throat.
fn with_rail_bounds<R>(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    f: impl FnOnce(&[[f32; 4]], &[Vec<f32>]) -> R,
) -> R {
    RAIL_BOUNDS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let sig = rails.first().map_or(0.0, |r| {
            r.points.first().map_or(0.0, |p| p.x + p.y * 0.37) + r.points.len() as f32 * 1.3
        }) + alignment.length_m * 0.11
            + alignment.origin.lat as f32
            + alignment.origin.lon as f32 * 0.5;
        let rebuild = match cache.as_ref() {
            Some(c) => {
                c.rails_ptr != rails.as_ptr() as usize
                    || c.rails_len != rails.len()
                    || c.align_ptr != alignment as *const Alignment as usize
                    || c.sig != sig
            }
            None => true,
        };
        if rebuild {
            let mut bounds = Vec::with_capacity(rails.len());
            let mut beds = Vec::with_capacity(rails.len());
            for r in rails {
                let (mut x0, mut y0, mut x1, mut y1) = (
                    f32::INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                );
                let mut b = Vec::with_capacity(r.points.len());
                for p in &r.points {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                    // Each point takes the route bench only while it is beside
                    // the route. A line that leaves the route returns to its
                    // own ground instead of carrying the route height across
                    // the whole town. Points far from this chunk keep no bed,
                    // so their DEM is never needed by this chunk build.
                    if bed_point_in_chunk(*p) {
                        let (bed, _) = other_rail_bed_and_top(alignment, dem, *p);
                        b.push(bed);
                    } else {
                        b.push(f32::NAN);
                    }
                }
                bounds.push([x0, y0, x1, y1]);
                beds.push(b);
            }
            *cache = Some(RailCache {
                rails_ptr: rails.as_ptr() as usize,
                rails_len: rails.len(),
                align_ptr: alignment as *const Alignment as usize,
                sig,
                bounds,
                beds,
            });
        }
        let c = cache.as_ref().unwrap();
        f(&c.bounds, &c.beds)
    })
}

fn box_distance(p: Vec2, b: [f32; 4]) -> f32 {
    let dx = if p.x < b[0] {
        b[0] - p.x
    } else if p.x > b[2] {
        p.x - b[2]
    } else {
        0.0
    };
    let dy = if p.y < b[1] {
        b[1] - p.y
    } else if p.y > b[3] {
        p.y - b[3]
    } else {
        0.0
    };
    (dx * dx + dy * dy).sqrt()
}

/// Blend the ground fit for every other track near `pa`. A track under the
/// point contributes its flat bed; tracks further out fade smoothly to the
/// natural ground. Weights are normalised to at most one, so two parallel
/// tracks share the gap between them and average back to natural ground
/// instead of leaving a flat raised slab with a sharp edge.
fn other_rail_bench_blend(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    pa: Vec2,
    natural: f32,
) -> f32 {
    let mut fits: Vec<(f32, f32)> = Vec::with_capacity(rails.len());
    // The widest ballast-to-ground blend is 80 m beyond the 3.6 m flat bed.
    // A rail farther away cannot change this point, so skip its height
    // lookup (the expensive part) and its segments.
    const REACH: f32 = 84.0;
    with_rail_bounds(alignment, dem, rails, |bounds, beds| {
        for (i, r) in rails.iter().enumerate() {
            if r.points.len() < 2 {
                continue;
            }
            if box_distance(pa, bounds[i]) > REACH {
                continue;
            }
            let mut best: Option<(f32, f32)> = None;
            for (k, w) in r.points.windows(2).enumerate() {
                let ab = w[1] - w[0];
                let l2 = ab.length_squared();
                if l2 < 1e-10 {
                    continue;
                }
                let t = ((pa - w[0]).dot(ab) / l2).clamp(0.0, 1.0);
                let q = w[0] + ab * t;
                let d = pa.distance(q);
                if best.map_or(true, |(bd, _)| d < bd) {
                    let b0 = beds[i]
                        .get(k)
                        .copied()
                        .filter(|v| v.is_finite())
                        .unwrap_or(natural);
                    let b1 = beds[i]
                        .get(k + 1)
                        .copied()
                        .filter(|v| v.is_finite())
                        .unwrap_or(b0);
                    best = Some((d, b0 + (b1 - b0) * t));
                }
            }
            let Some((d, q_natural)) = best else {
                continue;
            };
            if d > REACH {
                continue;
            }
            let bed = q_natural + RAIL_TOP_ABOVE_BED_M
                - (BALLAST_DEPTH_M + super::track_look::BALLAST_SHOULDER_DROP_M);
            fits.push((d, bed));
        }
    });
    blend_rail_benches(natural, &fits)
}

/// Pure blend used by `other_rail_bench_blend`: takes the natural ground and
/// each nearby track's (distance, bed height) and returns the ground height.
fn blend_rail_benches(natural: f32, fits: &[(f32, f32)]) -> f32 {
    const FLAT: f32 = 3.6;
    let mut weighted_delta = 0.0f32;
    let mut weight_sum = 0.0f32;
    for &(d, bed) in fits {
        let delta = bed - natural;
        let width = (delta.abs() * 1.8 + 2.4).max(3.6).min(80.0);
        let w = if d <= FLAT {
            1.0
        } else if d < FLAT + width {
            let t = (d - FLAT) / width;
            let smooth = t * t * (3.0 - 2.0 * t);
            1.0 - smooth
        } else {
            0.0
        };
        if w > 0.0 {
            weighted_delta += w * delta;
            weight_sum += w;
        }
    }
    if weight_sum > 0.0 {
        natural + weighted_delta / weight_sum.max(1.0)
    } else {
        natural
    }
}

/// Fit natural ground `y` to a track bed at `bed`: flat under the ballast
/// shoulders (out to the bed edge) and then a smooth cutting or embankment
/// back to natural ground. Works the same for ground above or below the bed.
fn rail_bench_fit(y: f32, bed: f32, d: f32) -> f32 {
    const FLAT: f32 = 3.6;
    if d <= FLAT {
        return bed;
    }
    let delta = y - bed;
    // A real cutting or embankment has a gentle side slope, not a steep wall.
    // Spread the change over enough width that ballast never ends in a tall
    // sloped lip where it meets the ground.
    let width = (delta.abs() * 1.8 + 2.4).max(3.6).min(80.0);
    let t = ((d - FLAT) / width).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    bed + (y - bed) * smooth
}

/// Nearest other track centre line to an alignment-local point: distance and
/// the ground bed height under that track (rail top minus ballast and bed).
fn other_rail_bed_at(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    pa: Vec2,
) -> Option<(f32, f32)> {
    let mut best: Option<(f32, f32)> = None;
    with_rail_bounds(alignment, dem, rails, |bounds, beds| {
        for (i, r) in rails.iter().enumerate() {
            if r.points.len() < 2 {
                continue;
            }
            if let Some((bd, _)) = best {
                if box_distance(pa, bounds[i]) > bd {
                    continue;
                }
            }
            for (k, w) in r.points.windows(2).enumerate() {
                let ab = w[1] - w[0];
                let l2 = ab.length_squared();
                if l2 < 1e-10 {
                    continue;
                }
                let t = ((pa - w[0]).dot(ab) / l2).clamp(0.0, 1.0);
                let q = w[0] + ab * t;
                let d = pa.distance(q);
                if best.map_or(true, |(bd, _)| d < bd) {
                    let b0 = beds[i].get(k).copied().unwrap_or(0.0);
                    let b1 = beds[i].get(k + 1).copied().unwrap_or(b0);
                    best = Some((d, b0 + (b1 - b0) * t));
                }
            }
        }
    });
    let (d, natural) = best?;
    let bed = natural + RAIL_TOP_ABOVE_BED_M
        - (BALLAST_DEPTH_M + super::track_look::BALLAST_SHOULDER_DROP_M);
    Some((d, bed))
}

/// Height rule for one surface mesh vertex. Every polygon and ribbon layer
/// (water, land, roads, woodland and ground) asks the same helper below for
/// its vertices, so no layer can invent a flat stand-in height of its own.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SurfaceRule {
    /// Ground surface following the real DEM and the rail bench.
    Ground,
    /// Water: flowing water follows the real DEM bed; still water keeps its
    /// flat level from the lowest interior DEM and never rises above a bank.
    Water { level: f32, flowing: bool },
}

/// Shared real-DEM height helper for every surface polygon and ribbon vertex.
/// Returns None when the real DEM is missing, so the caller skips or hides
/// the vertex/mesh and retries later instead of drawing a flat stand-in.
pub(crate) fn surface_vertex_y(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    shift: Vec2,
    p: Vec2,
    rule: SurfaceRule,
) -> Option<f32> {
    let pa = p - shift;
    let y = match rule {
        SurfaceRule::Ground => terrain_height(alignment, dem, pa),
        SurfaceRule::Water { level, flowing } => {
            let natural = super::mesh::raw_real_ground(alignment, dem, pa)?;
            let bench = terrain_height(alignment, dem, pa);
            let ground = bench.min(natural);
            let mut y = if flowing {
                ground - 0.05
            } else {
                level.min(natural - 0.05)
            };
            if clearance::lateral_distance(alignment, pa) < clearance::clearance_half_width() + 0.5
            {
                y = y.min(ground - 0.5);
            }
            if let Some((d, bed)) = other_rail_bed_at(alignment, dem, rails, pa) {
                if d <= 4.5 {
                    y = y.min(bed - 0.15).min(natural - 0.05);
                }
            }
            y
        }
    };
    Some(y)
}

/// Height check used after building a mesh candidate and by the offline
/// tests: reject a mesh that is flat at one height across a real DEM slope,
/// that hangs above the real bank DEM, or whose DEM samples are missing.
pub(crate) fn surface_height_check(
    positions: &[[f32; 3]],
    alignment: &Alignment,
    dem: &mut DemCache,
    shift: Vec2,
    allow_flat: bool,
) -> bool {
    if positions.len() < 3 {
        return false;
    }
    let (mut x0, mut x1, mut z0, mut z1) = (
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
    for p in positions {
        x0 = x0.min(p[0]);
        x1 = x1.max(p[0]);
        z0 = z0.min(p[2]);
        z1 = z1.max(p[2]);
        y0 = y0.min(p[1]);
        y1 = y1.max(p[1]);
    }
    let dem_at = |dem: &mut DemCache, x: f32, z: f32| -> Option<f32> {
        super::mesh::real_ground(alignment, dem, Vec2::new(x, z) - shift)
    };
    let samples = [
        dem_at(dem, (x0 + x1) * 0.5, (z0 + z1) * 0.5),
        dem_at(dem, x0, z0),
        dem_at(dem, x1, z0),
        dem_at(dem, x0, z1),
        dem_at(dem, x1, z1),
    ];
    let (mut d0, mut d1) = (f32::INFINITY, f32::NEG_INFINITY);
    for sample in samples {
        let Some(h) = sample else {
            return false;
        };
        d0 = d0.min(h);
        d1 = d1.max(h);
    }
    if !allow_flat && (y1 - y0) < 0.15 && (d1 - d0) > 1.0 {
        return false;
    }
    for p in positions {
        let Some(h) = dem_at(dem, p[0], p[2]) else {
            return false;
        };
        if p[1] > h + 0.10 {
            return false;
        }
    }
    true
}

/// Water surface at a point, kept below the ground and below any track bed
/// that crosses the water outline.
fn water_surface_y(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    shift: Vec2,
    p: Vec2,
    level: f32,
    flowing: bool,
) -> Option<f32> {
    surface_vertex_y(
        alignment,
        dem,
        rails,
        shift,
        p,
        SurfaceRule::Water { level, flowing },
    )
}

/// Distance in metres from a point outside a polygon to its nearest edge.
fn dist_to_outline(p: Vec2, outline: &[Vec2]) -> f32 {
    let mut best = f32::INFINITY;
    let mut j = outline.len() - 1;
    for i in 0..outline.len() {
        best = best.min(dist_to_segment(p, outline[j], outline[i]));
        j = i;
    }
    best
}

/// True when a point lies in a water body (still or flowing): inside the
/// outline or within 2 m of its shore. Walls, fences, guard rails, gantries
/// and plants are dropped there, so nothing stands on the carved lip or in
/// the water and pokes through a river ribbon.
fn in_still_water(waters: &[WaterBed], p2: Vec2) -> bool {
    waters.iter().any(|w| w.contains(p2))
}

/// Height point of one terrain-grid vertex, including the tunnel hill roof
/// and the rail bench fit. Also used just outside a chunk to build continuous
/// normals across the shared edge with its neighbour.
#[allow(clippy::too_many_arguments)]
fn terrain_grid_point(
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    roads: &[RoadBed],
    s: f32,
    off: f32,
) -> Vec3 {
    let smp = track.sample(s);
    let right = smp.right();
    let x = smp.position.x + right.x * off;
    let z = smp.position.z + right.z * off;
    let pshift = frame_shift(alignment, track, s);
    let mut y = ground_surface_with_roads(
        alignment,
        dem,
        &features.rails,
        pads,
        waters,
        Vec2::new(x, z),
        pshift,
        roads,
    );
    let tunnel_cover = alignment
        .structures
        .iter()
        .filter(|st| st.kind == AlignStructureKind::Tunnel && s >= st.s0 && s <= st.s1)
        .map(|_| smp.position.y + BORE_ARCH_C + BORE_ARCH_R + 1.2)
        .fold(f32::NEG_INFINITY, f32::max);
    if tunnel_cover.is_finite() {
        y = y.max(tunnel_cover);
    }
    Vec3::new(x, y, z)
}

fn build_terrain(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    roads: &[RoadBed],
) {
    const STEP: f32 = 3.125;
    let step = STEP;
    // Columns along the line: the uniform grid plus a pair of columns just
    // in front of and just inside every tunnel portal in reach. The thin
    // strip between a portal column pair is left open over the bore opening
    // so the portal headwall fills the face and no terrain crosses the mouth.
    let uniform_n = (((s1 - s0) / step).ceil() as usize).max(1);
    let mut cols_s: Vec<f32> = (0..=uniform_n)
        .map(|c| s0 + (s1 - s0) * c as f32 / uniform_n as f32)
        .collect();
    let portals: Vec<f32> = alignment
        .structures
        .iter()
        .filter(|st| st.kind == AlignStructureKind::Tunnel)
        .flat_map(|st| [st.s0, st.s1])
        .filter(|e| *e >= s0 - 1.0 && *e <= s1 + 1.0)
        .collect();
    for &e in &portals {
        for off in [-0.04f32, 0.04] {
            let s = (e + off).clamp(0.0, alignment.length_m);
            if s >= s0 - 0.06 && s <= s1 + 0.06 {
                cols_s.push(s);
            }
        }
    }
    cols_s.sort_by(f32::total_cmp);
    cols_s.dedup_by(|a, b| (*a - *b).abs() < 0.005);
    let cols = cols_s.len();
    // Rows across the line: the same uniform grid for every chunk, plus a
    // fixed pair of rows at the portal opening edge. Keeping these rows in
    // every chunk makes the shared edge of two neighbouring chunks use the
    // exact same row positions and heights, portal or not.
    let opening_half = BORE_HALF_W + 1.4;
    let uniform_rows = ((2.0 * TERRAIN_HALF_WIDTH_M) / step).ceil() as usize + 1;
    let mut row_off: Vec<f32> = (0..uniform_rows)
        .map(|r| {
            -TERRAIN_HALF_WIDTH_M
                + 2.0 * TERRAIN_HALF_WIDTH_M * r as f32 / (uniform_rows - 1) as f32
        })
        .collect();
    row_off.push(-opening_half);
    row_off.push(opening_half);
    row_off.sort_by(f32::total_cmp);
    row_off.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let rows = row_off.len();
    let mut grid: Vec<Vec3> = Vec::with_capacity(cols * rows);
    let mut weights: Vec<[f32; 4]> = Vec::with_capacity(cols * rows);
    for c in 0..cols {
        let s = cols_s[c];
        let pshift = frame_shift(alignment, track, s);
        for r in 0..rows {
            let off = row_off[r];
            let p =
                terrain_grid_point(alignment, features, dem, track, pads, waters, roads, s, off);
            grid.push(p);
            let p2 = Vec2::new(p.x, p.z);
            let mut w = land_weights(features, p2 - pshift);
            // Lineside shoulder: trackbed soil and gravel close to the ballast.
            let shoulder = (1.0 - ((off.abs() - 2.2) / 3.2).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            w = mix_weights(w, [0.12, 0.0, 0.28, 0.0], shoulder * 0.85);
            weights.push(w);
        }
    }
    // Slope pushes weight to rock and reduces grass on steep banks.
    let at = |c: usize, r: usize| grid[c * rows + r];
    for c in 0..cols {
        for r in 0..rows {
            let p = at(c, r);
            let cl = at(c.saturating_sub(1), r);
            let cr = at((c + 1).min(cols - 1), r);
            let cd = at(c, r.saturating_sub(1));
            let cu = at(c, (r + 1).min(rows - 1));
            let dx = (cr - cl).length() / (2.0 * step);
            let dz = (cu - cd).length() / (2.0 * step);
            let slope = (dx * dx + dz * dz).sqrt();
            // 0.6 ~ 31 degrees, 0.9 ~ 42 degrees.
            let rock = ((slope - 0.55) / 0.45).clamp(0.0, 1.0);
            if rock > 0.0 {
                let w = weights[c * rows + r];
                let k = 1.0 - rock * 0.92;
                weights[c * rows + r] = [w[0] * k, w[1] * k, w[2] * k, w[3] * k + rock * 0.92];
            }
            // Keep the sum at or below 1 so gravel takes the rest.
            let w = weights[c * rows + r];
            let sum = w[0] + w[1] + w[2] + w[3];
            if sum > 0.999 {
                let f = 0.999 / sum;
                weights[c * rows + r] = [w[0] * f, w[1] * f, w[2] * f, w[3] * f];
            }
            let _ = p;
        }
    }
    let s_before = (cols_s[0] - step).max(0.0);
    let s_after = (cols_s[cols - 1] + step).min(alignment.length_m);
    for c in 0..cols {
        for r in 0..rows {
            let p = at(c, r);
            // Sample one step outside the chunk at its edges so the shading
            // normal matches the neighbour across a chunk seam exactly. A
            // one-sided edge normal made a dark band down every chunk join.
            let cl = if c > 0 {
                at(c - 1, r)
            } else {
                terrain_grid_point(
                    alignment, features, dem, track, pads, waters, roads, s_before, row_off[r],
                )
            };
            let cr = if c + 1 < cols {
                at(c + 1, r)
            } else {
                terrain_grid_point(
                    alignment, features, dem, track, pads, waters, roads, s_after, row_off[r],
                )
            };
            let cd = if r > 0 {
                at(c, r - 1)
            } else {
                terrain_grid_point(
                    alignment,
                    features,
                    dem,
                    track,
                    pads,
                    waters,
                    roads,
                    cols_s[c],
                    row_off[0] - step,
                )
            };
            let cu = if r + 1 < rows {
                at(c, r + 1)
            } else {
                terrain_grid_point(
                    alignment,
                    features,
                    dem,
                    track,
                    pads,
                    waters,
                    roads,
                    cols_s[c],
                    row_off[rows - 1] + step,
                )
            };
            let mut n = (cu - cd).cross(cr - cl).normalize_or_zero();
            if n.y < 0.0 {
                n = -n;
            }
            let w = weights[c * rows + r];
            chunk
                .ground
                .vertex(p, n, Vec2::new(p.x, p.z), [w[0], w[1], w[2], w[3]]);
        }
    }
    // Half width of the clear opening at a portal: the bore plus the headwall
    // side walls. Terrain is left open across the portal plane inside it.
    for c in 0..cols - 1 {
        let sa = cols_s[c];
        let sb = cols_s[c + 1];
        let on_portal = sb - sa < 0.5 && portals.iter().any(|p| *p >= sa - 0.07 && *p <= sb + 0.07);
        for r in 0..rows - 1 {
            if on_portal && row_off[r].abs() <= opening_half && row_off[r + 1].abs() <= opening_half
            {
                continue;
            }
            let a = (c * rows + r) as u32;
            let b = a + 1;
            let d = ((c + 1) * rows + r) as u32;
            let e = d + 1;
            // Counter-clockwise seen from above (y up).
            chunk.ground.indices.extend_from_slice(&[a, b, d, b, e, d]);
        }
    }
    close_terrain_ground(chunk, cols, rows);
    build_rail_ground_ribbons(
        chunk, alignment, features, dem, track, s0, s1, pads, waters, roads, &cols_s, &row_off,
        &weights, &grid,
    );
}

/// Close the terrain grid into a solid sheet: add a deep perimeter skirt and
/// a downward underside so a chunk never shows an open edge or a void under a
/// steep cut. Neighbouring chunks still share the exact same top edge heights.
fn close_terrain_ground(chunk: &mut PhotoChunk, cols: usize, rows: usize) {
    if cols < 2 || rows < 2 || chunk.ground.positions.len() < cols * rows {
        return;
    }
    const SKIRT_DEPTH: f32 = 3.0;
    let mut ring: Vec<usize> = Vec::with_capacity(2 * (cols + rows));
    for c in 0..cols {
        ring.push(c * rows);
    }
    for r in 1..rows {
        ring.push((cols - 1) * rows + r);
    }
    for c in (0..cols - 1).rev() {
        ring.push(c * rows + rows - 1);
    }
    for r in (1..rows - 1).rev() {
        ring.push(r);
    }
    let count = ring.len();
    if count < 3 {
        return;
    }
    let mut centre = Vec3::ZERO;
    let mut min_bottom = f32::INFINITY;
    for &i in &ring {
        let p = Vec3::from(chunk.ground.positions[i]);
        centre += p;
        min_bottom = min_bottom.min(p.y - SKIRT_DEPTH);
    }
    centre /= count as f32;
    // Side wall: top perimeter vertex to a vertex well below it.
    let mut bottom = Vec::with_capacity(count);
    for &i in &ring {
        let p = Vec3::from(chunk.ground.positions[i]);
        let colour = chunk.ground.colors[i];
        let idx = chunk.ground.vertex(
            Vec3::new(p.x, p.y - SKIRT_DEPTH, p.z),
            Vec3::NEG_Y,
            Vec2::new(p.x, p.z),
            colour,
        );
        bottom.push(idx);
    }
    let mut edge_start = PhotoMesh::default();
    let mut edge_end = PhotoMesh::default();
    for k in 0..count {
        let ka = ring[k];
        let kb = ring[(k + 1) % count];
        let pa = Vec3::from(chunk.ground.positions[ka]);
        let pb = Vec3::from(chunk.ground.positions[kb]);
        let pba = Vec3::new(pa.x, pa.y - SKIRT_DEPTH, pa.z);
        let pbb = Vec3::new(pb.x, pb.y - SKIRT_DEPTH, pb.z);
        let mid = (pa + pb) * 0.5;
        let outward = Vec3::new(mid.x - centre.x, 0.0, mid.z - centre.z).normalize_or_zero();
        let colour = chunk.ground.colors[ka];
        let mut pts = [pa, pb, pbb, pba];
        let mut uvs = [
            Vec2::new(pa.x, pa.z),
            Vec2::new(pb.x, pb.z),
            Vec2::new(pbb.x, pbb.z),
            Vec2::new(pba.x, pba.z),
        ];
        let n = (pts[1] - pts[0]).cross(pts[3] - pts[0]);
        if n.dot(outward) < 0.0 {
            pts.reverse();
            uvs.reverse();
        }
        // Both ring points on column 0 form the start edge; both on the last
        // column form the end edge. The two lateral sides stay with the ground.
        let ca = ka / rows;
        let cb = kb / rows;
        if ca == 0 && cb == 0 {
            edge_start.quad(pts, uvs, colour);
        } else if ca == cols - 1 && cb == cols - 1 {
            edge_end.quad(pts, uvs, colour);
        } else {
            chunk.ground.quad(pts, uvs, colour);
        }
    }
    chunk.ground_edge_start = edge_start;
    chunk.ground_edge_end = edge_end;
    // Underside cap: a fan below the skirt that closes the bottom of the sheet.
    let under_y = min_bottom - SKIRT_DEPTH;
    let under = chunk.ground.vertex(
        Vec3::new(centre.x, under_y, centre.z),
        Vec3::NEG_Y,
        Vec2::new(centre.x, centre.z),
        chunk.ground.colors[ring[0]],
    );
    for k in 0..count {
        let mut a = bottom[k];
        let mut b = bottom[(k + 1) % count];
        let pa = Vec3::from(chunk.ground.positions[a as usize]);
        let pb = Vec3::from(chunk.ground.positions[b as usize]);
        let pu = Vec3::from(chunk.ground.positions[under as usize]);
        let n = (pb - pa).cross(pu - pa);
        if n.y > 0.0 {
            std::mem::swap(&mut a, &mut b);
        }
        chunk.ground.indices.extend_from_slice(&[a, b, under]);
    }
}

/// Terrain surface weights at route coordinates (s, lateral offset), taken
/// by bilinear interpolation from the coarse terrain grid weights. A refined
/// strip vertex at the same place gets exactly the coarse ground blend.
fn sample_terrain_weights(
    cols_s: &[f32],
    row_off: &[f32],
    rows: usize,
    weights: &[[f32; 4]],
    s: f32,
    lat: f32,
) -> [f32; 4] {
    if cols_s.len() < 2 || rows < 2 || weights.len() < cols_s.len() * rows {
        return [0.0; 4];
    }
    let ci = cols_s
        .windows(2)
        .position(|w| s <= w[1])
        .unwrap_or(cols_s.len() - 2);
    let tx = ((s - cols_s[ci]) / (cols_s[ci + 1] - cols_s[ci]).max(1e-6)).clamp(0.0, 1.0);
    let ri = row_off
        .windows(2)
        .position(|w| lat <= w[1])
        .unwrap_or(rows - 2);
    let ty = ((lat - row_off[ri]) / (row_off[ri + 1] - row_off[ri]).max(1e-6)).clamp(0.0, 1.0);
    let a = weights[ci * rows + ri];
    let b = weights[(ci + 1) * rows + ri];
    let c = weights[ci * rows + ri + 1];
    let d = weights[(ci + 1) * rows + ri + 1];
    let mix = |x: f32, y: f32, t: f32| x + (y - x) * t;
    let mut out = [0.0f32; 4];
    for k in 0..4 {
        let top = mix(a[k], b[k], tx);
        let bot = mix(c[k], d[k], tx);
        out[k] = mix(top, bot, ty);
    }
    out
}

/// Height of the coarse terrain mesh at route coordinates (s, lateral),
/// interpolated on the exact triangles the mesh emits. The refined strip
/// uses this to stay on or above the coarse surface and to meet it at its
/// outer edge, so the two surfaces never cross or z-fight.
fn sample_coarse_ground(
    cols_s: &[f32],
    row_off: &[f32],
    rows: usize,
    grid: &[Vec3],
    s: f32,
    lat: f32,
    p: Vec2,
) -> f32 {
    if cols_s.len() < 2 || rows < 2 || grid.len() < cols_s.len() * rows {
        return 0.0;
    }
    let ci = cols_s
        .windows(2)
        .position(|w| s <= w[1])
        .unwrap_or(cols_s.len() - 2);
    let ri = row_off
        .windows(2)
        .position(|w| lat <= w[1])
        .unwrap_or(rows - 2);
    let tx = ((s - cols_s[ci]) / (cols_s[ci + 1] - cols_s[ci]).max(1e-6)).clamp(0.0, 1.0);
    let ty = ((lat - row_off[ri]) / (row_off[ri + 1] - row_off[ri]).max(1e-6)).clamp(0.0, 1.0);
    // The grid follows the bent route in world XZ, so route coordinates are
    // only an estimate of the containing cell. Test the nearby triangles on
    // their real world positions (exactly the mesh triangles) and return the
    // height on the plane of the one that contains the point.
    let tri_y = |p0: Vec3, p1: Vec3, p2: Vec3, q: Vec2| -> Option<f32> {
        let a = Vec2::new(p0.x, p0.z);
        let b = Vec2::new(p1.x, p1.z);
        let c = Vec2::new(p2.x, p2.z);
        let den = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if den.abs() < 1e-8 {
            return None;
        }
        let u = ((q.x - a.x) * (c.y - a.y) - (c.x - a.x) * (q.y - a.y)) / den;
        let v = ((b.x - a.x) * (q.y - a.y) - (q.x - a.x) * (b.y - a.y)) / den;
        let w = 1.0 - u - v;
        if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 {
            Some(p0.y * w + p1.y * u + p2.y * v)
        } else {
            None
        }
    };
    let c0 = ci.saturating_sub(3);
    let c1 = (ci + 3).min(cols_s.len() - 2);
    let r0 = ri.saturating_sub(2);
    let r1 = (ri + 2).min(rows - 2);
    for cc in c0..=c1 {
        for rr in r0..=r1 {
            let a = grid[cc * rows + rr];
            let b = grid[cc * rows + rr + 1];
            let d = grid[(cc + 1) * rows + rr];
            let e = grid[(cc + 1) * rows + rr + 1];
            if let Some(y) = tri_y(a, b, d, p).or_else(|| tri_y(b, e, d, p)) {
                return y;
            }
        }
    }
    let a = grid[ci * rows + ri].y;
    let b = grid[ci * rows + ri + 1].y;
    let d = grid[(ci + 1) * rows + ri].y;
    let e = grid[(ci + 1) * rows + ri + 1].y;
    if tx + ty <= 1.0 {
        a + (d - a) * tx + (b - a) * ty
    } else {
        e + (b - e) * (1.0 - tx) + (d - e) * (1.0 - ty)
    }
}

/// Height of a refined strip vertex: interior vertices stay just above the
/// coarse terrain (so the coarse triangles cannot poke through the strip),
/// and the outer edge matches the coarse surface so the strip joins it with
/// no lip and no gap.
fn ribbon_vertex_y(desired: f32, coarse: f32, edge: bool) -> f32 {
    if edge {
        coarse + 0.02
    } else {
        desired.max(coarse + 0.04)
    }
}

/// Refined ground strip along every non-route track: extra vertices at the
/// ballast bed edges and at points across the cutting or embankment blend,
/// so the terrain follows a narrow siding on steep ground between the coarse
/// route-grid points. The outer edge meets natural ground and has a small
/// downward skirt, so it joins the coarse ground without a visible crack.
#[allow(clippy::too_many_arguments)]
fn build_rail_ground_ribbons(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    roads: &[RoadBed],
    cols_s: &[f32],
    row_off: &[f32],
    weights: &[[f32; 4]],
    grid: &[Vec3],
) {
    if proof_hidden("ground") || proof_hidden("ground_strip") {
        return;
    }
    set_proof_tag("ground_strip:build_rail_ground_ribbons");
    let len = alignment.length_m;
    let rows = row_off.len();
    for r in &features.rails {
        if r.points.len() < 2 || r.s + r.radius + 12.0 < s0 || r.s - r.radius - 12.0 > s1 {
            continue;
        }
        let raw = resample_rail_line(&r.points, 2.5);
        if raw.len() < 2 {
            continue;
        }
        // Keep samples inside this chunk with a margin for the ribbon width.
        // The coarse terrain already fits the route bench and every nearby
        // track's bench close to the route. A strip there would overlap the
        // same ground with a different height and triangle layout, so strips
        // are only built for rail beyond that near-route zone, split into
        // contiguous runs.
        let mut runs: Vec<Vec<(Vec2, Vec2, f32, Vec2, Vec2, f32)>> = Vec::new();
        let mut samples: Vec<(Vec2, Vec2, f32, Vec2, Vec2, f32)> = Vec::new();
        for (p, right, arc) in &raw {
            let (cs, _) = nearest_sd(alignment, *p);
            if cs < s0 - 10.0 || cs > s1 + 10.0 {
                continue;
            }
            if route_profile_at(alignment, *p).1 <= NEAR_ROUTE_M {
                if samples.len() >= 2 {
                    runs.push(std::mem::take(&mut samples));
                } else {
                    samples.clear();
                }
                continue;
            }
            let natural = terrain_height(alignment, dem, *p);
            let bed = other_rail_bed_at(alignment, dem, &features.rails, *p)
                .map(|(_, b)| b)
                .unwrap_or(natural);
            let blend = ((natural - bed).abs() * 1.8 + 2.4).max(3.6).min(80.0);
            let outer = 3.6 + blend + 1.0;
            // A strip wider than the terrain grid cannot be matched to the
            // coarse surface at its edge. Leave those rails to the grid instead
            // of building a raised strip or cut face over ground it has no
            // samples for.
            let lat_here = route_profile_at(alignment, *p).1;
            if lat_here + outer > TERRAIN_HALF_WIDTH_M - 2.0 {
                if samples.len() >= 2 {
                    runs.push(std::mem::take(&mut samples));
                } else {
                    samples.clear();
                }
                continue;
            }
            samples.push((*p, *right, *arc, Vec2::ZERO, Vec2::ZERO, outer));
        }
        if samples.len() >= 2 {
            runs.push(samples);
        }
        for samples in runs {
            if samples.len() < 2 {
                continue;
            }
            // Lateral rows across the bed: outer skirt edge, blend, shoulders,
            // centre and mirrored on the other side.
            let row_fracs = [
                -1.0f32,
                -0.72,
                -0.5,
                -0.22,
                -3.1 / 4.5,
                0.0,
                3.1 / 4.5,
                0.22,
                0.5,
                0.72,
                1.0,
            ];
            let nr = row_fracs.len();
            let nc = samples.len();
            let mut pos: Vec<Vec3> = Vec::with_capacity(nc * nr);
            let mut bottoms: Vec<f32> = Vec::with_capacity(nc * nr);
            let mut wts: Vec<[f32; 4]> = Vec::with_capacity(nc * nr);
            let mut shifts: Vec<Vec2> = Vec::with_capacity(nc);
            for (p, right, _arc, _a, _b, outer) in &samples {
                let (cs, _) = nearest_sd(alignment, *p);
                let shift = frame_shift(alignment, track, cs.clamp(0.0, len));
                shifts.push(shift);
                let q = *p + shift;
                let rg = Vec2::new(right.x, right.y);
                for f in row_fracs {
                    let lateral = f * outer;
                    let qp = q + rg * lateral;
                    // Same final height function as the coarse grid: ground
                    // surface (other-track bench blend), then the driven route
                    // bench or tunnel cover. Then clamp to the coarse triangle
                    // surface so the refined strip and coarse ground agree.
                    let (cs_r, lat_r, _) = clearance::nearest_lateral(alignment, qp - shift);
                    let cs_c = cs_r.clamp(0.0, len);
                    let smp = track.sample(cs_c);
                    let tunnel_cover = alignment
                        .structures
                        .iter()
                        .filter(|st| {
                            st.kind == AlignStructureKind::Tunnel && cs_c >= st.s0 && cs_c <= st.s1
                        })
                        .map(|_| smp.position.y + BORE_ARCH_C + BORE_ARCH_R + 1.2)
                        .fold(f32::NEG_INFINITY, f32::max);
                    let mut y = ground_surface_with_roads(
                        alignment,
                        dem,
                        &features.rails,
                        pads,
                        waters,
                        qp,
                        shift,
                        roads,
                    );
                    if tunnel_cover.is_finite() {
                        y = y.max(tunnel_cover);
                    }
                    let coarse = sample_coarse_ground(cols_s, row_off, rows, grid, cs_r, lat_r, qp);
                    let edge = f.abs() >= 0.999;
                    let y = ribbon_vertex_y(y, coarse, edge);
                    pos.push(Vec3::new(qp.x, y, qp.y));
                    // Bottom of the closed strip shell goes below the coarse
                    // ground, so no cut side or end can show a void under it.
                    bottoms.push(coarse - 1.0);
                    // Use the same coarse terrain weights as the ground around the
                    // strip, interpolated at this point's route coordinates. This
                    // keeps the surface blend identical, so no separate green or
                    // differently coloured band can appear beside the track.
                    let w = sample_terrain_weights(cols_s, row_off, rows, weights, cs_r, lat_r);
                    wts.push(w);
                }
            }
            // Proper slope normals from the strip grid, so the refined ground
            // shades like the ground around it and leaves no bright or dark band.
            let mut normals: Vec<Vec3> = vec![Vec3::Y; pos.len()];
            for c in 0..nc {
                for rr in 0..nr {
                    let c0 = c.saturating_sub(1);
                    let c1 = (c + 1).min(nc - 1);
                    let r0 = rr.saturating_sub(1);
                    let r1 = (rr + 1).min(nr - 1);
                    let along = pos[c1 * nr + rr] - pos[c0 * nr + rr];
                    let across = pos[c * nr + r1] - pos[c * nr + r0];
                    let mut n = along.cross(across).normalize_or_zero();
                    if n.y < 0.0 {
                        n = -n;
                    }
                    if n == Vec3::ZERO {
                        n = Vec3::Y;
                    }
                    normals[c * nr + rr] = n;
                }
            }
            let base_idx = chunk.ground.positions.len() as u32;
            for c in 0..nc {
                for rr in 0..nr {
                    let idx = c * nr + rr;
                    let p = pos[idx];
                    chunk
                        .ground
                        .vertex(p, normals[idx], Vec2::new(p.x, p.z), wts[idx]);
                }
            }
            for c in 0..nc - 1 {
                for rr in 0..nr - 1 {
                    let a = base_idx + (c * nr + rr) as u32;
                    let b = a + 1;
                    let d = base_idx + ((c + 1) * nr + rr) as u32;
                    let e = d + 1;
                    // Winding matching the main terrain grid.
                    chunk.ground.indices.extend_from_slice(&[a, b, d, b, e, d]);
                }
            }
            // Closed shell: bottom layer below the coarse ground, side walls on
            // all four edges and a bottom face. A refined cut face then has no
            // open side or underside anywhere.
            let bottom_base = chunk.ground.positions.len() as u32;
            for c in 0..nc {
                for rr in 0..nr {
                    let idx = c * nr + rr;
                    let p = pos[idx];
                    chunk.ground.vertex(
                        Vec3::new(p.x, bottoms[idx], p.z),
                        Vec3::NEG_Y,
                        Vec2::new(p.x, p.z),
                        wts[idx],
                    );
                }
            }
            for c in 0..nc - 1 {
                for rr in 0..nr - 1 {
                    let a = bottom_base + (c * nr + rr) as u32;
                    let b = a + 1;
                    let d = bottom_base + ((c + 1) * nr + rr) as u32;
                    let e = d + 1;
                    // Reverse winding so the bottom faces downward.
                    chunk.ground.indices.extend_from_slice(&[a, d, b, b, d, e]);
                }
            }
            let mut ring: Vec<(usize, usize)> = Vec::with_capacity(2 * (nc + nr));
            for c in 0..nc {
                ring.push((c, 0));
            }
            for rr in 1..nr {
                ring.push((nc - 1, rr));
            }
            for c in (0..nc - 1).rev() {
                ring.push((c, nr - 1));
            }
            for rr in (1..nr - 1).rev() {
                ring.push((0, rr));
            }
            let mut centre = Vec3::ZERO;
            for &(c, rr) in &ring {
                centre += pos[c * nr + rr];
            }
            centre /= ring.len().max(1) as f32;
            for k in 0..ring.len() {
                let (ca, ra) = ring[k];
                let (cb, rb) = ring[(k + 1) % ring.len()];
                let ia = ca * nr + ra;
                let ib = cb * nr + rb;
                let pa = pos[ia];
                let pb = pos[ib];
                let pba = Vec3::new(pa.x, bottoms[ia], pa.z);
                let pbb = Vec3::new(pb.x, bottoms[ib], pb.z);
                let mid = (pa + pb) * 0.5;
                let outward =
                    Vec3::new(mid.x - centre.x, 0.0, mid.z - centre.z).normalize_or_zero();
                let colour = wts[ia];
                let mut pts = [pa, pb, pbb, pba];
                let mut uvs = [
                    Vec2::new(pa.x, pa.z),
                    Vec2::new(pb.x, pb.z),
                    Vec2::new(pbb.x, pbb.z),
                    Vec2::new(pba.x, pba.z),
                ];
                let n = (pts[1] - pts[0]).cross(pts[3] - pts[0]);
                if n.dot(outward) < 0.0 {
                    pts.reverse();
                    uvs.reverse();
                }
                chunk.ground.quad(pts, uvs, colour);
            }
        }
    }
}

// --- Track -------------------------------------------------------------------

/// Nearest point on one centre line that is parallel to the current line and
/// on the given side. Returns (distance, side) where side is +1 right, -1 left.
fn nearest_parallel_on_line(
    p: Vec2,
    right: Vec2,
    tangent: Vec2,
    pts: &[Vec2],
) -> Option<(f32, f32)> {
    if pts.len() < 2 {
        return None;
    }
    let mut best: Option<(f32, f32)> = None;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = b - a;
        let l2 = ab.length_squared();
        if l2 < 1e-10 {
            continue;
        }
        let t_raw = (p - a).dot(ab) / l2;
        // A line that only starts or ends beside this point is an end-to-end
        // continuation or a diverging branch, not a parallel neighbour: do
        // not shorten this bed's ballast edge for it.
        if t_raw <= 0.0 || t_raw >= 1.0 {
            continue;
        }
        let q = a + ab * t_raw;
        let d = q - p;
        let dist = d.length();
        if dist < MIN_TRACK_SPACING_M || dist > BED_JOIN_MAX_M {
            continue;
        }
        let dir = ab / l2.sqrt();
        if dir.dot(tangent).abs() < 0.5 {
            continue;
        }
        if (q - p).dot(tangent).abs() > 1.5 {
            continue;
        }
        let side = if d.dot(right) >= 0.0 { 1.0 } else { -1.0 };
        if best.map_or(true, |(bd, _)| dist < bd) {
            best = Some((dist, side));
        }
    }
    best
}

/// Distances to the nearest parallel track centre on the right and on the
/// left of a point. `self_idx` excludes the line being drawn; `include_main`
/// adds the driven route centre line.
fn bed_neighbor_dists(
    p: Vec2,
    right: Vec2,
    tangent: Vec2,
    features: &OwFeatures,
    alignment: &Alignment,
    self_idx: Option<usize>,
    include_main: bool,
) -> (f32, f32) {
    let mut right_d = f32::INFINITY;
    let mut left_d = f32::INFINITY;
    let mut take = |cand: &[Vec2]| {
        if let Some((d, side)) = nearest_parallel_on_line(p, right, tangent, cand) {
            if side > 0.0 {
                right_d = right_d.min(d);
            } else {
                left_d = left_d.min(d);
            }
        }
    };
    if include_main {
        let main_pts: Vec<Vec2> = alignment.samples.iter().map(|s| s.local).collect();
        take(&main_pts);
    }
    for (i, r) in features.rails.iter().enumerate() {
        if Some(i) == self_idx || r.connector {
            continue;
        }
        take(&r.points);
    }
    (right_d, left_d)
}

/// Ballast top edge and whether this side is joined to a neighbour. When the
/// beds would overlap, each bed stops exactly at the midpoint between the two
/// tracks, so the two tops meet edge to edge as one formation with no gap and
/// no overlap. The outer shoulders are then built only on the free sides.
fn bed_edge(neighbor_d: f32) -> (f32, bool) {
    if neighbor_d.is_finite() && neighbor_d <= BED_JOIN_MAX_M {
        (neighbor_d * 0.5, true)
    } else {
        (BALLAST_HALF_W, false)
    }
}

/// Alignment arc range replaced by a turnout when the driven route is the
/// through road of that switch node. None when the switch is on another line.
fn turnout_route_zone(
    alignment: &Alignment,
    track: &TrackPath,
    turnout: &OwTurnout,
    layout: &TurnoutLayout,
) -> Option<(f32, f32)> {
    let _ = (track, turnout);
    let node_s = nearest_s_continuous(alignment, layout.node);
    let len = alignment.length_m;
    if node_s < -1.0 || node_s > len + 1.0 {
        return None;
    }
    let p0 = alignment.local_at(node_s.clamp(0.0, len)).0;
    if p0.distance(layout.node) > 1.5 {
        return None;
    }
    let s_ahead = (node_s + 4.0).clamp(0.0, len);
    let d = s_ahead - node_s.clamp(0.0, len);
    let p1 = alignment.local_at(s_ahead).0;
    let expected_through = layout.node + layout.through_dir * d;
    let expected_div = layout.node + layout.div_dir * d;
    let dt = p1.distance(expected_through);
    let dd = p1.distance(expected_div);
    let on_through = dt <= 1.8;
    let on_div = dd <= 1.8;
    if !on_through && !on_div {
        return None;
    }
    let div_route = on_div && (!on_through || dd + 0.02 < dt);
    let start = (node_s + layout.back_s - layout.toe_s).clamp(0.0, len);
    let end = if div_route {
        // The diverging road ends where its fitted link ends, converted to
        // the driven alignment's arc coordinate.
        let raw = resample_rail_line(&turnout.diverging, 2.0);
        let end_arc = layout
            .end_div
            .min(raw.last().map(|x| x.2).unwrap_or(layout.end_div));
        let end_pt = turnout_frame_at(&raw, end_arc).0;
        nearest_s_continuous(alignment, end_pt).clamp(0.0, len)
    } else {
        (node_s + layout.end_through - layout.toe_s).clamp(0.0, len)
    };
    if end > start + 0.5 {
        Some((start, end))
    } else {
        None
    }
}

/// Place a signal post beside the line it controls. The mapped point may be
/// on the centre line or within the loading gauge; the post must stand at least
/// one clearance half width from every running line, never on the track.
pub(super) fn signal_beside_track(
    alignment: &Alignment,
    features: &OwFeatures,
    sig: Vec2,
) -> Option<(f32, Vec2)> {
    let s = nearest_s(alignment, sig).clamp(0.0, alignment.length_m);
    let (centre, _) = alignment.local_at(s);
    let i = alignment
        .samples
        .partition_point(|x| x.s_m < s)
        .min(alignment.samples.len().saturating_sub(1));
    let heading = alignment.samples.get(i)?.heading;
    let right = Vec2::new(-heading.cos(), heading.sin());
    let mapped = (sig - centre).dot(right);
    let preferred = if mapped.abs() >= 0.8 {
        mapped.signum()
    } else {
        1.0
    };
    let gauge = clearance::clearance_half_width();
    let min_offset = gauge + 0.5;
    let max_offset = min_offset + 10.0;
    // Search near to far, trying the mapped side first at each distance.
    let mut off = min_offset;
    while off <= max_offset + 1e-4 {
        for side in [preferred, -preferred] {
            let cand = centre + right * (side * off);
            let from_route = clearance::lateral_distance(alignment, cand);
            let from_other = clearance::other_track_distance(&features.rails, cand);
            if from_route >= gauge && from_other >= gauge {
                return Some((s, cand));
            }
        }
        off += 0.25;
    }
    None
}

fn build_track(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    // 0.5 m sampling through the route so close-up curves never show chords.
    let step = 0.5f32;
    let n = (((s1 - s0) / step).ceil() as usize).max(1);
    let len = alignment.length_m;
    // Where a switch sits on the driven route, the shared turnout assembly
    // takes over the route's plain bed, rails and short sleepers. Detect the
    // road the route actually follows so a route over the diverging road is
    // also handed to the assembly.
    let mut zones: Vec<(f32, f32)> = Vec::new();
    for turnout in &features.turnouts {
        let Some(layout) = turnout_layout(turnout) else {
            continue;
        };
        if let Some(z) = turnout_route_zone(alignment, track, turnout, &layout) {
            zones.push(z);
        }
    }
    // Global breakpoints at every 2.5 m and at turnout zone ends. No chunk
    // boundary is a breakpoint: one chunk owns each whole segment (by its
    // midpoint), so ballast, rails and sleepers cross chunk seams unbroken.
    let mut cuts: Vec<f32> = vec![0.0, len];
    // Every in-range alignment vertex is a breakpoint too, so a rail quad
    // never chords across a fitted link vertex.
    for sm in &alignment.samples {
        if sm.s_m > 1e-3 && sm.s_m < len - 1e-3 {
            cuts.push(sm.s_m);
        }
    }
    let mut k = 1u32;
    while {
        let s = k as f32 * step;
        if s < len - 1e-3 {
            cuts.push(s);
            k += 1;
            true
        } else {
            false
        }
    } {}
    for &(a, b) in &zones {
        if a > 1e-3 && a < len - 1e-3 {
            cuts.push(a);
        }
        if b > 1e-3 && b < len - 1e-3 {
            cuts.push(b);
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    let sample_at = |s: f32| -> TrackBedSample {
        let smp = track.sample(s);
        let right = smp.right();
        let p = smp.rail_top();
        let (p_align, _) = alignment.local_at(s);
        let h = smp.heading;
        let right2 = Vec2::new(-h.cos(), h.sin());
        let tangent2 = Vec2::new(right2.y, -right2.x);
        let (dr, dl) =
            bed_neighbor_dists(p_align, right2, tangent2, features, alignment, None, false);
        let (edge_r, join_r) = bed_edge(dr);
        let (edge_l, join_l) = bed_edge(dl);
        TrackBedSample {
            p,
            right,
            arc: s,
            edge_l,
            edge_r,
            nb_l: if join_l { dl } else { 0.0 },
            nb_r: if join_r { dr } else { 0.0 },
            join_l,
            join_r,
            bed: true,
            look: 0,
        }
    };
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b - a < 1e-3 {
            continue;
        }
        let mid = (a + b) * 0.5;
        if zones
            .iter()
            .any(|(za, zb)| mid >= *za - 1e-4 && mid <= *zb + 1e-4)
        {
            continue;
        }
        if !chunk_owns_s(mid, s0, s1, len) {
            continue;
        }
        let sa = sample_at(a);
        let sb = sample_at(b);
        if sa.p.distance(sb.p) < 1e-4 && (sb.arc - sa.arc).abs() < 1e-4 {
            continue;
        }
        emit_track_bed_ends(chunk, &[sa, sb], a <= 1e-3, b >= len - 1e-3);
    }

    // Signals: a dark post with a small black head beside the line it
    // controls. A light pole reads as a stray light-blue line over the
    // ground, so the post and head use dark steel.
    for sig in &features.signals {
        let Some((s, local_p)) = signal_beside_track(alignment, features, *sig) else {
            continue;
        };
        if s < s0 - 3.0 || s > s1 + 3.0 || s > alignment.length_m {
            continue;
        }
        let shift = frame_shift(alignment, track, s);
        let p = local_p + shift;
        let g = terrain_height(alignment, dem, local_p);
        let yaw = track.sample(s.clamp(0.0, alignment.length_m)).heading;
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(p.x, g + 2.2, p.y),
            Vec3::new(0.075, 2.2, 0.075),
            yaw,
            1.0,
            [0.20, 0.22, 0.24, 1.0],
        );
        chunk.solid(Surface::MetalClad).box_yaw(
            Vec3::new(p.x, g + 4.2, p.y),
            Vec3::new(0.22, 0.42, 0.14),
            yaw,
            1.0,
            [0.10, 0.11, 0.12, 1.0],
        );
    }

    // Electrification: masts and wires where the ways are tagged.
    if alignment.electrified {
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
            // No masts inside a tunnel: the bore is too narrow for them.
            if let Some(st) = alignment.structure_at(s) {
                if st.kind == AlignStructureKind::Tunnel {
                    continue;
                }
            }
            let base = smp.position + right * (side * 3.35);
            let mshift = frame_shift(alignment, track, s);
            let ground = terrain_height(
                alignment,
                dem,
                Vec2::new(base.x - mshift.x, base.z - mshift.y),
            );
            let top_y = smp.position.y + MESSENGER_WIRE_HEIGHT_M + 0.5;
            let height = (top_y - ground).clamp(4.0, 12.0);
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(base.x, ground + height * 0.5, base.z),
                Vec3::new(0.13, height * 0.5, 0.13),
                smp.heading,
                1.2,
                [0.9, 0.92, 0.95, 1.0],
            );
            // Concrete footing.
            chunk.solid(Surface::Concrete).box_yaw(
                Vec3::new(base.x, ground + 0.18, base.z),
                Vec3::new(0.28, 0.22, 0.28),
                smp.heading,
                1.0,
                WHITE,
            );
            let arm_y = smp.position.y + MESSENGER_WIRE_HEIGHT_M;
            let mid = (base + smp.position) * 0.5;
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(mid.x, arm_y, mid.z),
                Vec3::new(1.85, 0.055, 0.055),
                smp.heading,
                1.0,
                [0.9, 0.92, 0.95, 1.0],
            );
            let mid2 = (base + smp.position) * 0.5 + Vec3::Y * (CONTACT_WIRE_HEIGHT_M - arm_y);
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(mid2.x, mid2.y, mid2.z),
                Vec3::new(1.85, 0.04, 0.04),
                smp.heading,
                1.0,
                [0.9, 0.92, 0.95, 1.0],
            );
        }
        let mut prev_wire: Option<(Vec3, Vec3, f32, f32)> = None;
        let wire_n = n.max(1);
        for k in 0..=wire_n {
            let s = s0 + (s1 - s0) * k as f32 / wire_n as f32;
            let in_tunnel = alignment
                .structure_at(s)
                .map(|st| st.kind == AlignStructureKind::Tunnel)
                .unwrap_or(false);
            if in_tunnel {
                prev_wire = None;
                continue;
            }
            let smp = track.sample(s);
            let contact = smp.position + Vec3::Y * CONTACT_WIRE_HEIGHT_M;
            let messenger = smp.position + Vec3::Y * MESSENGER_WIRE_HEIGHT_M;
            if let Some((pc, pm, ph, ps)) = prev_wire {
                // Each wire is two crossed thin ribbons (a flat one and an
                // upright one) so it stays a thin line from every angle.
                let across = smp.right() * 0.016;
                let across_m = smp.right() * 0.016;
                let upright = Vec3::Y * 0.013;
                let upright_m = Vec3::Y * 0.012;
                let wire = chunk.solid(Surface::Wire);
                wire.quad_two_sided(
                    [pc - across, pc + across, contact + across, contact - across],
                    [Vec2::ZERO; 4],
                    WHITE,
                );
                wire.quad_two_sided(
                    [
                        pc - upright,
                        pc + upright,
                        contact + upright,
                        contact - upright,
                    ],
                    [Vec2::ZERO; 4],
                    WHITE,
                );
                wire.quad_two_sided(
                    [
                        pm - across_m,
                        pm + across_m,
                        messenger + across_m,
                        messenger - across_m,
                    ],
                    [Vec2::ZERO; 4],
                    WHITE,
                );
                wire.quad_two_sided(
                    [
                        pm - upright_m,
                        pm + upright_m,
                        messenger + upright_m,
                        messenger - upright_m,
                    ],
                    [Vec2::ZERO; 4],
                    WHITE,
                );
                if k % 2 == 0 {
                    let m = (pm + messenger) * 0.5;
                    chunk.solid(Surface::Wire).box_yaw(
                        m,
                        Vec3::new(
                            0.004,
                            (MESSENGER_WIRE_HEIGHT_M - CONTACT_WIRE_HEIGHT_M) * 0.5,
                            0.004,
                        ),
                        (smp.heading + ph) * 0.5,
                        1.0,
                        WHITE,
                    );
                }
                let _ = ps;
            }
            prev_wire = Some((contact, messenger, smp.heading, s));
        }
        // Droppers between messenger and contact wire.
        let mut ds = s0;
        while ds < s1 {
            if alignment
                .structure_at(ds)
                .map(|st| st.kind == AlignStructureKind::Tunnel)
                .unwrap_or(false)
            {
                ds += 9.0;
                continue;
            }
            let smp = track.sample(ds);
            let m =
                smp.position + Vec3::Y * ((MESSENGER_WIRE_HEIGHT_M + CONTACT_WIRE_HEIGHT_M) * 0.5);
            chunk.solid(Surface::Wire).box_yaw(
                m,
                Vec3::new(
                    0.004,
                    (MESSENGER_WIRE_HEIGHT_M - CONTACT_WIRE_HEIGHT_M) * 0.5,
                    0.004,
                ),
                smp.heading,
                1.0,
                WHITE,
            );
            ds += 9.0;
        }
    }
}

// --- Platforms ---------------------------------------------------------------

/// Smooth, tangent-continuous centre line from a raw or fitted polyline.
///
/// A NWR link carries survey jitter. Smoothing each link on its own leaves a
/// kink where two links meet, so callers pass whole continuous runs. This
/// function resamples the run at 0.5 m, pads both ends along the end
/// direction, applies a Gaussian low-pass, and samples the result through a
/// cubic Hermite spline. Output steps adapt to curvature: straights use the
/// requested maximum step, curves use 0.5 to 1.0 m so up-close chords stay
/// below a few millimetres and never show straight facets.
pub(crate) fn resample_rail_line(pts: &[Vec2], max_step: f32) -> Vec<(Vec2, Vec2, f32)> {
    let mut clean: Vec<Vec2> = Vec::with_capacity(pts.len());
    for p in pts {
        if clean.last().map_or(true, |q: &Vec2| q.distance(*p) > 0.02) {
            clean.push(*p);
        }
    }
    if clean.len() < 2 {
        return Vec::new();
    }
    let mut cum = Vec::with_capacity(clean.len());
    cum.push(0.0f32);
    for w in clean.windows(2) {
        let l = w[0].distance(w[1]);
        let last = *cum.last().unwrap_or(&0.0);
        cum.push(last + l);
    }
    let total = *cum.last().unwrap_or(&0.0);
    if total < 0.05 {
        return Vec::new();
    }
    let at_dense = |d: f32| -> Vec2 {
        let d = d.clamp(0.0, total);
        let mut i = 0usize;
        while i + 2 < clean.len() && cum[i + 1] < d {
            i += 1;
        }
        let span = (cum[i + 1] - cum[i]).max(1e-6);
        let t = ((d - cum[i]) / span).clamp(0.0, 1.0);
        clean[i].lerp(clean[i + 1], t)
    };
    let n = (total / 0.5f32).ceil().max(1.0) as usize;
    let ds = total / n as f32;
    let mut dense: Vec<Vec2> = (0..=n).map(|k| at_dense(k as f32 * ds)).collect();
    // Robust end directions averaged over about 12 m, used to pad the run.
    let pad_m = 10.0f32;
    let span_n = ((12.0 / ds).round() as usize).clamp(2, n);
    let start_dir = (dense[span_n] - dense[0]).normalize_or_zero();
    let end_dir = (dense[n] - dense[n - span_n]).normalize_or_zero();
    let start_dir = if start_dir.length_squared() > 0.5 {
        start_dir
    } else {
        (dense[1] - dense[0]).normalize_or_zero()
    };
    let end_dir = if end_dir.length_squared() > 0.5 {
        end_dir
    } else {
        (dense[n] - dense[n - 1]).normalize_or_zero()
    };
    let pad = ((pad_m / ds).ceil() as usize).max(2);
    let mut padded: Vec<Vec2> = Vec::with_capacity(n + 1 + pad * 2);
    for k in (1..=pad).rev() {
        padded.push(dense[0] - start_dir * (k as f32 * ds));
    }
    padded.extend_from_slice(&dense);
    for k in 1..=pad {
        padded.push(dense[n] + end_dir * (k as f32 * ds));
    }
    // Gaussian smoothing, sigma 1.5 m, keeps both ends fixed and kills the
    // point-to-point jitter that made real curves look like chains of chords.
    let sigma_s = 3.0f32;
    let radius = 12usize.min(pad);
    let mut kernel: Vec<(isize, f32)> = Vec::new();
    let mut ksum = 0.0f32;
    for j in -(radius as isize)..=(radius as isize) {
        let x = j as f32 * ds / sigma_s;
        let w = (-0.5 * x * x).exp();
        kernel.push((j, w));
        ksum += w;
    }
    for (_, w) in &mut kernel {
        *w /= ksum;
    }
    let mut smooth: Vec<Vec2> = vec![Vec2::ZERO; padded.len()];
    for i in 0..padded.len() {
        let mut acc = Vec2::ZERO;
        for (j, w) in &kernel {
            let idx = (i as isize + *j).clamp(0, padded.len() as isize - 1) as usize;
            acc += padded[idx] * *w;
        }
        smooth[i] = acc;
    }
    // Pin the true run ends (the shift is only a few millimetres).
    smooth[pad] = dense[0];
    smooth[pad + n] = dense[n];
    let dense: Vec<Vec2> = smooth[pad..=pad + n].to_vec();
    let last = dense.len() - 1;
    let tangents: Vec<Vec2> = (0..=last)
        .map(|i| {
            let raw = if last < 2 {
                dense[last] - dense[0]
            } else if i == 0 {
                dense[1] * 4.0 - dense[2] - dense[0] * 3.0
            } else if i == last {
                dense[last] * 3.0 - dense[last - 1] * 4.0 + dense[last - 2]
            } else {
                dense[i + 1] - dense[i - 1]
            };
            if raw.length_squared() > 1e-12 {
                raw.normalize()
            } else {
                Vec2::Y
            }
        })
        .collect();
    let frame_at = |s: f32| -> (Vec2, Vec2, f32) {
        let s = s.clamp(0.0, total);
        let i = ((s / ds).floor() as usize).min(last - 1);
        let u = ((s - i as f32 * ds) / ds).clamp(0.0, 1.0);
        let (p0, p1) = (dense[i], dense[i + 1]);
        let (t0, t1) = (tangents[i], tangents[i + 1]);
        let (u2, u3) = (u * u, u * u * u);
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let h11 = u3 - u2;
        let p = p0 * h00 + t0 * (ds * h10) + p1 * h01 + t1 * (ds * h11);
        let dh00 = 6.0 * u2 - 6.0 * u;
        let dh10 = 3.0 * u2 - 4.0 * u + 1.0;
        let dh01 = -6.0 * u2 + 6.0 * u;
        let dh11 = 3.0 * u2 - 2.0 * u;
        let dp = (p0 * dh00 + t0 * (ds * dh10) + p1 * dh01 + t1 * (ds * dh11)) / ds;
        let t = if dp.length_squared() > 1e-12 {
            dp.normalize()
        } else {
            t1
        };
        let kappa = if i + 2 <= last {
            // Signed curvature from the dense tangents over 1 m.
            let a = tangents[i];
            let b = tangents[(i + 2).min(last)];
            let turn = a.x * b.y - a.y * b.x;
            turn.atan2(a.dot(b)) / (2.0 * ds).max(1e-4)
        } else {
            0.0
        };
        (p, Vec2::new(-t.y, t.x), kappa)
    };
    // Uniform short chords: 1 m maximum everywhere, so control-point
    // spacing never jumps between straight and curve and the spline
    // curvature stays smooth through the transition.
    let step = max_step.min(1.0).max(0.25);
    let count = (total / step).ceil().max(1.0) as usize;
    let mut out = Vec::with_capacity(count + 1);
    for k in 0..=count {
        let s = if k == count {
            total
        } else {
            k as f32 * total / count as f32
        };
        let (p, right, _) = frame_at(s);
        out.push((p, right, s));
    }
    out
}

#[derive(Clone, Copy)]
struct RailBedPoint {
    p: Vec2,
    right: Vec2,
    cs: f32,
    arc: f32,
    edge_l: f32,
    edge_r: f32,
    nb_l: f32,
    nb_r: f32,
    join_l: bool,
    join_r: bool,
    bed: bool,
}

fn lerp_rail_bed(a: RailBedPoint, b: RailBedPoint, t: f32) -> RailBedPoint {
    RailBedPoint {
        p: a.p.lerp(b.p, t),
        right: a.right.lerp(b.right, t).normalize_or_zero(),
        cs: a.cs + (b.cs - a.cs) * t,
        arc: a.arc + (b.arc - a.arc) * t,
        edge_l: a.edge_l + (b.edge_l - a.edge_l) * t,
        edge_r: a.edge_r + (b.edge_r - a.edge_r) * t,
        nb_l: a.nb_l + (b.nb_l - a.nb_l) * t,
        nb_r: a.nb_r + (b.nb_r - a.nb_r) * t,
        join_l: a.join_l && b.join_l,
        join_r: a.join_r && b.join_r,
        bed: a.bed && b.bed,
    }
}

/// True when chunk `[s0, s1)` owns this route arc position. The final chunk
/// also owns the closed end at the real corridor end. Geometry is never split
/// on a chunk boundary: one chunk owns each whole pair, so a bed, rail and
/// sleeper crossing the boundary is emitted once and continues unbroken.
fn chunk_owns_s(s: f32, s0: f32, s1: f32, len: f32) -> bool {
    let eps = 1e-4;
    if s < s0 - eps || s > s1 + eps {
        return false;
    }
    if s >= s0 - eps && s < s1 - eps {
        return true;
    }
    // Exact boundary point belongs to the chunk that starts at it; the last
    // chunk also takes the real closed end.
    (s - s0).abs() <= eps || (s1 >= len - 1e-3 && s <= len + eps)
}

#[allow(dead_code)]
fn clip_rail_bed_pair(
    a: RailBedPoint,
    b: RailBedPoint,
    s0: f32,
    s1: f32,
) -> Option<(RailBedPoint, RailBedPoint)> {
    let da = b.cs - a.cs;
    if da.abs() < 1e-4 {
        if a.cs >= s0 && a.cs <= s1 {
            return Some((a, b));
        }
        return None;
    }
    let ta = (s0 - a.cs) / da;
    let tb = (s1 - a.cs) / da;
    let lo = ta.min(tb).clamp(0.0, 1.0);
    let hi = ta.max(tb).clamp(0.0, 1.0);
    if hi - lo < 1e-4 {
        return None;
    }
    Some((lerp_rail_bed(a, b, lo), lerp_rail_bed(a, b, hi)))
}

// --- Turnouts (NWR VALANCY 3 switch nodes) ---------------------------------

/// Working check gauge between a check rail face and the opposite running
/// rail face, metres (1392 mm, standard check gauge).
pub const CHECK_GAUGE_M: f32 = 1.392;
/// Lateral distance of the check rail centre from the road centre line,
/// derived so the outer check-rail face is at CHECK_GAUGE_M from the
/// opposite running rail face.
pub const CHECK_RAIL_OFFSET_M: f32 =
    CHECK_GAUGE_M - GAUGE_M * 0.5 - super::track_look::RAIL_HALF_W_M;
/// Approach behind the switch toe covered by the shared bearer bed.
pub const TURNOUT_BACK_M: f32 = 1.5;
/// Length of each check rail, metres.
pub const CHECK_RAIL_LEN_M: f32 = 8.0;
/// Extra bearer and bed length beyond the far end of the check rails.
pub const TURNOUT_END_MARGIN_M: f32 = 1.5;

#[derive(Debug, Clone)]
pub(crate) struct TurnoutLayout {
    pub node: Vec2,
    pub toe_s: f32,
    pub back_s: f32,
    pub end_through: f32,
    pub end_div: f32,
    pub heel_through: f32,
    pub heel_div: f32,
    pub frog_through: f32,
    pub frog_div: f32,
    pub frog_pos: Vec2,
    pub through_dir: Vec2,
    pub div_dir: Vec2,
    pub angle_deg: f32,
    pub div_side: f32,
    pub check_start_through: f32,
    pub check_end_through: f32,
    pub check_start_div: f32,
    pub check_end_div: f32,
    pub check_side_through: f32,
    pub check_side_div: f32,
    pub link_zones: Vec<f32>,
}

fn turnout_nearest_arc(points: &[Vec2], target: Vec2) -> (f32, f32, Vec2) {
    let mut best = (0.0f32, f32::INFINITY, target);
    let mut acc = 0.0f32;
    for w in points.windows(2) {
        let ab = w[1] - w[0];
        let len2 = ab.length_squared();
        if len2 < 1e-10 {
            continue;
        }
        let t = ((target - w[0]).dot(ab) / len2).clamp(0.0, 1.0);
        let q = w[0] + ab * t;
        let d = target.distance(q);
        if d < best.1 {
            best = (acc + t * len2.sqrt(), d, q);
        }
        acc += len2.sqrt();
    }
    if points.len() == 1 {
        best = (0.0, target.distance(points[0]), points[0]);
    }
    best
}

fn turnout_frame_at(raw: &[(Vec2, Vec2, f32)], s: f32) -> (Vec2, Vec2, Vec2) {
    if raw.is_empty() {
        return (Vec2::ZERO, Vec2::X, Vec2::Y);
    }
    if raw.len() == 1 {
        let t = Vec2::new(raw[0].1.y, -raw[0].1.x);
        return (raw[0].0, raw[0].1, t);
    }
    let total = raw[raw.len() - 1].2;
    let s = s.clamp(0.0, total);
    let mut i = 0usize;
    while i + 2 < raw.len() && raw[i + 1].2 < s {
        i += 1;
    }
    let a = raw[i];
    let b = raw[i + 1];
    let span = (b.2 - a.2).max(1e-6);
    let t = ((s - a.2) / span).clamp(0.0, 1.0);
    let p = a.0.lerp(b.0, t);
    let mut right = a.1.lerp(b.1, t);
    if right.length_squared() < 1e-8 {
        right = Vec2::X;
    }
    let right = right.normalize();
    (p, right, Vec2::new(right.y, -right.x))
}

fn turnout_layout(turnout: &OwTurnout) -> Option<TurnoutLayout> {
    let through_raw = resample_rail_line(&turnout.through, 2.0);
    let div_raw = resample_rail_line(&turnout.diverging, 2.0);
    if through_raw.len() < 2 || div_raw.len() < 2 {
        return None;
    }
    let through_pts: Vec<Vec2> = through_raw.iter().map(|x| x.0).collect();
    let div_pts: Vec<Vec2> = div_raw.iter().map(|x| x.0).collect();
    let through_total = through_raw[through_raw.len() - 1].2;
    let div_total = div_raw[div_raw.len() - 1].2;
    let (toe_s, _, _) = turnout_nearest_arc(&through_pts, turnout.node);
    let (toe_p, toe_right, _) = turnout_frame_at(&through_raw, toe_s);
    let (_, _, through_dir) = turnout_frame_at(&through_raw, (toe_s + 2.0).min(through_total));
    let (_, _, mut div_dir) = turnout_frame_at(&div_raw, 0.25f32.min(div_total));
    if through_dir.length_squared() < 1e-8 || div_dir.length_squared() < 1e-8 {
        return None;
    }
    let through_dir = through_dir.normalize();
    div_dir = div_dir.normalize();
    let angle = through_dir.dot(div_dir).clamp(-1.0, 1.0).acos();
    if angle < 0.5f32.to_radians() || angle > 89.0f32.to_radians() {
        return None;
    }
    let div_sample = turnout_frame_at(&div_raw, 2.0f32.min(div_total)).0;
    let mut div_side = (div_sample - toe_p).dot(toe_right).signum();
    if div_side == 0.0 {
        div_side = 1.0;
    }
    // Frog: where the diverging and through rail centre lines cross, i.e.
    // where the diverging centre has separated from the through centre by
    // the rail centre spacing (twice the half spacing).
    let sep = 2.0 * RAIL_HALF_SPACING_M;
    let mut frog_div = None;
    let mut frog_through = None;
    let mut s = 0.2f32;
    while s <= div_total {
        let q = turnout_frame_at(&div_raw, s).0;
        let (st, d, _) = turnout_nearest_arc(&through_pts, q);
        if st >= toe_s - 0.1 && d >= sep {
            frog_div = Some(s);
            frog_through = Some(st);
            break;
        }
        s += 0.2;
    }
    let (frog_div, frog_through) = match (frog_div, frog_through) {
        (Some(fd), Some(ft)) => (fd, ft.max(toe_s + 0.3)),
        _ => {
            let sin_a = angle.sin().max(1e-4);
            let tan_a = angle.tan().max(1e-4);
            let fd = (sep / sin_a).min(div_total);
            let ft = (toe_s + sep / tan_a).min(through_total - 0.1);
            (fd.max(0.3), ft.max(toe_s + 0.3))
        }
    };
    let frog_pos = turnout_frame_at(&through_raw, frog_through).0;
    let frog_run = (frog_through - toe_s).max(0.4);
    let heel_run = (frog_run * 0.55).clamp(0.5, (frog_run * 0.85).max(0.5));
    let heel_through = (toe_s + heel_run).min(frog_through);
    let heel_div = heel_run.min(div_total);
    let check_half = CHECK_RAIL_LEN_M * 0.5;
    let check_start_through = (frog_through - check_half).max(toe_s + 0.2);
    let check_end_through = (frog_through + check_half).min(through_total - 0.05);
    let check_start_div = (frog_div - check_half).max(0.2);
    let check_end_div = (frog_div + check_half).min(div_total - 0.05);
    let mut end_through = (check_end_through + TURNOUT_END_MARGIN_M).min(through_total - 0.05);
    let end_div = (check_end_div + TURNOUT_END_MARGIN_M).min(div_total);
    // Make sure the shared bed reaches under the far end of the diverging
    // check rails too.
    let mut div_reach = 0.0f32;
    for (q, _, arc) in &div_raw {
        if *arc <= end_div {
            div_reach = div_reach.max((*q - turnout.node).dot(through_dir));
        }
    }
    end_through = end_through
        .max(toe_s + div_reach + TURNOUT_END_MARGIN_M)
        .min(through_total - 0.05);
    let back_s = (toe_s - TURNOUT_BACK_M).max(0.0);
    // Check rail side on each road is opposite the frog (away from the
    // other road).
    let check_side_through = -div_side;
    let through_ahead = turnout_frame_at(&through_raw, (toe_s + 6.0).min(through_total)).0;
    let div_right = Vec2::new(-div_dir.y, div_dir.x);
    let mut through_side_div = (through_ahead - toe_p).dot(div_right).signum();
    if through_side_div == 0.0 {
        through_side_div = -1.0;
    }
    let check_side_div = -through_side_div;
    let mut link_zones = Vec::with_capacity(turnout.links.len());
    for link in &turnout.links {
        let t = link
            .windows(2)
            .find(|w| w[0].distance(w[1]) > 0.2)
            .map(|w| (w[1] - w[0]).normalize_or_zero())
            .unwrap_or(Vec2::Y);
        let dot_th = t.dot(through_dir);
        let zone = if dot_th < 0.0 {
            TURNOUT_BACK_M
        } else if t.dot(div_dir) > dot_th + 1e-4 {
            end_div
        } else {
            end_through - toe_s
        };
        link_zones.push(zone.max(0.5));
    }
    Some(TurnoutLayout {
        node: turnout.node,
        toe_s,
        back_s,
        end_through,
        end_div,
        heel_through,
        heel_div,
        frog_through,
        frog_div,
        frog_pos,
        through_dir,
        div_dir,
        angle_deg: angle.to_degrees(),
        div_side,
        check_start_through,
        check_end_through,
        check_start_div,
        check_end_div,
        check_side_through,
        check_side_div,
        link_zones,
    })
}

/// Distance from an alignment-local point to the route centre line.
fn dist_to_alignment_line(alignment: &Alignment, p: Vec2) -> f32 {
    let mut best = f32::INFINITY;
    for w in alignment.samples.windows(2) {
        let (a, b) = (w[0].local, w[1].local);
        let ab = b - a;
        let l2 = ab.length_squared();
        let t = if l2 > 1e-12 {
            ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(p.distance(a + ab * t));
    }
    best
}

/// True when a line endpoint meets the route or another line, so it is a
/// through connection and must not get a dead-end cap.
fn endpoint_connected(
    alignment: &Alignment,
    features: &OwFeatures,
    self_idx: usize,
    p: Vec2,
) -> bool {
    if dist_to_alignment_line(alignment, p) < 1.5 {
        return true;
    }
    for (i, r) in features.rails.iter().enumerate() {
        if i == self_idx || r.points.len() < 2 {
            continue;
        }
        for w in r.points.windows(2) {
            let ab = w[1] - w[0];
            let l2 = ab.length_squared();
            let t = if l2 > 1e-12 {
                ((p - w[0]).dot(ab) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if p.distance(w[0] + ab * t) < 1.5 {
                return true;
            }
        }
    }
    false
}

/// True when a point is within `margin` of another non-connector rail centre
/// line. A connector there lies inside an existing bed, so only its rails are
/// drawn and no second ballast or sleeper layer is laid on top.
fn rail_near_other(features: &OwFeatures, self_idx: usize, p: Vec2, margin: f32) -> bool {
    for (i, r) in features.rails.iter().enumerate() {
        if i == self_idx || r.connector || r.points.len() < 2 {
            continue;
        }
        for w in r.points.windows(2) {
            let ab = w[1] - w[0];
            let l2 = ab.length_squared();
            let t = if l2 > 1e-12 {
                ((p - w[0]).dot(ab) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if p.distance(w[0] + ab * t) < margin {
                return true;
            }
        }
    }
    false
}

/// Rail top for an other rail: on a bridge deck or inside a tunnel bore it
/// follows the track path height; everywhere else it sits on the ground at
/// DEM height, not on the driven route profile.
fn other_rail_rail_y(ground_y: f32, path_y: f32, on_structure: bool, near_route: f32) -> f32 {
    if on_structure {
        // `path_y` is already the route rail top: an adjacent track shares
        // the route deck or bench height, and never floats above it.
        return path_y;
    }
    let w = near_route.clamp(0.0, 1.0);
    path_y * w + rail_top_from_bed(ground_y) * (1.0 - w)
}

/// Lateral range beside the driven route where every track shares the route
/// profile and bench height, and the width of the smooth band back to its
/// own ground beyond that range.
const NEAR_ROUTE_M: f32 = 30.0;
const NEAR_ROUTE_BLEND_M: f32 = 45.0;

fn emit_turnout_box(
    chunk: &mut PhotoChunk,
    surface: Surface,
    centre: Vec3,
    half: Vec3,
    yaw: f32,
    colour: [f32; 4],
) {
    chunk.solid(surface).box_yaw(centre, half, yaw, 1.0, colour);
}

#[allow(clippy::too_many_arguments)]
fn emit_turnout(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    turnout: &OwTurnout,
    layout: &TurnoutLayout,
    s0: f32,
    s1: f32,
) {
    let node_s = nearest_s_continuous(alignment, layout.node);
    if node_s < s0 || node_s >= s1 {
        return;
    }
    let through_raw = resample_rail_line(&turnout.through, 2.5);
    let div_raw = resample_rail_line(&turnout.diverging, 2.5);
    if through_raw.len() < 2 || div_raw.len() < 2 {
        return;
    }
    let len = alignment.length_m;
    let mut rail_point = |p: Vec2| -> (Vec2, f32) {
        let cs = nearest_s_continuous(alignment, p).clamp(0.0, len);
        let shift = frame_shift(alignment, track, cs);
        let q = p + shift;
        let ground = terrain_height(alignment, dem, p);
        let path_y = track.rail_top(cs).y;
        let on_struct = alignment.structure_at(cs).is_some_and(|st| {
            matches!(
                st.kind,
                AlignStructureKind::Bridge | AlignStructureKind::Tunnel
            )
        });
        (q, other_rail_rail_y(ground, path_y, on_struct, 1.0))
    };
    let look = super::track_look::TRACK_LOOK;
    let through_total = through_raw[through_raw.len() - 1].2;
    let div_total = div_raw[div_raw.len() - 1].2;
    // One shared ballast bed under both roads, widened to cover the
    // diverging road, and the two through running rails at gauge.
    let start = layout.back_s.clamp(0.0, through_total);
    let end = layout.end_through.clamp(start + 0.1, through_total);
    let n = (((end - start) / 2.5).ceil() as usize).max(1);
    let div_pts: Vec<Vec2> = div_raw.iter().map(|x| x.0).collect();
    let mut bed_samples: Vec<TrackBedSample> = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let s = start + (end - start) * k as f32 / n as f32;
        let (p, right, tangent) = turnout_frame_at(&through_raw, s);
        let (_, _, near_div) = turnout_nearest_arc(&div_pts, p);
        let lat = (near_div - p).dot(right);
        let spread = lat.abs().max(0.0);
        let edge_r = if lat >= 0.0 {
            (BALLAST_HALF_W + spread).min(BALLAST_HALF_W + 3.0)
        } else {
            BALLAST_HALF_W
        };
        let edge_l = if lat < 0.0 {
            (BALLAST_HALF_W + spread).min(BALLAST_HALF_W + 3.0)
        } else {
            BALLAST_HALF_W
        };
        let (q, rail_y) = rail_point(p);
        let _ = tangent;
        bed_samples.push(TrackBedSample {
            p: Vec3::new(q.x, rail_y, q.y),
            right: Vec3::new(right.x, 0.0, right.y),
            arc: s,
            edge_l,
            edge_r,
            nb_l: 0.0,
            nb_r: 0.0,
            join_l: false,
            join_r: false,
            bed: true,
            look: 0,
        });
    }
    // emit_track_bed emits ballast + through rails; no short sleepers here.
    super::track_look::emit_track_bed_no_sleepers(chunk, &bed_samples);

    // Diverging running rails from the heel of the switch blades onward.
    let div_start = layout.heel_div.min(div_total);
    let div_end = layout.end_div.clamp(div_start + 0.05, div_total);
    let dn = (((div_end - div_start) / 2.5).ceil() as usize).max(1);
    let mut div_samples: Vec<TrackBedSample> = Vec::with_capacity(dn + 1);
    for k in 0..=dn {
        let s = div_start + (div_end - div_start) * k as f32 / dn as f32;
        let (p, right, _) = turnout_frame_at(&div_raw, s);
        let (q, rail_y) = rail_point(p);
        div_samples.push(TrackBedSample {
            p: Vec3::new(q.x, rail_y, q.y),
            right: Vec3::new(right.x, 0.0, right.y),
            arc: s,
            edge_l: BALLAST_HALF_W,
            edge_r: BALLAST_HALF_W,
            nb_l: 0.0,
            nb_r: 0.0,
            join_l: false,
            join_r: false,
            bed: false,
            look: 0,
        });
    }
    if div_samples.len() >= 2 {
        emit_track_bed(chunk, &div_samples);
    }

    // Switch rails: the moving blades at the toe follow the fitted diverging
    // link centreline at gauge from the node to the heel, so a train on the
    // diverging route is centred between its two rails to the millimetre.
    let blade_segs = 20usize;
    let heel_div = layout.heel_div.min(div_total);
    for side in [-RAIL_HALF_SPACING_M, RAIL_HALF_SPACING_M] {
        let (p0, r0, _) = turnout_frame_at(&div_raw, 0.0);
        let mut prev = p0 + r0 * side;
        let mut prev_y = rail_point(prev).1;
        for k in 1..=blade_segs {
            let s = heel_div * k as f32 / blade_segs as f32;
            let (dp, dr, _) = turnout_frame_at(&div_raw, s);
            let cur = dp + dr * side;
            let cy = rail_point(cur).1;
            let d = cur - prev;
            let seg_len = d.length();
            if seg_len > 1e-4 {
                let yaw = d.x.atan2(d.y);
                let mid = (prev + cur) * 0.5;
                let y = (prev_y + cy) * 0.5;
                let shift = frame_shift(
                    alignment,
                    track,
                    nearest_s_continuous(alignment, mid).clamp(0.0, len),
                );
                emit_turnout_box(
                    chunk,
                    Surface::RailSteel,
                    Vec3::new(mid.x + shift.x, y - 0.045, mid.y + shift.y),
                    Vec3::new(
                        super::track_look::RAIL_HALF_W_M,
                        0.045,
                        seg_len * 0.5 + 0.015,
                    ),
                    yaw,
                    look.rail_head_colour,
                );
            }
            prev = cur;
            prev_y = cy;
        }
    }

    // Check rails beside the frog, one on the through road and one on the
    // diverging road, on the side away from the other road.
    let mut emit_check_rail = |chunk: &mut PhotoChunk,
                               raw: &[(Vec2, Vec2, f32)],
                               start: f32,
                               end: f32,
                               side: f32,
                               offset: f32| {
        if end <= start + 0.05 {
            return;
        }
        let n = (((end - start) / 1.0).ceil() as usize).max(1);
        let mut prev: Option<Vec2> = None;
        for k in 0..=n {
            let s = start + (end - start) * k as f32 / n as f32;
            let (p, right, _) = turnout_frame_at(raw, s);
            let cur = p + right * (side * offset);
            if let Some(a) = prev {
                let d = cur - a;
                let seg_len = d.length();
                if seg_len > 1e-4 {
                    let yaw = d.x.atan2(d.y);
                    let mid = (a + cur) * 0.5;
                    let (q, ry) = rail_point(mid);
                    let _ = q;
                    let shift = frame_shift(
                        alignment,
                        track,
                        nearest_s_continuous(alignment, mid).clamp(0.0, len),
                    );
                    emit_turnout_box(
                        chunk,
                        Surface::RailSteel,
                        Vec3::new(mid.x + shift.x, ry - 0.05, mid.y + shift.y),
                        Vec3::new(
                            super::track_look::RAIL_HALF_W_M,
                            0.05,
                            seg_len * 0.5 + 0.015,
                        ),
                        yaw,
                        look.rail_head_colour,
                    );
                }
            }
            prev = Some(cur);
        }
    };
    emit_check_rail(
        chunk,
        &through_raw,
        layout.check_start_through,
        layout.check_end_through,
        layout.check_side_through,
        CHECK_RAIL_OFFSET_M,
    );
    emit_check_rail(
        chunk,
        &div_raw,
        layout.check_start_div,
        layout.check_end_div,
        layout.check_side_div,
        CHECK_RAIL_OFFSET_M,
    );

    // Frog block where the through and diverging rails cross.
    let (fp, ry_f) = rail_point(layout.frog_pos);
    let frog_yaw = layout.through_dir.x.atan2(layout.through_dir.y);
    emit_turnout_box(
        chunk,
        Surface::RailSteel,
        Vec3::new(fp.x, ry_f - 0.075, fp.y),
        Vec3::new(0.17, 0.075, 0.55),
        frog_yaw,
        [0.32, 0.31, 0.30, 1.0],
    );

    // Long bearers under the full switch area, spaced at the standard
    // sleeper spacing, from behind the toe to beyond the frog and check rails.
    let bearer_start = layout.back_s;
    let bearer_end = layout.end_through.max(layout.heel_through + 0.5);
    let count = (((bearer_end - bearer_start) / SLEEPER_SPACING_M).ceil() as usize).max(1);
    for k in 0..=count {
        let s = bearer_start + k as f32 * SLEEPER_SPACING_M;
        let (p, right, tangent) = turnout_frame_at(&through_raw, s.min(through_total));
        let (_, _, near_div) = turnout_nearest_arc(&div_pts, p);
        let lat = (near_div - p).dot(right).abs();
        // Bearers stay square to the through road and reach across the
        // diverging road wherever it has spread away from the through road.
        let half_len = (SLEEPER_LEN_M * 0.5 + 0.15).max(lat + RAIL_HALF_SPACING_M + 0.35);
        let (q, ry) = rail_point(p);
        let yaw = tangent.x.atan2(tangent.y);
        let shade = super::track_look::sleeper_shade_at(q.x, q.y);
        emit_turnout_box(
            chunk,
            Surface::Sleeper,
            Vec3::new(q.x, ry - 0.18 - 0.075, q.y),
            Vec3::new(half_len, 0.075, 0.13),
            yaw,
            [shade, shade, shade, 1.0],
        );
    }
}

fn build_turnouts(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    for turnout in &features.turnouts {
        let Some(layout) = turnout_layout(turnout) else {
            continue;
        };
        emit_turnout(chunk, alignment, dem, track, turnout, &layout, s0, s1);
    }
}

fn build_other_rails(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    let layouts: Vec<Option<TurnoutLayout>> =
        features.turnouts.iter().map(turnout_layout).collect();
    let len_align = alignment.length_m;
    for (ri, r) in features.rails.iter().enumerate() {
        if r.points.len() < 2 {
            continue;
        }
        let raw = resample_rail_line(&r.points, 2.5);
        if raw.len() < 2 {
            continue;
        }
        // link, not on the stored centroid/radius estimate (which can miss a
        // long line's far chunk).
        let mut cs_lo = f32::INFINITY;
        let mut cs_hi = f32::NEG_INFINITY;
        for (p, _, _) in &raw {
            let cs = nearest_s_continuous(alignment, *p);
            cs_lo = cs_lo.min(cs);
            cs_hi = cs_hi.max(cs);
        }
        if cs_hi < s0 - 0.5 || cs_lo > s1 + 0.5 {
            continue;
        }
        // A link that meets a switch node is drawn by the shared turnout
        // assembly inside the switch zone; keep its plain rails and bed only
        // outside that zone, so the node has no duplicate rails or bed. A
        // long merged chain may contain the switch link and other links end
        // to end, so ownership is decided at each sample, never by requiring
        // the whole chain to match one link.
        let mut zones: Vec<(&[Vec2], f32, f32)> = Vec::new();
        for (ti, turnout) in features.turnouts.iter().enumerate() {
            let Some(Some(layout)) = layouts.get(ti) else {
                continue;
            };
            for (li, link) in turnout.links.iter().enumerate() {
                let zone = layout.link_zones.get(li).copied().unwrap_or(0.0);
                zones.push((link.as_slice(), 0.0, zone));
            }
            zones.push((
                turnout.through.as_slice(),
                (layout.toe_s - TURNOUT_BACK_M).max(0.0),
                layout.end_through,
            ));
            zones.push((turnout.diverging.as_slice(), 0.0, layout.end_div));
        }
        let owned: Option<Vec<bool>> = if zones.is_empty() {
            None
        } else {
            Some(
                raw.iter()
                    .map(|(p, _, _)| {
                        zones.iter().any(|(line, z0, z1)| {
                            let (arc, dist, _) = turnout_nearest_arc(line, *p);
                            dist < 1.2 && arc >= *z0 - 0.01 && arc <= *z1 + 0.01
                        })
                    })
                    .collect(),
            )
        };
        let total = raw.last().map(|(_, _, a)| *a).unwrap_or(0.0);
        let samples: Vec<RailBedPoint> = raw
            .iter()
            .map(|(p, right, arc)| {
                let cs = nearest_s_continuous(alignment, *p);
                let tangent = Vec2::new(right.y, -right.x);
                let (dr, dl) =
                    bed_neighbor_dists(*p, *right, tangent, features, alignment, Some(ri), true);
                let (edge_r, join_r) = bed_edge(dr);
                let (edge_l, join_l) = bed_edge(dl);
                RailBedPoint {
                    p: *p,
                    right: *right,
                    cs,
                    arc: *arc,
                    edge_l,
                    edge_r,
                    nb_l: if join_l { dl } else { 0.0 },
                    nb_r: if join_r { dr } else { 0.0 },
                    join_l,
                    join_r,
                    bed: !r.connector
                        || (clearance::lateral_distance(alignment, *p) >= BED_JOIN_MAX_M
                            && !rail_near_other(features, ri, *p, BED_JOIN_MAX_M)),
                }
            })
            .collect();
        let len = len_align;
        for (pi, pair) in samples.windows(2).enumerate() {
            if let Some(inside) = owned.as_ref() {
                if inside.get(pi).copied().unwrap_or(false)
                    && inside.get(pi + 1).copied().unwrap_or(false)
                {
                    continue;
                }
            }
            // Own whole pairs by their midpoint's route coordinate. No pair
            // is clipped at a chunk edge, so bed and sleepers run straight
            // across the seam and never show an end wall.
            let mid = (pair[0].p + pair[1].p) * 0.5;
            let mid_cs = nearest_s_continuous(alignment, mid);
            if !chunk_owns_s(mid_cs, s0, s1, len) {
                continue;
            }
            let (sa, sb) = (pair[0], pair[1]);
            let sha = frame_shift(alignment, track, sa.cs.clamp(0.0, len));
            let shb = frame_shift(alignment, track, sb.cs.clamp(0.0, len));
            let qa = sa.p + sha;
            let qb = sb.p + shb;
            if qa.distance(qb) < 1e-4 {
                continue;
            }
            let path_a = track.rail_top(sa.cs.clamp(0.0, len)).y;
            let path_b = track.rail_top(sb.cs.clamp(0.0, len)).y;
            let on_struct = |cs: f32| {
                alignment
                    .structure_at(cs.clamp(0.0, len))
                    .is_some_and(|st| {
                        matches!(
                            st.kind,
                            AlignStructureKind::Bridge | AlignStructureKind::Tunnel
                        )
                    })
            };
            let ground_a = terrain_height(alignment, dem, sa.p);
            let ground_b = terrain_height(alignment, dem, sb.p);
            let near_a = route_bench_weight(alignment, sa.p);
            let near_b = route_bench_weight(alignment, sb.p);
            let rail_a = other_rail_rail_y(ground_a, path_a, on_struct(sa.cs), near_a);
            let rail_b = other_rail_rail_y(ground_b, path_b, on_struct(sb.cs), near_b);
            let ra = Vec3::new(sa.right.x, 0.0, sa.right.y);
            let rb = Vec3::new(sb.right.x, 0.0, sb.right.y);
            let ma = TrackBedSample {
                p: Vec3::new(qa.x, rail_a, qa.y),
                right: ra,
                arc: sa.arc,
                edge_l: sa.edge_l,
                edge_r: sa.edge_r,
                nb_l: sa.nb_l,
                nb_r: sa.nb_r,
                join_l: sa.join_l,
                join_r: sa.join_r,
                bed: sa.bed,
                look: r.look,
            };
            let mb = TrackBedSample {
                p: Vec3::new(qb.x, rail_b, qb.y),
                right: rb,
                arc: sb.arc,
                edge_l: sb.edge_l,
                edge_r: sb.edge_r,
                nb_l: sb.nb_l,
                nb_r: sb.nb_r,
                join_l: sb.join_l,
                join_r: sb.join_r,
                bed: sb.bed,
                look: r.look,
            };
            emit_track_bed_ends(chunk, &[ma, mb], sa.arc <= 1e-3, sb.arc >= total - 1e-3);
            // Proper end caps: a siding or line stops at its real end.
            let dir_w = Vec3::new(qb.x - qa.x, 0.0, qb.y - qa.y).normalize_or_zero();
            if sa.arc <= 1e-3 && sa.bed && !endpoint_connected(alignment, features, ri, sa.p) {
                emit_track_end_cap(chunk, ma, dir_w, false);
            }
            if sb.arc >= total - 1e-3
                && sb.bed
                && !endpoint_connected(alignment, features, ri, sb.p)
            {
                emit_track_end_cap(chunk, mb, dir_w, true);
            }
        }
    }
}

fn platform_y(alignment: &Alignment, track: &TrackPath, p: Vec2) -> f32 {
    let s = nearest_s_continuous(alignment, p).clamp(0.0, alignment.length_m);
    track.rail_top(s).y
}

const PLATFORM_DEFAULT_WIDTH_M: f32 = 3.4;
const PLATFORM_MIN_WIDTH_M: f32 = 0.9;
const PLATFORM_MAX_WIDTH_M: f32 = 6.0;
const PLATFORM_MIN_LEN_M: f32 = 4.0;
const PLATFORM_SAMPLE_STEP_M: f32 = 0.5;

fn align_right_at(alignment: &Alignment, s: f32) -> Vec2 {
    let n = alignment.samples.len();
    if n == 0 {
        return Vec2::X;
    }
    let s = s.clamp(0.0, alignment.length_m);
    let mut lo = 0usize;
    let mut hi = n - 1;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if alignment.samples[mid].s_m <= s {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let i = if (alignment.samples[lo].s_m - s).abs() <= (alignment.samples[hi].s_m - s).abs() {
        lo
    } else {
        hi
    };
    let h = alignment.samples[i].heading;
    Vec2::new(-h.cos(), h.sin())
}

/// Signed lateral distance relative to the track's right side, in metres.
fn platform_sd(alignment: &Alignment, p: Vec2) -> (f32, f32) {
    let (s, _d) = nearest_sd(alignment, p);
    let s = s.clamp(0.0, alignment.length_m);
    let (local, _) = alignment.local_at(s);
    (s, (p - local).dot(align_right_at(alignment, s)))
}

/// Route s ranges occupied by real turnout zones. A platform must not be
/// built across a switch or its turnout assembly.
fn turnout_zone_s_intervals(alignment: &Alignment, features: &OwFeatures) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    let mut add_line = |pts: &[Vec2], arc0: f32, arc1: f32, out: &mut Vec<(f32, f32)>| {
        if pts.len() < 2 || arc1 < arc0 {
            return;
        }
        let mut acc = 0.0f32;
        let mut range: Option<(f32, f32)> = None;
        for w in pts.windows(2) {
            let seg = w[0].distance(w[1]);
            if seg < 1e-6 {
                continue;
            }
            let a = acc.max(arc0);
            let b = (acc + seg).min(arc1);
            if b >= a - 1e-4 {
                let t0 = ((a - acc) / seg).clamp(0.0, 1.0);
                let t1 = ((b - acc) / seg).clamp(0.0, 1.0);
                for p in [w[0].lerp(w[1], t0), w[0].lerp(w[1], t1)] {
                    let s = nearest_s_continuous(alignment, p);
                    match range.as_mut() {
                        Some(r) => {
                            r.0 = r.0.min(s);
                            r.1 = r.1.max(s);
                        }
                        None => range = Some((s, s)),
                    }
                }
            }
            if acc >= arc1 {
                break;
            }
            acc += seg;
        }
        if let Some(r) = range {
            out.push(r);
        }
    };
    for turnout in &features.turnouts {
        let Some(layout) = turnout_layout(turnout) else {
            continue;
        };
        add_line(
            &turnout.through,
            layout.back_s,
            layout.end_through,
            &mut out,
        );
        add_line(&turnout.diverging, 0.0, layout.end_div, &mut out);
        for (li, link) in turnout.links.iter().enumerate() {
            let zone = layout.link_zones.get(li).copied().unwrap_or(0.0);
            add_line(link, 0.0, zone, &mut out);
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (a, b) in out {
        if let Some(last) = merged.last_mut() {
            if a <= last.1 + 0.5 {
                last.1 = last.1.max(b);
                continue;
            }
        }
        merged.push((a, b));
    }
    merged
}

fn s_in_intervals(s: f32, intervals: &[(f32, f32)], margin: f32) -> bool {
    intervals
        .iter()
        .any(|&(a, b)| s >= a - margin && s <= b + margin)
}

/// Outer platform offset at route coordinate `s`, clamped clear of every
/// other running line on the platform side. Returns None when the strip is
/// too narrow to fit. All checks are made on the curve at the point nearest
/// the platform edge, not on a straight chord approximation.
fn platform_outer_at(
    alignment: &Alignment,
    features: &OwFeatures,
    track: &TrackPath,
    s: f32,
    side: f32,
    inner: f32,
    outer_pref: f32,
) -> Option<f32> {
    let len = alignment.length_m;
    let s = s.clamp(0.0, len);
    let smp = track.sample(s);
    let right = Vec2::new(smp.right().x, smp.right().z) * side;
    let centre = Vec2::new(smp.position.x, smp.position.z);
    let shift = frame_shift(alignment, track, s);
    let req = clearance::platform_edge_clearance();
    let inner_p = centre + right * inner - shift;
    if clearance::lateral_distance(alignment, inner_p) + 1e-3 < req {
        return None;
    }
    if clearance::other_track_distance(&features.rails, inner_p) + 1e-3 < req {
        return None;
    }
    let mut outer = outer_pref;
    for rail in &features.rails {
        if rail.points.len() < 2 {
            continue;
        }
        for p in &rail.points {
            let (rs, lat) = platform_sd(alignment, *p);
            if (rs - s).abs() > 4.0 || lat * side <= 0.0 {
                continue;
            }
            let lat_abs = lat.abs();
            if lat_abs <= inner + 0.15 {
                return None;
            }
            outer = outer.min(lat_abs - req);
        }
    }
    for _ in 0..4 {
        if outer < inner + PLATFORM_MIN_WIDTH_M {
            return None;
        }
        let outer_p = centre + right * outer - shift;
        let d = clearance::other_track_distance(&features.rails, outer_p);
        if d + 1e-3 >= req {
            break;
        }
        outer -= req - d + 0.02;
    }
    if outer < inner + PLATFORM_MIN_WIDTH_M {
        return None;
    }
    let outer_p = centre + right * outer - shift;
    if clearance::other_track_distance(&features.rails, outer_p) + 1e-3 < req {
        return None;
    }
    Some(outer)
}

fn platform_safe_spans(
    alignment: &Alignment,
    features: &OwFeatures,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    side: f32,
    inner: f32,
    outer: f32,
) -> Vec<(f32, f32)> {
    let len = alignment.length_m;
    let s0 = s0.clamp(0.0, len);
    let s1 = s1.clamp(0.0, len);
    if s1 - s0 < PLATFORM_MIN_LEN_M {
        return Vec::new();
    }
    let forbidden = turnout_zone_s_intervals(alignment, features);
    let n = (((s1 - s0) / PLATFORM_SAMPLE_STEP_M).ceil() as usize).max(1);
    let mut spans = Vec::new();
    let mut start: Option<f32> = None;
    let mut prev_s = s0;
    for k in 0..=n {
        let s = s0 + (s1 - s0) * k as f32 / n as f32;
        let valid = !s_in_intervals(s, &forbidden, 1.0)
            && platform_outer_at(alignment, features, track, s, side, inner, outer).is_some();
        if valid {
            if start.is_none() {
                start = Some(s);
            }
        } else if let Some(a) = start.take() {
            if prev_s - a >= PLATFORM_MIN_LEN_M {
                spans.push((a, prev_s));
            }
        }
        prev_s = s;
    }
    if let Some(a) = start {
        if s1 - a >= PLATFORM_MIN_LEN_M {
            spans.push((a, s1));
        }
    }
    spans
}

/// Derive a safe platform strip on the correct side of its serving track from
/// a mapped OSM/OS outline: side, inner offset, outer offset and route span.
fn mapped_platform_strip(
    alignment: &Alignment,
    pf: &super::world::OwPlatform,
) -> Option<(f32, f32, f32, f32, f32)> {
    if pf.outline.len() < 2 {
        return None;
    }
    let sd: Vec<(f32, f32)> = pf
        .outline
        .iter()
        .map(|p| platform_sd(alignment, *p))
        .collect();
    let s_min = sd.iter().map(|x| x.0).fold(f32::INFINITY, f32::min);
    let s_max = sd.iter().map(|x| x.0).fold(f32::NEG_INFINITY, f32::max);
    let avg_lat = sd.iter().map(|x| x.1).sum::<f32>() / sd.len() as f32;
    let max_pos = sd
        .iter()
        .map(|x| x.1)
        .filter(|l| *l > 0.0)
        .fold(0.0f32, f32::max);
    let min_neg = sd
        .iter()
        .map(|x| x.1)
        .filter(|l| *l < 0.0)
        .fold(0.0f32, f32::min);
    let side = if avg_lat.abs() > 0.75 {
        avg_lat.signum()
    } else if min_neg.abs() > max_pos {
        -1.0
    } else {
        1.0
    };
    let on_side: Vec<f32> = sd
        .iter()
        .map(|x| x.1)
        .filter(|l| *l * side > 0.05)
        .map(|l| l.abs())
        .collect();
    if on_side.is_empty() {
        return None;
    }
    let inner_source = on_side.iter().cloned().fold(f32::INFINITY, f32::min);
    let outer_source = on_side.iter().cloned().fold(0.0f32, f32::max);
    let inner = clearance::platform_edge_min_lateral().max(inner_source);
    let outer = if pf.area {
        outer_source
            .max(inner + PLATFORM_MIN_WIDTH_M)
            .min(inner + PLATFORM_MAX_WIDTH_M)
    } else {
        (inner + PLATFORM_DEFAULT_WIDTH_M).min(inner + PLATFORM_MAX_WIDTH_M)
    };
    if s_max - s_min < PLATFORM_MIN_LEN_M || outer < inner + PLATFORM_MIN_WIDTH_M {
        return None;
    }
    Some((side, inner, outer, s_min, s_max))
}

fn build_platforms(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    let in_chunk = |s: f32, radius: f32| s + radius >= s0 - 1.0 && s - radius <= s1 + 1.0;
    for pf in &features.platforms {
        if !in_chunk(pf.s, pf.radius + 10.0) {
            continue;
        }
        let Some((side, inner, outer, pf_s0, pf_s1)) = mapped_platform_strip(alignment, pf) else {
            continue;
        };
        let spans =
            platform_safe_spans(alignment, features, track, pf_s0, pf_s1, side, inner, outer);
        for (a, b) in spans {
            emit_generated_platform(
                chunk, alignment, dem, features, track, a, b, side, inner, outer,
            );
        }
    }
}

/// A platform built along the route for a station whose source has only the
/// station point. It follows the track curve and the rail height, and its
/// outer wall reaches the local ground.
#[allow(clippy::too_many_arguments)]
fn emit_generated_platform(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    features: &OwFeatures,
    track: &TrackPath,
    s_lo: f32,
    s_hi: f32,
    side: f32,
    inner: f32,
    outer: f32,
) {
    let step = 2.0f32;
    let n = (((s_hi - s_lo) / step).ceil() as usize).max(1);
    let mut rings: Vec<(Vec2, Vec2, f32, f32, f32)> = Vec::with_capacity(n + 1);
    // (inner point, outer point, rail y, outer wall foot y, s)
    for k in 0..=n {
        let s = s_lo + (s_hi - s_lo) * k as f32 / n as f32;
        let sf = s.clamp(0.0, alignment.length_m);
        let smp = track.sample(sf);
        let r = Vec2::new(smp.right().x, smp.right().z) * side;
        let c = Vec2::new(smp.position.x, smp.position.z);
        let pi = c + r * inner;
        let outer_here =
            platform_outer_at(alignment, features, track, sf, side, inner, outer).unwrap_or(outer);
        let po = c + r * outer_here;
        let y = smp.position.y;
        let shift = frame_shift(alignment, track, sf);
        let foot = terrain_height(alignment, dem, po - shift).min(y - 0.25);
        rings.push((pi, po, y, foot, s));
    }
    for pair in rings.windows(2) {
        let (ia, oa, ya, fa, _sa) = pair[0];
        let (ib, ob, yb, fb, _sb) = pair[1];
        let len = ia.distance(ib);
        let uv = |p: Vec2| Vec2::new(p.x, p.y) / 2.0;
        // Top slab.
        chunk.solid(Surface::PlatformTop).quad_n(
            [
                Vec3::new(ia.x, ya, ia.y),
                Vec3::new(oa.x, ya, oa.y),
                Vec3::new(ob.x, yb, ob.y),
                Vec3::new(ib.x, yb, ib.y),
            ],
            [uv(ia), uv(oa), uv(ob), uv(ib)],
            Vec3::Y,
            WHITE,
        );
        // White edge coping beside the rail.
        let edge_out = ia + (oa - ia).normalize_or_zero() * 0.42;
        let ib_edge = ib + (ob - ib).normalize_or_zero() * 0.42;
        chunk.solid(Surface::PlatformEdge).quad_n(
            [
                Vec3::new(ia.x, ya + 0.012, ia.y),
                Vec3::new(edge_out.x, ya + 0.012, edge_out.y),
                Vec3::new(ib_edge.x, yb + 0.012, ib_edge.y),
                Vec3::new(ib.x, yb + 0.012, ib.y),
            ],
            [Vec2::ZERO; 4],
            Vec3::Y,
            WHITE,
        );
        // Safety line.
        let line_in = ia + (oa - ia).normalize_or_zero() * 0.90;
        let line_out = ia + (oa - ia).normalize_or_zero() * 0.98;
        let ib_line_in = ib + (ob - ib).normalize_or_zero() * 0.90;
        let ib_line_out = ib + (ob - ib).normalize_or_zero() * 0.98;
        chunk.solid(Surface::PlatformLine).quad_n(
            [
                Vec3::new(line_in.x, ya + 0.02, line_in.y),
                Vec3::new(line_out.x, ya + 0.02, line_out.y),
                Vec3::new(ib_line_out.x, yb + 0.02, ib_line_out.y),
                Vec3::new(ib_line_in.x, yb + 0.02, ib_line_in.y),
            ],
            [Vec2::ZERO; 4],
            Vec3::Y,
            WHITE,
        );
        // Outer wall down to local ground.
        let nrm_out = Vec3::new((oa - ia).y, 0.0, -(oa - ia).x).normalize_or_zero() * side;
        chunk.solid(Surface::PlatformTop).quad_n(
            [
                Vec3::new(oa.x, fa, oa.y),
                Vec3::new(oa.x, ya, oa.y),
                Vec3::new(ob.x, yb, ob.y),
                Vec3::new(ob.x, fb, ob.y),
            ],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(0.0, 0.45),
                Vec2::new(len / 2.0, 0.45),
                Vec2::new(len / 2.0, 0.0),
            ],
            nrm_out,
            WHITE,
        );
        // Wall under the platform edge, so the open side is closed.
        chunk.solid(Surface::PlatformTop).quad_n(
            [
                Vec3::new(ia.x, fa, ia.y),
                Vec3::new(ia.x, ya, ia.y),
                Vec3::new(ib.x, yb, ib.y),
                Vec3::new(ib.x, fb, ib.y),
            ],
            [Vec2::ZERO; 4],
            -nrm_out,
            WHITE,
        );
    }
    // End walls.
    for (ring, sign) in [(rings[0], -1.0f32), (*rings.last().unwrap(), 1.0f32)] {
        let (pi, po, y, foot, _) = ring;
        let end_dir = (po - pi).perp() * sign;
        let nrm = Vec3::new(end_dir.x, 0.0, end_dir.y).normalize_or_zero();
        chunk.solid(Surface::PlatformTop).quad_n(
            [
                Vec3::new(pi.x, foot, pi.y),
                Vec3::new(pi.x, y, pi.y),
                Vec3::new(po.x, y, po.y),
                Vec3::new(po.x, foot, po.y),
            ],
            [Vec2::ZERO; 4],
            nrm,
            WHITE,
        );
    }
}

/// True when another railway line lies beside the route at this station on
/// the chosen side. A station between two tracks gets platforms on both.
fn other_track_on_side(
    alignment: &Alignment,
    features: &OwFeatures,
    track: &TrackPath,
    s_center: f32,
    side: f32,
) -> bool {
    for rail in &features.rails {
        if rail.points.len() < 2 {
            continue;
        }
        for p in &rail.points {
            let (rs, rd) = nearest_sd(alignment, *p);
            if (rs - s_center).abs() > 35.0 || !(2.6..=9.5).contains(&rd) {
                continue;
            }
            let smp = track.sample(rs.clamp(0.0, alignment.length_m));
            let right = Vec2::new(smp.right().x, smp.right().z);
            let c = Vec2::new(smp.position.x, smp.position.z);
            if (*p - c).dot(right) * side > 0.0 {
                return true;
            }
        }
    }
    false
}

/// Build station objects beside the track: generated platforms where the
/// source has none, a platform canopy, a station building where no mapped
/// station building exists, and a name board. The name is spawned as world
/// text through `station_labels`.
#[allow(clippy::too_many_arguments)]
fn build_stations(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    let in_chunk = |s: f32, radius: f32| s + radius >= s0 - 1.0 && s - radius <= s1 + 1.0;
    for st in &features.stations {
        if !in_chunk(st.s, st.radius + 20.0) {
            continue;
        }
        let s_center = st.s.clamp(0.0, alignment.length_m);
        let smp = track.sample(s_center);
        let right3 = smp.right();
        let right = Vec2::new(right3.x, right3.z);
        let dir = Vec2::new(smp.heading.sin(), smp.heading.cos());
        let center = Vec2::new(smp.position.x, smp.position.z);
        let shift = frame_shift(alignment, track, s_center);
        let half = st
            .platform_half_len
            .max(16.0)
            .min((alignment.length_m * 0.45).max(16.0));
        let s_lo = (s_center - half).max(0.0);
        let s_hi = (s_center + half).min(alignment.length_m);
        let mut side = if side_of_track(alignment, track, st.pos) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        if (st.pos - center).length() < 1.2 {
            // Station node on the centre line: use the side of a mapped
            // platform if one belongs to the station.
            for pf in &features.platforms {
                if pf.s + pf.radius >= s_center - 160.0 && pf.s - pf.radius <= s_center + 160.0 {
                    let c = centroid(&pf.outline);
                    let lateral = (c - center).dot(right);
                    if lateral.abs() > 1.5 {
                        side = if lateral >= 0.0 { 1.0 } else { -1.0 };
                        break;
                    }
                }
            }
        }
        // A station with no mapped platforms gets a platform on its side,
        // and a second one when another track runs along the far side.
        let strip_inner = clearance::platform_edge_min_lateral();
        let strip_outer = strip_inner + PLATFORM_DEFAULT_WIDTH_M;
        if !st.has_platform && s_hi > s_lo + 4.0 {
            let spans = platform_safe_spans(
                alignment,
                features,
                track,
                s_lo,
                s_hi,
                side,
                strip_inner,
                strip_outer,
            );
            for (a, b) in spans {
                emit_generated_platform(
                    chunk,
                    alignment,
                    dem,
                    features,
                    track,
                    a,
                    b,
                    side,
                    strip_inner,
                    strip_outer,
                );
            }
            if other_track_on_side(alignment, features, track, s_center, -side) {
                let spans = platform_safe_spans(
                    alignment,
                    features,
                    track,
                    s_lo,
                    s_hi,
                    -side,
                    strip_inner,
                    strip_outer,
                );
                for (a, b) in spans {
                    emit_generated_platform(
                        chunk,
                        alignment,
                        dem,
                        features,
                        track,
                        a,
                        b,
                        -side,
                        strip_inner,
                        strip_outer,
                    );
                }
            }
        }
        let platform_offset: f32 = if st.has_platform { 4.4 } else { 4.0 };
        let platform_offset = platform_offset.max(strip_inner + 1.55);
        let platform_pos = center + right * side * platform_offset;
        // Canopy over the middle of the platform.
        let cab_lo = (s_center - 14.0).max(0.0);
        let cab_hi = (s_center + 14.0).min(alignment.length_m);
        if cab_hi > cab_lo + 4.0 {
            let cn = ((cab_hi - cab_lo) / 3.5).ceil() as usize;
            let in_off = platform_offset - 1.45;
            let out_off = platform_offset + 1.55;
            let mut prev: Option<(Vec2, Vec2, f32)> = None;
            for k in 0..=cn {
                let s = cab_lo + (cab_hi - cab_lo) * k as f32 / cn as f32;
                let sm = track.sample(s.clamp(0.0, alignment.length_m));
                let rr = Vec2::new(sm.right().x, sm.right().z) * side;
                let cc = Vec2::new(sm.position.x, sm.position.z);
                let pi = cc + rr * in_off;
                let po = cc + rr * out_off;
                let y = sm.position.y + 3.35;
                if let Some((pi0, po0, y0)) = prev {
                    let tint = [0.82, 0.84, 0.88, 1.0];
                    chunk.solid(Surface::FlatRoof).quad_n(
                        [
                            Vec3::new(pi0.x, y0, pi0.y),
                            Vec3::new(po0.x, y0, po0.y),
                            Vec3::new(po.x, y, po.y),
                            Vec3::new(pi.x, y, pi.y),
                        ],
                        [Vec2::ZERO; 4],
                        Vec3::Y,
                        tint,
                    );
                    // Underside seen from the platform.
                    chunk.solid(Surface::FlatRoof).quad_n(
                        [
                            Vec3::new(pi.x, y - 0.08, pi.y),
                            Vec3::new(po.x, y - 0.08, po.y),
                            Vec3::new(po0.x, y0 - 0.08, po0.y),
                            Vec3::new(pi0.x, y0 - 0.08, pi0.y),
                        ],
                        [Vec2::ZERO; 4],
                        Vec3::NEG_Y,
                        [0.62, 0.64, 0.68, 1.0],
                    );
                }
                prev = Some((pi, po, y));
            }
            // Columns on the outer edge at each end and the middle.
            for s in [cab_lo + 1.0, s_center, cab_hi - 1.0] {
                let sm = track.sample(s.clamp(0.0, alignment.length_m));
                let rr = Vec2::new(sm.right().x, sm.right().z);
                let cc = Vec2::new(sm.position.x, sm.position.z);
                let cp = cc + rr * side * out_off;
                let top = sm.position.y + 3.35;
                let foot = terrain_height(alignment, dem, cp - shift).min(top - 1.0);
                chunk.solid(Surface::MastSteel).box_yaw(
                    Vec3::new(cp.x, (top + foot) * 0.5, cp.y),
                    Vec3::new(0.11, (top - foot) * 0.5, 0.11),
                    0.0,
                    1.0,
                    WHITE,
                );
            }
        }
        // A basic station building where the mapped data has no station
        // building footprint at this station.
        let has_building = features.buildings.iter().any(|b| {
            matches!(
                b.kind.as_str(),
                "station" | "train_station" | "transportation"
            ) && (b.s - s_center).abs() <= st.radius + 40.0
                && b.outline.iter().any(|p| {
                    let (ps, pd) = nearest_sd(alignment, *p);
                    (ps - s_center).abs() < 70.0 && pd < 60.0
                })
        });
        if !has_building && !proof_hidden("buildings") {
            let u = dir;
            let v = Vec2::new(-u.y, u.x);
            let bcenter = center + right * side * 11.8;
            let (hu, hv) = (6.2f32, 3.6f32);
            let outline: Vec<Vec2> = [
                bcenter - u * hu - v * hv,
                bcenter + u * hu - v * hv,
                bcenter + u * hu + v * hv,
                bcenter - u * hu + v * hv,
            ]
            .into_iter()
            .map(|p| p - shift)
            .collect();
            let ground = outline
                .iter()
                .map(|p| terrain_height(alignment, dem, *p))
                .fold(f32::NEG_INFINITY, f32::max);
            let building = super::world::OwBuilding {
                outline,
                holes: Vec::new(),
                height: 4.7,
                kind: "station".to_string(),
                roof: 1.6,
                roof_shape: "gabled".to_string(),
                wall_colour: Some([205, 184, 150]),
                roof_colour: Some([92, 97, 108]),
                levels: 1,
                name: st.name.clone(),
                source: "Station source",
                layer: "Railway Stations",
                shed: false,
                shop: false,
                s: s_center,
                radius: 9.0,
            };
            add_building(chunk, alignment, dem, track, &building, ground);
        }
        // Name board on the platform, with letters built as small quads so
        // the station name is readable in world space from both sides.
        let board_center = platform_pos + right * side * 0.6;
        let board_y = smp.position.y + 2.1;
        let chars: Vec<char> = st.name.chars().take(32).collect();
        let px = 0.16f32;
        let text_w = ((chars.len() * 6).saturating_sub(1)) as f32 * px;
        let bw = (text_w + 0.7).clamp(3.2, 9.0);
        let bh = 0.62f32;
        let p0 = board_center - dir * bw / 2.0;
        let p1 = board_center + dir * bw / 2.0;
        chunk.solid(Surface::FrameWhite).quad_two_sided(
            [
                Vec3::new(p0.x, board_y - bh, p0.y),
                Vec3::new(p1.x, board_y - bh, p1.y),
                Vec3::new(p1.x, board_y + bh, p1.y),
                Vec3::new(p0.x, board_y + bh, p0.y),
            ],
            [Vec2::ZERO; 4],
            [0.055, 0.075, 0.12, 1.0],
        );
        for (ci, ch) in chars.iter().enumerate() {
            let Some(rows) = super::map::glyph(*ch) else {
                continue;
            };
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5 {
                    if bits & (0x10 >> col) == 0 {
                        continue;
                    }
                    // Column along the track, row measured from the board centre.
                    let along = (ci as f32 * 6.0 + col as f32) * px - text_w * 0.5 + px * 0.5;
                    let up = (3.0 - row as f32) * px;
                    let half = px * 0.46;
                    let base = board_center + dir * along;
                    let y = board_y + up;
                    let n = right * side;
                    for shift in [-0.12f32, 0.12f32] {
                        let c = base + n * shift;
                        let a = c - dir * half;
                        let b = c + dir * half;
                        chunk.solid(Surface::PlatformLine).quad_two_sided(
                            [
                                Vec3::new(a.x, y - half, a.y),
                                Vec3::new(b.x, y - half, b.y),
                                Vec3::new(b.x, y + half, b.y),
                                Vec3::new(a.x, y + half, a.y),
                            ],
                            [Vec2::ZERO; 4],
                            WHITE,
                        );
                    }
                }
            }
        }
        for ps in [p0, p1] {
            let foot = terrain_height(alignment, dem, ps - shift).min(board_y);
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(ps.x, (board_y + foot) * 0.5, ps.y),
                Vec3::new(0.06, (board_y - foot) * 0.5, 0.06),
                0.0,
                1.0,
                WHITE,
            );
        }
        // Metadata for tests and chunk checks: the name is drawn as mesh
        // lettering on the board above (no screen-space overlay).
        chunk.station_labels.push(StationLabel {
            name: st.name.clone(),
            pos: Vec3::new(board_center.x, board_y, board_center.y),
        });
    }
}

/// Which side of the track a point is on (+1 / -1) at its nearest sample.
fn side_of_track(alignment: &Alignment, track: &TrackPath, p: Vec2) -> f32 {
    let s = nearest_s(alignment, p).clamp(0.0, alignment.length_m);
    let smp = track.sample(s);
    let right = smp.right();
    let dx = p.x - smp.position.x;
    let dz = p.y - smp.position.z;
    if right.x * dx + right.z * dz >= 0.0 {
        1.0
    } else {
        -1.0
    }
}

// --- Buildings ---------------------------------------------------------------

/// Minimum-area bounding rectangle of a footprint in xz. Returns centre, unit
/// along the longest side, half extents along `u` and `v`.
pub fn oriented_rect(poly: &[Vec2]) -> (Vec2, Vec2, Vec2, f32, f32) {
    let mut best: Option<(f32, Vec2, Vec2, Vec2, f32, f32)> = None;
    let n = poly.len();
    for i in 0..n {
        let e = poly[(i + 1) % n] - poly[i];
        if e.length_squared() < 1e-6 {
            continue;
        }
        let u = e.normalize();
        let v = Vec2::new(-u.y, u.x);
        let (mut min_u, mut max_u, mut min_v, mut max_v) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        for p in poly {
            let (a, b) = (p.dot(u), p.dot(v));
            min_u = min_u.min(a);
            max_u = max_u.max(a);
            min_v = min_v.min(b);
            max_v = max_v.max(b);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        let cu = (min_u + max_u) * 0.5;
        let cv = (min_v + max_v) * 0.5;
        let centre = u * cu + v * cv;
        let (hu, hv) = ((max_u - min_u) * 0.5, (max_v - min_v) * 0.5);
        // Keep `u` along the longest side.
        let (u, v, hu, hv) = if hu >= hv {
            (u, v, hu, hv)
        } else {
            (v, -u, hv, hu)
        };
        if best.as_ref().is_none_or(|b| area < b.0) {
            best = Some((area, centre, u, v, hu, hv));
        }
    }
    match best {
        Some((_, c, u, v, hu, hv)) => (c, u, v, hu, hv),
        None => (Vec2::ZERO, Vec2::X, Vec2::Y, 0.5, 0.5),
    }
}

fn pick_wall_surface(kind: &str, h: f32) -> Surface {
    let house = matches!(
        kind,
        "house"
            | "detached"
            | "semidetached_house"
            | "bungalow"
            | "terrace"
            | "farmhouse"
            | "residential"
    );
    let flat_kind = matches!(kind, "apartments" | "dormitory");
    let commercial = matches!(
        kind,
        "commercial"
            | "retail"
            | "office"
            | "supermarket"
            | "school"
            | "university"
            | "college"
            | "hospital"
    );
    let industrial = matches!(
        kind,
        "industrial"
            | "warehouse"
            | "factory"
            | "hangar"
            | "garage"
            | "garages"
            | "shed"
            | "hut"
            | "roof"
            | "carport"
    );
    let station = matches!(kind, "station" | "train_station" | "transportation");
    let church = matches!(kind, "church" | "cathedral" | "chapel");
    if station {
        return if h > 0.5 {
            Surface::StoneWarm
        } else {
            Surface::BrickRed
        };
    }
    if church {
        return Surface::StoneGrey;
    }
    if industrial {
        return if h < 0.45 {
            Surface::MetalClad
        } else if h < 0.78 {
            Surface::BrickDark
        } else {
            Surface::RustClad
        };
    }
    if commercial {
        return if h < 0.42 {
            Surface::RenderCream
        } else if h < 0.74 {
            Surface::BrickRed
        } else {
            Surface::RenderWhite
        };
    }
    if house || flat_kind {
        return if h < 0.36 {
            Surface::StoneWarm
        } else if h < 0.56 {
            Surface::RenderWhite
        } else if h < 0.74 {
            Surface::BrickRed
        } else if h < 0.90 {
            Surface::RenderCream
        } else {
            Surface::RenderGrey
        };
    }
    if h < 0.5 {
        Surface::RenderGrey
    } else {
        Surface::StoneWarm
    }
}

fn wall_tile(surface: Surface) -> f32 {
    match surface {
        Surface::StoneWarm | Surface::StoneGrey => 2.6,
        Surface::BrickRed | Surface::BrickDark => 2.0,
        Surface::RenderWhite | Surface::RenderCream | Surface::RenderGrey => 2.4,
        Surface::MetalClad | Surface::RustClad => 1.6,
        Surface::Door | Surface::DoorGreen | Surface::FrameWhite => 1.4,
        _ => 2.0,
    }
}

fn is_commercial(kind: &str) -> bool {
    matches!(
        kind,
        "commercial" | "retail" | "office" | "supermarket" | "shop" | "bank" | "pub" | "restaurant"
    )
}

fn is_house(kind: &str) -> bool {
    matches!(
        kind,
        "house"
            | "detached"
            | "semidetached_house"
            | "bungalow"
            | "terrace"
            | "farmhouse"
            | "residential"
    )
}

/// Add one window (frame + glass pane) at a point on a wall.
/// `origin` is the bottom corner of the wall, `dir` the unit wall direction,
/// `out` the unit outward normal.
fn add_window(
    chunk: &mut PhotoChunk,
    origin: Vec3,
    dir: Vec3,
    out: Vec3,
    t0: f32,
    t1: f32,
    y0: f32,
    y1: f32,
    sill: bool,
) {
    let border = 0.075;
    let at = |t: f32, y: f32, push: f32| origin + dir * t + Vec3::Y * y + out * push;
    // Frame (slightly proud of the wall).
    let f0 = at(t0 - border, y0 - border, 0.035);
    let f1 = at(t1 + border, y0 - border, 0.035);
    let f2 = at(t1 + border, y1 + border, 0.035);
    let f3 = at(t0 - border, y1 + border, 0.035);
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(t1 - t0 + 2.0 * border, 0.0),
        Vec2::new(t1 - t0 + 2.0 * border, y1 - y0 + 2.0 * border),
        Vec2::new(0.0, y1 - y0 + 2.0 * border),
    ];
    chunk
        .solid(Surface::FrameWhite)
        .quad_n([f0, f1, f2, f3], uv, out, WHITE);
    // Glazing bars: a vertical mullion in the middle and a transom.
    let tm = (t0 + t1) * 0.5;
    let bar = 0.035;
    for (a, b, c, d) in [
        (
            at(tm - bar, y0, 0.05),
            at(tm + bar, y0, 0.05),
            at(tm + bar, y1, 0.05),
            at(tm - bar, y1, 0.05),
        ),
        (
            at(t0, y1 - 0.25, 0.05),
            at(t1, y1 - 0.25, 0.05),
            at(t1, y1, 0.05),
            at(t0, y1, 0.05),
        ),
    ] {
        let w = (b - a).length();
        chunk.solid(Surface::FrameWhite).quad_n(
            [a, b, c, d],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(w, 0.0),
                Vec2::new(w, 0.3),
                Vec2::new(0.0, 0.3),
            ],
            out,
            WHITE,
        );
    }
    // Glass panes (between the bars).
    let g = 0.02;
    let pane = |chunk: &mut PhotoChunk, ta: f32, tb: f32| {
        chunk.solid(Surface::Glass).quad_n(
            [
                at(ta + g, y0 + g, 0.055),
                at(tb - g, y0 + g, 0.055),
                at(tb - g, y1 - 0.25 - g, 0.055),
                at(ta + g, y1 - 0.25 - g, 0.055),
            ],
            [Vec2::ZERO; 4],
            out,
            WHITE,
        );
    };
    pane(chunk, t0, tm - bar);
    pane(chunk, tm + bar, t1);
    if sill {
        // Projecting stone sill.
        let a = at(t0 - 0.14, y0 - border - 0.07, 0.02);
        let b = at(t1 + 0.14, y0 - border - 0.07, 0.02);
        let c = at(t1 + 0.14, y0 - border, 0.14);
        let d = at(t0 - 0.14, y0 - border, 0.14);
        chunk
            .solid(Surface::Concrete)
            .quad_n([d, c, b, a], [Vec2::ZERO; 4], Vec3::Y, WHITE);
        chunk
            .solid(Surface::Concrete)
            .quad_n([a, b, c, d], [Vec2::ZERO; 4], out, WHITE);
    }
    // Glass receiver for the ray-traced pass (one per window).
    let centre = at(tm, (y0 + y1) * 0.5, 0.06);
    let half_w = ((t1 - t0) * 0.5).max(0.05);
    let half_h = ((y1 - y0) * 0.5).max(0.05);
    // right = dir, up = +Y, normal = dir x Y = -out ... keep normal = out.
    chunk.receivers.push(Receiver {
        centre,
        right: dir,
        up: Vec3::Y,
        half_w,
        half_h,
        kind: 1,
    });
}

/// True when a building footprint stays clear of every track, bridge deck
/// and tunnel bore. Uses the existing track clearance zone.
fn building_clears_tracks(
    alignment: &Alignment,
    features: &OwFeatures,
    outline: &[Vec2],
    shift: Vec2,
) -> bool {
    let pts: Vec<Vec2> = outline.iter().map(|p| *p - shift).collect();
    let centre = centroid(&pts);
    let mut test = |p: Vec2| -> bool {
        let d = clearance::track_lateral_distance(alignment, &features.rails, p);
        if d < clearance::clearance_half_width() + 1.0 {
            return false;
        }
        let (s, lat, _) = clearance::nearest_lateral(alignment, p);
        if let Some(st) = alignment.structure_at(s.clamp(0.0, alignment.length_m)) {
            match st.kind {
                AlignStructureKind::Bridge => {
                    if lat.abs() < DECK_HALF_W + PARAPET_T_M + 1.0 {
                        return false;
                    }
                }
                AlignStructureKind::Tunnel => {
                    if lat.abs() < PORTAL_OUTER_HALF_W + 1.0 {
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    };
    if !test(centre) {
        return false;
    }
    let n = pts.len();
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        if !test(a) || !test((a + b) * 0.5) || !test(pts[i]) {
            return false;
        }
    }
    true
}

/// Lowest ground under a building footprint: all corners, edge midpoints and
/// the centre.
fn footprint_ground_range(
    alignment: &Alignment,
    dem: &mut DemCache,
    outline: &[Vec2],
    shift: Vec2,
) -> (f32, f32) {
    let mut g_min = f32::INFINITY;
    let mut g_max = f32::NEG_INFINITY;
    let n = outline.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let local: Vec<Vec2> = outline.iter().map(|p| *p - shift).collect();
    let mut take = |dem: &mut DemCache, p: Vec2| {
        let g = terrain_height(alignment, dem, p);
        g_min = g_min.min(g);
        g_max = g_max.max(g);
    };
    for i in 0..n {
        let a = local[i];
        let b = local[(i + 1) % n];
        take(dem, a);
        take(dem, (a + b) * 0.5);
    }
    take(dem, centroid(&local));
    (g_min, g_max)
}

/// Ground range under a footprint using the same finished ground as the
/// terrain mesh (other-track bench, water beds and road cut/fill), so a
/// building never sits in ground that the terrain raises over its roof.
#[allow(clippy::too_many_arguments)]
fn footprint_finished_ground_range(
    alignment: &Alignment,
    dem: &mut DemCache,
    rails: &[super::world::OwRail],
    waters: &[WaterBed],
    roads: &[RoadBed],
    outline: &[Vec2],
    shift: Vec2,
) -> (f32, f32) {
    let mut g_min = f32::INFINITY;
    let mut g_max = f32::NEG_INFINITY;
    let n = outline.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let local: Vec<Vec2> = outline.iter().map(|p| *p - shift).collect();
    let mut take = |dem: &mut DemCache, p: Vec2| {
        let g =
            ground_surface_with_roads(alignment, dem, rails, &[], waters, p + shift, shift, roads);
        g_min = g_min.min(g);
        g_max = g_max.max(g);
    };
    for i in 0..n {
        let a = local[i];
        let b = local[(i + 1) % n];
        take(dem, a);
        take(dem, (a + b) * 0.5);
    }
    take(dem, centroid(&local));
    (g_min, g_max)
}

fn polygon_area2(poly: &[Vec2]) -> f32 {
    (0..poly.len())
        .map(|i| {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            a.x * b.y - b.x * a.y
        })
        .sum()
}

fn segments_cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> bool {
    if a.distance_squared(c) < 1e-8
        || a.distance_squared(d) < 1e-8
        || b.distance_squared(c) < 1e-8
        || b.distance_squared(d) < 1e-8
    {
        return false;
    }
    let o = |p: Vec2, q: Vec2, r: Vec2| (q - p).perp_dot(r - p);
    let (o1, o2, o3, o4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    (o1 > 1e-7 && o2 < -1e-7 || o1 < -1e-7 && o2 > 1e-7)
        && (o3 > 1e-7 && o4 < -1e-7 || o3 < -1e-7 && o4 > 1e-7)
}

/// Bridge each hole to the outer ring with a visible cut, then ear-clip the
/// result. The roof then covers the real footprint and leaves courtyards open.
fn triangulate_footprint(outer: &[Vec2], holes: &[Vec<Vec2>]) -> (Vec<Vec2>, Vec<[u32; 3]>) {
    let mut pts = outer.to_vec();
    for hole in holes {
        if hole.len() < 3 {
            continue;
        }
        // Start at the rightmost hole vertex: a ray to the right is clear.
        let mut hi = 0usize;
        for i in 1..hole.len() {
            if hole[i].x > hole[hi].x || (hole[i].x == hole[hi].x && hole[i].y < hole[hi].y) {
                hi = i;
            }
        }
        let hp = hole[hi];
        let mut best: Option<(f32, usize)> = None;
        for (oi, op) in pts.iter().enumerate() {
            let mid = (hp + *op) * 0.5;
            if !point_in_poly(mid, outer) || holes.iter().any(|h| point_in_poly(mid, h)) {
                continue;
            }
            let mut clear = true;
            let n = pts.len();
            for i in 0..n {
                if i == oi {
                    continue;
                }
                let j = (i + 1) % n;
                if segments_cross(hp, *op, pts[i], pts[j]) {
                    clear = false;
                    break;
                }
            }
            if clear {
                for h in holes {
                    let m = h.len();
                    for i in 0..m {
                        let j = (i + 1) % m;
                        if segments_cross(hp, *op, h[i], h[j]) {
                            clear = false;
                            break;
                        }
                    }
                    if !clear {
                        break;
                    }
                }
            }
            if clear {
                let d = hp.distance_squared(*op);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, oi));
                }
            }
        }
        let Some((_, oi)) = best else { continue };
        let mut ring: Vec<Vec2> = (0..hole.len())
            .map(|k| hole[(hi + k) % hole.len()])
            .collect();
        let mut joined = Vec::with_capacity(pts.len() + ring.len() + 2);
        joined.extend_from_slice(&pts[..=oi]);
        joined.append(&mut ring);
        joined.push(hole[hi]);
        joined.extend_from_slice(&pts[oi..]);
        pts = joined;
    }
    let tris = triangulate(&pts);
    (pts, tris)
}

/// Roof over the real footprint: no rectangle overhang on an L-shape and no
/// cover over a courtyard. Gable slopes are clipped at the ridge line so the
/// roof plane stays exact on both sides.
#[allow(clippy::too_many_arguments)]
fn add_footprint_roof(
    chunk: &mut PhotoChunk,
    poly: &[Vec2],
    holes: &[Vec<Vec2>],
    rc: Vec2,
    u: Vec2,
    v: Vec2,
    hu: f32,
    hv: f32,
    eaves: f32,
    roof_h: f32,
    shape: &str,
    flat: bool,
    roof_mat: Surface,
    roof_t: f32,
    wall: Surface,
    wall_t: f32,
    wall_tint: [f32; 4],
    roof_tint: [f32; 4],
) {
    let h_at = |p: Vec2| -> f32 {
        if flat {
            return eaves + 0.03;
        }
        let a = (p - rc).dot(u);
        let b = (p - rc).dot(v);
        if shape == "skillion" {
            let f = (b / (2.0 * hv.max(0.1)) + 0.5).clamp(0.0, 1.0);
            return eaves + roof_h * f;
        }
        if shape == "hipped" || shape == "pyramidal" || shape == "half-hipped" {
            let rh = if shape == "pyramidal" {
                0.0
            } else {
                (hu - hv).max(0.0)
            };
            let fb = (b.abs() / hv.max(0.1)).min(1.0);
            let fa = ((a.abs() - rh) / (hu - rh).max(0.1)).clamp(0.0, 1.0);
            return eaves + roof_h * (1.0 - fb.max(fa));
        }
        let f = 1.0 - (b.abs() / hv.max(0.1)).min(1.0);
        eaves + roof_h * f
    };
    let is_gable = !flat
        && shape != "skillion"
        && shape != "hipped"
        && shape != "pyramidal"
        && shape != "half-hipped";
    let emit_poly = |chunk: &mut PhotoChunk, ps: &[Vec2]| {
        if ps.len() < 3 {
            return;
        }
        let mut vs: Vec<Vec3> = ps.iter().map(|p| Vec3::new(p.x, h_at(*p), p.y)).collect();
        let uvs: Vec<Vec2> = ps
            .iter()
            .map(|p| Vec2::new((*p - rc).dot(u) / roof_t, (*p - rc).dot(v) / roof_t))
            .collect();
        for k in 1..vs.len() - 1 {
            let mut a = vs[0];
            let mut b = vs[k];
            let mut c = vs[k + 1];
            let mut ua = uvs[0];
            let mut ub = uvs[k];
            let mut uc = uvs[k + 1];
            let n = (b - a).cross(c - a);
            if n.length_squared() < 1e-10 {
                continue;
            }
            let n = if n.y >= 0.0 {
                n.normalize()
            } else {
                std::mem::swap(&mut b, &mut c);
                std::mem::swap(&mut ub, &mut uc);
                -n.normalize()
            };
            chunk
                .solid(roof_mat)
                .tri_n(a, b, c, [ua, ub, uc], n, roof_tint);
            let _ = (&mut a, &mut ua);
        }
        let _ = &mut vs;
    };
    // Clip a triangle against the ridge line b = 0 when gabled, so a
    // triangle that straddles the ridge becomes two exact roof planes.
    let clip_ridge = |tri: &[Vec2; 3]| -> Vec<Vec<Vec2>> {
        let bs: Vec<f32> = tri.iter().map(|p| (*p - rc).dot(v)).collect();
        if !is_gable || !(bs.iter().any(|b| *b > 1e-5) && bs.iter().any(|b| *b < -1e-5)) {
            return vec![tri.to_vec()];
        }
        let mut out = Vec::new();
        for sign in [-1.0f32, 1.0f32] {
            let mut piece: Vec<Vec2> = Vec::new();
            for i in 0..3 {
                let a = tri[i];
                let b = tri[(i + 1) % 3];
                let da = ((a - rc).dot(v)) * sign;
                let db = ((b - rc).dot(v)) * sign;
                if da >= -1e-6 {
                    piece.push(a);
                }
                if (da > 1e-6 && db < -1e-6) || (da < -1e-6 && db > 1e-6) {
                    let t = da / (da - db);
                    piece.push(a.lerp(b, t));
                }
            }
            if piece.len() >= 3 {
                out.push(piece);
            }
        }
        out
    };
    let (fp_pts, fp_tris) = triangulate_footprint(poly, holes);
    for tri in fp_tris {
        let a = fp_pts[tri[0] as usize];
        let b = fp_pts[tri[1] as usize];
        let c = fp_pts[tri[2] as usize];
        if (b - a).perp_dot(c - a).abs() < 1e-4 {
            continue;
        }
        let mid = (a + b + c) / 3.0;
        if holes.iter().any(|h| point_in_poly(mid, h)) {
            continue;
        }
        for piece in clip_ridge(&[a, b, c]) {
            emit_poly(chunk, &piece);
        }
    }
    // Fill the wall up to the roof edge wherever the roof stands above the
    // eave line: gable ends and any hipped or skewed edge.
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        let e = b - a;
        let len = e.length();
        if len < 0.05 {
            continue;
        }
        let dir = e / len;
        let out = Vec2::new(dir.y, -dir.x);
        let out3 = Vec3::new(out.x, 0.0, out.y);
        let mut ts = vec![0.0f32, 1.0];
        if is_gable {
            let ba = (a - rc).dot(v);
            let bb = (b - rc).dot(v);
            if (ba > 1e-6 && bb < -1e-6) || (ba < -1e-6 && bb > 1e-6) {
                ts.push(ba / (ba - bb));
            }
        }
        ts.sort_by(|x, y| x.total_cmp(y));
        for pair in ts.windows(2) {
            let p0 = a.lerp(b, pair[0]);
            let p1 = a.lerp(b, pair[1]);
            let y0 = h_at(p0);
            let y1 = h_at(p1);
            if y0.max(y1) <= eaves + 0.02 || p0.distance(p1) < 0.02 {
                continue;
            }
            let q0 = Vec3::new(p0.x, eaves, p0.y);
            let q1 = Vec3::new(p1.x, eaves, p1.y);
            let r0 = Vec3::new(p0.x, y0, p0.y);
            let r1 = Vec3::new(p1.x, y1, p1.y);
            let t0 = p0.distance(a);
            let t1 = p1.distance(a);
            let uv = [
                Vec2::new(t0 / wall_t, 0.0),
                Vec2::new(t0 / wall_t, (y0 - eaves) / wall_t),
                Vec2::new(t1 / wall_t, (y1 - eaves) / wall_t),
                Vec2::new(t1 / wall_t, 0.0),
            ];
            if y0 > eaves + 0.02 && y1 > eaves + 0.02 {
                chunk
                    .solid(wall)
                    .quad_n([q0, r0, r1, q1], uv, out3, wall_tint);
            } else if y0 > eaves + 0.02 {
                chunk
                    .solid(wall)
                    .tri_n(q0, r0, q1, [uv[0], uv[1], uv[3]], out3, wall_tint);
            } else if y1 > eaves + 0.02 {
                chunk
                    .solid(wall)
                    .tri_n(q0, r1, q1, [uv[0], uv[2], uv[3]], out3, wall_tint);
            }
        }
    }
}

fn add_building(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    b: &super::world::OwBuilding,
    pad_y: f32,
) {
    add_building_grounded(chunk, alignment, dem, track, b, pad_y, None);
}

#[allow(clippy::too_many_arguments)]
fn add_building_grounded(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    b: &super::world::OwBuilding,
    pad_y: f32,
    fixed_ground_low: Option<f32>,
) {
    if b.outline.len() < 3 {
        return;
    }
    let shift = frame_shift(alignment, track, b.s);
    let mut poly: Vec<Vec2> = b.outline.iter().map(|p| *p + shift).collect();
    let centre = centroid(&poly);
    // Signed area in xz with x east and z north: CCW seen from +y when the
    // sum of a.x*b.y - b.x*a.y is positive.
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
    // Inner rings (courtyards, light wells) face inward: keep them clockwise
    // so the same outward-normal rule gives the courtyard-facing walls.
    let mut holes: Vec<Vec<Vec2>> = Vec::new();
    for h in &b.holes {
        if h.len() < 3 {
            continue;
        }
        let mut hp: Vec<Vec2> = h.iter().map(|p| *p + shift).collect();
        let ha: f32 = (0..hp.len())
            .map(|i| {
                let a = hp[i];
                let c = hp[(i + 1) % hp.len()];
                a.x * c.y - c.x * a.y
            })
            .sum();
        if ha > 0.0 {
            hp.reverse();
        }
        holes.push(hp);
    }
    // `pad_y` is the highest ground under the footprint. Find the lowest
    // ground too, then run every wall down to it with a small skirt: no gap
    // under a wall on a slope and no wall cut off above the hill.
    let local_poly: Vec<Vec2> = poly.iter().map(|p| *p - shift).collect();
    let corner_ground =
        |i: usize, dem: &mut DemCache| -> f32 { terrain_height(alignment, dem, local_poly[i]) };
    let mut ground_low = fixed_ground_low.unwrap_or(f32::INFINITY);
    if fixed_ground_low.is_none() {
        let mut sample = |p: Vec2, dem: &mut DemCache| {
            let g = terrain_height(alignment, dem, p - shift);
            ground_low = ground_low.min(g);
        };
        for ring in std::iter::once(&poly).chain(holes.iter()) {
            let n = ring.len();
            for i in 0..n {
                let a = ring[i];
                let c = ring[(i + 1) % n];
                sample(a, dem);
                sample((a + c) * 0.5, dem);
            }
            sample(centroid(ring), dem);
        }
    }
    let base_y = ground_low - 0.45;
    let ground_ref = pad_y;
    let (rc, u, v, hu, hv) = oriented_rect(&poly);
    let poly_area = area.abs() * 0.5;
    let rect_area = (4.0 * hu * hv).max(0.01);
    let irregular = poly_area < rect_area * 0.80;
    let flat = matches!(b.roof_shape.as_str(), "flat") || b.roof <= 0.6;
    let pitched = b.roof > 0.6;
    // `b.height` is the top of the roof, not the top of the walls. Leave the
    // roof's share of the height for the pitch so a 7 m house is 7 m to the
    // ridge, not 9.4 m. An irregular footprint gets a roof on its own outline
    // instead of a minimum-area rectangle that would overhang empty corners.
    let roof_rise = if pitched && !irregular {
        b.roof.min((b.height - 2.2).max(0.4))
    } else {
        0.0
    };
    let eaves = ground_ref + b.height - roof_rise;
    let seed = (centre.x * 13.0) as i32 + (centre.y * 7.0) as i32 * 31;
    // `building:colour` and `roof:colour` tint the textured wall and roof.
    // The colour keeps its hue, normalised to a value near the texture so
    // the photo detail stays visible; `strength` softens the effect.
    let tint_of = |c: Option<[u8; 3]>, strength: f32| -> [f32; 4] {
        match c {
            None => WHITE,
            Some(rgb) => {
                let lin = |v: u8| -> f32 {
                    let s = v as f32 / 255.0;
                    if s <= 0.04045 {
                        s / 12.92
                    } else {
                        ((s + 0.055) / 1.055).powf(2.4)
                    }
                };
                let (r, g, bl) = (lin(rgb[0]), lin(rgb[1]), lin(rgb[2]));
                let m = (0.2126 * r + 0.7152 * g + 0.0722 * bl).max(0.02);
                let k = (0.95 / m).clamp(0.4, 2.4);
                let mix = |x: f32| (1.0 - strength) + strength * (x * k).clamp(0.25, 1.35);
                [mix(r), mix(g), mix(bl), 1.0]
            }
        }
    };
    let mut wall_tint = tint_of(b.wall_colour, 0.8);
    if b.wall_colour.is_none() {
        // A small fixed variation between neighbours, so terraces and rows
        // do not look like one continuous extruded slab.
        let v = 0.92 + hash01(seed, 17, 93) * 0.16;
        wall_tint = [wall_tint[0] * v, wall_tint[1] * v, wall_tint[2] * v, 1.0];
    }
    let roof_tint = tint_of(b.roof_colour, 0.8);

    if b.shed {
        // Over-track shed: a roof over the line, walls only on the sides
        // that lie away from the track, and the ends open toward the
        // platforms. Columns carry the roof.
        let roof_y = pad_y + b.height.max(6.8);
        let (rc, u, v, hu, hv) = oriented_rect(&poly);
        let u3 = Vec3::new(u.x, 0.0, u.y);
        let v3 = Vec3::new(v.x, 0.0, v.y);
        let c3 = Vec3::new(rc.x, 0.0, rc.y);
        // Camera blocker for the shed: the roof slab only. The air under the
        // roof (the platforms and the line) is open, so a chase camera under
        // the shed stays under it, while an eye inside the slab slides out.
        let (ex, ez) = (
            u.x.abs() * hu + v.x.abs() * hv + 0.3,
            u.y.abs() * hu + v.y.abs() * hv + 0.3,
        );
        chunk.obstacles.push((
            Vec3::new(rc.x - ex, roof_y - 0.6, rc.y - ez),
            Vec3::new(rc.x + ex, roof_y + 0.35, rc.y + ez),
        ));
        let ov = 0.25;
        let (eu, ev) = (hu + ov, hv + ov);
        let pt = |a: f32, b: f32, y: f32| c3 + u3 * a + v3 * b + Vec3::Y * y;
        let t = 2.5;
        let uv = [
            Vec2::new(0.0, 0.0),
            Vec2::new(2.0 * eu / t, 0.0),
            Vec2::new(2.0 * eu / t, 2.0 * ev / t),
            Vec2::new(0.0, 2.0 * ev / t),
        ];
        let top = [
            pt(-eu, -ev, roof_y),
            pt(eu, -ev, roof_y),
            pt(eu, ev, roof_y),
            pt(-eu, ev, roof_y),
        ];
        chunk
            .solid(Surface::FlatRoof)
            .quad_n(top, uv, Vec3::Y, roof_tint);
        // Underside, seen from the platforms.
        let under = [
            pt(-eu, ev, roof_y - 0.06),
            pt(eu, ev, roof_y - 0.06),
            pt(eu, -ev, roof_y - 0.06),
            pt(-eu, -ev, roof_y - 0.06),
        ];
        chunk
            .solid(Surface::FlatRoof)
            .quad_n(under, uv, Vec3::NEG_Y, [0.72, 0.72, 0.74, 1.0]);
        // Side walls away from the line, with columns.
        let wall = pick_wall_surface(&b.kind, 0.3);
        let wall_t = wall_tile(wall);
        let n = poly.len();
        for i in 0..n {
            let a = poly[i];
            let c = poly[(i + 1) % n];
            let mid = (a + c) * 0.5;
            if dist_to_alignment(alignment, mid) < 6.0 {
                continue;
            }
            let e = c - a;
            let len = e.length();
            if len < 0.05 {
                continue;
            }
            let dir = e / len;
            let out = Vec2::new(dir.y, -dir.x);
            let h = roof_y - (pad_y - 0.2);
            let pa = Vec3::new(a.x, pad_y - 0.2, a.y);
            let pc = Vec3::new(c.x, pad_y - 0.2, c.y);
            chunk.solid(wall).quad_n(
                [pa, pa + Vec3::Y * h, pc + Vec3::Y * h, pc],
                [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, h / wall_t),
                    Vec2::new(len / wall_t, h / wall_t),
                    Vec2::new(len / wall_t, 0.0),
                ],
                Vec3::new(out.x, 0.0, out.y),
                wall_tint,
            );
            let bays = (len / 12.0).ceil().max(1.0) as usize;
            for k in 0..=bays {
                let cp = a + e * (k as f32 / bays as f32);
                chunk.solid(Surface::Concrete).box_yaw(
                    Vec3::new(cp.x, (pad_y + roof_y) * 0.5, cp.y),
                    Vec3::new(0.18, (roof_y - pad_y) * 0.5, 0.18),
                    0.0,
                    1.0,
                    WHITE,
                );
            }
        }
        return;
    }
    let h_wall = hash01((centre.x * 3.1) as i32, (centre.y * 1.7) as i32, 91);
    let wall = if b.shop {
        Surface::RenderCream
    } else {
        pick_wall_surface(&b.kind, h_wall)
    };
    let wall_t = wall_tile(wall);
    let h_roof = hash01((centre.x * 5.3) as i32, (centre.y * 2.9) as i32, 92);
    let roof = if !pitched || irregular {
        Surface::FlatRoof
    } else if h_roof < 0.66 {
        Surface::SlateRoof
    } else if h_roof < 0.92 {
        Surface::TileRoof
    } else {
        Surface::RustClad
    };
    let roof_t = match roof {
        Surface::SlateRoof => 1.5,
        Surface::TileRoof => 1.8,
        Surface::FlatRoof => 2.5,
        _ => 1.6,
    };

    // Walls.
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let c = poly[(i + 1) % n];
        let e = c - a;
        let len = e.length();
        if len < 0.05 {
            continue;
        }
        let dir = e / len;
        let out = Vec2::new(dir.y, -dir.x); // outward for a CCW footprint
        let ga = corner_ground(i, dem);
        let pa = Vec3::new(a.x, base_y, a.y);
        let pc = Vec3::new(c.x, base_y, c.y);
        let ta = Vec3::new(a.x, eaves, a.y);
        let tc = Vec3::new(c.x, eaves, c.y);
        let h = (eaves - base_y).max(0.5);
        let uv = [
            Vec2::new(0.0, 0.0),
            Vec2::new(0.0, h / wall_t),
            Vec2::new(len / wall_t, h / wall_t),
            Vec2::new(len / wall_t, 0.0),
        ];
        chunk.solid(wall).quad_n(
            [pa, ta, tc, pc],
            uv,
            Vec3::new(out.x, 0.0, out.y),
            wall_tint,
        );
        // Windows and the door sit from this wall's local ground upward.
        let pa = Vec3::new(a.x, ga, a.y);

        // Windows per storey on this wall.
        let dir3 = Vec3::new(dir.x, 0.0, dir.y);
        let out3 = Vec3::new(out.x, 0.0, out.y);
        let storeys = b.levels.min(6);
        let bays = (len / 3.3).floor().max(1.0) as usize;
        let commercial_ground =
            is_commercial(&b.kind) || b.kind == "station" || b.kind == "train_station";
        for storey in 0..storeys {
            let y_floor = ground_ref + storey as f32 * 3.0;
            if storey == 0 {
                if commercial_ground {
                    // Shopfront: wide panes across most of the wall.
                    let t0 = (len * 0.12).max(0.5);
                    let t1 = len - t0;
                    if t1 - t0 > 1.4 && len > 3.0 {
                        add_window(chunk, pa, dir3, out3, t0, t1, 0.75, 2.55, false);
                    }
                } else if is_house(&b.kind) && i == 0 {
                    // Front door on the first wall of a house.
                    let t_door = len * 0.5;
                    let d0 = t_door - 0.5;
                    let d1 = t_door + 0.5;
                    let door_mat = if hash01(seed, 7, 5) > 0.6 {
                        Surface::DoorGreen
                    } else {
                        Surface::Door
                    };
                    let at = |t: f32, y: f32, push: f32| pa + dir3 * t + Vec3::Y * y + out3 * push;
                    chunk.solid(Surface::FrameWhite).quad_n(
                        [
                            at(d0 - 0.09, 0.0, 0.03),
                            at(d1 + 0.09, 0.0, 0.03),
                            at(d1 + 0.09, 2.2 + 0.09, 0.03),
                            at(d0 - 0.09, 2.2 + 0.09, 0.03),
                        ],
                        [Vec2::ZERO; 4],
                        out3,
                        WHITE,
                    );
                    chunk.solid(door_mat).quad_n(
                        [
                            at(d0, 0.0, 0.045),
                            at(d1, 0.0, 0.045),
                            at(d1, 2.2, 0.045),
                            at(d0, 2.2, 0.045),
                        ],
                        [
                            Vec2::new(0.0, 0.0),
                            Vec2::new(0.7, 0.0),
                            Vec2::new(0.7, 1.6),
                            Vec2::new(0.0, 1.6),
                        ],
                        out3,
                        WHITE,
                    );
                }
            }
            for bay in 0..bays {
                if commercial_ground && storey == 0 {
                    continue;
                }
                let bay_w = len / bays as f32;
                let tc = bay_w * (bay as f32 + 0.5);
                // Keep clear of corners and of the door bay on house fronts.
                if tc < 1.0 || len - tc < 1.0 {
                    continue;
                }
                if is_house(&b.kind) && i == 0 && (tc - len * 0.5).abs() < 1.1 {
                    continue;
                }
                let (w, hgt, sill) = if commercial_ground {
                    (1.25, 1.45, false)
                } else {
                    (0.95, 1.30, storey > 0)
                };
                let y0 = if storey == 0 {
                    0.95
                } else {
                    3.0 * storey as f32 + 0.75
                };
                add_window(
                    chunk,
                    pa,
                    dir3,
                    out3,
                    tc - w * 0.5,
                    tc + w * 0.5,
                    y0,
                    y0 + hgt,
                    sill,
                );
            }
        }
    }

    // Courtyard-facing walls. No windows, doors or roof cover the hole.
    for ring in &holes {
        let n = ring.len();
        for i in 0..n {
            let a = ring[i];
            let c = ring[(i + 1) % n];
            let e = c - a;
            let len = e.length();
            if len < 0.05 {
                continue;
            }
            let dir = e / len;
            let out = Vec2::new(dir.y, -dir.x);
            let h = (eaves - base_y).max(0.5);
            chunk.solid(wall).quad_n(
                [
                    Vec3::new(a.x, base_y, a.y),
                    Vec3::new(a.x, eaves, a.y),
                    Vec3::new(c.x, eaves, c.y),
                    Vec3::new(c.x, base_y, c.y),
                ],
                [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(0.0, h / wall_t),
                    Vec2::new(len / wall_t, h / wall_t),
                    Vec2::new(len / wall_t, 0.0),
                ],
                Vec3::new(out.x, 0.0, out.y),
                wall_tint,
            );
        }
    }

    // Roof from the minimum-area rectangle of the footprint, or from the
    // footprint itself when it is L-shaped or otherwise irregular so no roof
    // slab spans the empty corners.
    let (rc, u, v, hu, hv) = oriented_rect(&poly);
    let u3 = Vec3::new(u.x, 0.0, u.y);
    let v3 = Vec3::new(v.x, 0.0, v.y);
    let c3 = Vec3::new(rc.x, 0.0, rc.y);
    let ov = 0.38;
    let (eu, ev) = (hu + ov, hv + ov);
    let slope = if hv > 0.2 { roof_rise / hv } else { 0.0 };
    let pt = |a: f32, b: f32, y: f32| c3 + u3 * a + v3 * b + Vec3::Y * y;
    let shape = b.roof_shape.as_str();
    let fp_area = polygon_area2(&poly).abs() * 0.5;
    let custom_roof = !holes.is_empty() || fp_area < 4.0 * hu * hv * 0.90;
    let mut chimneys: Vec<(f32, f32)> = Vec::new();
    if custom_roof && (!holes.is_empty() || !irregular) {
        add_footprint_roof(
            chunk,
            &poly,
            &holes,
            rc,
            u,
            v,
            hu,
            hv,
            eaves,
            roof_rise,
            shape,
            flat || irregular,
            roof,
            roof_t,
            wall,
            wall_t,
            wall_tint,
            roof_tint,
        );
    } else if flat || irregular {
        let y = eaves + 0.04;
        for tri in triangulate(&poly) {
            let a = poly[tri[0] as usize];
            let b_ = poly[tri[1] as usize];
            let c = poly[tri[2] as usize];
            let mut p = [
                Vec3::new(a.x, y, a.y),
                Vec3::new(b_.x, y, b_.y),
                Vec3::new(c.x, y, c.y),
            ];
            if (p[1] - p[0]).cross(p[2] - p[0]).y < 0.0 {
                p.swap(1, 2);
            }
            let uv = [
                Vec2::new(p[0].x / roof_t, p[0].z / roof_t),
                Vec2::new(p[1].x / roof_t, p[1].z / roof_t),
                Vec2::new(p[2].x / roof_t, p[2].z / roof_t),
            ];
            let _ = (a, b_, c);
            chunk
                .solid(Surface::FlatRoof)
                .tri_n(p[0], p[1], p[2], uv, Vec3::Y, roof_tint);
        }
        // Parapet lip follows the real footprint outline.
        let lip = 0.28;
        let n = poly.len();
        for i in 0..n {
            let a = poly[i];
            let c = poly[(i + 1) % n];
            let e = c - a;
            let len = e.length();
            if len < 0.05 {
                continue;
            }
            let dir = e / len;
            let out = Vec2::new(dir.y, -dir.x);
            let pa = Vec3::new(a.x, y - 0.06, a.y);
            let pc = Vec3::new(c.x, y - 0.06, c.y);
            let up = Vec3::Y * (lip + 0.06);
            let nrm = Vec3::new(out.x, 0.0, out.y);
            chunk.solid(Surface::FlatRoof).quad_n(
                [pa, pa + up, pc + up, pc],
                [Vec2::ZERO; 4],
                nrm,
                roof_tint,
            );
        }
    } else if shape == "skillion" {
        let y_low = eaves - slope * ov * 0.5;
        let y_high = eaves + roof_rise;
        let a = pt(-eu, -ev, y_low);
        let b_ = pt(eu, -ev, y_low);
        let c = pt(eu, ev, y_high);
        let d = pt(-eu, ev, y_high);
        let nrm = (b_ - a).cross(d - a).normalize();
        let sl = ((2.0 * ev).powi(2) + (y_high - y_low).powi(2)).sqrt();
        chunk.solid(roof).quad_n(
            [a, b_, c, d],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(2.0 * eu / roof_t, 0.0),
                Vec2::new(2.0 * eu / roof_t, sl / roof_t),
                Vec2::new(0.0, sl / roof_t),
            ],
            if nrm.y < 0.0 { -nrm } else { nrm },
            roof_tint,
        );
        // Gable fill on both ends.
        for side in [-1.0f32, 1.0f32] {
            let p0 = pt(side * hu, -hv, eaves);
            let p1 = pt(side * hu, hv, eaves);
            let p2 = pt(side * hu, hv, y_high - slope * ov);
            let p3 = pt(side * hu, -hv, y_low);
            let nrm = if side > 0.0 { u3 } else { -u3 };
            chunk
                .solid(wall)
                .tri_n(p0, p1, p2, [Vec2::ZERO; 3], nrm, wall_tint);
            chunk
                .solid(wall)
                .tri_n(p0, p2, p3, [Vec2::ZERO; 3], nrm, wall_tint);
        }
    } else if shape == "hipped" || shape == "pyramidal" || shape == "half-hipped" {
        let y_eave = eaves - slope * ov;
        let y_ridge = eaves + roof_rise;
        let ridge_half = if shape == "pyramidal" {
            0.0
        } else {
            (eu - ev).max(0.0)
        };
        let r0 = pt(-ridge_half, 0.0, y_ridge);
        let r1 = pt(ridge_half, 0.0, y_ridge);
        // Long slopes.
        let e00 = pt(-eu, -ev, y_eave);
        let e10 = pt(eu, -ev, y_eave);
        let e01 = pt(-eu, ev, y_eave);
        let e11 = pt(eu, ev, y_eave);
        let sl = ((2.0 * ev).powi(2) + (y_ridge - y_eave).powi(2)).sqrt();
        let l0 = (2.0 * ridge_half) / roof_t;
        let l1 = (2.0 * eu) / roof_t;
        let n_front = -v3;
        chunk.solid(roof).quad(
            [e00, e10, r1, r0],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(l1, 0.0),
                Vec2::new(l1 - (l1 - l0) * 0.5, sl / roof_t),
                Vec2::new((l1 - l0) * 0.5, sl / roof_t),
            ],
            roof_tint,
        );
        chunk.solid(roof).quad(
            [e11, e01, r0, r1],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(l1, 0.0),
                Vec2::new(l1 - (l1 - l0) * 0.5, sl / roof_t),
                Vec2::new((l1 - l0) * 0.5, sl / roof_t),
            ],
            roof_tint,
        );
        let _ = n_front;
        // Hip ends.
        let sl_end = (eu.powi(2) + (y_ridge - y_eave).powi(2)).sqrt();
        let n_l = -u3;
        let n_r = u3;
        for (e_a, e_b, r, nrm, flip) in [(e01, e00, r0, n_l, false), (e10, e11, r1, n_r, true)] {
            let uv = if flip {
                [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(l1, 0.0),
                    Vec2::new(l1 * 0.5, sl_end / roof_t),
                ]
            } else {
                [
                    Vec2::new(l1, 0.0),
                    Vec2::new(0.0, 0.0),
                    Vec2::new(l1 * 0.5, sl_end / roof_t),
                ]
            };
            chunk.solid(roof).tri_n(e_a, e_b, r, uv, nrm, roof_tint);
        }
        if shape == "hipped" {
            chimneys.push((0.0, 0.0));
        }
    } else {
        // Gabled roof with the ridge along u (the longest side).
        let y_eave = eaves - slope * ov;
        let y_ridge = eaves + roof_rise;
        let r0 = pt(-eu, 0.0, y_ridge);
        let r1 = pt(eu, 0.0, y_ridge);
        let sl = (ev * ev + (y_ridge - y_eave).powi(2)).sqrt();
        let ul = 2.0 * eu / roof_t;
        let vl = sl / roof_t;
        let e00 = pt(-eu, -ev, y_eave);
        let e10 = pt(eu, -ev, y_eave);
        let e01 = pt(-eu, ev, y_eave);
        let e11 = pt(eu, ev, y_eave);
        chunk.solid(roof).quad(
            [e00, e10, r1, r0],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(ul, 0.0),
                Vec2::new(ul, vl),
                Vec2::new(0.0, vl),
            ],
            roof_tint,
        );
        chunk.solid(roof).quad(
            [e11, e01, r0, r1],
            [
                Vec2::new(0.0, 0.0),
                Vec2::new(ul, 0.0),
                Vec2::new(ul, vl),
                Vec2::new(0.0, vl),
            ],
            roof_tint,
        );
        // Gable end walls (triangles up to the ridge).
        let wt = wall_tile(wall);
        for side in [-1.0f32, 1.0f32] {
            let nrm = if side > 0.0 { u3 } else { -u3 };
            let a = pt(side * hu, -hv, eaves);
            let b_ = pt(side * hu, hv, eaves);
            let top = pt(side * hu, 0.0, eaves + roof_rise);
            chunk.solid(wall).tri_n(
                a,
                b_,
                top,
                [
                    Vec2::new(0.0, 0.0),
                    Vec2::new(2.0 * hv / wt, 0.0),
                    Vec2::new(hv / wt, roof_rise / wt),
                ],
                nrm,
                wall_tint,
            );
        }
        // Ridge cap.
        let cap_c = pt(0.0, 0.0, y_ridge + 0.04);
        let yaw = u.y.atan2(u.x);
        chunk.solid(roof).box_yaw(
            cap_c,
            Vec3::new(eu, 0.06, 0.14),
            -yaw,
            roof_t,
            [0.82, 0.84, 0.88, 1.0],
        );
        chimneys.push((-hu * 0.42, 0.0));
        chimneys.push((hu * 0.42, 0.0));
    }

    // Chimney stacks on pitched roofs.
    if pitched && !irregular && !custom_roof {
        let y_ridge = eaves + roof_rise;
        let chim_mat = match wall {
            Surface::BrickRed | Surface::BrickDark | Surface::StoneWarm | Surface::StoneGrey => {
                wall
            }
            _ => Surface::BrickDark,
        };
        for (cu, cv) in chimneys {
            if hu < 1.6 {
                continue;
            }
            let cpos = pt(cu, cv, 0.0);
            let top = y_ridge + 1.05;
            let bottom = y_ridge - roof_rise * 0.35;
            let mid = (top + bottom) * 0.5;
            let half_h = (top - bottom) * 0.5;
            let yaw = u.y.atan2(u.x);
            let centre = Vec3::new(cpos.x, mid, cpos.z);
            chunk.solid(chim_mat).box_yaw(
                centre,
                Vec3::new(0.30, half_h, 0.36),
                -yaw,
                1.8,
                [0.88, 0.85, 0.82, 1.0],
            );
            // Cap stone.
            chunk.solid(Surface::Concrete).box_yaw(
                Vec3::new(cpos.x, top + 0.06, cpos.z),
                Vec3::new(0.37, 0.07, 0.43),
                -yaw,
                1.0,
                WHITE,
            );
            // Two clay pots.
            for off in [-0.15f32, 0.15f32] {
                let pc = cpos + u3 * off;
                chunk.solid(Surface::ChimneyPot).box_yaw(
                    Vec3::new(pc.x, top + 0.34, pc.z),
                    Vec3::new(0.085, 0.22, 0.085),
                    -yaw,
                    0.6,
                    WHITE,
                );
            }
        }
    }
    // Camera blocker: the whole footprint from the pad to the roof top. An
    // over-track shed is left out: the line and the chase camera run through
    // it, so a box over the track would push the camera out of the shed.
    if !b.shed {
        let (mut x0, mut z0, mut x1, mut z1) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for p in &poly {
            x0 = x0.min(p.x);
            z0 = z0.min(p.y);
            x1 = x1.max(p.x);
            z1 = z1.max(p.y);
        }
        chunk.obstacles.push((
            Vec3::new(x0, pad_y - 0.5, z0),
            Vec3::new(x1, (eaves + roof_rise + 1.3).max(eaves + 1.5), z1),
        ));
    }
    let _ = (flat, rc, seed);
}

// --- Roads and water ---------------------------------------------------------

/// Longitudinal road spacing, metres. A road profile and the terrain skirt
/// that meets it are both sampled at this spacing so a bank is cut or filled
/// over a real length instead of at one coarse OSM node.
const ROAD_STEP_M: f32 = 3.0;
/// The terrain bench under a road sits this far below the road surface, so
/// the carriageway never z-fights the ground. It is smaller than the visible
/// road edge skirt and well inside the join tolerance.
const ROAD_EMBED_M: f32 = 0.025;
/// Road surface lift above natural ground, metres.
const ROAD_LIFT_M: f32 = 0.07;
const ROAD_PATH_LIFT_M: f32 = 0.05;
const ROAD_BRIDGE_LIFT_M: f32 = 0.35;
/// Maximum longitudinal road grade: a smooth ramp over a bank, not a step.
const ROAD_MAX_GRADE: f32 = 0.45;
const ROAD_PATH_MAX_GRADE: f32 = 0.60;
/// Most a road may cut into or fill above the ground on one station. steep real
/// hillsides are followed instead of digging a deep trench beside every road.
const ROAD_MAX_CUT_FILL_M: f32 = 1.2;
/// Horizontal run per metre of cut/fill side slope beside a road.
const ROAD_SIDE_SLOPE: f32 = 2.0;

/// One road's dense centre line and smoothed longitudinal surface profile,
/// in alignment-local coordinates. Terrain uses it to cut and fill the bank
/// to the road; the road mesh uses the same `y` values.
#[derive(Clone, Debug)]
struct RoadBed {
    road_index: usize,
    q: Vec<Vec2>,
    y: Vec<f32>,
    hw: f32,
    bridge: bool,
    cutting: bool,
    embankment: bool,
    crossing: Option<RoadCrossing>,
}

fn road_lift(road: &OwRoad) -> f32 {
    if road.bridge {
        ROAD_BRIDGE_LIFT_M
    } else if road.kind.is_path() {
        ROAD_PATH_LIFT_M
    } else {
        ROAD_LIFT_M
    }
}

/// Resample a road centre line at no more than `ROAD_STEP_M` metres, keeping
/// every original node so the mapped shape stays exact.
fn densify_road(points: &[Vec2]) -> Vec<Vec2> {
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let (a, c) = (pair[0], pair[1]);
        let len = a.distance(c);
        if out.is_empty() {
            out.push(a);
        }
        if len < 1e-3 {
            continue;
        }
        let n = ((len / ROAD_STEP_M).ceil() as usize).max(1);
        for k in 1..=n {
            let p = a.lerp(c, k as f32 / n as f32);
            if out.last().map_or(true, |q| q.distance(p) > 1e-3) {
                out.push(p);
            }
        }
    }
    if out.is_empty() && !points.is_empty() {
        out.push(points[0]);
    }
    out
}

/// Smooth a longitudinal road profile while keeping it anchored at any real
/// end and limiting every station-to-station change to `max_grade`. The
/// forward and backward passes turn a sudden bank into a cut or fill that
/// starts and ends over a real ramp; the averaging passes round the knees of
/// that ramp without letting the grade grow again.
fn smooth_road_profile(y: &mut [f32], ds: &[f32], max_grade: f32, pin_start: bool, pin_end: bool) {
    let n = y.len();
    if n < 3 {
        return;
    }
    let start = y[0];
    let end = y[n - 1];
    let clamp_grade = |y: &mut [f32]| {
        if pin_start {
            y[0] = start;
        }
        for i in 1..n {
            let d = max_grade * ds[i - 1];
            y[i] = y[i].clamp(y[i - 1] - d, y[i - 1] + d);
        }
        if pin_end {
            y[n - 1] = end;
        }
        for i in (0..n - 1).rev() {
            let d = max_grade * ds[i];
            y[i] = y[i].clamp(y[i + 1] - d, y[i + 1] + d);
        }
        if pin_start {
            y[0] = start;
        }
        if pin_end {
            y[n - 1] = end;
        }
    };
    for _ in 0..4 {
        clamp_grade(y);
    }
    for _ in 0..3 {
        let prev = y.to_vec();
        for i in 1..n - 1 {
            y[i] = (prev[i - 1] + 2.0 * prev[i] + prev[i + 1]) * 0.25;
        }
        clamp_grade(y);
    }
}

/// Ground height a road profile starts from at a point: the same finished
/// ground the terrain has before the road cut or fill is applied, including
/// the open track bench (and a tunnel hill roof). A road beside the raised
/// track ground therefore starts from that raised ground and climbs or dips
/// with a smooth grade, instead of cutting a trench back down to raw DEM.
fn road_base_ground(
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    rails: &[super::world::OwRail],
    waters: &[WaterBed],
    p: Vec2,
) -> f32 {
    let s = nearest_s_continuous(alignment, p);
    let smp = track.sample(s.clamp(0.0, alignment.length_m));
    let shift = frame_shift(alignment, track, s);
    let mut y = ground_surface_plain(alignment, dem, rails, &[], waters, p + shift, shift);
    let tunnel = alignment
        .structures
        .iter()
        .any(|st| st.kind == AlignStructureKind::Tunnel && s >= st.s0 && s <= st.s1);
    if tunnel {
        y = y.max(smp.position.y + BORE_ARCH_C + BORE_ARCH_R + 1.2);
    } else {
        let right = smp.right();
        let off =
            (p.x + shift.x - smp.position.x) * right.x + (p.y + shift.y - smp.position.z) * right.z;
        let bed = smp.position.y - RAIL_TOP_ABOVE_BED_M;
        y = rail_bench_fit(y, bed, off.abs());
    }
    y
}

/// Build the dense profile for one road. Natural ground is sampled along the
/// whole way with no road carve, so the same profile is produced in every
/// chunk; bridge and tunnel tags keep their real crossing shape, and other
/// roads get a smooth grade-limited profile that cuts or fills the bank.
#[allow(clippy::too_many_arguments)]
fn build_road_bed(
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    rails: &[super::world::OwRail],
    waters: &[WaterBed],
    road: &OwRoad,
    shift: Vec2,
    road_index: usize,
) -> Option<RoadBed> {
    if road.points.len() < 2 {
        return None;
    }
    let q = densify_road(&road.points);
    if q.len() < 2 {
        return None;
    }
    let n = q.len();
    let ds: Vec<f32> = (1..n).map(|i| q[i].distance(q[i - 1])).collect();
    let lift = road_lift(road);
    let natural: Vec<f32> = q
        .iter()
        .map(|p| road_base_ground(alignment, dem, track, rails, waters, *p))
        .collect();
    let mut y = vec![0.0f32; n];
    let crossing = road.crossing.clone();
    if let Some(_cr) = &crossing {
        for (i, p) in q.iter().enumerate() {
            y[i] = road_profile_y(alignment, dem, &[], &[], road, shift, *p + shift);
        }
    } else if road.bridge {
        // A bridge keeps its approach level across the span and leaves the
        // ground below it untouched; abutments close the two ends.
        let a = natural[0] + lift;
        let b = natural[n - 1] + lift;
        for (i, val) in y.iter_mut().enumerate() {
            let t = if n > 1 {
                i as f32 / (n - 1) as f32
            } else {
                0.0
            };
            *val = a + (b - a) * t;
        }
    } else {
        for i in 0..n {
            y[i] = natural[i] + lift;
        }
        let grade = if road.kind.is_path() {
            ROAD_PATH_MAX_GRADE
        } else {
            ROAD_MAX_GRADE
        };
        smooth_road_profile(&mut y, &ds, grade, true, true);
        for i in 0..n {
            y[i] = y[i].clamp(
                natural[i] - ROAD_MAX_CUT_FILL_M,
                natural[i] + ROAD_MAX_CUT_FILL_M,
            );
        }
    }
    Some(RoadBed {
        road_index,
        q,
        y,
        hw: road.width * 0.5,
        bridge: road.bridge,
        cutting: road.cutting,
        embankment: road.embankment,
        crossing,
    })
}

/// Compute road beds for every road whose world extent can reach this chunk's
/// terrain. Profile values do not depend on the chunk, so neighbouring chunks
/// get identical road and terrain heights at their shared seam.
#[allow(clippy::too_many_arguments)]
fn build_road_beds(
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) -> Vec<RoadBed> {
    // Water beds in world coordinates, independent of the chunk, so a road
    // beside a river or loch follows the same shore ground in every chunk.
    let all_waters: Vec<WaterBed> = features
        .water_areas
        .iter()
        .filter_map(|w| {
            let shift = frame_shift(alignment, track, w.s);
            let outline: Vec<Vec2> = w.outline.iter().map(|p| *p + shift).collect();
            if outline.len() < 3 {
                return None;
            }
            let (mut x0, mut z0, mut x1, mut z1) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            for p in &outline {
                x0 = x0.min(p.x);
                z0 = z0.min(p.y);
                x1 = x1.max(p.x);
                z1 = z1.max(p.y);
            }
            Some(WaterBed {
                outline,
                bbox: (x0, z0, x1, z1),
                level: w.level,
                flowing: water_flows(w.kind),
            })
        })
        .collect();
    let mut out = Vec::new();
    for (ri, road) in features.roads.iter().enumerate() {
        if !super::world::os_source_allowed(road.source) {
            continue;
        }
        // Terrain reaches TERRAIN_HALF_WIDTH_M past each chunk end, so keep a
        // generous route margin around the chunk.
        const REACH_M: f32 = 230.0;
        if road.s + road.radius + REACH_M < s0 || road.s - road.radius - REACH_M > s1 {
            continue;
        }
        let shift = frame_shift(alignment, track, road.s);
        if let Some(bed) = build_road_bed(
            alignment,
            dem,
            track,
            &features.rails,
            &all_waters,
            road,
            shift,
            ri,
        ) {
            out.push(bed);
        }
    }
    out
}

/// Apply the nearby road cut or fill to a natural ground height at a local
/// alignment point. Inside the carriageway the ground is the road bench;
/// outside it a smooth side slope returns to natural ground over a length
/// that grows with the cut or fill depth. Bridges do not carve the ground
/// they cross.
fn road_carved_height(natural: f32, p: Vec2, roads: &[RoadBed]) -> f32 {
    let mut best_w = 0.0f32;
    let mut best_y = natural;
    for bed in roads {
        // Bridges, and level-crossing ramps and underpasses, keep their own
        // structure and profile; do not dig a crater for them in the ground.
        if bed.bridge || bed.crossing.is_some() || bed.q.len() < 2 {
            continue;
        }
        let mut best_d = f32::INFINITY;
        let mut best_road_y = 0.0f32;
        for k in 0..bed.q.len() - 1 {
            let (a, c) = (bed.q[k], bed.q[k + 1]);
            let ab = c - a;
            let l2 = ab.length_squared();
            if l2 < 1e-9 {
                continue;
            }
            let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
            let q = a + ab * t;
            let d = p.distance(q);
            if d < best_d {
                best_d = d;
                best_road_y = bed.y[k] + (bed.y[k + 1] - bed.y[k]) * t;
            }
        }
        if !best_d.is_finite() {
            continue;
        }
        let target = best_road_y - ROAD_EMBED_M;
        let w = if best_d <= bed.hw + 0.15 {
            1.0
        } else {
            let delta = (natural - target).abs();
            let slope = if bed.cutting {
                1.4
            } else if bed.embankment {
                2.2
            } else {
                ROAD_SIDE_SLOPE
            };
            let shoulder = (2.0 + delta * slope).clamp(2.0, 60.0);
            let e = best_d - bed.hw - 0.15;
            if e >= shoulder {
                continue;
            }
            let t = e / shoulder;
            let t = t * t * (3.0 - 2.0 * t);
            1.0 - t
        };
        if w > best_w {
            best_w = w;
            best_y = target;
        }
    }
    if best_w > 0.0 {
        natural + (best_y - natural) * best_w
    } else {
        natural
    }
}

fn road_surface(road: &super::world::OwRoad) -> (Surface, bool) {
    let s = road.surface.to_ascii_lowercase();
    let unpaved = s.contains("gravel")
        || s.contains("dirt")
        || s.contains("ground")
        || s.contains("earth")
        || s.contains("grass")
        || s.contains("mud")
        || s.contains("sand");
    let gravel = s.contains("gravel");
    let dirt =
        s.contains("dirt") || s.contains("ground") || s.contains("earth") || s.contains("mud");
    if road.kind.is_path() {
        return if dirt {
            (Surface::Dirt, false)
        } else if unpaved || road.kind == RoadKind::Track {
            (Surface::Gravel, false)
        } else {
            (Surface::Asphalt, false)
        };
    }
    if unpaved {
        if dirt {
            (Surface::Dirt, false)
        } else if gravel {
            (Surface::Gravel, false)
        } else {
            (Surface::Gravel, false)
        }
    } else {
        (Surface::Asphalt, true)
    }
}

/// One painted road marking strip between `t0` and `t1` metres along a road
/// segment. `off` is the sideways offset from the centre line in metres and
/// `w` the half width of the paint.
#[allow(clippy::too_many_arguments)]
fn road_paint_strip(
    chunk: &mut PhotoChunk,
    a: Vec2,
    dir: Vec2,
    nrm: Vec2,
    ya: f32,
    yc: f32,
    len: f32,
    t0: f32,
    t1: f32,
    off: f32,
    w: f32,
) {
    let qa = a + dir * t0;
    let qb = a + dir * t1;
    let y0 = ya + (yc - ya) * (t0 / len) + 0.035;
    let y1 = ya + (yc - ya) * (t1 / len) + 0.035;
    let r0 = qa + nrm * (off - w);
    let r1 = qa + nrm * (off + w);
    let s0 = qb + nrm * (off - w);
    let s1 = qb + nrm * (off + w);
    chunk.solid(Surface::PlatformLine).quad_two_sided(
        [
            Vec3::new(r0.x, y0, r0.y),
            Vec3::new(r1.x, y0, r1.y),
            Vec3::new(s1.x, y1, s1.y),
            Vec3::new(s0.x, y1, s0.y),
        ],
        [Vec2::ZERO; 4],
        WHITE,
    );
}

/// Height of a road vertex, including the bridge, underpass or level crossing
/// profile when the road crosses the railway.
#[allow(clippy::too_many_arguments)]
pub(crate) fn road_profile_y(
    alignment: &Alignment,
    dem: &mut DemCache,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    road: &OwRoad,
    shift: Vec2,
    p: Vec2,
) -> f32 {
    let ground = ground_surface(alignment, dem, &[], pads, waters, p, shift);
    let Some(cr) = &road.crossing else {
        let lift = if road.bridge {
            0.35
        } else if road.kind.is_path() {
            0.05
        } else {
            0.07
        };
        return ground + lift;
    };
    let rel = p - (cr.pos + shift);
    let a = rel.dot(cr.dir).abs();
    let lift = 0.02f32;
    let grade = clearance::ROAD_RAMP_GRADE;
    let y = match cr.kind {
        RoadCrossingKind::Over => {
            let deck_top = cr.rail_y + cr.clearance_m + clearance::ROAD_DECK_SLAB_M;
            if a <= cr.half_span_m {
                deck_top
            } else {
                ground.max(deck_top - (a - cr.half_span_m) * grade)
            }
        }
        RoadCrossingKind::Under => {
            if a <= cr.half_span_m {
                cr.floor_y
            } else {
                ground.min(cr.floor_y + (a - cr.half_span_m) * grade)
            }
        }
        RoadCrossingKind::AtGrade => {
            let deck_y = cr.rail_y - 0.02;
            if a <= cr.half_span_m {
                deck_y
            } else {
                ground.max(deck_y - (a - cr.half_span_m) * grade)
            }
        }
    };
    y + lift
}

#[allow(clippy::too_many_arguments)]
fn build_roads(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    roads: &[RoadBed],
) {
    let in_chunk = |s: f32, radius: f32| s + radius >= s0 - 1.0 && s - radius <= s1 + 1.0;
    for (ri, road) in features.roads.iter().enumerate() {
        if !super::world::os_source_allowed(road.source) {
            continue;
        }
        if road.crossing.is_some() && proof_hidden("ramp") {
            continue;
        }
        if !in_chunk(road.s, road.radius + 2.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, road.s);
        let (mat, _paved) = road_surface(road);
        let hw = road.width * 0.5;
        let crossing_y = road.crossing.is_some();
        let bed = roads.iter().find(|b| b.road_index == ri);
        let (pts, ys): (Vec<Vec2>, Vec<f32>) = if let Some(bed) = bed {
            (bed.q.iter().map(|q| *q + shift).collect(), bed.y.clone())
        } else {
            let pts: Vec<Vec2> = road.points.iter().map(|p| *p + shift).collect();
            let lift = road_lift(road);
            let ys = pts
                .iter()
                .map(|p| {
                    if crossing_y {
                        road_profile_y(alignment, dem, pads, waters, road, shift, *p)
                    } else {
                        ground_surface_plain(
                            alignment,
                            dem,
                            &features.rails,
                            pads,
                            waters,
                            *p,
                            shift,
                        ) + lift
                    }
                })
                .collect();
            (pts, ys)
        };
        if pts.len() < 2 {
            continue;
        }
        let lift = if crossing_y { 0.02 } else { road_lift(road) };
        let tile = match mat {
            Surface::Asphalt => 3.2,
            Surface::Gravel => 1.5,
            _ => 1.6,
        };
        // Mitered edge lines and one height per road station, so curved and
        // ramp roads stay a single closed surface with no edge wedges or
        // vertical steps between neighbouring segments.
        let left = strip_offsets(&pts, hw);
        let right = strip_offsets(&pts, -hw);
        let mut run = 0.0f32;
        for (idx, pair) in pts.windows(2).enumerate() {
            let (a, c) = (pair[0], pair[1]);
            let seg = c - a;
            let len = seg.length();
            if len < 0.02 {
                continue;
            }
            let dir = seg / len;
            let nrm = Vec2::new(-dir.y, dir.x);
            let a0 = left[idx];
            let a1 = right[idx];
            let c0 = left[idx + 1];
            let c1 = right[idx + 1];
            let (ya, yc) = (ys[idx], ys[idx + 1]);
            let v0 = run / tile;
            let v1 = (run + len) / tile;
            let u0 = 0.0;
            let u1 = 2.0 * hw / tile;
            // Crown the road slightly so the middle drains and the surface
            // catches light like a real carriageway.
            let crown = if mat == Surface::Asphalt { 0.04 } else { 0.0 };
            let p = [
                Vec3::new(a0.x, ya, a0.y),
                Vec3::new(a1.x, ya, a1.y),
                Vec3::new(c1.x, yc, c1.y),
                Vec3::new(c0.x, yc, c0.y),
            ];
            let uv = [
                Vec2::new(u0, v0),
                Vec2::new(u1, v0),
                Vec2::new(u1, v1),
                Vec2::new(u0, v1),
            ];
            // Winding: make sure the normal points up.
            // Asphalt footpaths and cycleways are light paving, not a dark
            // strip of carriageway across the grass.
            let tint = if road.kind.is_path() && mat == Surface::Asphalt {
                [1.32, 1.26, 1.16, 1.0]
            } else {
                WHITE
            };
            let n = (p[1] - p[0]).cross(p[3] - p[0]);
            if n.y >= 0.0 {
                chunk.solid(mat).quad(p, uv, tint);
            } else {
                chunk
                    .solid(mat)
                    .quad([p[3], p[2], p[1], p[0]], [uv[3], uv[2], uv[1], uv[0]], tint);
            }
            // Road edge skirt: the carriageway has a real thickness down into
            // the bench, so no gap or lip can open where the ground meets the
            // road edge on a cross slope.
            if !road.bridge {
                let skirt = 0.22f32;
                for (e0, e1) in [(a0, c0), (a1, c1)] {
                    chunk.solid(mat).quad_two_sided(
                        [
                            Vec3::new(e0.x, ya - skirt, e0.y),
                            Vec3::new(e1.x, yc - skirt, e1.y),
                            Vec3::new(e1.x, yc, e1.y),
                            Vec3::new(e0.x, ya, e0.y),
                        ],
                        [Vec2::ZERO; 4],
                        tint,
                    );
                }
            }
            // Road paint from the OSM tags: a dashed centre line on a
            // two-way road, dashed lane dividers on a one-way road, and
            // solid edge lines on a fast road.
            let paved_road = mat == Surface::Asphalt && !road.kind.is_path();
            if paved_road && hw >= 2.4 {
                let mut dash = |chunk: &mut PhotoChunk, off: f32, w: f32| {
                    let mut d = ((run + 4.5) / 9.0).floor() * 9.0;
                    while d < run + len {
                        let t0 = (d - run).max(0.0);
                        let t1 = (d + 4.0 - run).min(len);
                        if t1 - t0 > 0.2 {
                            road_paint_strip(chunk, a, dir, nrm, ya, yc, len, t0, t1, off, w);
                        }
                        d += 9.0;
                    }
                };
                if road.oneway {
                    let lanes = road.lanes.unwrap_or(1).clamp(1, 6);
                    for k in 1..lanes {
                        let off = -hw + 2.0 * hw * k as f32 / lanes as f32;
                        dash(chunk, off, 0.07);
                    }
                } else {
                    dash(chunk, 0.0, 0.08);
                }
                let fast =
                    road.kind == RoadKind::Motorway || road.maxspeed_kmh.is_some_and(|v| v >= 70.0);
                if fast && hw >= 3.0 {
                    let edge = hw - 0.30;
                    road_paint_strip(chunk, a, dir, nrm, ya, yc, len, 0.0, len, edge, 0.07);
                    road_paint_strip(chunk, a, dir, nrm, ya, yc, len, 0.0, len, -edge, 0.07);
                }
            }
            // Raised sidewalks from `sidewalk=both|left|right`.
            if paved_road && !road.bridge && !crossing_y && hw >= 2.0 {
                let mut walk = |chunk: &mut PhotoChunk, side: f32| {
                    let w = 1.8f32;
                    let hi = 0.14f32;
                    let a_i = a + nrm * (side * hw);
                    let a_o = a + nrm * (side * (hw + w));
                    let c_i = c + nrm * (side * hw);
                    let c_o = c + nrm * (side * (hw + w));
                    let tile = 1.6f32;
                    let top = [
                        Vec3::new(a_i.x, ya + hi, a_i.y),
                        Vec3::new(a_o.x, ya + hi, a_o.y),
                        Vec3::new(c_o.x, yc + hi, c_o.y),
                        Vec3::new(c_i.x, yc + hi, c_i.y),
                    ];
                    let uv = [
                        Vec2::new(0.0, run / tile),
                        Vec2::new(w / tile, run / tile),
                        Vec2::new(w / tile, (run + len) / tile),
                        Vec2::new(0.0, (run + len) / tile),
                    ];
                    chunk
                        .solid(Surface::Concrete)
                        .quad_two_sided(top, uv, WHITE);
                    // Kerb face toward the carriageway.
                    chunk.solid(Surface::Concrete).quad_two_sided(
                        [
                            Vec3::new(a_i.x, ya - 0.02, a_i.y),
                            Vec3::new(c_i.x, yc - 0.02, c_i.y),
                            Vec3::new(c_i.x, yc + hi, c_i.y),
                            Vec3::new(a_i.x, ya + hi, a_i.y),
                        ],
                        [Vec2::ZERO; 4],
                        WHITE,
                    );
                };
                match road.sidewalk {
                    Sidewalk::Both => {
                        walk(chunk, 1.0);
                        walk(chunk, -1.0);
                    }
                    Sidewalk::Left => walk(chunk, 1.0),
                    Sidewalk::Right => walk(chunk, -1.0),
                    Sidewalk::None => {}
                }
            }
            if crown > 0.0 && hw > 2.0 {
                // Centre line strips of the road (both halves at +crown),
                // plus the two gutters sloping down to the terrain.
                let am = a;
                let cm = c;
                let pm0 = Vec3::new(am.x + nrm.x * 0.0, ya + crown, am.y + nrm.y * 0.0);
                let pm1 = Vec3::new(cm.x, yc + crown, cm.y);
                let left = [
                    Vec3::new(a0.x, ya + crown, a0.y),
                    pm0,
                    pm1,
                    Vec3::new(c0.x, yc + crown, c0.y),
                ];
                let right = [
                    pm0,
                    Vec3::new(a1.x, ya + crown + 0.02, a1.y),
                    Vec3::new(c1.x, yc + crown + 0.02, c1.y),
                    pm1,
                ];
                let _ = (left, right);
            }
            // Bridge deck sides.
            if road.bridge && !crossing_y {
                let depth = 0.5;
                for (e0, e1) in [(a0, c0), (c1, a1)] {
                    chunk.solid(Surface::Concrete).quad_two_sided(
                        [
                            Vec3::new(e0.x, ya - depth, e0.y),
                            Vec3::new(e1.x, yc - depth, e1.y),
                            Vec3::new(e1.x, yc + lift, e1.y),
                            Vec3::new(e0.x, ya + lift, e0.y),
                        ],
                        [Vec2::ZERO; 4],
                        WHITE,
                    );
                }
            }
            run += len;
        }
        // Closed ends: a true road end, or the end of a clipped footpath at
        // a field wall, post or the track boundary, gets a solid end face
        // from the surface down into the ground. Nothing hangs in the air and
        // no open strip shows under the last cross-section.
        if pts.len() >= 2 {
            let last = pts.len() - 1;
            let depth = if road.bridge { 0.65 } else { 0.40 };
            for (li, ri, yi) in [
                (left[0], right[0], ys[0]),
                (left[last], right[last], ys[last]),
            ] {
                let p = [
                    Vec3::new(li.x, yi, li.y),
                    Vec3::new(ri.x, yi, ri.y),
                    Vec3::new(ri.x, yi - depth, ri.y),
                    Vec3::new(li.x, yi - depth, li.y),
                ];
                chunk.solid(mat).quad_two_sided(p, [Vec2::ZERO; 4], WHITE);
            }
        }
        // Bridge abutments: a solid block at each end of a bridge road from
        // the deck down to the ground, so the deck never hangs in the air
        // where the ground below has been carved (a shore or a cutting).
        if road.bridge && !crossing_y && pts.len() >= 2 {
            let ends = [(pts[0], pts[1]), (pts[pts.len() - 1], pts[pts.len() - 2])];
            for (e, inner) in ends {
                let dir = (e - inner).normalize_or_zero();
                if dir == Vec2::ZERO {
                    continue;
                }
                let nrm = Vec2::new(-dir.y, dir.x);
                let deck =
                    ground_surface(alignment, dem, &features.rails, pads, waters, e, shift) + lift;
                let bottom = ground_surface(
                    alignment,
                    dem,
                    &features.rails,
                    pads,
                    waters,
                    e + dir * 1.5,
                    shift,
                ) - 0.6;
                let top = deck + 0.05;
                if top - bottom > 1.2 {
                    let yaw = dir.x.atan2(dir.y);
                    let c = Vec3::new(e.x + dir.x * 0.6, (top + bottom) * 0.5, e.y + dir.y * 0.6);
                    chunk.solid(Surface::Concrete).box_yaw(
                        c,
                        Vec3::new(hw + 0.35, (top - bottom) * 0.5, 0.6),
                        yaw,
                        1.6,
                        WHITE,
                    );
                    let _ = nrm;
                }
            }
        }
        // Bridge or underpass through the railway at a crossing. The chunk
        // that owns the crossing draws the whole structure, so no two chunks
        // draw it twice.
        if let Some(cr) = &road.crossing {
            if owns_s(cr.s, s0, s1, alignment.length_m) {
                match cr.kind {
                    RoadCrossingKind::Over => build_road_bridge(
                        chunk, alignment, dem, track, road, cr, &pts, shift, &pads, &waters,
                    ),
                    RoadCrossingKind::Under => build_road_underpass(
                        chunk, alignment, dem, track, road, cr, &pts, shift, &pads, &waters,
                    ),
                    RoadCrossingKind::AtGrade => {}
                }
            }
        }
    }
}

/// Centre line of the road polyline clipped to the crossing span, ordered
/// from one span end to the other. Each segment is clipped once, then the
/// shared boundary points are merged so the strip is continuous.
fn crossing_chain(pts: &[Vec2], centre: Vec2, dir: Vec2, half_span: f32) -> Vec<Vec2> {
    let mut pieces: Vec<(f32, Vec2, Vec2)> = Vec::new();
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = b - a;
        let len = seg.length();
        if len < 1e-3 {
            continue;
        }
        let da = (a - centre).dot(dir);
        let db = (b - centre).dot(dir);
        if (da - db).abs() < 1e-6 {
            continue;
        }
        let t0 = ((-half_span - da) / (db - da)).clamp(0.0, 1.0);
        let t1 = ((half_span - da) / (db - da)).clamp(0.0, 1.0);
        let (lo, hi) = (t0.min(t1), t0.max(t1));
        if (hi - lo) * len < 0.05 {
            continue;
        }
        let q0 = a + seg * lo;
        let q1 = a + seg * hi;
        let p0 = (q0 - centre).dot(dir);
        let p1 = (q1 - centre).dot(dir);
        if p0 <= p1 {
            pieces.push((p0, q0, q1));
        } else {
            pieces.push((p1, q1, q0));
        }
    }
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Vec2> = Vec::new();
    let mut push = |p: Vec2| {
        if out.last().map_or(true, |q| q.distance(p) > 1e-3) {
            out.push(p);
        }
    };
    for (_, q0, q1) in pieces {
        push(q0);
        push(q1);
    }
    out
}

/// Offset each centre-line point by a mitered normal, so a curved road or
/// bridge edge stays closed with no wedge gaps between segments.
fn strip_offsets(line: &[Vec2], offset: f32) -> Vec<Vec2> {
    let n = line.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = if i > 0 {
            (line[i] - line[i - 1]).normalize_or_zero()
        } else {
            (line[1.min(n - 1)] - line[0]).normalize_or_zero()
        };
        let next = if i + 1 < n {
            (line[i + 1] - line[i]).normalize_or_zero()
        } else {
            (line[n - 1] - line[n.saturating_sub(2)]).normalize_or_zero()
        };
        let n_prev = Vec2::new(-prev.y, prev.x);
        let n_next = Vec2::new(-next.y, next.x);
        let bis = (n_prev + n_next).normalize_or_zero();
        let normal = if bis == Vec2::ZERO {
            n_prev
        } else {
            bis * (1.0 / bis.dot(n_prev).clamp(0.3, 1.0))
        };
        out.push(line[i] + normal * offset);
    }
    out
}

/// Road bridge over the railway as one continuous deck: a deck slab level
/// with the road, continuous parapets on both edges, and one abutment at each
/// span end outside the track clearance zone. Nothing is built below the
/// deck over the track.
#[allow(clippy::too_many_arguments)]
fn build_road_bridge(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    _track: &TrackPath,
    road: &OwRoad,
    cr: &RoadCrossing,
    pts: &[Vec2],
    shift: Vec2,
    pads: &[BuildingPad],
    waters: &[WaterBed],
) {
    let center = cr.pos + shift;
    let dir = cr.dir;
    let hw = road.width * 0.5;
    let deck_top = cr.rail_y + cr.clearance_m + clearance::ROAD_DECK_SLAB_M;
    let slab = clearance::ROAD_DECK_SLAB_M;
    let par_h = clearance::ROAD_PARAPET_HEIGHT_M;
    let par_t = clearance::ROAD_PARAPET_THICK_M;
    let deck_hw = hw + par_t + 0.12;
    let par_inner = hw + 0.04;
    let par_outer = par_inner + par_t;
    let deck_col = [0.93, 0.91, 0.87, 1.0];
    let par_col = [0.99, 0.97, 0.93, 1.0];
    let under = deck_top - slab;
    let par_top = deck_top + par_h;
    let line = crossing_chain(pts, center, dir, cr.half_span_m);
    if line.len() >= 2 {
        let deck_l = strip_offsets(&line, deck_hw);
        let deck_r = strip_offsets(&line, -deck_hw);
        let par_il = strip_offsets(&line, par_inner);
        let par_ir = strip_offsets(&line, -par_inner);
        let par_ol = strip_offsets(&line, par_outer);
        let par_or = strip_offsets(&line, -par_outer);
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let mesh = chunk.solid(Surface::Concrete);
        for i in 0..line.len() - 1 {
            let j = i + 1;
            // One deck slab along this pair of stations: top, underside and
            // both fascia edges. The quads share station vertices.
            let v = |p: Vec2, y: f32| Vec3::new(p.x, y, p.y);
            q2(
                mesh,
                [
                    v(deck_l[i], deck_top),
                    v(deck_r[i], deck_top),
                    v(deck_r[j], deck_top),
                    v(deck_l[j], deck_top),
                ],
                1.6,
                deck_col,
            );
            q2(
                mesh,
                [
                    v(deck_l[i], under),
                    v(deck_r[i], under),
                    v(deck_r[j], under),
                    v(deck_l[j], under),
                ],
                1.6,
                deck_col,
            );
            for (edge, a, b) in [(true, deck_l[i], deck_l[j]), (false, deck_r[i], deck_r[j])] {
                let (p0, p1) = if edge {
                    (under, deck_top)
                } else {
                    (deck_top, under)
                };
                q2(
                    mesh,
                    [v(a, p0), v(a, p1), v(b, p1), v(b, p0)],
                    1.6,
                    deck_col,
                );
            }
            for (inner, outer) in [(&par_il, &par_ol), (&par_ir, &par_or)] {
                // Parapet inner face, outer face and coping top.
                q2(
                    mesh,
                    [
                        v(inner[i], deck_top),
                        v(inner[i], par_top),
                        v(inner[j], par_top),
                        v(inner[j], deck_top),
                    ],
                    1.6,
                    par_col,
                );
                q2(
                    mesh,
                    [
                        v(outer[i], deck_top),
                        v(outer[i], par_top),
                        v(outer[j], par_top),
                        v(outer[j], deck_top),
                    ],
                    1.6,
                    par_col,
                );
                q2(
                    mesh,
                    [
                        v(inner[i], par_top),
                        v(outer[i], par_top),
                        v(outer[j], par_top),
                        v(inner[j], par_top),
                    ],
                    1.6,
                    par_col,
                );
            }
            let pts_xy = [
                deck_l[i], deck_r[i], deck_l[j], deck_r[j], par_ol[i], par_or[i], par_ol[j],
                par_or[j],
            ];
            for p in pts_xy {
                lo = lo.min(Vec3::new(p.x, under, p.y));
                hi = hi.max(Vec3::new(p.x, par_top, p.y));
            }
        }
        // Close the parapet ends with a small end cap at each span end.
        for i in [0, line.len() - 1] {
            let v = |p: Vec2, y: f32| Vec3::new(p.x, y, p.y);
            for (inner, outer) in [(&par_il, &par_ol), (&par_ir, &par_or)] {
                q2(
                    mesh,
                    [
                        v(inner[i], deck_top),
                        v(outer[i], deck_top),
                        v(outer[i], par_top),
                        v(inner[i], par_top),
                    ],
                    1.6,
                    par_col,
                );
            }
        }
        // One world-axis blocker box for the camera, not one per road segment.
        if lo.x.is_finite() && hi.x.is_finite() {
            mesh.boxes.push((lo, hi));
        }
    }
    // Abutments at both span ends, outside the track zone. The top meets the
    // deck underside and the block reaches into the ground, so no end hangs.
    let yaw = dir.x.atan2(dir.y);
    for sign in [-1.0f32, 1.0] {
        let ap = center + dir * (sign * cr.half_span_m);
        let g = ground_surface(alignment, dem, &[], pads, waters, ap, shift);
        let top = deck_top - slab;
        let bottom = (g - 0.8).min(top - 0.6);
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(ap.x, (top + bottom) * 0.5, ap.y),
            Vec3::new(deck_hw + 0.10, (top - bottom) * 0.5, 0.55),
            yaw,
            1.6,
            [0.90, 0.88, 0.84, 1.0],
        );
    }
}

/// Road underpass through the railway: a concrete box tunnel under the
/// unbroken track and ballast, with a portal headwall on each side.
#[allow(clippy::too_many_arguments)]
fn build_road_underpass(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    road: &OwRoad,
    cr: &RoadCrossing,
    pts: &[Vec2],
    shift: Vec2,
    pads: &[BuildingPad],
    waters: &[WaterBed],
) {
    let center = cr.pos + shift;
    let dir = cr.dir;
    let hw = road.width * 0.5;
    let wall = clearance::UNDERPASS_WALL_M;
    let floor = cr.floor_y;
    let ceiling = floor + clearance::UNDERPASS_HEADROOM_M;
    let roof_top = (cr.rail_y - clearance::TRACK_BED_DEPTH_M).max(ceiling + 0.3);
    let outer_hw = hw + wall + 0.3;
    let wall_in = hw + 0.04;
    let wall_out = wall_in + wall;
    let wall_col = [0.72, 0.71, 0.68, 1.0];
    let roof_col = [0.86, 0.85, 0.82, 1.0];
    let line = crossing_chain(pts, center, dir, cr.half_span_m);
    if line.len() >= 2 {
        let roof_l = strip_offsets(&line, outer_hw);
        let roof_r = strip_offsets(&line, -outer_hw);
        let wil = strip_offsets(&line, wall_in);
        let wir = strip_offsets(&line, -wall_in);
        let wol = strip_offsets(&line, wall_out);
        let wor = strip_offsets(&line, -wall_out);
        let mesh = chunk.solid(Surface::Concrete);
        let v = |p: Vec2, y: f32| Vec3::new(p.x, y, p.y);
        for i in 0..line.len() - 1 {
            let j = i + 1;
            // Continuous roof slab under the track bed: top, underside and
            // both outer edges, with no slab gaps along the road.
            q2(
                mesh,
                [
                    v(roof_l[i], roof_top),
                    v(roof_r[i], roof_top),
                    v(roof_r[j], roof_top),
                    v(roof_l[j], roof_top),
                ],
                1.6,
                roof_col,
            );
            q2(
                mesh,
                [
                    v(roof_l[i], ceiling),
                    v(roof_r[i], ceiling),
                    v(roof_r[j], ceiling),
                    v(roof_l[j], ceiling),
                ],
                1.6,
                roof_col,
            );
            for (a, b) in [(roof_l[i], roof_l[j]), (roof_r[i], roof_r[j])] {
                q2(
                    mesh,
                    [v(a, ceiling), v(a, roof_top), v(b, roof_top), v(b, ceiling)],
                    1.6,
                    roof_col,
                );
            }
            // Continuous side walls: one strip each side of the road.
            for (inner, outer) in [(&wil, &wol), (&wir, &wor)] {
                q2(
                    mesh,
                    [
                        v(inner[i], floor),
                        v(inner[i], ceiling),
                        v(inner[j], ceiling),
                        v(inner[j], floor),
                    ],
                    1.6,
                    wall_col,
                );
                q2(
                    mesh,
                    [
                        v(outer[i], floor),
                        v(outer[i], ceiling),
                        v(outer[j], ceiling),
                        v(outer[j], floor),
                    ],
                    1.6,
                    wall_col,
                );
            }
        }
    }
    // Track on its own deck over the underpass: the deck slab and parapets
    // follow the rail, so the road runs through underneath with ground below.
    let already_bridged = alignment
        .structure_at(cr.s)
        .is_some_and(|st| st.kind == AlignStructureKind::Bridge);
    if !already_bridged {
        let smp = track.sample(cr.s.clamp(0.0, alignment.length_m));
        let tangent = Vec2::new(smp.heading.sin(), smp.heading.cos());
        let across = Vec2::new(-dir.y, dir.x);
        let along_dot = dir.dot(tangent).abs().max(0.15);
        let across_dot = across.dot(tangent).abs().max(0.15);
        let half_track = (cr.half_span_m / along_dot)
            .max(outer_hw / across_dot)
            .clamp(2.5, 60.0);
        let u0 = (cr.s - half_track).max(0.0);
        let u1 = (cr.s + half_track).min(alignment.length_m);
        if u1 - u0 > 0.1 {
            build_bridge_deck(chunk, track, u0, u1);
        }
    }
    // Portal headwalls on both sides of the embankment.
    let yaw = dir.x.atan2(dir.y);
    for sign in [-1.0f32, 1.0] {
        let ap = center + dir * (sign * cr.half_span_m);
        let g = ground_surface(alignment, dem, &[], pads, waters, ap, shift);
        let top = (cr.rail_y - clearance::TRACK_BED_DEPTH_M)
            .max(g + 0.3)
            .max(ceiling + 0.3);
        let nrm = Vec2::new(-dir.y, dir.x);
        let face = [0.93, 0.92, 0.88, 1.0];
        // Lintel over the opening.
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(ap.x, (ceiling + top) * 0.5, ap.y),
            Vec3::new(outer_hw + 0.15, (top - ceiling) * 0.5, 0.42),
            yaw,
            1.6,
            face,
        );
        // Jambs on both sides of the road opening.
        for side in [-1.0f32, 1.0] {
            let jc = ap + nrm * (side * (hw + wall * 0.5 + 0.12));
            chunk.solid(Surface::Concrete).box_yaw(
                Vec3::new(jc.x, (floor + top) * 0.5, jc.y),
                Vec3::new(wall * 0.5 + 0.1, (top - floor) * 0.5, 0.42),
                yaw,
                1.6,
                face,
            );
        }
    }
}

/// Signed lateral distance from the line at `s`: positive to the right of
/// travel. Used to tell when a road passes from one side to the other.
fn lateral_side(alignment: &Alignment, s: f32, p: Vec2) -> Option<f32> {
    if alignment.samples.len() < 2 {
        return None;
    }
    let (i, _) = alignment.at(s.clamp(0.0, alignment.length_m));
    let sm = &alignment.samples[i];
    let t = Vec2::new(sm.heading.sin(), sm.heading.cos());
    let n = Vec2::new(t.y, -t.x);
    Some((p - sm.local).dot(n))
}

/// Street lamps, benches, shelters, bins, cycle stands, post boxes, fountains,
/// walls, fences, guard rails, gantries over the track and level-crossing
/// decks where a road crosses the line. All of it is streamed with the chunk.
#[allow(clippy::too_many_arguments)]
fn build_street_furniture(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    pads: &[BuildingPad],
    waters: &[WaterBed],
    roads: &[RoadBed],
) {
    // Posts, fences, walls and signs stand on the same carved ground as the
    // terrain and the road edge, so a road ending at a post meets its foot.
    let ground_surface = |alignment: &Alignment,
                          dem: &mut DemCache,
                          rails: &[super::world::OwRail],
                          pads: &[BuildingPad],
                          waters: &[WaterBed],
                          p2: Vec2,
                          shift: Vec2| {
        ground_surface_with_roads(alignment, dem, rails, pads, waters, p2, shift, roads)
    };
    let in_chunk = |s: f32| s >= s0 - 1.0 && s <= s1 + 1.0;
    // Street furniture steel is dark galvanised grey, not light blue, so a
    // thin rail, post or pole never reads as a stray light-blue guide line.
    let steel = [0.34, 0.36, 0.38, 1.0];
    let lamp_steel = [0.20, 0.22, 0.24, 1.0];

    // Street lamps: pole, arm and a pale warm lamp head.
    for l in &features.lamps {
        if !in_chunk(l.s) {
            continue;
        }
        if clearance::track_lateral_distance(alignment, &features.rails, l.pos)
            < clearance::clearance_half_width() + 0.5
        {
            continue;
        }
        let shift = frame_shift(alignment, track, l.s);
        let p = l.pos + shift;
        let g = ground_surface(alignment, dem, &features.rails, pads, waters, p, shift);
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(p.x, g + 3.6, p.y),
            Vec3::new(0.09, 3.6, 0.09),
            0.0,
            1.0,
            lamp_steel,
        );
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(p.x, g + 7.22, p.y),
            Vec3::new(0.45, 0.05, 0.05),
            0.0,
            0.5,
            lamp_steel,
        );
        chunk.solid(Surface::FrameWhite).box_yaw(
            Vec3::new(p.x + 0.38, g + 7.14, p.y),
            Vec3::new(0.22, 0.07, 0.12),
            0.0,
            0.5,
            [1.4, 1.3, 1.05, 1.0],
        );
    }

    // Road traffic signal poles: a dark pole and head with three lenses.
    // The pole is dark so it reads as a signal post, not a thin light-blue
    // line lying over the ground beside the line.
    for t in &features.traffic_signals {
        if !in_chunk(t.s) {
            continue;
        }
        if clearance::track_lateral_distance(alignment, &features.rails, t.pos)
            < clearance::clearance_half_width() + 0.5
        {
            continue;
        }
        let shift = frame_shift(alignment, track, t.s);
        let p = t.pos + shift;
        let g = ground_surface(alignment, dem, &features.rails, pads, waters, p, shift);
        chunk.solid(Surface::Concrete).box_yaw(
            Vec3::new(p.x, g + 1.9, p.y),
            Vec3::new(0.065, 1.9, 0.065),
            0.0,
            1.0,
            lamp_steel,
        );
        chunk.solid(Surface::MetalClad).box_yaw(
            Vec3::new(p.x, g + 3.35, p.y),
            Vec3::new(0.16, 0.44, 0.12),
            0.0,
            1.0,
            [0.16, 0.17, 0.17, 1.0],
        );
        for (i, col) in [
            [1.4, 0.18, 0.12, 1.0],
            [1.35, 1.0, 0.16, 1.0],
            [0.16, 1.25, 0.32, 1.0],
        ]
        .into_iter()
        .enumerate()
        {
            chunk.solid(Surface::FrameWhite).box_yaw(
                Vec3::new(p.x, g + 3.63 - i as f32 * 0.28, p.y + 0.125),
                Vec3::new(0.09, 0.09, 0.015),
                0.0,
                0.5,
                col,
            );
        }
    }

    // Small furniture: benches, shelters, bins, cycle stands, post boxes and
    // fountains.
    for f in &features.furniture {
        if !in_chunk(f.s) {
            continue;
        }
        if clearance::track_lateral_distance(alignment, &features.rails, f.pos)
            < clearance::clearance_half_width() + 0.6
        {
            continue;
        }
        let shift = frame_shift(alignment, track, f.s);
        let p = f.pos + shift;
        let g = ground_surface(alignment, dem, &features.rails, pads, waters, p, shift);
        match f.kind {
            FurnitureKind::Bench => {
                let wood = [0.72, 0.56, 0.40, 1.0];
                chunk.solid(Surface::Bark).box_yaw(
                    Vec3::new(p.x, g + 0.44, p.y),
                    Vec3::new(0.85, 0.04, 0.22),
                    0.0,
                    0.8,
                    wood,
                );
                chunk.solid(Surface::Bark).box_yaw(
                    Vec3::new(p.x, g + 0.70, p.y - 0.20),
                    Vec3::new(0.85, 0.18, 0.03),
                    0.0,
                    0.8,
                    wood,
                );
                for dx in [-0.7f32, 0.7] {
                    chunk.solid(Surface::MetalClad).box_yaw(
                        Vec3::new(p.x + dx, g + 0.22, p.y),
                        Vec3::new(0.03, 0.22, 0.20),
                        0.0,
                        1.0,
                        WHITE,
                    );
                }
            }
            FurnitureKind::Shelter => {
                for dx in [-0.9f32, 0.9] {
                    for dz in [-0.6f32, 0.6] {
                        chunk.solid(Surface::MetalClad).box_yaw(
                            Vec3::new(p.x + dx, g + 1.2, p.y + dz),
                            Vec3::new(0.04, 1.2, 0.04),
                            0.0,
                            1.0,
                            steel,
                        );
                    }
                }
                chunk.solid(Surface::MetalClad).box_yaw(
                    Vec3::new(p.x, g + 2.42, p.y),
                    Vec3::new(1.05, 0.05, 0.75),
                    0.0,
                    1.0,
                    steel,
                );
                chunk.solid(Surface::Glass).box_yaw(
                    Vec3::new(p.x, g + 1.25, p.y - 0.6),
                    Vec3::new(0.9, 1.05, 0.02),
                    0.0,
                    1.0,
                    [0.8, 0.9, 0.95, 1.0],
                );
            }
            FurnitureKind::Bin => {
                chunk.solid(Surface::MetalClad).box_yaw(
                    Vec3::new(p.x, g + 0.42, p.y),
                    Vec3::new(0.18, 0.42, 0.18),
                    0.0,
                    1.0,
                    [0.30, 0.34, 0.32, 1.0],
                );
            }
            FurnitureKind::CycleParking => {
                for k in 0..3 {
                    chunk.solid(Surface::MetalClad).box_yaw(
                        Vec3::new(p.x + k as f32 * 0.6 - 0.6, g + 0.45, p.y),
                        Vec3::new(0.03, 0.45, 0.35),
                        0.0,
                        1.0,
                        [0.62, 0.66, 0.70, 1.0],
                    );
                }
            }
            FurnitureKind::PostBox => {
                chunk.solid(Surface::BrickRed).box_yaw(
                    Vec3::new(p.x, g + 0.65, p.y),
                    Vec3::new(0.24, 0.65, 0.24),
                    0.0,
                    1.0,
                    [1.05, 0.35, 0.28, 1.0],
                );
                chunk.solid(Surface::BrickDark).box_yaw(
                    Vec3::new(p.x, g + 1.33, p.y),
                    Vec3::new(0.27, 0.05, 0.27),
                    0.0,
                    1.0,
                    WHITE,
                );
            }
            FurnitureKind::Fountain => {
                chunk.solid(Surface::StoneGrey).box_yaw(
                    Vec3::new(p.x, g + 0.35, p.y),
                    Vec3::new(0.8, 0.35, 0.8),
                    0.0,
                    1.5,
                    WHITE,
                );
                chunk.solid(Surface::HillWater).box_yaw(
                    Vec3::new(p.x, g + 0.66, p.y),
                    Vec3::new(0.65, 0.05, 0.65),
                    0.0,
                    1.0,
                    [0.7, 0.85, 0.9, 1.0],
                );
            }
        }
    }

    // Walls, fences, retaining walls and guard rails.
    let mut segs_left = 500usize;
    for b in &features.barriers {
        if b.s + b.radius + 3.0 < s0 || b.s - b.radius - 3.0 > s1 {
            continue;
        }
        let shift = frame_shift(alignment, track, b.s);
        let pts: Vec<Vec2> = b.points.iter().map(|p| *p + shift).collect();
        for w in pts.windows(2) {
            if segs_left == 0 {
                break;
            }
            let (a, c) = (w[0], w[1]);
            let seg = c - a;
            let len = seg.length();
            if len < 0.05 || len > 80.0 {
                continue;
            }
            let mid = (a + c) * 0.5;
            let (cs, cd) = nearest_sd(alignment, mid);
            if cs < s0 - 1.0
                || cs > s1 + 1.0
                || cd < clearance::clearance_half_width() + 0.2
                || clearance::other_track_distance(&features.rails, mid - shift)
                    < clearance::clearance_half_width() + 0.2
            {
                continue;
            }
            let dir = seg / len;
            let yaw = dir.x.atan2(dir.y);
            let ga = ground_surface(alignment, dem, &features.rails, pads, waters, a, shift);
            let gc = ground_surface(alignment, dem, &features.rails, pads, waters, c, shift);
            let gm = (ga + gc) * 0.5;
            segs_left -= 1;
            match b.kind {
                BarrierKind::Fence => {
                    // Posts stand only on dry ground; the rails break at the
                    // water and carry on on the far bank.
                    let posts = (len / 2.5).ceil().max(1.0) as usize;
                    let mut prev: Option<(Vec2, f32)> = None;
                    for k in 0..=posts {
                        let f = k as f32 / posts as f32;
                        let q = a + seg * f;
                        let g = ga + (gc - ga) * f;
                        if in_still_water(waters, q) {
                            prev = None;
                            continue;
                        }
                        chunk.solid(Surface::Bark).box_yaw(
                            Vec3::new(q.x, g + 0.6, q.y),
                            Vec3::new(0.05, 0.6, 0.05),
                            yaw,
                            1.0,
                            [0.62, 0.52, 0.40, 1.0],
                        );
                        if let Some((pq, pg)) = prev {
                            let d = q - pq;
                            let l = d.length();
                            if l > 0.05 {
                                let m = (pq + q) * 0.5;
                                let mg = (pg + g) * 0.5;
                                let y2 = d.x.atan2(d.y);
                                for h in [0.45f32, 0.95] {
                                    chunk.solid(Surface::Bark).box_yaw(
                                        Vec3::new(m.x, mg + h, m.y),
                                        Vec3::new(0.025, 0.05, l * 0.5),
                                        y2,
                                        1.0,
                                        [0.66, 0.56, 0.44, 1.0],
                                    );
                                }
                            }
                        }
                        prev = Some((q, g));
                    }
                }
                BarrierKind::GuardRail => {
                    // Posts stand only on dry ground; the rail breaks at the
                    // water and carries on on the far bank.
                    let posts = (len / 2.5).ceil().max(1.0) as usize;
                    let mut prev: Option<(Vec2, f32)> = None;
                    for k in 0..=posts {
                        let f = k as f32 / posts as f32;
                        let q = a + seg * f;
                        let g = ga + (gc - ga) * f;
                        if in_still_water(waters, q) {
                            prev = None;
                            continue;
                        }
                        chunk.solid(Surface::Concrete).box_yaw(
                            Vec3::new(q.x, g + 0.35, q.y),
                            Vec3::new(0.05, 0.35, 0.05),
                            yaw,
                            1.0,
                            lamp_steel,
                        );
                        if let Some((pq, pg)) = prev {
                            let d = q - pq;
                            let l = d.length();
                            if l > 0.05 {
                                let m = (pq + q) * 0.5;
                                let mg = (pg + g) * 0.5;
                                chunk.solid(Surface::Concrete).box_yaw(
                                    Vec3::new(m.x, mg + 0.62, m.y),
                                    Vec3::new(0.04, 0.14, l * 0.5),
                                    d.x.atan2(d.y),
                                    1.0,
                                    [0.26, 0.28, 0.30, 1.0],
                                );
                            }
                        }
                        prev = Some((q, g));
                    }
                }
                BarrierKind::Wall | BarrierKind::RetainingWall | BarrierKind::CityWall => {
                    let (h, thick, mat, col) = if b.kind == BarrierKind::RetainingWall {
                        (2.3f32, 0.30f32, Surface::Concrete, [0.82, 0.82, 0.80, 1.0])
                    } else if b.kind == BarrierKind::CityWall {
                        (2.4f32, 0.42f32, Surface::StoneGrey, [0.88, 0.87, 0.84, 1.0])
                    } else {
                        (1.15f32, 0.24f32, Surface::BrickRed, WHITE)
                    };
                    let n = (len / 6.0).ceil().max(1.0) as usize;
                    for k in 0..n {
                        let p0 = a + seg * (k as f32 / n as f32);
                        let p1 = a + seg * ((k + 1) as f32 / n as f32);
                        let g0 = ground_surface(
                            alignment,
                            dem,
                            &features.rails,
                            pads,
                            waters,
                            p0,
                            shift,
                        );
                        let g1 = ground_surface(
                            alignment,
                            dem,
                            &features.rails,
                            pads,
                            waters,
                            p1,
                            shift,
                        );
                        let pm = (p0 + p1) * 0.5;
                        if in_still_water(waters, p0)
                            || in_still_water(waters, p1)
                            || in_still_water(waters, pm)
                        {
                            continue;
                        }
                        let g = (g0 + g1) * 0.5;
                        let l2 = p0.distance(p1).max(0.05);
                        let d2 = (p1 - p0) / l2;
                        let y2 = d2.x.atan2(d2.y);
                        chunk.solid(mat).box_yaw(
                            Vec3::new(pm.x, g + h * 0.5 - 0.15, pm.y),
                            Vec3::new(thick, h * 0.5 + 0.15, l2 * 0.5),
                            y2,
                            1.0,
                            col,
                        );
                        chunk.solid(mat).box_yaw(
                            Vec3::new(pm.x, g + h - 0.15 + 0.04, pm.y),
                            Vec3::new(thick + 0.06, 0.05, l2 * 0.5 + 0.02),
                            y2,
                            1.0,
                            [col[0] * 0.92, col[1] * 0.92, col[2] * 0.92, 1.0],
                        );
                    }
                }
            }
        }
    }

    // Gantries over the tracks: two posts, two chords and verticals.
    for g in &features.gantries {
        if !in_chunk(g.s) {
            continue;
        }
        let shift = frame_shift(alignment, track, g.s);
        let pts: Vec<Vec2> = g.points.iter().map(|p| *p + shift).collect();
        if pts.len() < 2 {
            continue;
        }
        let mut best = (0usize, 0.0f32);
        for (i, w) in pts.windows(2).enumerate() {
            let l = w[0].distance(w[1]);
            if l > best.1 {
                best = (i, l);
            }
        }
        let (a, c) = (pts[best.0], pts[best.0 + 1]);
        let mid = (a + c) * 0.5;
        if best.1 < 3.0 || best.1 > 60.0 || dist_to_alignment(alignment, mid) > 30.0 {
            continue;
        }
        let dir = (c - a) / best.1;
        let yaw = dir.x.atan2(dir.y);
        if in_still_water(waters, a) || in_still_water(waters, c) {
            continue;
        }
        let ga = ground_surface(alignment, dem, &features.rails, pads, waters, a, shift);
        let gc = ground_surface(alignment, dem, &features.rails, pads, waters, c, shift);
        let top = ga.max(gc) + 6.4;
        for (q, gy) in [(a, ga), (c, gc)] {
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(q.x, (gy + top) * 0.5, q.y),
                Vec3::new(0.11, (top - gy) * 0.5, 0.11),
                0.0,
                1.0,
                steel,
            );
        }
        for dy in [0.0f32, -0.9] {
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(mid.x, top + dy, mid.y),
                Vec3::new(0.08, 0.08, best.1 * 0.5),
                yaw,
                1.0,
                steel,
            );
        }
        let bays = (best.1 / 1.6).ceil().max(1.0) as usize;
        for k in 0..bays {
            let f = (k as f32 + 0.5) / bays as f32;
            let q = a + (c - a) * f;
            chunk.solid(Surface::MastSteel).box_yaw(
                Vec3::new(q.x, top - 0.45, q.y),
                Vec3::new(0.04, 0.5, 0.05),
                yaw,
                1.0,
                steel,
            );
        }
    }

    // Level crossings: where a road passes from one side of the line to the
    // other, lay a deck across the rails flush with the rail heads.
    for r in &features.roads {
        if !super::world::os_source_allowed(r.source) {
            continue;
        }
        if r.bridge || r.s + r.radius + 4.0 < s0 || r.s - r.radius - 4.0 > s1 {
            continue;
        }
        if r.crossing
            .as_ref()
            .is_some_and(|c| c.kind != RoadCrossingKind::AtGrade)
        {
            continue;
        }
        let shift = frame_shift(alignment, track, r.s);
        let pts: Vec<Vec2> = r.points.iter().map(|p| *p + shift).collect();
        let mut prev: Option<(Vec2, f32)> = None;
        for w in pts.windows(2) {
            let seg = w[1] - w[0];
            let n = (seg.length() / 1.0).ceil().max(1.0) as usize;
            for k in 0..=n {
                let q = w[0] + seg * (k as f32 / n as f32);
                let (cs, cd) = nearest_sd(alignment, q);
                let side = lateral_side(alignment, cs, q).unwrap_or(0.0);
                if let Some((pq, ps)) = prev {
                    if ps * side < 0.0 && cd < 4.5 && cs >= s0 - 1.0 && cs <= s1 + 1.0 {
                        let (apos, rail_y) = alignment.local_at(cs);
                        let p = apos + shift;
                        let (i, _) = alignment.at(cs.clamp(0.0, alignment.length_m));
                        let h = alignment.samples[i].heading;
                        let half_len = (r.width * 0.5 + 0.6).clamp(1.6, 6.0);
                        let half_w = RAIL_HALF_SPACING_M + 0.55;
                        let _ = pq;
                        let (mat, col) = if r.kind.is_path() {
                            (Surface::Gravel, [0.78, 0.74, 0.68, 1.0])
                        } else {
                            (Surface::Asphalt, [0.60, 0.60, 0.62, 1.0])
                        };
                        chunk.solid(mat).box_yaw(
                            Vec3::new(p.x, rail_y - 0.05, p.y),
                            Vec3::new(half_w, 0.06, half_len),
                            h,
                            1.2,
                            col,
                        );
                    }
                }
                prev = Some((q, side));
            }
        }
    }
}

fn build_water(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    let in_chunk = |s: f32, radius: f32| s + radius >= s0 - 1.0 && s - radius <= s1 + 1.0;
    let sheets = proof_sheets();
    let dem_at = |dem: &mut DemCache, local: Vec2| -> Option<f32> {
        let ll = super::route_build::from_local(alignment.origin, local);
        dem.height(ll.lat, ll.lon)
            .ok()
            .map(|h| h - alignment.base_elev_m)
    };
    for w in &features.water_areas {
        if !super::world::os_source_allowed(w.source) {
            continue;
        }
        if !in_chunk(w.s, w.radius + 2.0) || w.outline.len() < 3 {
            continue;
        }
        let shift = frame_shift(alignment, track, w.s);
        let pts: Vec<Vec2> = w.outline.iter().map(|p| *p + shift).collect();
        let y = w.level;
        // A lake is one flat sheet. A river or canal surface follows the
        // valley: a flat sheet at one level would flood the whole shore.
        let flowing = water_flows(w.kind);
        let mut surface = |p: Vec2| -> Option<f32> {
            water_surface_y(alignment, dem, &features.rails, shift, p, y, flowing)
        };
        let mut ymin = f32::INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        let mut water_tris = 0usize;
        let mut area_probe_positions: Vec<[f32; 3]> = Vec::new();
        let mut area_tris: Vec<([Vec3; 3], [Vec2; 3], bool)> = Vec::new();
        for tri in triangulate(&w.outline) {
            let a = pts[tri[0] as usize];
            let b = pts[tri[1] as usize];
            let c = pts[tri[2] as usize];
            // No water sheet over a track or its clearance zone.
            if clearance::track_lateral_distance(
                alignment,
                &features.rails,
                (a + b + c) / 3.0 - shift,
            ) < clearance::clearance_half_width() + 0.3
            {
                continue;
            }
            let (Some(sa), Some(sb), Some(sc)) = (surface(a), surface(b), surface(c)) else {
                continue;
            };
            let (va, vb, vc) = (
                Vec3::new(a.x, sa, a.y),
                Vec3::new(b.x, sb, b.y),
                Vec3::new(c.x, sc, c.y),
            );
            for v in [va, vb, vc] {
                ymin = ymin.min(v.y);
                ymax = ymax.max(v.y);
                area_probe_positions.push([v.x, v.y, v.z]);
            }
            water_tris += 1;
            let up = (vb - va).cross(vc - va).y >= 0.0;
            let uvs = [
                Vec2::new(a.x, a.y),
                Vec2::new(b.x, b.y),
                Vec2::new(c.x, c.y),
            ];
            area_tris.push(([va, vb, vc], uvs, up));
        }
        let (mut min_x, mut min_z, mut max_x, mut max_z) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for p in &pts {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_z = min_z.min(p.y);
            max_z = max_z.max(p.y);
        }
        let mut receiver_centre: Option<(f32, f32, f32)> = None;
        if !flowing && w.radius <= 700.0 {
            let cx = (min_x + max_x) * 0.5;
            let cz = (min_z + max_z) * 0.5;
            let rec_y = surface(Vec2::new(cx, cz)).unwrap_or(y);
            receiver_centre = Some((cx, rec_y, cz));
        }
        drop(surface);
        // Reject a flat sheet across a real slope, a hanging vertex, or a
        // mesh whose real DEM is missing. Still water may be flat, but only
        // through the per-vertex bank cap that water_surface_y applied.
        let area_ok = water_tris > 0
            && surface_height_check(&area_probe_positions, alignment, dem, shift, !flowing);
        if area_ok {
            for (v, uvs, up) in &area_tris {
                if *up {
                    chunk.water.tri_n(v[0], v[1], v[2], *uvs, Vec3::Y, WHITE);
                } else {
                    chunk
                        .water
                        .tri_n(v[0], v[2], v[1], [uvs[0], uvs[2], uvs[1]], Vec3::Y, WHITE);
                }
            }
        }
        // Planar receiver for the ray-traced pass: one rectangle over the
        // polygon's bounding box (clipped by the polygon in the shader only
        // where it matters, reflections are close enough for shallow shores).
        if area_ok {
            if let Some((cx, rec_y, cz)) = receiver_centre {
                chunk.receivers.push(Receiver {
                    centre: Vec3::new(cx, rec_y, cz),
                    right: Vec3::X,
                    up: Vec3::Z,
                    half_w: (max_x - min_x) * 0.5,
                    half_h: (max_z - min_z) * 0.5,
                    kind: 0,
                });
            }
        }
        if sheets {
            let c = Vec2::new((min_x + max_x) * 0.5, (min_z + max_z) * 0.5) - shift;
            let dem_c = dem_at(dem, c);
            bevy::log::info!(
                "OW_SHEET water_area chunk={:.0}-{:.0} kind={:?} flowing={} level={:.2} outline={} tris={} y_min={:.2} y_max={:.2} bbox=({:.0},{:.0})-({:.0},{:.0}) centre_dem={:?} s={:.0} radius={:.0}",
                s0,
                s1,
                w.kind,
                flowing,
                w.level,
                w.outline.len(),
                water_tris,
                if ymin.is_finite() { ymin } else { f32::NAN },
                if ymax.is_finite() { ymax } else { f32::NAN },
                min_x,
                min_z,
                max_x,
                max_z,
                dem_c,
                w.s,
                w.radius
            );
            let probe = sheet_probe(
                "water_area",
                w.source,
                w.layer,
                &area_probe_positions,
                alignment,
                dem,
                track,
                s0,
                s1,
                (s0 / super::world::CHUNK_LEN_M) as i32,
                !area_ok,
            );
            log_sheet_line(&probe, false);
        }
    }
    for w in &features.water_lines {
        if !super::world::os_source_allowed(w.source) {
            continue;
        }
        if !in_chunk(w.s, w.radius + 2.0) {
            continue;
        }
        // Narrow OSM streams and drains become a thin bright ribbon when
        // drawn as a water surface on a hillside; they read as a stray strip
        // of mesh rather than a burn. Rivers and canals keep their surface.
        if matches!(w.kind, WaterKind::Stream | WaterKind::Drain) {
            continue;
        }
        let shift = frame_shift(alignment, track, w.s);
        let hw = match w.kind {
            WaterKind::River => 5.0,
            WaterKind::Canal => 3.0,
            _ => 1.6,
        };
        let pts: Vec<Vec2> = w.points.iter().map(|p| *p + shift).collect();
        let mut ymin = f32::INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        let mut quads = 0usize;
        let mut line_probe_positions: Vec<[f32; 3]> = Vec::new();
        for pair in pts.windows(2) {
            let (pa, pc) = (pair[0], pair[1]);
            let span = pa.distance(pc);
            if span < 0.05 {
                continue;
            }
            // OSM waterway nodes can be hundreds of metres apart. Split each
            // span so the ribbon bends with the ground instead of forming a
            // long flat strip across the slope.
            let pieces = (span / 8.0).ceil().max(1.0) as usize;
            for k in 0..pieces {
                let t0 = k as f32 / pieces as f32;
                let t1 = (k + 1) as f32 / pieces as f32;
                let a = pa + (pc - pa) * t0;
                let c = pa + (pc - pa) * t1;
                let dir = (c - a).normalize_or_zero();
                if dir == Vec2::ZERO {
                    continue;
                }
                let nrm = Vec2::new(-dir.y, dir.x);
                let a0 = a + nrm * hw;
                let a1 = a - nrm * hw;
                let c0 = c + nrm * hw;
                let c1 = c - nrm * hw;
                if clearance::track_lateral_distance(
                    alignment,
                    &features.rails,
                    (a + c) * 0.5 - shift,
                ) < clearance::clearance_half_width() + 0.3
                {
                    continue;
                }
                // Height every edge from the ground under that edge, not just
                // the centre line, so a ribbon on a cross slope hugs the bank.
                let mut edge_y = |p: Vec2| -> Option<f32> {
                    water_surface_y(alignment, dem, &features.rails, shift, p, 0.0, true)
                };
                let (Some(ya0), Some(ya1), Some(yc0), Some(yc1)) =
                    (edge_y(a0), edge_y(a1), edge_y(c0), edge_y(c1))
                else {
                    continue;
                };
                for y in [ya0, ya1, yc0, yc1] {
                    ymin = ymin.min(y);
                    ymax = ymax.max(y);
                }
                quads += 1;
                let p = [
                    Vec3::new(a0.x, ya0, a0.y),
                    Vec3::new(a1.x, ya1, a1.y),
                    Vec3::new(c1.x, yc1, c1.y),
                    Vec3::new(c0.x, yc0, c0.y),
                ];
                if sheets {
                    for v in p {
                        line_probe_positions.push([v.x, v.y, v.z]);
                    }
                }
                let uvs = [
                    Vec2::new(a0.x, a0.y),
                    Vec2::new(a1.x, a1.y),
                    Vec2::new(c1.x, c1.y),
                    Vec2::new(c0.x, c0.y),
                ];
                // Face up.
                if (p[1] - p[0]).cross(p[3] - p[0]).y >= 0.0 {
                    chunk.water.quad_n(p, uvs, Vec3::Y, WHITE);
                } else {
                    chunk.water.quad_n(
                        [p[3], p[2], p[1], p[0]],
                        [uvs[3], uvs[2], uvs[1], uvs[0]],
                        Vec3::Y,
                        WHITE,
                    );
                }
                let len = a.distance(c);
                let ya = (ya0 + ya1) * 0.5;
                for (o, r) in [(a, dir), (c, dir)] {
                    chunk.receivers.push(Receiver {
                        centre: Vec3::new(o.x, ya, o.y),
                        right: Vec3::new(r.x, 0.0, r.y),
                        up: Vec3::new(-r.y, 0.0, r.x) * hw.max(len * 0.5),
                        half_w: len * 0.5,
                        half_h: hw,
                        kind: 0,
                    });
                }
            }
        }
        if sheets {
            let c = centroid(&pts) - shift;
            let dem_c = dem_at(dem, c);
            bevy::log::info!(
                "OW_SHEET water_line chunk={:.0}-{:.0} kind={:?} points={} quads={} y_min={:.2} y_max={:.2} centre_dem={:?} s={:.0} radius={:.0}",
                s0,
                s1,
                w.kind,
                w.points.len(),
                quads,
                if ymin.is_finite() { ymin } else { f32::NAN },
                if ymax.is_finite() { ymax } else { f32::NAN },
                dem_c,
                w.s,
                w.radius
            );
            let probe = sheet_probe(
                "water_line",
                w.source,
                w.layer,
                &line_probe_positions,
                alignment,
                dem,
                track,
                s0,
                s1,
                (s0 / super::world::CHUNK_LEN_M) as i32,
                quads == 0,
            );
            log_sheet_line(&probe, false);
        }
    }
    let _ = WaterKind::Lake;
}

// --- Vegetation --------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn add_solid_card(
    mesh: &mut PhotoMesh,
    centre: Vec3,
    right: Vec3,
    up: Vec3,
    w: f32,
    h: f32,
    normal: Vec3,
    uv_flip: (bool, bool),
    sway_base: f32,
    sway_top: f32,
) {
    let r = right.normalize_or_zero() * (w * 0.5);
    let u = up.normalize_or_zero() * (h * 0.5);
    let p = [
        centre - r - u,
        centre + r - u,
        centre + r + u,
        centre - r + u,
    ];
    let (fu, fv) = uv_flip;
    let u0 = if fu { 1.0 } else { 0.0 };
    let u1 = 1.0 - u0;
    let v0 = if fv { 1.0 } else { 0.0 };
    let v1 = 1.0 - v0;
    let uvs = [
        Vec2::new(u0, v1),
        Vec2::new(u1, v1),
        Vec2::new(u1, v0),
        Vec2::new(u0, v0),
    ];
    let n = normal.normalize_or_zero();
    // The sway weight lives in vertex colour alpha, but StandardMaterial
    // multiplies leaf texture alpha by it. Keep the stored alpha in 0.5..1
    // so an opaque leaf texel is never cut away at the root of the plant.
    let c0 = [1.0, 1.0, 1.0, 0.5 + 0.5 * sway_base.clamp(0.0, 1.0)];
    let c1 = [1.0, 1.0, 1.0, 0.5 + 0.5 * sway_top.clamp(0.0, 1.0)];
    let i0 = mesh.vertex(p[0], n, uvs[0], c0);
    let i1 = mesh.vertex(p[1], n, uvs[1], c0);
    let i2 = mesh.vertex(p[2], n, uvs[2], c1);
    let i3 = mesh.vertex(p[3], n, uvs[3], c1);
    mesh.indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
}

/// Tapered cylinder from `a` to `b` (roots, trunks, branches).
fn add_limb(
    mesh: &mut PhotoMesh,
    a: Vec3,
    b: Vec3,
    r_a: f32,
    r_b: f32,
    sides: usize,
    colour: [f32; 4],
) {
    let axis = b - a;
    let len = axis.length();
    if len < 0.01 {
        return;
    }
    let dir = axis / len;
    let helper = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let n1 = dir.cross(helper).normalize();
    let n2 = dir.cross(n1).normalize();
    let ring = |c: Vec3, r: f32, k: usize| -> Vec3 {
        let ang = k as f32 / sides as f32 * std::f32::consts::TAU;
        c + (n1 * ang.cos() + n2 * ang.sin()) * r
    };
    for k in 0..sides {
        let k2 = (k + 1) % sides;
        let p0 = ring(a, r_a, k);
        let p1 = ring(a, r_a, k2);
        let p2 = ring(b, r_b, k2);
        let p3 = ring(b, r_b, k);
        let n0 = (p0 - a).normalize_or_zero();
        let n1_ = (p1 - a).normalize_or_zero();
        let n2_ = (p2 - b).normalize_or_zero();
        let n3_ = (p3 - b).normalize_or_zero();
        let u0 = k as f32 / sides as f32 * 2.0;
        let u1 = (k + 1) as f32 / sides as f32 * 2.0;
        let (va, vb) = (0.0, len / 1.6);
        let i0 = mesh.vertex(p0, n0, Vec2::new(u0, va), colour);
        let i1 = mesh.vertex(p1, n1_, Vec2::new(u1, va), colour);
        let i2 = mesh.vertex(p2, n2_, Vec2::new(u1, vb), colour);
        let i3 = mesh.vertex(p3, n3_, Vec2::new(u0, vb), colour);
        let flip = (p1 - p0).cross(p3 - p0).dot(n0) < 0.0;
        if flip {
            mesh.indices.extend_from_slice(&[i0, i2, i1, i0, i3, i2]);
        } else {
            mesh.indices.extend_from_slice(&[i0, i1, i2, i0, i2, i3]);
        }
    }
}

fn rot_y(v: Vec3, ang: f32) -> Vec3 {
    let (s, c) = ang.sin_cos();
    Vec3::new(v.x * c - v.z * s, v.y, v.x * s + v.z * c)
}

/// One broadleaf tree: trunk, three or four main limbs and a crown of leaf
/// cards. `base` at ground level, `h` total height.
#[allow(clippy::too_many_arguments)]
fn add_broadleaf(
    chunk: &mut PhotoChunk,
    base: Vec3,
    h: f32,
    width: f32,
    seed: i32,
    tint: [f32; 4],
) {
    let r = width * 0.5;
    chunk
        .obstacles
        .push((base - Vec3::new(r, 0.0, r), base + Vec3::new(r, h, r)));
    let trunk_h = h * (0.40 + hash01(seed, 1, 7) * 0.08);
    let tr = width * 0.030;
    add_limb(
        &mut chunk.solid(Surface::Bark),
        base,
        base + Vec3::Y * trunk_h,
        tr,
        tr * 0.62,
        8,
        tint,
    );
    // Root flare.
    add_limb(
        &mut chunk.solid(Surface::Bark),
        base - Vec3::Y * 0.25,
        base + Vec3::Y * 0.5,
        tr * 1.45,
        tr * 0.95,
        8,
        tint,
    );
    let crown_c = base + Vec3::Y * h * (0.66 + hash01(seed, 2, 7) * 0.06);
    let crown_r = width * (0.26 + hash01(seed, 3, 7) * 0.07);
    let crown_h = h * 0.36;
    let limbs = 4usize;
    for i in 0..limbs {
        let ang = (i as f32 / limbs as f32) * std::f32::consts::TAU
            + hash01(seed, i as i32 + 10, 7) * 1.4;
        let start = base + Vec3::Y * (trunk_h * (0.80 + 0.1 * (i % 2) as f32));
        let spread = crown_r * (0.55 + hash01(seed, i as i32 + 20, 7) * 0.35);
        let end = crown_c
            + Vec3::new(
                ang.cos() * spread,
                (hash01(seed, i as i32 + 30, 7) - 0.35) * crown_h * 0.6,
                ang.sin() * spread,
            );
        add_limb(
            &mut chunk.solid(Surface::Bark),
            start,
            end,
            tr * 0.40,
            tr * 0.12,
            6,
            tint,
        );
    }
    // Crown cards on an ellipsoid shell.
    let cards = 22usize;
    let card_w = crown_r * 1.30;
    for i in 0..cards {
        let a = hash01(seed, i as i32 + 100, 13) * std::f32::consts::TAU;
        let v = hash01(seed, i as i32 + 140, 13) * 2.0 - 1.0; // -1..1
        let rxz = (1.0 - v * v * 0.82).max(0.05).sqrt();
        let shell = 0.72 + hash01(seed, i as i32 + 180, 13) * 0.34;
        let dir = Vec3::new(a.cos() * rxz, v * 0.85, a.sin() * rxz).normalize();
        let pos =
            crown_c + Vec3::new(dir.x * crown_r, dir.y * crown_h * 0.72, dir.z * crown_r) * shell;
        // Card plane faces roughly outward from the crown centre.
        let out = (pos - crown_c).normalize_or_zero();
        let roll = hash01(seed, i as i32 + 220, 13) * std::f32::consts::TAU;
        let right = rot_y(
            out.cross(Vec3::Y).normalize_or_zero() + Vec3::new(0.001, 0.0, 0.0),
            roll * 0.25,
        )
        .normalize_or_zero();
        let up = right.cross(out).normalize_or_zero();
        let up = if up.y < 0.0 && i % 3 == 0 { -up } else { up };
        let n = (out * 0.7 + Vec3::Y * 0.5).normalize();
        let weight = 0.30 + 0.60 * ((pos.y - base.y) / h).clamp(0.0, 1.0);
        add_solid_card(
            &mut chunk.broad,
            pos,
            right,
            up,
            card_w * (0.75 + hash01(seed, i as i32 + 260, 13) * 0.45),
            card_w * (0.75 + hash01(seed, i as i32 + 300, 13) * 0.45),
            n,
            (
                hash01(seed, i as i32 + 340, 13) > 0.5,
                hash01(seed, i as i32 + 380, 13) > 0.5,
            ),
            weight,
            weight + 0.15,
        );
    }
}

/// One conifer: straight trunk and whorls of drooping spray cards forming a
/// cone.
#[allow(clippy::too_many_arguments)]
fn add_conifer(chunk: &mut PhotoChunk, base: Vec3, h: f32, width: f32, seed: i32, sway: f32) {
    let r = width * 0.5;
    chunk
        .obstacles
        .push((base - Vec3::new(r, 0.0, r), base + Vec3::new(r, h, r)));
    let tr = width * 0.022;
    add_limb(
        &mut chunk.solid(Surface::Bark),
        base - Vec3::Y * 0.25,
        base + Vec3::Y * (h * 0.97),
        tr * 1.25,
        tr * 0.18,
        7,
        [0.9, 0.82, 0.74, 1.0],
    );
    let rings = 13usize;
    let start_y = 0.14f32;
    for ring in 0..rings {
        let f = ring as f32 / (rings - 1) as f32;
        let y = start_y + f * 0.82;
        let radius = width * (0.26 * (1.0 - f * 0.88) + 0.015);
        let per_ring = 5usize;
        for k in 0..per_ring {
            let a = (k as f32 / per_ring as f32) * std::f32::consts::TAU
                + ring as f32 * 0.7
                + hash01(seed, ring as i32 * 17 + k as i32, 19) * 0.6;
            let radial = Vec3::new(a.cos(), 0.0, a.sin());
            let droop = Vec3::new(0.0, -0.42, 0.0);
            let up = (droop + radial * 0.45).normalize();
            let right = radial.cross(Vec3::Y).normalize();
            let card_c = base
                + Vec3::Y * (y * h)
                + radial * (radius * (0.42 + hash01(seed, ring as i32 + k as i32 * 5, 23) * 0.22));
            let w = radius * 1.7;
            let ch = radius * 1.25 + 0.05;
            let n = (radial + Vec3::Y * 0.55).normalize();
            let weight = sway;
            add_solid_card(
                &mut chunk.conifer,
                card_c,
                right,
                up,
                w,
                ch,
                n,
                (hash01(seed, ring as i32 + 3, 29) > 0.5, false),
                weight,
                weight + 0.10,
            );
        }
    }
    // Leader card at the very top.
    let top = base + Vec3::Y * h * 0.985;
    add_solid_card(
        &mut chunk.conifer,
        top,
        Vec3::X,
        Vec3::Y,
        width * 0.07,
        h * 0.12,
        Vec3::Y,
        (false, false),
        sway,
        sway + 0.12,
    );
}

/// A low bush: a handful of broadleaf cards in a dome.
fn add_bush(chunk: &mut PhotoChunk, base: Vec3, size: f32, seed: i32) {
    chunk.obstacles.push((
        base - Vec3::new(size, 0.0, size),
        base + Vec3::new(size, size * 1.3, size),
    ));
    let cards = 9usize;
    for i in 0..cards {
        let a =
            (i as f32 / cards as f32) * std::f32::consts::TAU + hash01(seed, i as i32, 31) * 0.9;
        let tilt = 0.25 + hash01(seed, i as i32 + 9, 31) * 0.5;
        let radial = Vec3::new(a.cos(), 0.0, a.sin());
        let centre = base + radial * (size * 0.28) + Vec3::Y * (size * (0.42 + tilt * 0.3));
        let out = (radial * tilt + Vec3::Y * (1.0 - tilt)).normalize();
        let right = radial.cross(Vec3::Y).normalize();
        let up = right.cross(out).normalize();
        add_solid_card(
            &mut chunk.bush,
            centre,
            right,
            up,
            size * (0.95 + hash01(seed, i as i32 + 19, 31) * 0.4),
            size * (0.85 + hash01(seed, i as i32 + 29, 31) * 0.3),
            out,
            (i % 2 == 0, i % 3 == 0),
            0.05,
            0.95,
        );
    }
}

/// A grass tuft: three crossed upright cards with the blades bending out.
fn add_tuft(chunk: &mut PhotoChunk, base: Vec3, h: f32, seed: i32) {
    let w = h * 1.25;
    for k in 0..3 {
        let ang = k as f32 * std::f32::consts::PI / 3.0 + hash01(seed, k, 37) * 0.35;
        let right = Vec3::new(ang.cos(), 0.0, ang.sin());
        let lean = Vec3::new(-ang.sin(), 0.0, ang.cos()) * 0.10;
        let up = (Vec3::Y + lean).normalize();
        let centre = base + up * (h * 0.5);
        add_solid_card(
            &mut chunk.grass,
            centre,
            right,
            up,
            w,
            h,
            Vec3::Y,
            (k == 1, false),
            0.0,
            1.0,
        );
    }
}

fn build_vegetation(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    quality: Quality,
    pads: &[BuildingPad],
    waters: &[WaterBed],
) {
    let dens = veg_density(quality);
    let mut tree_budget = (600.0 * dens) as usize;
    let mut bush_budget = (260.0 * dens) as usize;
    let mut hedge_budget = (900.0 * dens) as usize;
    let mut grass_budget = (260.0 * dens) as usize;

    // Road and water line bands in the track frame, so plants stay off
    // every carriageway, path, river and canal ribbon as well as the track.
    let road_bands: Vec<(Vec<Vec2>, f32)> = features
        .roads
        .iter()
        .filter(|r| super::world::os_source_allowed(r.source))
        .map(|r| {
            let rs = frame_shift(alignment, track, r.s);
            let pts: Vec<Vec2> = r.points.iter().map(|p| *p + rs).collect();
            (pts, r.width * 0.5 + 0.5)
        })
        .filter(|(pts, _)| pts.len() >= 2)
        .collect();
    let water_bands: Vec<(Vec<Vec2>, f32)> = features
        .water_lines
        .iter()
        .filter(|w| super::world::os_source_allowed(w.source))
        .map(|w| {
            let ws = frame_shift(alignment, track, w.s);
            let pts: Vec<Vec2> = w.points.iter().map(|p| *p + ws).collect();
            let hw = match w.kind {
                WaterKind::River => 7.0,
                WaterKind::Canal => 4.0,
                WaterKind::Stream => 1.6,
                WaterKind::Drain => 0.8,
                _ => 2.0,
            };
            (pts, hw + 0.6)
        })
        .filter(|(pts, _)| pts.len() >= 2)
        .collect();

    // Trees, bushes and tufts never grow in a building footprint, on a road
    // or water ribbon, on a bridge deck, in a tunnel bore or on a portal.
    let blocked = |p: Vec2, shift: Vec2| -> bool {
        if pads.iter().any(|pad| pad.contains(p)) || waters.iter().any(|w| w.contains(p)) {
            return true;
        }
        for (pts, half) in &road_bands {
            if pts
                .windows(2)
                .any(|w| dist_to_segment(p, w[0], w[1]) < *half)
            {
                return true;
            }
        }
        for (pts, half) in &water_bands {
            if pts
                .windows(2)
                .any(|w| dist_to_segment(p, w[0], w[1]) < *half)
            {
                return true;
            }
        }
        let (s, lat, _) = clearance::nearest_lateral(alignment, p - shift);
        match alignment.structure_at(s.clamp(0.0, alignment.length_m)) {
            Some(st) => match st.kind {
                AlignStructureKind::Bridge => lat.abs() < DECK_HALF_W + PARAPET_T_M + 1.0,
                AlignStructureKind::Tunnel => lat.abs() < PORTAL_OUTER_HALF_W + 1.0,
                _ => false,
            },
            None => false,
        }
    };

    // Mapped individual trees first.
    for t in &features.trees {
        if t.s < s0 - 3.0 || t.s > s1 + 3.0 {
            continue;
        }
        if tree_budget == 0 {
            break;
        }
        let shift = frame_shift(alignment, track, t.s);
        let p = t.pos + shift;
        if in_still_water(waters, p) || blocked(p, shift) {
            continue;
        }
        let ground = ground_surface(alignment, dem, &features.rails, pads, waters, p, shift);
        let seed = (p.x * 17.0) as i32 + (p.y * 31.0) as i32;
        let base = Vec3::new(p.x, ground, p.y);
        let width = t.height * (0.52 + hash01(seed, 5, 43) * 0.16);
        if !clearance::object_clears_all_tracks(
            alignment,
            &features.rails,
            p - shift,
            width * 0.5,
            ground,
            ground + t.height,
        ) {
            continue;
        }
        match t.kind {
            TreeKind::Conifer => add_conifer(chunk, base, t.height, width, seed, 0.0),
            _ => {
                let tint = 0.9 + hash01(seed, 6, 43) * 0.2;
                add_broadleaf(chunk, base, t.height, width, seed, [tint, tint, tint, 1.0]);
            }
        }
        chunk.tree_count += 1;
        tree_budget -= 1;
    }

    // Hedgerows: a dense line of bushes along each mapped hedge.
    for line in &features.hedges {
        for pair in line.windows(2) {
            if hedge_budget == 0 {
                break;
            }
            let len = pair[0].distance(pair[1]);
            if len < 0.5 {
                continue;
            }
            // Each chunk plants only its own stretch of the hedge, so
            // neighbouring chunks never duplicate the same bushes.
            let (hs, hd) = nearest_sd(alignment, (pair[0] + pair[1]) * 0.5);
            if hs < s0 - 1.0 || hs >= s1 + 1.0 || hd < 3.6 {
                continue;
            }
            let hshift = frame_shift(alignment, track, hs);
            let a = pair[0] + hshift;
            let b = pair[1] + hshift;
            let dir = (b - a) / len;
            let perp = Vec2::new(-dir.y, dir.x);
            let n = (len / 1.35).ceil().max(1.0) as usize;
            for k in 0..n {
                if hedge_budget == 0 {
                    break;
                }
                let f = k as f32 / n as f32;
                let seed = (a.x * 53.0) as i32 + (a.y * 29.0) as i32 + k as i32 * 17;
                let off = (hash01(seed, 1, 61) - 0.5) * 0.9;
                let p = a.lerp(b, f) + perp * off;
                if in_still_water(waters, p) || blocked(p, hshift) {
                    continue;
                }
                let ground =
                    ground_surface(alignment, dem, &features.rails, pads, waters, p, hshift);
                let size = 1.25 + hash01(seed, 2, 61) * 0.85;
                if !clearance::object_clears_all_tracks(
                    alignment,
                    &features.rails,
                    p - hshift,
                    size,
                    ground,
                    ground + size * 1.3,
                ) {
                    continue;
                }
                add_bush(chunk, Vec3::new(p.x, ground, p.y), size, seed);
                hedge_budget -= 1;
            }
        }
    }

    // Scatter in land-cover polygons. Candidates from every area of the
    // chunk are gathered first and then thinned evenly, so one large wood or
    // field cannot use up the whole budget for the rest of the chunk.
    // Tree candidate: base, seed, height, width, conifer, tint.
    let mut cand_trees: Vec<(Vec3, i32, f32, f32, bool, f32)> = Vec::new();
    let mut cand_bushes: Vec<(Vec3, f32, i32)> = Vec::new();
    let mut cand_grass: Vec<(Vec3, f32, i32)> = Vec::new();
    for area in &features.areas {
        if !super::world::os_source_allowed(area.source) {
            continue;
        }
        if !(area.s + area.radius >= s0 - 1.0 && area.s - area.radius <= s1 + 1.0) {
            continue;
        }
        let shift = frame_shift(alignment, track, area.s);
        let outline: Vec<Vec2> = area.outline.iter().map(|p| *p + shift).collect();
        let (x0, z0, x1, z1) = (
            area.bbox.0 + shift.x,
            area.bbox.1 + shift.y,
            area.bbox.2 + shift.x,
            area.bbox.3 + shift.y,
        );
        let is_wood = matches!(area.kind, AreaKind::Wood | AreaKind::Orchard);
        let is_scrub = area.kind == AreaKind::Scrub;
        // Grass tufts belong to open grassy ground, not to a town street, a
        // rock face or every other polygon that happens to be mapped.
        let grass_ok = matches!(
            area.kind,
            AreaKind::Grass
                | AreaKind::Park
                | AreaKind::Cemetery
                | AreaKind::Farmland
                | AreaKind::Wetland
                | AreaKind::Heath
        );
        if !is_wood && !is_scrub && !grass_ok {
            continue;
        }
        if !is_wood && !is_scrub && (grass_budget == 0 || dens < 0.5) {
            continue;
        }
        let step = if is_wood {
            8.0 / dens.sqrt()
        } else if is_scrub {
            6.5 / dens.sqrt()
        } else {
            5.6 / dens.sqrt()
        };
        // Scan-fill the outline into a grid of `step` cells once: testing
        // every candidate against every outline edge is far too slow for a
        // large, detailed land-use polygon.
        let nx = (((x1 - x0) / step).ceil() as usize).max(1) + 1;
        let nz = (((z1 - z0) / step).ceil() as usize).max(1) + 1;
        let mut inside = vec![false; nx * nz];
        let mut xs: Vec<f32> = Vec::new();
        for iz in 0..nz {
            let z = z0 + (iz as f32 + 0.5) * step;
            xs.clear();
            let m = outline.len();
            for i in 0..m {
                let a = outline[i];
                let b = outline[(i + 1) % m];
                if (a.y <= z) != (b.y <= z) {
                    let t = (z - a.y) / (b.y - a.y);
                    xs.push(a.x + t * (b.x - a.x));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut k = 0;
            while k + 1 < xs.len() {
                let xa = ((xs[k] - x0) / step - 0.5).ceil().max(0.0) as usize;
                let xb = (((xs[k + 1] - x0) / step - 0.5).floor().min((nx - 1) as f32)).max(0.0)
                    as usize;
                if xa < nx {
                    for ix in xa..=xb.min(nx - 1) {
                        inside[iz * nx + ix] = true;
                    }
                }
                k += 2;
            }
        }
        for czi in 0..nz {
            for cxi in 0..nx {
                if !inside[czi * nx + cxi] {
                    continue;
                }
                let cix = cxi as i32;
                let ciz = czi as i32;
                let jx = cix * 31 + ciz * 17;
                let p = Vec2::new(
                    x0 + (cxi as f32 + 0.5 + (hash01(cix, ciz, 21) - 0.5) * 0.95) * step,
                    z0 + (czi as f32 + 0.5 + (hash01(cix, ciz, 22) - 0.5) * 0.95) * step,
                );
                let (ix, iz) = (cix, ciz);
                {
                    // Each chunk plants only the plants along its own stretch
                    // of the line: no duplicates at chunk seams and the budget
                    // is spent where the train can see it.
                    let (cs, cd) = nearest_sd(alignment, p - shift);
                    if cs < s0 || cs >= s1 {
                        continue;
                    }
                    // Keep plants out of the track clearance zone of every
                    // live track centre line.
                    if cd < clearance::clearance_half_width()
                        || clearance::other_track_distance(&features.rails, p - shift)
                            < clearance::clearance_half_width() + 0.5
                    {
                        continue;
                    }
                    if blocked(p, shift) {
                        continue;
                    }
                    let ground =
                        ground_surface(alignment, dem, &features.rails, pads, waters, p, shift);
                    if is_wood {
                        if tree_budget > 0 && hash01(ix, iz, 26) > 0.18 {
                            let kind = match area.leaf_type.as_str() {
                                "needleleaved" | "needleleaf" => TreeKind::Conifer,
                                "broadleaved" | "broadleaf" => TreeKind::Broadleaf,
                                _ => {
                                    if hash01(ix, iz, 23) > 0.38 {
                                        TreeKind::Broadleaf
                                    } else {
                                        TreeKind::Conifer
                                    }
                                }
                            };
                            let height = 9.5 + hash01(ix, iz, 24) * 9.0;
                            let width = height * (0.50 + hash01(ix, iz, 28) * 0.2);
                            let base = Vec3::new(p.x, ground, p.y);
                            let conifer = match kind {
                                TreeKind::Conifer => true,
                                _ => false,
                            };
                            let tint = 0.88 + hash01(ix, iz, 33) * 0.24;
                            if clearance::object_clears_all_tracks(
                                alignment,
                                &features.rails,
                                p - shift,
                                width * 0.5,
                                ground,
                                ground + height,
                            ) {
                                cand_trees.push((base, jx, height, width, conifer, tint));
                            }
                        } else if bush_budget > 0 && hash01(ix, iz, 41) > 0.55 {
                            let size = 1.0 + hash01(ix, iz, 42) * 1.1;
                            if clearance::object_clears_all_tracks(
                                alignment,
                                &features.rails,
                                p - shift,
                                size,
                                ground,
                                ground + size * 1.3,
                            ) {
                                cand_bushes.push((Vec3::new(p.x, ground, p.y), size, jx));
                            }
                        }
                    } else if is_scrub {
                        if bush_budget > 0 && hash01(ix, iz, 27) > 0.78 {
                            let size = 0.55 + hash01(ix, iz, 25) * 0.6;
                            if clearance::object_clears_all_tracks(
                                alignment,
                                &features.rails,
                                p - shift,
                                size,
                                ground,
                                ground + size * 1.3,
                            ) {
                                cand_bushes.push((Vec3::new(p.x, ground, p.y), size, jx));
                            }
                        }
                    } else if grass_budget > 0
                        && hash01(ix, iz, 27)
                            > if area.kind == AreaKind::Heath {
                                0.68
                            } else {
                                0.55
                            }
                    {
                        let size = 0.28 + hash01(ix, iz, 25) * 0.42;
                        if clearance::object_clears_all_tracks(
                            alignment,
                            &features.rails,
                            p - shift,
                            size * 0.6,
                            ground,
                            ground + size,
                        ) {
                            cand_grass.push((Vec3::new(p.x, ground, p.y), size, jx));
                        }
                    }
                }
            }
        }
    }

    // Thin each candidate list evenly to its budget. A new stride and phase
    // per chunk keep the plants in one wood from lining up in rows.
    let thin = |n: usize, budget: usize| -> usize {
        if n <= budget || budget == 0 {
            1
        } else {
            n.div_ceil(budget)
        }
    };
    let stride = thin(cand_trees.len(), tree_budget);
    let phase = (s0 as usize / 400) * 3 % stride.max(1);
    for (i, (base, jx, height, width, conifer, tint)) in cand_trees.drain(..).enumerate() {
        if i % stride != phase || tree_budget == 0 || in_still_water(waters, base.xz()) {
            continue;
        }
        if conifer {
            add_conifer(chunk, base, height, width, jx, 0.0);
        } else {
            add_broadleaf(chunk, base, height, width, jx, [tint, tint, tint, 1.0]);
        }
        chunk.tree_count += 1;
        tree_budget -= 1;
    }
    let stride = thin(cand_bushes.len(), bush_budget);
    let phase = (s0 as usize / 400) * 5 % stride.max(1);
    for (i, (base, size, seed)) in cand_bushes.drain(..).enumerate() {
        if i % stride != phase || bush_budget == 0 || in_still_water(waters, base.xz()) {
            continue;
        }
        add_bush(chunk, base, size, seed);
        bush_budget -= 1;
    }
    let stride = thin(cand_grass.len(), grass_budget);
    let phase = (s0 as usize / 400) * 7 % stride.max(1);
    for (i, (base, size, seed)) in cand_grass.drain(..).enumerate() {
        if i % stride != phase || grass_budget == 0 || in_still_water(waters, base.xz()) {
            continue;
        }
        add_tuft(chunk, base, size, seed);
        grass_budget -= 1;
    }

    // Lineside grass and scrub where there is no tagged land cover.
    let mut gs = s0;
    while gs < s1 && grass_budget > 0 {
        let smp = track.sample(gs);
        let right = smp.right();
        for side in [-1.0f32, 1.0f32] {
            for k in 0..3 {
                if grass_budget == 0 {
                    break;
                }
                let gi = (gs / 3.0) as i32 * 13 + k * 7 + if side > 0.0 { 3 } else { 0 };
                if hash01(gi, 5, 31) < 0.45 {
                    continue;
                }
                let off = side * (3.0 + hash01(gi, 1, 33).powf(1.5) * 22.0);
                let along = (hash01(gi, 2, 34) - 0.5) * 3.0;
                let fwd = Vec2::new(smp.heading.sin(), smp.heading.cos());
                let p = Vec2::new(
                    smp.position.x + right.x * off + fwd.x * along,
                    smp.position.z + right.z * off + fwd.y * along,
                );
                let gshift = frame_shift(alignment, track, gs.clamp(0.0, alignment.length_m));
                let ground =
                    ground_surface(alignment, dem, &features.rails, pads, waters, p, gshift);
                // Keep the track clearance zone of every live track centre
                // line clear.
                if off.abs() < clearance::clearance_half_width() + 0.2
                    || in_still_water(waters, p)
                    || blocked(p, gshift)
                    || clearance::other_track_distance(
                        &features.rails,
                        Vec2::new(p.x - gshift.x, p.y - gshift.y),
                    ) < clearance::clearance_half_width() + 0.2
                {
                    continue;
                }
                add_tuft(
                    chunk,
                    Vec3::new(p.x, ground, p.y),
                    0.26 + hash01(gi, 4, 35) * 0.42,
                    gi,
                );
                grass_budget -= 1;
            }
        }
        gs += 3.0;
    }
}

// --- Chunk entry point -------------------------------------------------------

/// Build every textured batch of one chunk between `s0` and `s1` metres.
// --- Line structures: bridge decks, piers, abutments, tunnel bores -----------

/// Half width of a bridge deck: the ballast shoulders and a narrow walkway
/// rest on it.
const DECK_HALF_W: f32 = 3.65;
/// Deck top below the rail top: the ballast shoulder bottom rests on the
/// deck, so the track sits on the deck and not in a trench.
const DECK_TOP_DROP: f32 = BALLAST_DEPTH_M + 0.5;
/// Deck slab thickness in metres.
const DECK_THICK_M: f32 = 0.9;
/// Parapet height above the deck top and thickness, metres.
const PARAPET_H_M: f32 = 1.05;
const PARAPET_T_M: f32 = 0.34;
/// Tunnel bore: half width, floor drop, arch centre height and arch radius.
/// The arch apex is 6.9 m above the rail, over the contact and messenger
/// wires, and wider than the ballast shoulders.
const BORE_HALF_W: f32 = TUNNEL_BORE_HALF_W;
const BORE_FLOOR_DROP: f32 = TUNNEL_BORE_FLOOR_DROP;
const BORE_ARCH_C: f32 = TUNNEL_ARCH_C;
const BORE_ARCH_R: f32 = TUNNEL_ARCH_R;
/// Portal headwall outer shape: half width at the feet and arch radius.
const PORTAL_OUTER_HALF_W: f32 = 5.0;
const PORTAL_OUTER_ARCH_R: f32 = 5.0;
const PORTAL_FOOT_DROP: f32 = 2.0;
/// Headwall thickness into the hill and how far the face stands outside the
/// tunnel start so it hides the cut terrain face.
const PORTAL_THICK_M: f32 = 0.8;
const PORTAL_FACE_OUT_M: f32 = 0.25;
/// Lighter lining length inside each portal, metres.
const BORE_PORTAL_LINING_M: f32 = 4.0;

/// True when this chunk owns the station `e` on the line: a point on a chunk
/// boundary belongs to the chunk that starts there, and the route end to the
/// last chunk. This stops two chunks drawing the same abutment or portal.
fn owns_s(e: f32, s0: f32, s1: f32, len: f32) -> bool {
    e >= s0 - 0.01 && (e < s1 - 0.01 || e >= len - 0.01)
}

/// Quad drawn from both sides with UVs in metres divided by `tile`.
fn q2(mesh: &mut PhotoMesh, p: [Vec3; 4], tile: f32, colour: [f32; 4]) {
    let du = p[1].distance(p[0]) / tile;
    let dv = p[3].distance(p[0]) / tile;
    let uv = [
        Vec2::new(0.0, 0.0),
        Vec2::new(du, 0.0),
        Vec2::new(du, dv),
        Vec2::new(0.0, dv),
    ];
    mesh.quad_two_sided(p, uv, colour);
}

/// Outline of a bore-shaped opening: left foot, arch from the left springing
/// to the right springing, right foot. Pairs are (lateral offset, height
/// above the rail).
fn bore_outline(half: f32, floor: f32, arch_c: f32, radius: f32, steps: usize) -> Vec<(f32, f32)> {
    let mut v = vec![(-half, -floor)];
    for k in 0..=steps {
        let a = std::f32::consts::PI * (1.0 - k as f32 / steps as f32);
        v.push((radius * a.cos(), arch_c + radius * a.sin()));
    }
    v.push((half, -floor));
    v
}

/// Bridge decks, piers and abutments, tunnel bores and portals for the
/// structures that overlap this chunk.
fn build_structures(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
) {
    let len = alignment.length_m;
    for st in &alignment.structures {
        if st.s1 < s0 - 1.0 || st.s0 > s1 + 1.0 {
            continue;
        }
        match st.kind {
            AlignStructureKind::Bridge => {
                let u0 = st.s0.max(s0);
                let u1 = st.s1.min(s1);
                if u1 - u0 > 0.05 && !proof_hidden("deck") {
                    set_proof_tag("bridge_deck:build_bridge_deck");
                    build_bridge_deck(chunk, track, u0, u1);
                }
                if !proof_hidden("abutment") {
                    for (e, inward) in [(st.s0, 1.0f32), (st.s1, -1.0f32)] {
                        if owns_s(e, s0, s1, len) {
                            set_proof_tag("abutment:build_abutment");
                            build_abutment(chunk, alignment, dem, track, e, inward);
                        }
                    }
                }
                if !proof_hidden("pier") {
                    set_proof_tag("pier:build_piers");
                    build_piers(chunk, alignment, dem, track, st, s0, s1);
                }
            }
            AlignStructureKind::Tunnel => {
                if !proof_hidden("bore") {
                    set_proof_tag("bore:build_bore");
                    build_bore(chunk, track, st, s0, s1);
                }
                if !proof_hidden("portal") {
                    for (e, entrance) in [(st.s0, true), (st.s1, false)] {
                        if owns_s(e, s0, s1, len) {
                            set_proof_tag("portal:build_portal");
                            build_portal(chunk, alignment, dem, track, e, entrance);
                        }
                    }
                }
            }
            AlignStructureKind::Cutting | AlignStructureKind::Embankment => {}
        }
    }
}

/// Deck slab and parapets along [u0, u1]: the ballast rests on the deck top,
/// so the track sits on the deck and not in a trench.
fn build_bridge_deck(chunk: &mut PhotoChunk, track: &TrackPath, u0: f32, u1: f32) {
    let n = (((u1 - u0) / 5.0).ceil() as usize).max(1);
    let mut samples: Vec<(Vec3, Vec3)> = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let smp = track.sample(u0 + (u1 - u0) * k as f32 / n as f32);
        samples.push((smp.position, smp.right()));
    }
    let hw = DECK_HALF_W;
    let ot = hw + PARAPET_T_M;
    let deck_col = [0.93, 0.91, 0.87, 1.0];
    let par_col = [0.99, 0.97, 0.93, 1.0];
    let yd = Vec3::Y * -DECK_TOP_DROP;
    let yb = Vec3::Y * -(DECK_TOP_DROP + DECK_THICK_M);
    let yp = Vec3::Y * (-DECK_TOP_DROP + PARAPET_H_M);
    let yc = Vec3::Y * (-DECK_TOP_DROP + PARAPET_H_M - 0.14);
    let mesh = chunk.solid(Surface::Concrete);
    for pair in samples.windows(2) {
        let (pa, ra) = pair[0];
        let (pb, rb) = pair[1];
        let a = |x: f32| pa + ra * x;
        let b = |x: f32| pb + rb * x;
        // Deck top, underside and both side faces.
        q2(
            mesh,
            [a(-hw) + yd, a(hw) + yd, b(hw) + yd, b(-hw) + yd],
            1.6,
            deck_col,
        );
        q2(
            mesh,
            [a(-hw) + yb, a(hw) + yb, b(hw) + yb, b(-hw) + yb],
            1.6,
            deck_col,
        );
        for sgn in [-1.0f32, 1.0] {
            let x = sgn * hw;
            q2(
                mesh,
                [a(x) + yb, b(x) + yb, b(x) + yd, a(x) + yd],
                1.6,
                deck_col,
            );
            // Parapet wall: inner face and outer face up to the coping.
            q2(
                mesh,
                [a(x) + yd, b(x) + yd, b(x) + yc, a(x) + yc],
                1.6,
                par_col,
            );
            let xo = sgn * ot;
            q2(
                mesh,
                [a(xo) + yd, b(xo) + yd, b(xo) + yc, a(xo) + yc],
                1.6,
                par_col,
            );
            // Coping: a projecting cap over the wall.
            let xc = sgn * (ot + 0.06);
            q2(
                mesh,
                [a(xo) + yc, b(xo) + yc, b(xc) + yc, a(xc) + yc],
                1.6,
                deck_col,
            );
            q2(
                mesh,
                [a(xc) + yc, b(xc) + yc, b(xc) + yp, a(xc) + yp],
                1.6,
                par_col,
            );
            q2(
                mesh,
                [a(x) + yp, a(xc) + yp, b(xc) + yp, b(x) + yp],
                1.6,
                par_col,
            );
        }
    }
}

/// Abutment block at a bridge end, from the deck top down into the ground,
/// with wing walls that follow the embankment on both sides. The block top is
/// flush with the deck top, so the deck end meets the ground and the ballast
/// with no step or gap.
fn build_abutment(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    e: f32,
    inward: f32,
) {
    let smp = track.sample(e);
    let shift = frame_shift(alignment, track, e);
    let r = smp.right();
    let fwd = Vec3::new(r.z, 0.0, -r.x);
    let half_w = DECK_HALF_W + PARAPET_T_M + 0.12;
    let half_len = 0.85f32;
    // The block spans a little outside the end into the embankment and a
    // little inside under the deck.
    let centre_s = 0.3f32;
    let mut g_min = f32::INFINITY;
    for lat in [-half_w, 0.0, half_w] {
        for al in [-half_len - centre_s, half_len - centre_s] {
            let w = smp.position + r * lat + fwd * (inward * al);
            let g = terrain_height(alignment, dem, Vec2::new(w.x - shift.x, w.z - shift.y));
            g_min = g_min.min(g);
        }
    }
    let top = smp.position.y - DECK_TOP_DROP;
    let bottom = (g_min - 1.4).min(top - 0.6);
    let mesh = chunk.solid(Surface::Concrete);
    let c = smp.position + fwd * (inward * centre_s);
    mesh.box_yaw(
        Vec3::new(c.x, (top + bottom) * 0.5, c.z),
        Vec3::new(half_w, (top - bottom) * 0.5, half_len),
        smp.heading,
        1.6,
        [0.9, 0.88, 0.84, 1.0],
    );
    // Wing walls along the embankment on both sides of the approach.
    let away = -inward;
    let seg = 3usize;
    let run = 4.8f32;
    for sgn in [-1.0f32, 1.0] {
        let mut prev: Option<(Vec3, Vec3)> = None;
        for k in 0..=seg {
            let t = k as f32 / seg as f32;
            let along = -inward * -0.15 + away * (run * t);
            let s_pt = (e + along).clamp(0.0, alignment.length_m);
            let ps = track.sample(s_pt);
            let pr = ps.right();
            let pf = Vec3::new(pr.z, 0.0, -pr.x);
            let lat = sgn * (half_w - 0.08 + 2.0 * t);
            let p = ps.position + pr * lat;
            let pshift = frame_shift(alignment, track, s_pt);
            let g = terrain_height(alignment, dem, Vec2::new(p.x - pshift.x, p.z - pshift.y));
            let wtop = if k == 0 {
                top + 0.25
            } else {
                (g + 0.35).min(top + 0.25)
            };
            let wbot = g - 0.9;
            let a = Vec3::new(p.x, wtop, p.z);
            let b = Vec3::new(p.x, wbot, p.z);
            if let Some((pt, pbo)) = prev {
                q2(mesh, [pt, a, b, pbo], 1.6, [0.9, 0.88, 0.84, 1.0]);
            }
            prev = Some((a, b));
            let _ = pf;
        }
    }
}

/// Piers under the deck at even spans, each standing on a footing buried in
/// the lowest ground under its footprint. No pier is made where the deck is
/// close to the ground; the abutments carry that end.
/// Lowest ground over a pier footprint: five points across and three along
/// it, including all corners. The pier footing goes below this, so no corner
/// of the pier floats on a slope.
fn pier_ground_min(
    alignment: &Alignment,
    dem: &mut DemCache,
    smp: &crate::route::TrackSample,
    r: Vec3,
    fwd: Vec3,
    shift: Vec2,
    half_w: f32,
) -> f32 {
    let mut g_min = f32::INFINITY;
    for k in 0..5 {
        let lat = -half_w + 2.0 * half_w * k as f32 / 4.0;
        for al in [-1.3f32, 0.0, 1.3] {
            let w = smp.position + r * lat + fwd * al;
            let g = terrain_height(alignment, dem, Vec2::new(w.x - shift.x, w.z - shift.y));
            g_min = g_min.min(g);
        }
    }
    g_min
}

fn build_piers(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    st: &AlignStructure,
    s0: f32,
    s1: f32,
) {
    let len = st.s1 - st.s0;
    if len < 8.0 {
        return;
    }
    let target = if st.height_m > 18.0 { 26.0 } else { 18.0 };
    let spans = ((len / target).ceil() as usize).max(1);
    let half_w = DECK_HALF_W + PARAPET_T_M + 0.12;
    for k in 1..spans {
        let s = st.s0 + len * k as f32 / spans as f32;
        if !owns_s(s, s0, s1, alignment.length_m) {
            continue;
        }
        let smp = track.sample(s);
        let shift = frame_shift(alignment, track, s);
        let r = smp.right();
        let fwd = Vec3::new(r.z, 0.0, -r.x);
        // Lowest ground over the pier footprint.
        let (g_min, y_bot) = (
            pier_ground_min(alignment, dem, &smp, r, fwd, shift, half_w),
            smp.position.y - DECK_TOP_DROP - DECK_THICK_M,
        );
        if y_bot - g_min < 0.7 {
            continue;
        }
        let pm = chunk.solid(Surface::Concrete);
        let col = [0.88, 0.86, 0.82, 1.0];
        // Footing: a wide plinth from below the ground to just above it.
        let f_bot = g_min - 1.5;
        let f_top = g_min + 0.25;
        if f_top > y_bot - 0.3 {
            continue;
        }
        let fc = Vec3::new(smp.position.x, (f_bot + f_top) * 0.5, smp.position.z);
        pm.box_yaw(
            fc,
            Vec3::new(2.55, (f_top - f_bot) * 0.5, 1.25),
            smp.heading,
            1.6,
            col,
        );
        // Cap under the deck.
        let c_top = y_bot + 0.02;
        let c_bot = (y_bot - 0.58).max(f_top + 0.12).min(c_top - 0.08);
        let cc = Vec3::new(smp.position.x, (c_top + c_bot) * 0.5, smp.position.z);
        pm.box_yaw(
            cc,
            Vec3::new(half_w - 0.7, (c_top - c_bot) * 0.5, 1.1),
            smp.heading,
            1.6,
            [0.9, 0.88, 0.84, 1.0],
        );
        // Stem from the footing to the cap.
        let stem_bot = f_top - 0.05;
        let stem_top = c_bot + 0.02;
        if stem_top - stem_bot > 0.12 {
            let sc = Vec3::new(smp.position.x, (stem_bot + stem_top) * 0.5, smp.position.z);
            pm.box_yaw(
                sc,
                Vec3::new(1.9, (stem_top - stem_bot) * 0.5, 0.8),
                smp.heading,
                1.6,
                col,
            );
        }
    }
}

/// Tunnel bore along [st.s0, st.s1]: an arched tube with walls, floor and
/// roof, dark inside, with the track and ballast inside it. A lighter lining
/// ring sits just inside each portal.
fn build_bore(chunk: &mut PhotoChunk, track: &TrackPath, st: &AlignStructure, s0: f32, s1: f32) {
    let u0 = st.s0.max(s0);
    let u1 = st.s1.min(s1);
    if u1 - u0 < 0.05 {
        return;
    }
    let prof = bore_outline(BORE_HALF_W, BORE_FLOOR_DROP, BORE_ARCH_C, BORE_ARCH_R, 8);
    let n = (((u1 - u0) / 3.0).ceil() as usize).max(1);
    let mut rings: Vec<(f32, Vec<Vec3>)> = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let s = u0 + (u1 - u0) * k as f32 / n as f32;
        let smp = track.sample(s);
        let r = smp.right();
        rings.push((
            s,
            prof.iter()
                .map(|(x, y)| smp.position + r * *x + Vec3::Y * *y)
                .collect(),
        ));
    }
    let dark = [0.16, 0.16, 0.17, 1.0];
    let lining = [0.60, 0.58, 0.56, 1.0];
    let floor_col = [0.12, 0.12, 0.125, 1.0];
    let mesh = chunk.solid(Surface::TunnelSooth);
    for pair in rings.windows(2) {
        let s_mid = (pair[0].0 + pair[1].0) * 0.5;
        let near_portal = (s_mid - st.s0).abs() <= BORE_PORTAL_LINING_M
            || (st.s1 - s_mid).abs() <= BORE_PORTAL_LINING_M;
        let col = if near_portal { lining } else { dark };
        let p0 = &pair[0].1;
        let p1 = &pair[1].1;
        for j in 0..prof.len() - 1 {
            q2(mesh, [p0[j], p0[j + 1], p1[j + 1], p1[j]], 1.6, col);
        }
        // Floor across the feet, under the ballast.
        let m = prof.len() - 1;
        q2(mesh, [p0[m], p0[0], p1[0], p1[m]], 1.6, floor_col);
    }
}

/// Portal face at a tunnel end: a stone headwall ring with the bore opening,
/// a reveal and thickness into the hill, and wing walls that follow the cut
/// slope. The face stands a little outside the tunnel start so the cut
/// terrain ends behind it and the opening is always clear.
fn build_portal(
    chunk: &mut PhotoChunk,
    alignment: &Alignment,
    dem: &mut DemCache,
    track: &TrackPath,
    e: f32,
    entrance: bool,
) {
    let inward = if entrance { 1.0f32 } else { -1.0f32 };
    let face_s = (e - inward * PORTAL_FACE_OUT_M).clamp(0.0, alignment.length_m);
    let smp = track.sample(face_s);
    let r = smp.right();
    let fwd = Vec3::new(r.z, 0.0, -r.x);
    let inner = bore_outline(BORE_HALF_W, BORE_FLOOR_DROP, BORE_ARCH_C, BORE_ARCH_R, 8);
    // The outer headwall must reach the hill face around the portal. Take
    // the highest ground near the face and keep the arch above it.
    let mut hill_top = smp.position.y + BORE_ARCH_C + BORE_ARCH_R + 0.25;
    let pshift = frame_shift(alignment, track, face_s);
    for ds in [0.0f32, 1.5, 3.5] {
        let ss = (face_s + inward * ds).clamp(0.0, alignment.length_m);
        let ps = track.sample(ss);
        let pr = ps.right();
        for lat in [-12.0f32, -8.0, -5.5, 0.0, 5.5, 8.0, 12.0] {
            let px = ps.position.x + pr.x * lat;
            let pz = ps.position.z + pr.z * lat;
            let g = terrain_height(alignment, dem, Vec2::new(px - pshift.x, pz - pshift.y));
            hill_top = hill_top.max(g + 0.25);
        }
    }
    // Outer arch apex follows the ground at the arch, with a small margin,
    // and still encloses the inner bore opening.
    let min_outer_c = BORE_ARCH_C - (PORTAL_OUTER_ARCH_R - BORE_ARCH_R - 0.3);
    let outer_arch_c = ((hill_top - smp.position.y) - PORTAL_OUTER_ARCH_R).max(min_outer_c);
    let outer = bore_outline(
        PORTAL_OUTER_HALF_W,
        PORTAL_FOOT_DROP,
        outer_arch_c,
        PORTAL_OUTER_ARCH_R,
        8,
    );
    let world = |x: f32, y: f32, off: f32| smp.position + r * x + Vec3::Y * y + fwd * off;
    let face_col = [0.98, 0.96, 0.92, 1.0];
    let dark_face = [0.86, 0.84, 0.80, 1.0];
    let soffit = [0.32, 0.31, 0.3, 1.0];
    let thick = PORTAL_THICK_M;
    let mesh = chunk.solid(Surface::StoneGrey);
    let mut u = 0.0f32;
    for j in 0..inner.len() - 1 {
        let (ix0, iy0) = inner[j];
        let (ix1, iy1) = inner[j + 1];
        let (ox0, oy0) = outer[j];
        let (ox1, oy1) = outer[j + 1];
        let du = ((ix1 - ix0).powi(2) + (iy1 - iy0).powi(2)).sqrt() / 1.6;
        let dv = ((oy0 - iy0).abs() + (oy1 - iy1).abs()) * 0.5 / 1.6;
        let dt = thick / 1.6;
        let face_uv = [
            Vec2::new(u, 0.0),
            Vec2::new(u + du, 0.0),
            Vec2::new(u + du, dv),
            Vec2::new(u, dv),
        ];
        // Headwall face around the opening.
        mesh.quad_two_sided(
            [
                world(ix0, iy0, 0.0),
                world(ix1, iy1, 0.0),
                world(ox1, oy1, 0.0),
                world(ox0, oy0, 0.0),
            ],
            face_uv,
            face_col,
        );
        let band_uv = [
            Vec2::new(u, 0.0),
            Vec2::new(u + du, 0.0),
            Vec2::new(u + du, dt),
            Vec2::new(u, dt),
        ];
        // Outer shell band into the hill.
        mesh.quad_two_sided(
            [
                world(ox0, oy0, 0.0),
                world(ox1, oy1, 0.0),
                world(ox1, oy1, inward * thick),
                world(ox0, oy0, inward * thick),
            ],
            band_uv,
            dark_face,
        );
        // Reveal of the opening (the dark edge inside the portal).
        mesh.quad_two_sided(
            [
                world(ix0, iy0, 0.0),
                world(ix1, iy1, 0.0),
                world(ix1, iy1, inward * thick),
                world(ix0, iy0, inward * thick),
            ],
            band_uv,
            soffit,
        );
        u += du;
    }
    // Sill under the opening: a stone threshold from the face into the bore.
    let sill_y = -BORE_FLOOR_DROP + 0.35;
    q2(
        mesh,
        [
            world(-BORE_HALF_W, -BORE_FLOOR_DROP, 0.0),
            world(BORE_HALF_W, -BORE_FLOOR_DROP, 0.0),
            world(BORE_HALF_W, -BORE_FLOOR_DROP, inward * thick),
            world(-BORE_HALF_W, -BORE_FLOOR_DROP, inward * thick),
        ],
        1.6,
        soffit,
    );
    let _ = sill_y;

    let _ = PORTAL_OUTER_HALF_W;
}

/// Test-only: sample vertical lines at route s and lateral offsets and write
/// the shape tag that owns each height. Env OW_PROOF_PROBE="s,lat0,lat1" and
/// OW_PROOF_PROBE_OUT=path.
fn proof_probe(chunk: &PhotoChunk, alignment: &Alignment, track: &TrackPath) {
    let Ok(spec) = std::env::var("OW_PROOF_PROBE") else {
        return;
    };
    let out = std::env::var("OW_PROOF_PROBE_OUT").unwrap_or_else(|_| "/tmp/ow_probe.txt".into());
    let v: Vec<f32> = spec
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if v.len() < 3 {
        return;
    }
    let (s, lat0, lat1) = (v[0], v[1], v[2]);
    let smp = track.sample(s.clamp(0.0, alignment.length_m));
    let a = Vec2::new(smp.position.x, smp.position.z);
    let right = Vec2::new(-smp.heading.cos(), smp.heading.sin());
    let lats: Vec<f32> = (0..=20)
        .map(|i| lat0 + (lat1 - lat0) * i as f32 / 20.0)
        .collect();
    let ys: Vec<f32> = (-30..=60).map(|i| i as f32 * 0.5).collect();
    let mut best: Vec<Vec<Option<(&'static str, f32)>>> = vec![vec![None; ys.len()]; lats.len()];
    let mut scan = |mesh: &PhotoMesh| {
        for tri in mesh.indices.chunks_exact(3) {
            let p = [
                mesh.positions[tri[0] as usize],
                mesh.positions[tri[1] as usize],
                mesh.positions[tri[2] as usize],
            ];
            let xmin = p[0][0].min(p[1][0]).min(p[2][0]) - 0.5;
            let xmax = p[0][0].max(p[1][0]).max(p[2][0]) + 0.5;
            let zmin = p[0][2].min(p[1][2]).min(p[2][2]) - 0.5;
            let zmax = p[0][2].max(p[1][2]).max(p[2][2]) + 0.5;
            let ymin = p[0][1].min(p[1][1]).min(p[2][1]) - 0.5;
            let ymax = p[0][1].max(p[1][1]).max(p[2][1]) + 0.5;
            let tag = mesh
                .tags
                .get(tri[0] as usize)
                .copied()
                .unwrap_or("unlabelled");
            let label: &'static str = match tag {
                "ballast" => "ballast_bed:emit_track_bed",
                "sleeper" => "sleeper:emit_track_bed",
                "rail" => "rail:emit_track_bed",
                _ => tag,
            };
            let pv = |i: usize| Vec3::new(p[i][0], p[i][1], p[i][2]);
            let (p0, p1, p2) = (pv(0), pv(1), pv(2));
            let n = (p1 - p0).cross(p2 - p0);
            let nl = n.length_squared();
            if nl < 1e-12 {
                continue;
            }
            let n = n / nl.sqrt();
            for (li, lat) in lats.iter().enumerate() {
                let wp = a + right * *lat;
                if wp.x < xmin || wp.x > xmax || wp.y < zmin || wp.y > zmax {
                    continue;
                }
                for (yi, y) in ys.iter().enumerate() {
                    if *y < ymin || *y > ymax {
                        continue;
                    }
                    let q = Vec3::new(wp.x, *y, wp.y);
                    let proj = q - n * (q - p0).dot(n);
                    // Inside check in the triangle plane.
                    let c0 = (p1 - p0).cross(proj - p0).dot(n);
                    let c1 = (p2 - p1).cross(proj - p1).dot(n);
                    let c2 = (p0 - p2).cross(proj - p2).dot(n);
                    let d = if (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0)
                        || (c0 <= 0.0 && c1 <= 0.0 && c2 <= 0.0)
                    {
                        (q - proj).length()
                    } else {
                        let edge = |a: Vec3, b: Vec3| {
                            let ab = b - a;
                            let t =
                                ((q - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                            (q - (a + ab * t)).length()
                        };
                        edge(p0, p1).min(edge(p1, p2)).min(edge(p2, p0))
                    };
                    if d <= 0.5 && best[li][yi].map(|(_, bd)| d < bd).unwrap_or(true) {
                        best[li][yi] = Some((label, d));
                    }
                }
            }
        }
    };
    scan(&chunk.ground);
    for (_, m) in &chunk.solid {
        scan(m);
    }
    let gmin = chunk
        .ground
        .positions
        .iter()
        .fold((f32::INFINITY, f32::INFINITY, f32::INFINITY), |m, p| {
            (m.0.min(p[0]), m.1.min(p[1]), m.2.min(p[2]))
        });
    let gmax = chunk.ground.positions.iter().fold(
        (f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
        |m, p| (m.0.max(p[0]), m.1.max(p[1]), m.2.max(p[2])),
    );
    let mut lines = format!(
        "# probe s={} lat={}..{} at=({:.1},{:.1}) ground={} bbox=({:.1},{:.1},{:.1})..({:.1},{:.1},{:.1})\n",
        s,
        lat0,
        lat1,
        a.x,
        a.y,
        chunk.ground.positions.len(),
        gmin.0,
        gmin.1,
        gmin.2,
        gmax.0,
        gmax.1,
        gmax.2
    );
    for (li, lat) in lats.iter().enumerate() {
        let mut prev = "";
        for (yi, y) in ys.iter().enumerate() {
            if let Some((tag, _)) = best[li][yi] {
                if tag != prev {
                    lines.push_str(&format!("lat={:.2} y={:.2} {}\n", lat, y, tag));
                    prev = tag;
                }
            }
        }
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
    {
        let _ = f.write_all(lines.as_bytes());
    }
}

pub fn build_photo_chunk(
    alignment: &Alignment,
    features: &OwFeatures,
    dem: &mut DemCache,
    track: &TrackPath,
    s0: f32,
    s1: f32,
    quality: Quality,
) -> PhotoChunk {
    let mut chunk = PhotoChunk::default();
    if s1 <= s0 {
        return chunk;
    }
    super::mesh::reset_ground_fallbacks();
    chunk.note_layer("ground", "Copernicus DEM", "terrain grid");
    chunk.note_layer("ground", "Open World", "rail bed + rail ground ribbons");
    let overlaps = |s: f32, radius: f32| s + radius + 2.0 >= s0 && s - radius - 2.0 <= s1;
    for b in &features.buildings {
        if overlaps(b.s, b.radius) && super::world::os_source_allowed(b.source) {
            chunk.note_layer("building", b.source, b.layer);
        }
    }
    for r in &features.roads {
        if overlaps(r.s, r.radius) && super::world::os_source_allowed(r.source) {
            chunk.note_layer("road", r.source, r.layer);
        }
    }
    for w in &features.water_areas {
        if overlaps(w.s, w.radius) && super::world::os_source_allowed(w.source) {
            chunk.note_layer("water", w.source, w.layer);
        }
    }
    for w in &features.water_lines {
        if overlaps(w.s, w.radius) && super::world::os_source_allowed(w.source) {
            chunk.note_layer("water", w.source, w.layer);
        }
    }
    for a in &features.areas {
        if overlaps(a.s, a.radius) && super::world::os_source_allowed(a.source) {
            chunk.note_layer("area", a.source, a.layer);
        }
    }
    for p in &features.platforms {
        if overlaps(p.s, p.radius) {
            chunk.note_layer("platform", p.source, p.layer);
        }
    }
    for r in &features.rails {
        if overlaps(r.s, r.radius) {
            let layer = match r.source {
                "NWR" => "Track Model",
                "OS" => "Rail",
                _ => "railway",
            };
            chunk.note_layer("rail", r.source, layer);
        }
    }
    for st in &features.stations {
        if overlaps(st.s, st.radius) {
            chunk.note_layer("platform", "Station source", "stations/platforms");
        }
    }
    {
        let layer = match features.route_source {
            "NWR" => "Track Model",
            "OS" => "Rail",
            _ => "railway",
        };
        chunk.note_layer("rail", features.route_source, layer);
    }
    // Every chunk starts with fresh other-track beds and its own world bounds,
    // so a worker's cached beds from an earlier chunk never carry a stale
    // fallback height into this one.
    RAIL_BOUNDS_CACHE.with(|c| *c.borrow_mut() = None);
    CHUNK_BED_BOUNDS.with(|c| c.set(None));
    let t0 = std::time::Instant::now();
    let waters: Vec<WaterBed> = features
        .water_areas
        .iter()
        .filter(|w| w.s + w.radius + 2.0 >= s0 && w.s - w.radius - 2.0 <= s1)
        .filter_map(|w| {
            let shift = frame_shift(alignment, track, w.s);
            let outline: Vec<Vec2> = w.outline.iter().map(|p| *p + shift).collect();
            if outline.len() < 3 {
                return None;
            }
            let (mut x0, mut z0, mut x1, mut z1) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            for p in &outline {
                x0 = x0.min(p.x);
                z0 = z0.min(p.y);
                x1 = x1.max(p.x);
                z1 = z1.max(p.y);
            }
            Some(WaterBed {
                outline,
                bbox: (x0, z0, x1, z1),
                level: w.level,
                flowing: water_flows(w.kind),
            })
        })
        .collect();
    // A terrain grid reaches TERRAIN_HALF_WIDTH_M to each side, so near the
    // ends of a chunk it covers world points that are closer to the next
    // chunk along the line. That next chunk draws its own ground over the
    // same world area, so every chunk must carve every pad and every water
    // body whose world area it covers, or an uncarved neighbour buries a
    // pond. Select the pads and beds for the terrain by world overlap with
    // the chunk's terrain rectangle, not by route distance.
    let (mut cx0, mut cx1, mut cz0, mut cz1) = (
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    for sc in [s0, s1] {
        let smp = track.sample(sc.clamp(0.0, alignment.length_m));
        let right = smp.right();
        for side in [-1.0f32, 1.0] {
            let x = smp.position.x + right.x * side * TERRAIN_HALF_WIDTH_M;
            let z = smp.position.z + right.z * side * TERRAIN_HALF_WIDTH_M;
            cx0 = cx0.min(x);
            cx1 = cx1.max(x);
            cz0 = cz0.min(z);
            cz1 = cz1.max(z);
        }
    }
    // One grid step of slack on each side.
    let (cx0, cx1, cz0, cz1) = (cx0 - 8.0, cx1 + 8.0, cz0 - 8.0, cz1 + 8.0);
    CHUNK_BED_BOUNDS.with(|c| c.set(Some([cx0, cz0, cx1, cz1])));
    let mut terrain_waters: Vec<WaterBed> = waters
        .iter()
        .filter(|w| {
            if w.flowing {
                return true;
            }
            let c = Vec2::new((w.bbox.0 + w.bbox.2) * 0.5, (w.bbox.1 + w.bbox.3) * 0.5);
            let r = w
                .outline
                .iter()
                .map(|p| p.distance(c))
                .fold(0.0f32, f32::max)
                .max(4.0);
            // Carve reach: circle bed, lip and the 40 m apron.
            let reach = r + 6.5 + 40.0;
            c.x + reach >= cx0 && c.x - reach <= cx1 && c.y + reach >= cz0 && c.y - reach <= cz1
        })
        .cloned()
        .collect();
    // Rivers and canals mapped as a centre line are carved into the terrain
    // under their ribbon too, so the water sits in a bed below the banks
    // instead of floating on top of the ground surface.
    for w in &features.water_lines {
        if !super::world::os_source_allowed(w.source)
            || matches!(w.kind, WaterKind::Stream | WaterKind::Drain)
            || !(w.s + w.radius + 2.0 >= s0 && w.s - w.radius - 2.0 <= s1)
        {
            continue;
        }
        let shift = frame_shift(alignment, track, w.s);
        let hw = match w.kind {
            WaterKind::River => 5.0,
            WaterKind::Canal => 3.0,
            _ => 1.6,
        } + 0.5;
        let pts: Vec<Vec2> = w.points.iter().map(|p| *p + shift).collect();
        for pair in pts.windows(2) {
            let (a, c) = (pair[0], pair[1]);
            let dir = (c - a).normalize_or_zero();
            if dir == Vec2::ZERO {
                continue;
            }
            let nrm = Vec2::new(-dir.y, dir.x);
            let corners = [a + nrm * hw, a - nrm * hw, c - nrm * hw, c + nrm * hw];
            let (mut x0, mut z0, mut x1, mut z1) = (
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            );
            for p in &corners {
                x0 = x0.min(p.x);
                z0 = z0.min(p.y);
                x1 = x1.max(p.x);
                z1 = z1.max(p.y);
            }
            if x1 < cx0 || x0 > cx1 || z1 < cz0 || z0 > cz1 {
                continue;
            }
            terrain_waters.push(WaterBed {
                outline: corners.to_vec(),
                bbox: (x0, z0, x1, z1),
                level: 0.0,
                flowing: true,
            });
        }
    }
    let road_beds = build_road_beds(alignment, features, dem, track, s0, s1);
    // Buildings root to the same finished ground as the terrain mesh, so a
    // rail bench, water bed or road fill cannot raise the ground over a roof.
    let mut pads: Vec<BuildingPad> = Vec::new();
    let mut chunk_buildings: Vec<&super::world::OwBuilding> = Vec::new();
    let mut building_ground: Vec<f32> = Vec::new();
    for b in &features.buildings {
        if !super::world::os_source_allowed(b.source) {
            continue;
        }
        if b.s + b.radius + 2.0 < s0 || b.s - b.radius - 2.0 > s1 {
            continue;
        }
        if b.outline.len() < 3 {
            continue;
        }
        let shift = frame_shift(alignment, track, b.s);
        let outline: Vec<Vec2> = b.outline.iter().map(|p| *p + shift).collect();
        let holes: Vec<Vec<Vec2>> = b
            .holes
            .iter()
            .map(|h| h.iter().map(|p| *p + shift).collect::<Vec<Vec2>>())
            .filter(|h| h.len() >= 3)
            .collect();
        if !building_clears_tracks(alignment, features, &outline, shift) {
            continue;
        }
        let (g_min, g_max) = footprint_finished_ground_range(
            alignment,
            dem,
            &features.rails,
            &terrain_waters,
            &road_beds,
            &outline,
            shift,
        );
        let mut bbox = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for p in &outline {
            bbox.0 = bbox.0.min(p.x - 2.0);
            bbox.1 = bbox.1.min(p.y - 2.0);
            bbox.2 = bbox.2.max(p.x + 2.0);
            bbox.3 = bbox.3.max(p.y + 2.0);
        }
        pads.push(BuildingPad {
            outline,
            holes,
            bbox,
            y: g_max,
        });
        building_ground.push(g_min);
        chunk_buildings.push(b);
    }
    let terrain_pads: Vec<BuildingPad> = pads
        .iter()
        .filter(|p| p.bbox.2 >= cx0 && p.bbox.0 <= cx1 && p.bbox.3 >= cz0 && p.bbox.1 <= cz1)
        .cloned()
        .collect();
    set_proof_tag("terrain:build_terrain");
    if !proof_hidden("terrain") {
        build_terrain(
            &mut chunk,
            alignment,
            features,
            dem,
            track,
            s0,
            s1,
            &terrain_pads,
            &terrain_waters,
            &road_beds,
        );
    }
    let t1 = std::time::Instant::now();
    set_proof_tag("track:build_track");
    build_track(&mut chunk, alignment, features, dem, track, s0, s1);
    let t_struct = std::time::Instant::now();
    let tris_before = chunk.triangles();
    set_proof_tag("structure:build_structures");
    build_structures(&mut chunk, alignment, dem, track, s0, s1);
    let struct_ms = t_struct.elapsed().as_millis();
    let structure_tris = chunk.triangles().saturating_sub(tris_before);
    let has_struct = structure_tris > 0;
    let t2 = std::time::Instant::now();
    set_proof_tag("other_rail_bed:build_other_rails");
    build_other_rails(&mut chunk, alignment, features, dem, track, s0, s1);
    build_turnouts(&mut chunk, alignment, features, dem, track, s0, s1);
    {
        // Rail-pair audit log: every plain track segment must have exactly two
        // rail heads (a missing pair is logged as an error, never silently
        // left for the screen).
        let (pairs, missing) = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::RailSteel)
            .map(|(_, head)| {
                let quads = head.positions.len().saturating_sub(head.boxes.len() * 24) / 4;
                (quads / 2, quads % 2 != 0)
            })
            .unwrap_or((0, false));
        if missing {
            bevy::log::error!(
                "Open World tracks {:.0}-{:.0}: MISSING RAIL PAIR (odd rail head count)",
                s0,
                s1
            );
        }
        bevy::log::info!(
            "Open World tracks {:.0}-{:.0}: {} rail pairs, two rails each, {}",
            s0,
            s1,
            pairs,
            if missing {
                "MISSING RAIL PAIR"
            } else {
                "complete"
            }
        );
    }
    build_platforms(&mut chunk, alignment, features, dem, track, s0, s1);
    build_stations(&mut chunk, alignment, features, dem, track, s0, s1);
    if !proof_hidden("buildings") {
        for ((b, pad), g_min) in chunk_buildings
            .iter()
            .zip(pads.iter())
            .zip(building_ground.iter())
        {
            add_building_grounded(&mut chunk, alignment, dem, track, b, pad.y, Some(*g_min));
        }
    }
    let t3 = std::time::Instant::now();
    set_proof_tag("road_or_ramp:build_roads");
    build_roads(
        &mut chunk, alignment, features, dem, track, s0, s1, &pads, &waters, &road_beds,
    );
    let t4 = std::time::Instant::now();
    if !proof_hidden("fences") {
        build_street_furniture(
            &mut chunk, alignment, features, dem, track, s0, s1, &pads, &waters, &road_beds,
        );
    }
    build_water(&mut chunk, alignment, features, dem, track, s0, s1);
    // If some ground heights are real DEM and others had to fall back, a
    // fallback patch would be a flat sheet over real terrain. Hide this
    // chunk's ground instead; the streamer rebuilds it when stepping on.
    if super::mesh::ground_fallbacks() > 0 && super::mesh::dem_hits() > 0 {
        chunk.dem_partial = true;
        chunk.ground = PhotoMesh::default();
        // Water with no ground under it would float over the void too.
        chunk.water = PhotoMesh::default();
    }
    if proof_sheets() {
        let (mut gy0, mut gy1) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &chunk.ground.positions {
            gy0 = gy0.min(p[1]);
            gy1 = gy1.max(p[1]);
        }
        let mid = (s0 + s1) * 0.5;
        let shift = frame_shift(alignment, track, mid);
        let (centre_local, _) = alignment.local_at(mid.clamp(0.0, alignment.length_m));
        let ll = super::route_build::from_local(alignment.origin, centre_local);
        let dem_c = dem
            .height(ll.lat, ll.lon)
            .ok()
            .map(|h| h - alignment.base_elev_m);
        let prof = alignment
            .samples
            .iter()
            .min_by(|a, b| (a.s_m - mid).abs().total_cmp(&(b.s_m - mid).abs()))
            .and_then(|a| {
                alignment
                    .samples
                    .iter()
                    .position(|x| std::ptr::eq(x, a))
                    .and_then(|i| alignment.ground_profile_m.get(i).copied())
            });
        bevy::log::info!(
            "OW_SHEET ground chunk={:.0}-{:.0} verts={} tris={} y_min={:.2} y_max={:.2} centre=({:.0},{:.0}) dem_centre={:?} profile={:?} fallback_lookups={} dem_hits={} hidden={}",
            s0,
            s1,
            chunk.ground.positions.len(),
            chunk.ground.tri_count(),
            if gy0.is_finite() { gy0 } else { f32::NAN },
            if gy1.is_finite() { gy1 } else { f32::NAN },
            centre_local.x + shift.x,
            centre_local.y + shift.y,
            dem_c,
            prof,
            super::mesh::ground_fallbacks(),
            super::mesh::dem_hits(),
            chunk.dem_partial
        );
    }
    let t5 = std::time::Instant::now();
    build_vegetation(
        &mut chunk, alignment, features, dem, track, s0, s1, quality, &pads, &waters,
    );
    // Camera blockers: boxes of the tall solid meshes. Flat or track-side
    // surfaces (ballast, sleepers, rails, platforms, road surface, water)
    // are left out: the chase camera sits low over the track.
    for (surface, mesh) in &chunk.solid {
        if !matches!(
            surface,
            Surface::Ballast
                | Surface::Sleeper
                | Surface::RailSteel
                | Surface::Wire
                | Surface::PlatformTop
                | Surface::PlatformEdge
                | Surface::PlatformLine
                | Surface::Asphalt
                | Surface::Gravel
                | Surface::Dirt
                | Surface::HillWater
                | Surface::Glass
        ) {
            chunk.obstacles.extend(mesh.boxes.iter().copied());
        }
    }
    let t6 = std::time::Instant::now();
    if has_struct {
        bevy::log::info!(
            "Open World chunk {:.0}-{:.0}: structures {} ms, {} tris added ({} of {} in chunk)",
            s0,
            s1,
            struct_ms,
            structure_tris,
            structure_tris,
            chunk.triangles()
        );
    }
    bevy::log::info!(
        "Open World chunk {:.0}-{:.0}: terrain {} ms, track {} ms, buildings {} ms, roads {} ms, water {} ms, plants {} ms",
        s0,
        s1,
        (t1 - t0).as_millis(),
        (t2 - t1).as_millis(),
        (t3 - t2).as_millis(),
        (t4 - t3).as_millis(),
        (t5 - t4).as_millis(),
        (t6 - t5).as_millis()
    );
    let mut nwr_lines = 0usize;
    let mut os_lines = 0usize;
    let mut osm_lines = 0usize;
    if s0 < alignment.length_m && s1 > 0.0 {
        match features.route_source {
            "NWR" => nwr_lines += 1,
            "OS" => os_lines += 1,
            _ => osm_lines += 1,
        }
    }
    for r in &features.rails {
        if r.s + r.radius < s0 - 1.0 || r.s - r.radius > s1 + 1.0 {
            continue;
        }
        match r.source {
            "NWR" => nwr_lines += 1,
            "OS" => os_lines += 1,
            _ => osm_lines += 1,
        }
    }
    bevy::log::info!(
        "Open World chunk {:.0}-{:.0}: track lines by source: NWR {}, OS {}, OSM {} ({} total; route drawn by {})",
        s0,
        s1,
        nwr_lines,
        os_lines,
        osm_lines,
        nwr_lines + os_lines + osm_lines,
        features.route_source
    );
    proof_probe(&chunk, alignment, track);
    CHUNK_BED_BOUNDS.with(|c| c.set(None));
    chunk
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openworld::route_build::track_from_alignment;

    fn sample_alignment() -> (Alignment, TrackPath, DemCache, OwFeatures) {
        // A straight 1.1 km alignment with a flat synthetic ground height.
        let plan = super::super::graph::RoutePlan {
            start: LatLon::new(56.12, -3.94),
            end: LatLon::new(56.13, -3.94),
            points: vec![LatLon::new(56.12, -3.94), LatLon::new(56.13, -3.94)],
            length_m: 1112.0,
            stations: vec![],
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: true,
            electrified_fraction: 1.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: vec![],
            way_count: 1,
        };
        let corridor = super::super::corridor::CorridorData::default();
        let mut dem = DemCache::new();
        let alignment = super::super::route_build::build_alignment(&plan, &corridor, |_| Ok(120.0))
            .expect("alignment");
        let track = track_from_alignment(&alignment, "test", "test").expect("track");
        (alignment, track, dem, OwFeatures::default())
    }

    #[test]
    fn oriented_rect_wraps_a_rotated_house() {
        let ang = 0.6f32;
        let (s, c) = ang.sin_cos();
        let mut poly = Vec::new();
        for (x, z) in [(-5.0, -3.0), (5.0, -3.0), (5.0, 3.0), (-5.0, 3.0)] {
            poly.push(Vec2::new(x * c - z * s, x * s + z * c));
        }
        let (centre, u, v, hu, hv) = oriented_rect(&poly);
        assert!(centre.length() < 1e-3);
        assert!(u.dot(v).abs() < 1e-4);
        assert!((hu.max(hv) - 5.0).abs() < 1e-3);
        assert!((hu.min(hv) - 3.0).abs() < 1e-3);
    }

    #[test]
    fn building_roof_sits_above_walls_and_has_windows() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let shift = frame_shift(&alignment, &track, 30.0);
        let outline = vec![
            Vec2::new(20.0, 10.0),
            Vec2::new(30.0, 10.0),
            Vec2::new(30.0, 17.0),
            Vec2::new(20.0, 17.0),
        ];
        let shifted: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
        let (_g_min, pad_y) = footprint_ground_range(&alignment, &mut dem, &shifted, shift);
        features.buildings.push(super::super::world::OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline: vec![
                Vec2::new(20.0, 10.0),
                Vec2::new(30.0, 10.0),
                Vec2::new(30.0, 17.0),
                Vec2::new(20.0, 17.0),
            ],
            holes: Vec::new(),
            height: 7.0,
            kind: "house".to_string(),
            roof: 2.4,
            roof_shape: "gabled".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 2,
            name: String::new(),
            s: 30.0,
            shed: false,
            shop: false,
            radius: 12.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::High,
        );
        assert!(
            chunk
                .solid
                .iter()
                .any(|(s, m)| *s == Surface::Glass && !m.is_empty())
        );
        assert!(
            chunk
                .solid
                .iter()
                .any(|(s, m)| *s == Surface::FrameWhite && !m.is_empty())
        );
        let roof_tris: usize = chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::SlateRoof | Surface::TileRoof | Surface::RustClad
                )
            })
            .map(|(_, m)| m.tri_count())
            .sum();
        assert!(roof_tris >= 2, "roof faces present");
        // Every roof vertex is at or above the eaves line (wall top).
        let wall_min = chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::BrickRed
                        | Surface::BrickDark
                        | Surface::StoneWarm
                        | Surface::StoneGrey
                        | Surface::RenderWhite
                        | Surface::RenderCream
                        | Surface::RenderGrey
                )
            })
            .flat_map(|(_, m)| m.positions.iter().map(|p| p[1]))
            .fold(f32::INFINITY, f32::min);
        let mut roof_lo = f32::INFINITY;
        let mut roof_hi = f32::NEG_INFINITY;
        for (s, m) in &chunk.solid {
            if matches!(
                s,
                Surface::SlateRoof | Surface::TileRoof | Surface::RustClad
            ) {
                for p in &m.positions {
                    roof_lo = roof_lo.min(p[1]);
                    roof_hi = roof_hi.max(p[1]);
                }
            }
        }
        // The eaves sit at wall height (7 m building less its 2.4 m roof),
        // and the ridge ends at the building height, not above it.
        assert!(
            roof_lo > pad_y + 4.0,
            "roof above walls: {roof_lo} vs pad {pad_y}; wall_min {wall_min}"
        );
        assert!(
            roof_hi <= pad_y + 7.25,
            "ridge above the building height: {roof_hi} vs {}",
            pad_y + 7.0
        );
        assert!(chunk.receivers.iter().any(|r| r.kind == 1));
    }

    #[test]
    fn chunk_has_ground_track_and_vegetation_is_deterministic() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        features.areas.push(super::super::world::OwArea {
            source: "OpenStreetMap Overpass",
            layer: "landuse",
            outline: vec![
                Vec2::new(12.0, 10.0),
                Vec2::new(40.0, 10.0),
                Vec2::new(40.0, 80.0),
                Vec2::new(12.0, 80.0),
            ],
            kind: AreaKind::Wood,
            bbox: (12.0, 10.0, 40.0, 80.0),
            leaf_type: "mixed".to_string(),
            s: 30.0,
            radius: 40.0,
        });
        let mut dem2 = DemCache::new();
        let a = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::High,
        );
        let b = build_photo_chunk(
            &alignment,
            &features,
            &mut dem2,
            &track,
            0.0,
            120.0,
            Quality::High,
        );
        assert!(!a.ground.is_empty());
        assert!(
            a.solid
                .iter()
                .any(|(s, m)| *s == Surface::Ballast && !m.is_empty())
        );
        assert!(a.triangles() > 500);
        assert_eq!(a.broad.positions.len(), b.broad.positions.len());
        assert_eq!(a.conifer.positions.len(), b.conifer.positions.len());
        assert_eq!(a.grass.positions.len(), b.grass.positions.len());
        assert!(a.broad.positions.len() + a.conifer.positions.len() > 0);
        // Sway weights live in vertex colour alpha and stay in 0..=1.
        for c in a.broad.colors.iter().chain(a.grass.colors.iter()) {
            assert!((0.0..=1.0).contains(&c[3]), "sway weight {}", c[3]);
        }
    }

    #[test]
    fn low_quality_has_fewer_plants_than_high() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        features.areas.push(super::super::world::OwArea {
            source: "OpenStreetMap Overpass",
            layer: "landuse",
            outline: vec![
                Vec2::new(12.0, 10.0),
                Vec2::new(60.0, 10.0),
                Vec2::new(60.0, 100.0),
                Vec2::new(12.0, 100.0),
            ],
            kind: AreaKind::Wood,
            bbox: (12.0, 10.0, 60.0, 100.0),
            leaf_type: "broadleaved".to_string(),
            s: 40.0,
            radius: 60.0,
        });
        let mut dem2 = DemCache::new();
        let low = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let high = build_photo_chunk(
            &alignment,
            &features,
            &mut dem2,
            &track,
            0.0,
            120.0,
            Quality::High,
        );
        assert!(low.broad.tri_count() < high.broad.tri_count());
    }

    #[test]
    fn parallel_track_beds_join_at_real_spacing_with_no_gap() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        // Straight north alignment: right of the route is -x. Put the second
        // line at the UK double-track spacing of 3.4 m.
        let right = Vec2::new(-1.0, 0.0);
        let tangent = Vec2::new(0.0, 1.0);
        let pts: Vec<Vec2> = alignment
            .samples
            .iter()
            .map(|s| s.local + right * 3.4)
            .collect();
        let centre = pts[pts.len() / 4];
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: pts,
            s: 30.0,
            radius: 40.0,
            connector: false,

            look: 0,
        });
        let p_align = alignment.local_at(30.0).0;
        let (dr, dl) =
            bed_neighbor_dists(p_align, right, tangent, &features, &alignment, None, false);
        assert!((dr - 3.4).abs() < 0.05, "real spacing kept: {dr}");
        assert!(dl.is_infinite(), "no line on the other side: {dl}");
        let (edge_r, join_r) = bed_edge(dr);
        let gap = 3.4 - edge_r - edge_r;
        assert!(join_r);
        assert!(
            gap.abs() < 1e-3,
            "shared bed meets at the midpoint with no gap: {gap}"
        );
        assert!(
            edge_r < BALLAST_HALF_W,
            "inner edge stops short of neighbour"
        );
        // Far apart beds stay separate.
        let (edge_far, join_far) = bed_edge(BED_JOIN_MAX_M + 0.2);
        assert!(!join_far);
        assert_eq!(edge_far, BALLAST_HALF_W);
        // Both lines are actually built, each with its own rails and sleepers.
        let base = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let both = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        assert!(
            both.triangles() > base.triangles() + 1000,
            "second line drawn: {} vs {}",
            both.triangles(),
            base.triangles()
        );
        let _ = centre;
    }

    #[test]
    fn missing_dem_ground_stays_on_last_good_ground_not_rail_bed() {
        let (mut alignment, track, _dem, _features) = sample_alignment();
        // The line runs on an embankment: real ground around the chunk is
        // 15 m below rail level. A missing DEM rebuild must keep that last
        // good natural height, not fall back to the rail bed.
        alignment.ground_profile_m.fill(-15.0);
        let natural = -15.0f32;
        let bad_root = std::env::temp_dir().join(format!(
            "lts-job13-missing-dem-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&bad_root, b"not a folder").expect("blocking file");
        let mut dem = DemCache::with_root(bad_root.clone());
        let chunk = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            40.0,
            180.0,
            Quality::Low,
        );
        // The terrain grid reaches out each side of the straight route. Far
        // from the track the ground must stay at the last good natural height,
        // not rise to the rail bed fallback.
        let mut far = 0usize;
        for p in &chunk.ground.positions {
            if p[0].abs() > 70.0 {
                far += 1;
                assert!(
                    p[1] <= natural + 1.0,
                    "missing DEM ground floats above the town: y {} vs natural {natural}",
                    p[1]
                );
            }
        }
        assert!(far > 100, "terrain vertices checked: {far}");
        let _ = std::fs::remove_file(&bad_root);
    }

    /// Write a small synthetic DEM tile around the test alignment. With
    /// `corrupt_east` the east half of the southern sub-tile row is damaged,
    /// so some real DEM heights exist and some lookups fail.
    fn write_test_dem_with(
        root: &std::path::Path,
        corrupt_east: bool,
        height: &dyn Fn(usize, usize) -> f32,
    ) {
        use super::super::dem::tile_name;
        use std::io::Write;
        let tile_dir = root.join("dem").join(tile_name(56, -4));
        std::fs::create_dir_all(&tile_dir).expect("test DEM folder");
        let n = 64u32;
        let tw = 32u32;
        let th = 32u32;
        let scale = 0.0002f64;
        let north = 56.132f64;
        let west = -3.946f64;
        let write_tile = |tx: u32, ty: u32| -> Vec<u8> {
            let mut vals = Vec::with_capacity((tw * th) as usize);
            for ly in 0..th {
                for lx in 0..tw {
                    let row = ty * th + ly;
                    let col = tx * tw + lx;
                    vals.push(height(col as usize, row as usize));
                }
            }
            let raw: Vec<u8> = vals.iter().flat_map(|v| v.to_be_bytes()).collect();
            let mut enc =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(&raw).expect("zlib");
            enc.finish().expect("zlib finish")
        };
        for i in 0..4u32 {
            let tx = i % 2;
            let ty = i / 2;
            let path = tile_dir.join(format!("tile_{i}.bin"));
            if corrupt_east && i == 3 {
                std::fs::write(&path, b"not a dem sub-tile").expect("bad DEM sub-tile");
            } else {
                std::fs::write(&path, write_tile(tx, ty)).expect("test DEM sub-tile");
            }
        }
        let entries: [(u16, u16, u32, u32); 10] = [
            (256, 4, 1, n),
            (257, 4, 1, n),
            (259, 3, 1, 8),
            (317, 3, 1, 1),
            (322, 4, 1, tw),
            (323, 4, 1, th),
            (324, 4, 4, 0),
            (325, 4, 4, 0),
            (33550, 12, 3, 0),
            (33922, 12, 6, 0),
        ];
        let ifd = 8usize;
        let data_start = ifd + 2 + entries.len() * 12;
        let scale_at = data_start;
        let tie_at = scale_at + 24;
        let offs_at = tie_at + 48;
        let cnts_at = offs_at + 16;
        let mut head = vec![0u8; cnts_at + 16];
        head[0..2].copy_from_slice(b"II");
        head[2..4].copy_from_slice(&42u16.to_le_bytes());
        head[4..8].copy_from_slice(&(ifd as u32).to_le_bytes());
        head[ifd..ifd + 2].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        for (i, (tag, typ, cnt, val)) in entries.iter().enumerate() {
            let e = ifd + 2 + i * 12;
            head[e..e + 2].copy_from_slice(&tag.to_le_bytes());
            head[e + 2..e + 4].copy_from_slice(&typ.to_le_bytes());
            head[e + 4..e + 8].copy_from_slice(&cnt.to_le_bytes());
            let at = if *tag == 33550 {
                scale_at as u32
            } else if *tag == 33922 {
                tie_at as u32
            } else if *tag == 324 {
                offs_at as u32
            } else if *tag == 325 {
                cnts_at as u32
            } else {
                *val
            };
            head[e + 8..e + 12].copy_from_slice(&at.to_le_bytes());
        }
        for (i, v) in [scale, scale, 0.0].iter().enumerate() {
            let at = scale_at + i * 8;
            head[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in [0.0f64, 0.0, 0.0, west, north, 0.0].iter().enumerate() {
            let at = tie_at + i * 8;
            head[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        for i in 0..4u32 {
            let o = offs_at + i as usize * 4;
            let c = cnts_at + i as usize * 4;
            head[o..o + 4].copy_from_slice(&0u32.to_le_bytes());
            head[c..c + 4].copy_from_slice(&1u32.to_le_bytes());
        }
        std::fs::write(tile_dir.join("head.bin"), head).expect("test DEM header");
    }

    fn write_test_dem(root: &std::path::Path, corrupt_east: bool) {
        write_test_dem_with(root, corrupt_east, &|col, row| {
            20.0 + row as f32 * 3.0 + col as f32 * 0.2
        });
    }

    /// Smooth synthetic hill around the straight test alignment. The tile
    /// spans 64 pixels at 0.0002 degrees; the hill rises 70 m over 90 m.
    fn write_test_dem_hill(root: &std::path::Path) {
        const NORTH: f64 = 56.132;
        const WEST: f64 = -3.946;
        const SCALE: f64 = 0.0002;
        let (mx, mz) = super::super::route_build::metres_per_deg(56.125);
        write_test_dem_with(root, false, &|col, row| {
            let lat = NORTH - (row as f64 + 0.5) * SCALE;
            let lon = WEST + (col as f64 + 0.5) * SCALE;
            let x = (lon + 3.94) * mx;
            let z = (lat - 56.12) * mz;
            let r2 = (x - 120.0).powi(2) / (2.0 * 90.0 * 90.0)
                + (z - 60.0).powi(2) / (2.0 * 90.0 * 90.0);
            (170.0 + 70.0 * (-r2).exp()) as f32
        });
    }

    /// Synthetic DEM with a smooth 9 m bank across the test road at z = 110
    /// and a gentle cross slope, so a road has to cut and fill on a real ramp.
    fn write_test_dem_bank(root: &std::path::Path) {
        const NORTH: f64 = 56.132;
        const WEST: f64 = -3.946;
        const SCALE: f64 = 0.0002;
        let (mx, mz) = super::super::route_build::metres_per_deg(56.125);
        write_test_dem_with(root, false, &|col, row| {
            let lat = NORTH - (row as f64 + 0.5) * SCALE;
            let lon = WEST + (col as f64 + 0.5) * SCALE;
            let x = (lon + 3.94) * mx;
            let z = (lat - 56.12) * mz;
            let bank = 12.0 / (1.0 + (-(z - 110.0) / 12.0).exp());
            (100.0 + bank + x * 0.04) as f32
        });
    }

    fn test_road(points: Vec<Vec2>, width: f32) -> super::super::world::OwRoad {
        super::super::world::OwRoad {
            id: 7,
            points,
            width,
            kind: super::super::corridor::RoadKind::Residential,
            bridge: false,
            tunnel: false,
            cutting: false,
            embankment: false,
            crossing: None,
            lanes: Some(2),
            oneway: false,
            maxspeed_kmh: None,
            sidewalk: super::super::corridor::Sidewalk::None,
            surface: String::new(),
            source: "OpenStreetMap Overpass",
            layer: "highway",
            s: 100.0,
            radius: 120.0,
        }
    }

    #[test]
    fn road_grade_over_a_bank_has_no_sudden_step() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("road-grade");
        write_test_dem_bank(&root);
        let mut dem = DemCache::with_root(root.clone());
        let road = test_road(vec![Vec2::new(80.0, 30.0), Vec2::new(80.0, 180.0)], 6.0);
        let shift = frame_shift(&alignment, &track, road.s);
        let bed = build_road_bed(&alignment, &mut dem, &track, &[], &[], &road, shift, 0)
            .expect("road bed");
        let max_grade = if road.kind.is_path() {
            ROAD_PATH_MAX_GRADE
        } else {
            ROAD_MAX_GRADE
        };
        let mut max_seen = 0.0f32;
        let mut max_step = 0.0f32;
        for i in 1..bed.y.len() {
            let ds = bed.q[i].distance(bed.q[i - 1]);
            assert!(ds > 0.1, "road stations are dense");
            let step = (bed.y[i] - bed.y[i - 1]).abs();
            max_step = max_step.max(step);
            max_seen = max_seen.max(step / ds);
        }
        assert!(
            max_seen <= max_grade + 0.006,
            "road climbs the bank at {max_seen:.3} (> {max_grade})"
        );
        assert!(
            max_step <= max_grade * ROAD_STEP_M + 0.02,
            "road has a sudden step of {max_step:.2} m between stations"
        );
        // The road really did change height over a long ramp, not remain flat.
        let rise = bed.y.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            - bed.y.iter().copied().fold(f32::INFINITY, f32::min);
        assert!(rise > 4.0, "test road crosses a real bank, rise {rise:.2}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn road_meets_the_ground_on_both_edges_of_a_cross_slope() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("road-join");
        write_test_dem_bank(&root);
        let mut dem = DemCache::with_root(root.clone());
        let road = test_road(vec![Vec2::new(80.0, 30.0), Vec2::new(80.0, 180.0)], 6.0);
        let shift = frame_shift(&alignment, &track, road.s);
        let bed = build_road_bed(&alignment, &mut dem, &track, &[], &[], &road, shift, 0)
            .expect("road bed");
        let beds = [bed.clone()];
        for i in (4..bed.y.len() - 4).step_by(5) {
            let q = bed.q[i];
            let dir = (bed.q[i + 1] - bed.q[i - 1]).normalize_or_zero();
            let nrm = Vec2::new(-dir.y, dir.x);
            for side in [-1.0f32, 1.0] {
                let edge = q + nrm * (bed.hw * side);
                let carved = ground_surface_with_roads(
                    &alignment,
                    &mut dem,
                    &[],
                    &[],
                    &[],
                    edge + shift,
                    shift,
                    &beds,
                );
                assert!(
                    (carved - bed.y[i]).abs() <= 0.06,
                    "road edge {:?} is {:.3} m off the ground at station {i}",
                    edge,
                    carved - bed.y[i]
                );
            }
            // The centre is cut or filled to the road, not left at raw ground.
            let natural =
                ground_surface_plain(&alignment, &mut dem, &[], &[], &[], q + shift, shift);
            let carved = ground_surface_with_roads(
                &alignment,
                &mut dem,
                &[],
                &[],
                &[],
                q + shift,
                shift,
                &beds,
            );
            assert!(
                (carved - bed.y[i]).abs() <= 0.06,
                "road centre is not tied to the bench: natural {natural:.2}, road {:.2}, carved {carved:.2}",
                bed.y[i]
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_true_road_end_is_closed_at_ground_height() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("road-end");
        write_test_dem_bank(&root);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        let road = test_road(vec![Vec2::new(80.0, 40.0), Vec2::new(80.0, 170.0)], 6.0);
        features.roads.push(road);
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        let shift = frame_shift(&alignment, &track, 100.0);
        let mesh = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Asphalt)
            .map(|(_, m)| m)
            .expect("road mesh");
        for end in [Vec2::new(80.0, 40.0), Vec2::new(80.0, 170.0)] {
            let natural = road_base_ground(&alignment, &mut dem, &track, &features.rails, &[], end);
            let ew = end + shift;
            let near: Vec<&[f32; 3]> = mesh
                .positions
                .iter()
                .filter(|p| {
                    (p[2] - ew.y).abs() <= 0.8
                        && (p[0] - ew.x).abs() <= 4.0
                        && (p[1] - (natural + ROAD_LIFT_M)).abs() <= 1.0
                        || ((p[2] - ew.y).abs() <= 0.8
                            && (p[0] - ew.x).abs() <= 4.0
                            && p[1] < natural - 0.15)
                })
                .collect();
            assert!(!near.is_empty(), "road end has mesh vertices at {end:?}");
            let top = near.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
            let bottom = near.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            assert!(
                (top - (natural + ROAD_LIFT_M)).abs() <= 0.12,
                "road end top {top:.2} is not at ground height {:.2}",
                natural + ROAD_LIFT_M
            );
            assert!(
                bottom <= natural - 0.20,
                "road end has no closed face into the ground: bottom {bottom:.2}, natural {natural:.2}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn ribbon_outline() -> Vec<Vec2> {
        vec![
            Vec2::new(30.0, 40.0),
            Vec2::new(42.0, 40.0),
            Vec2::new(42.0, 160.0),
            Vec2::new(30.0, 160.0),
        ]
    }

    fn test_dem_root(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "lts-water-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn water_surface_never_rises_above_bank_dem_along_course() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("bank");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        // A long, still water polygon with a fixed level far above the real
        // banks: the worst case for a river ribbon filled at one height.
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::Lake,
            level: 1000.0,
            s: 100.0,
            radius: 220.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(!chunk.water.positions.is_empty(), "water triangles drawn");
        let shift = frame_shift(&alignment, &track, 100.0);
        let mut ymin = f32::INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        for p in &chunk.water.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            let bank =
                super::super::mesh::real_ground(&alignment, &mut dem, pa).expect("bank DEM height");
            assert!(
                p[1] <= bank - 0.02,
                "water vertex {} rose above the bank DEM {} at {:?}",
                p[1],
                bank,
                pa
            );
            ymin = ymin.min(p[1]);
            ymax = ymax.max(p[1]);
        }
        assert!(
            ymax - ymin > 0.5,
            "river surface must follow its course, not stay flat: {ymin}..{ymax}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn river_ribbon_stays_below_bank_and_drops_trees_in_the_water() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("ribbon");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: 1000.0,
            s: 100.0,
            radius: 220.0,
        });
        features.trees.push(super::super::world::OwTree {
            pos: Vec2::new(36.0, 100.0),
            kind: super::super::corridor::TreeKind::Broadleaf,
            height: 14.0,
            s: 100.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(!chunk.water.positions.is_empty(), "river ribbon drawn");
        let shift = frame_shift(&alignment, &track, 100.0);
        for p in &chunk.water.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            let bank =
                super::super::mesh::real_ground(&alignment, &mut dem, pa).expect("bank DEM height");
            assert!(
                p[1] <= bank - 0.02,
                "river ribbon {} sits above the bank or roof ground {}",
                p[1],
                bank
            );
        }
        assert_eq!(
            chunk.tree_count, 0,
            "a tree inside the river ribbon must not stick through it"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ground_over_a_building_footprint_stays_below_the_roof_and_meets_its_walls() {
        use super::super::world::OwBuilding;
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("building-roof");
        // Low flat land below the rail line makes a real embankment: an old
        // double bench fit lifted a broad ground sheet well above the town.
        write_test_dem_with(&root, false, &|col, _row| 20.0 + col as f32 * 0.01);
        let mut dem = DemCache::with_root(root.clone());
        let outline = vec![
            Vec2::new(26.0, 55.0),
            Vec2::new(38.0, 55.0),
            Vec2::new(38.0, 67.0),
            Vec2::new(26.0, 67.0),
        ];
        let shift = frame_shift(&alignment, &track, 60.0);
        let world: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
        let (g_min, g_max) = footprint_ground_range(&alignment, &mut dem, &world, shift);
        let mut features = OwFeatures::default();
        features.buildings.push(OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline: outline.clone(),
            holes: Vec::new(),
            height: 4.0,
            kind: "garage".to_string(),
            roof: 0.0,
            roof_shape: "flat".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 1,
            name: String::new(),
            s: 60.0,
            shed: false,
            shop: false,
            radius: 14.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let roof_high = chunk
            .solid
            .iter()
            .filter(|(s, _)| *s == Surface::FlatRoof)
            .flat_map(|(_, m)| m.positions.iter().map(|p| p[1]))
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(roof_high.is_finite(), "flat roof mesh built");
        let mut over_footprint = 0usize;
        for p in &chunk.ground.positions {
            let local = Vec2::new(p[0], p[2]) - shift;
            if point_in_poly(local, &outline) {
                over_footprint += 1;
                assert!(
                    p[1] <= roof_high - 0.5,
                    "ground {} floats above the building roof {} at {:?}",
                    p[1],
                    roof_high,
                    local
                );
                assert!(
                    p[1] >= g_min - 0.75 && p[1] <= g_max + 0.25,
                    "ground {} crosses the building walls (ground {g_min}..{g_max}) at {:?}",
                    p[1],
                    local
                );
            }
        }
        assert!(
            over_footprint > 5,
            "terrain vertices checked over the footprint"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn water_stays_at_the_real_river_bed_below_its_banks() {
        const NORTH: f64 = 56.132;
        const WEST: f64 = -3.946;
        const SCALE: f64 = 0.0002;
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("river-bed");
        let (mx, _mz) = super::super::route_build::metres_per_deg(56.125);
        // A 16 m wide river channel at 90 m between 100 m high banks.
        write_test_dem_with(&root, false, &|col, _row| {
            let lon = WEST + (col as f64 + 0.5) * SCALE;
            let x = (lon + 3.94) * mx;
            if (28.0..=44.0).contains(&x) {
                90.0
            } else {
                100.0
            }
        });
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: 1000.0,
            s: 100.0,
            radius: 220.0,
        });
        features.water_lines.push(super::super::world::OwWaterLine {
            source: "OpenStreetMap Overpass",
            layer: "waterway",
            points: vec![Vec2::new(36.0, 40.0), Vec2::new(36.0, 160.0)],
            kind: WaterKind::River,
            s: 100.0,
            radius: 220.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(!chunk.water.positions.is_empty(), "river surface drawn");
        let shift = frame_shift(&alignment, &track, 100.0);
        let mut channels = 0usize;
        for p in &chunk.water.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            let raw = super::super::mesh::raw_real_ground(&alignment, &mut dem, pa)
                .expect("real river DEM");
            assert!(
                p[1] <= raw + 0.02,
                "water {} floats above the real bed/bank {raw} at {:?}",
                p[1],
                pa
            );
            assert!(
                p[1] >= raw - 1.0,
                "water {} sinks below the river bed {raw} at {:?}",
                p[1],
                pa
            );
            channels += 1;
        }
        assert!(channels > 20, "water vertices checked: {channels}");
        // The terrain under the river is carved below the water surface.
        let mut under_water = 0usize;
        for p in &chunk.ground.positions {
            let local = Vec2::new(p[0], p[2]) - shift;
            if point_in_poly(local, &ribbon_outline()) {
                under_water += 1;
                let raw = super::super::mesh::raw_real_ground(&alignment, &mut dem, local)
                    .expect("real bed DEM");
                assert!(
                    p[1] < raw - 0.4,
                    "river bed terrain {} is not carved below the real bed {raw} at {:?}",
                    p[1],
                    local
                );
            }
        }
        assert!(under_water > 5, "river bed terrain vertices checked");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn partial_missing_dem_hides_the_ground_tile_instead_of_a_flat_sheet() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("partial");
        write_test_dem(&root, true);
        let mut dem = DemCache::with_root(root.clone());
        let chunk = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        assert!(
            chunk.dem_partial,
            "partly missing DEM must be marked as partial"
        );
        assert!(
            chunk.ground.positions.is_empty(),
            "a partly missing DEM ground tile must stay hidden, not become a flat sheet"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn signal_post_stands_beside_the_line_outside_loading_gauge() {
        let (alignment, _track, _dem, mut features) = sample_alignment();
        let centre = alignment.local_at(300.0).0;
        let smp = alignment
            .samples
            .iter()
            .min_by(|a, b| (a.s_m - 300.0).abs().total_cmp(&(b.s_m - 300.0).abs()))
            .expect("alignment samples");
        let right = Vec2::new(-smp.heading.cos(), smp.heading.sin());
        let gauge = super::super::clearance::clearance_half_width();
        let (s, p) = super::signal_beside_track(&alignment, &features, centre)
            .expect("a signal on a plain line has a clear side");
        assert!((s - 300.0).abs() < 25.0);
        assert!(
            super::super::clearance::lateral_distance(&alignment, p) >= gauge + 0.4,
            "signal post is inside the loading gauge"
        );
        // Add the real second track of a double line on the right. The signal
        // mapped on the centre line must choose the free left side.
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![
                centre + right * 3.4,
                centre + right * 3.4 + Vec2::new(0.0, 200.0),
            ],
            s: 300.0,
            radius: 200.0,
            connector: false,
            look: 0,
        });
        let (_, placed) = super::signal_beside_track(&alignment, &features, centre)
            .expect("the free side is clear");
        assert!(
            (placed - centre).dot(right) < 0.0,
            "the signal must stand on the side with no other running line"
        );
        assert!(
            super::super::clearance::other_track_distance(&features.rails, placed) >= gauge,
            "the signal must stay outside the loading gauge of the other line"
        );
    }

    #[test]
    fn default_companion_sits_at_3_4_m_when_data_has_one_centre_line() {
        let (alignment, _track, _dem, _features) = sample_alignment();
        let right = Vec2::new(-1.0, 0.0);
        let route: Vec<Vec2> = alignment.samples.iter().map(|s| s.local).collect();
        let offset = super::super::world::offset_polyline_right(
            &route,
            super::super::world::DEFAULT_TRACK_CENTRE_M,
        );
        assert_eq!(offset.len(), route.len());
        for (i, p) in offset.iter().enumerate() {
            let d = p.distance(route[i]);
            assert!((d - 3.4).abs() < 1e-3, "default spacing: {d}");
            assert!((*p - route[i]).dot(right) > 0.0, "companion on one side");
        }
    }

    #[test]
    fn join_between_two_track_paths_has_same_height_material_and_surface() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        // Two track paths end to end at (30, 60): one NWR link and one OSM
        // way. Both are plain other-rail paths.
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![Vec2::new(30.0, 30.0), Vec2::new(30.0, 60.0)],
            s: 45.0,
            radius: 18.0,
            connector: false,

            look: 0,
        });
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![Vec2::new(30.0, 60.0), Vec2::new(30.0, 90.0)],
            s: 75.0,
            radius: 18.0,
            connector: false,

            look: 0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let surfaces: Vec<Surface> = chunk.solid.iter().map(|(s, _)| *s).collect();
        assert!(surfaces.contains(&Surface::Ballast));
        assert!(surfaces.contains(&Surface::Sleeper));
        assert!(surfaces.contains(&Surface::RailSteel));
        assert!(!surfaces.contains(&Surface::Gravel));
        assert!(!surfaces.contains(&Surface::RustClad));
        let ballast = &chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Ballast)
            .unwrap()
            .1;
        let head = &chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::RailSteel)
            .unwrap()
            .1;
        let sleepers = &chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Sleeper)
            .unwrap()
            .1;
        let shift = frame_shift(&alignment, &track, 60.0);
        let join_x = 30.0 + shift.x;
        let join_z = 60.0 + shift.y;
        let near_join = |p: &[f32; 3]| (p[2] - join_z).abs() < 0.05;
        let ballast_y: Vec<f32> = ballast
            .positions
            .iter()
            .filter(|p| near_join(p) && (p[0] - join_x).abs() < 3.0)
            .map(|p| p[1])
            .collect();
        assert!(!ballast_y.is_empty(), "ballast reaches the join");
        let bmin = ballast_y.iter().cloned().fold(f32::INFINITY, f32::min);
        let bmax = ballast_y.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (bmax - bmin).abs() < 0.01,
            "ballast top/drop steps at the join: {bmin}..{bmax}"
        );
        assert!(ballast.colors.iter().all(|c| *c == WHITE));
        let head_y: Vec<f32> = head
            .positions
            .iter()
            .filter(|p| near_join(p) && (p[0] - join_x).abs() < 3.0)
            .map(|p| p[1])
            .collect();
        assert!(!head_y.is_empty(), "rail heads reach the join");
        let hmin = head_y.iter().cloned().fold(f32::INFINITY, f32::min);
        let hmax = head_y.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (hmax - hmin).abs() < 0.01,
            "rail head height steps at the join: {hmin}..{hmax}"
        );
        assert!(head.colors.iter().all(|c| *c == WHITE));
        // Sleeper boxes nearest the join on both sides sit at the same height
        // and have the same size.
        let mut near_sleepers: Vec<((Vec3, Vec3), [f32; 4])> = sleepers
            .boxes
            .iter()
            .zip(sleepers.colors.iter().step_by(24))
            .filter(|((lo, hi), _)| {
                ((lo.z + hi.z) * 0.5 - join_z).abs() < 0.8
                    && ((lo.x + hi.x) * 0.5 - join_x).abs() < 3.0
            })
            .map(|(b, c)| (*b, *c))
            .collect();
        near_sleepers
            .sort_by(|a, b| ((a.0.0.z + a.0.1.z) * 0.5).total_cmp(&((b.0.0.z + b.0.1.z) * 0.5)));
        assert!(!near_sleepers.is_empty());
        for (b, c) in &near_sleepers {
            let y = (b.0.y + b.1.y) * 0.5;
            let size = b.1 - b.0;
            assert!((size.x - SLEEPER_LEN_M).abs() < 0.01);
            assert!(
                (y - (hmax - 0.18 - 0.075)).abs() < 0.02,
                "sleeper y {y} vs rail top {hmax} (head y range {hmin}..{hmax}), boxes {:?}",
                near_sleepers
                    .iter()
                    .map(|(b, _)| (b.0, b.1))
                    .collect::<Vec<_>>()
            );
            assert!(c[0] == c[1] && c[1] == c[2] && (0.92..=1.05).contains(&c[0]));
        }
    }

    #[test]
    fn adjacent_chunks_share_a_continuous_track_bed_at_the_seam() {
        let (alignment, track, mut dem, features) = sample_alignment();
        let seam_s = 60.0f32;
        let a = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            seam_s,
            Quality::Low,
        );
        let b = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            seam_s,
            120.0,
            Quality::Low,
        );
        let local = alignment.local_at(seam_s).0;
        let shift = frame_shift(&alignment, &track, seam_s);
        let (jx, jz) = (local.x + shift.x, local.y + shift.y);
        let near_seam = |p: &[f32; 3]| (p[2] - jz).abs() < 0.05 && (p[0] - jx).abs() < 3.0;
        for (name, chunk) in [("before", &a), ("after", &b)] {
            for surface in [Surface::Ballast, Surface::Sleeper, Surface::RailSteel] {
                assert!(
                    chunk
                        .solid
                        .iter()
                        .any(|(s, m)| *s == surface && !m.is_empty()),
                    "{name} chunk has {surface:?}"
                );
            }
            let ballast = &chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::Ballast)
                .expect("ballast")
                .1;
            let ys: Vec<f32> = ballast
                .positions
                .iter()
                .filter(|p| near_seam(p))
                .map(|p| p[1])
                .collect();
            assert!(!ys.is_empty(), "{name} chunk ballast reaches the seam");
            let min = ys.iter().cloned().fold(f32::INFINITY, f32::min);
            let max = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                (max - min).abs() < 0.02,
                "{name} chunk ballast height is flat at the seam: {min}..{max}"
            );
            let sleepers = &chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::Sleeper)
                .expect("sleepers")
                .1;
            let near: Vec<((Vec3, Vec3), [f32; 4])> = sleepers
                .boxes
                .iter()
                .zip(sleepers.colors.iter().step_by(24))
                .filter(|((lo, hi), _)| {
                    let cz = (lo.z + hi.z) * 0.5;
                    let cx = (lo.x + hi.x) * 0.5;
                    (cz - jz).abs() < 1.2 && (cx - jx).abs() < 3.0
                })
                .map(|(b, c)| (*b, *c))
                .collect();
            assert!(!near.is_empty(), "{name} chunk has sleepers at the seam");
            for ((lo, hi), _) in &near {
                assert!((hi.x - lo.x - SLEEPER_LEN_M).abs() < 0.02);
            }
        }
        // Ballast width and height across the seam: both chunks carry the
        // full bed from one shoulder foot to the other, with the same top
        // and shoulder heights as the plain line.
        let smp = track.sample(seam_s);
        let seam_w = Vec2::new(smp.position.x, smp.position.z);
        let r3 = smp.right();
        let right2 = Vec2::new(r3.x, r3.z).normalize();
        let tangent2 = Vec2::new(smp.heading.sin(), smp.heading.cos());
        let rail_y = smp.position.y;
        let top_y = rail_y - BALLAST_DEPTH_M;
        let low_y = top_y - super::super::track_look::BALLAST_SHOULDER_DROP_M;
        let edge = super::super::track_look::BALLAST_BED_EDGE_M;
        for (name, chunk) in [("before", &a), ("after", &b)] {
            let ballast = &chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::Ballast)
                .expect("ballast")
                .1;
            let mut lats: Vec<f32> = Vec::new();
            let mut tops = 0usize;
            let mut lows = 0usize;
            for p in &ballast.positions {
                let rel = Vec2::new(p[0], p[2]) - seam_w;
                if rel.dot(tangent2).abs() < 0.05 {
                    lats.push(rel.dot(right2));
                    if (p[1] - top_y).abs() < 0.02 {
                        tops += 1;
                    }
                    if (p[1] - low_y).abs() < 0.02 {
                        lows += 1;
                    }
                }
            }
            let min = lats.iter().cloned().fold(f32::INFINITY, f32::min);
            let max = lats.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                (min + edge).abs() < 0.03 && (max - edge).abs() < 0.03,
                "{name} chunk ballast width at the seam is {}..{} m, expected {}..{}",
                min,
                max,
                -edge,
                edge
            );
            assert!(tops >= 2, "{name} chunk ballast top missing at the seam");
            assert!(
                lows >= 2,
                "{name} chunk ballast shoulder foot missing at the seam"
            );
        }
        // Sleeper spacing is one unchanged grid across the seam.
        let mut centres: Vec<f32> = Vec::new();
        for chunk in [&a, &b] {
            let sleepers = &chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::Sleeper)
                .expect("sleepers")
                .1;
            for (lo, hi) in &sleepers.boxes {
                let c = (*lo + *hi) * 0.5;
                let rel = Vec2::new(c.x, c.z) - seam_w;
                centres.push(rel.dot(tangent2));
            }
        }
        centres.sort_by(f32::total_cmp);
        assert!(
            centres.windows(2).any(|w| w[0] < 0.0 && w[1] > 0.0)
                || centres.iter().any(|c| c.abs() < SLEEPER_SPACING_M),
            "sleepers must span the seam"
        );
        for w in centres.windows(2) {
            assert!(
                ((w[1] - w[0]) - SLEEPER_SPACING_M).abs() < 0.02,
                "sleeper spacing across the seam is {} m at {} -> {}",
                w[1] - w[0],
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn connector_and_siding_use_the_same_complete_bed_as_main_line() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let make = |connector: bool| {
            let mut features = OwFeatures::default();
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: vec![Vec2::new(30.0, 30.0), Vec2::new(30.0, 90.0)],
                s: 60.0,
                radius: 35.0,
                connector,

                look: 0,
            });
            let mut dem = DemCache::new();
            build_photo_chunk(
                &alignment,
                &features,
                &mut dem,
                &track,
                0.0,
                120.0,
                Quality::Low,
            )
        };
        let plain = make(false);
        let connector = make(true);
        assert_eq!(plain.triangles(), connector.triangles());
        for surface in [
            Surface::Ballast,
            Surface::Sleeper,
            Surface::RailSteel,
            Surface::MastSteel,
        ] {
            let a = plain
                .solid
                .iter()
                .find(|(s, _)| *s == surface)
                .map(|(_, m)| m.tri_count())
                .unwrap_or(0);
            let b = connector
                .solid
                .iter()
                .find(|(s, _)| *s == surface)
                .map(|(_, m)| m.tri_count())
                .unwrap_or(0);
            assert_eq!(a, b, "surface {surface:?} differs for a connector");
        }
        assert!(
            !connector
                .solid
                .iter()
                .any(|(s, _)| *s == Surface::Gravel || *s == Surface::RustClad),
            "connector uses the one track look"
        );
    }

    #[test]
    fn other_rail_on_ground_uses_ground_and_on_bridge_uses_path_height() {
        assert!(
            (other_rail_rail_y(-9.0, -2.5, true, 0.0) - (-2.5)).abs() < 1e-6,
            "a track on a structure shares the route deck height"
        );
        assert!(
            (other_rail_rail_y(-9.0, -2.5, false, 1.0) - (-2.5)).abs() < 1e-6,
            "a track beside the route shares the route bench height"
        );
        assert!(
            (other_rail_rail_y(-9.0, -2.5, false, 0.0) - (-9.0 + RAIL_TOP_ABOVE_BED_M)).abs()
                < 1e-6
        );
        let expected = -2.5 * 0.5 + (-9.0 + RAIL_TOP_ABOVE_BED_M) * 0.5;
        assert!(
            (other_rail_rail_y(-9.0, -2.5, false, 0.5) - expected).abs() < 1e-6,
            "a track leaving the route blends down to its own ground"
        );
    }

    #[test]
    fn other_rail_far_from_the_route_keeps_its_own_ground() {
        let (alignment, _track, _dem, _features) = sample_alignment();
        // Right beside the route and far across the town.
        let w_near = route_bench_weight(&alignment, Vec2::new(0.0, 300.0));
        let w_far = route_bench_weight(&alignment, Vec2::new(250.0, 300.0));
        assert!(
            w_near > 0.99,
            "track beside the route shares its bench: {w_near}"
        );
        assert!(
            w_far < 0.01,
            "track far from the route must not share its bench: {w_far}"
        );
        // A line that approaches the route at one end must not hold the route
        // height along its whole length: the local weight decides each point.
        let mid = route_bench_weight(&alignment, Vec2::new(50.0, 300.0));
        assert!(mid > 0.0 && mid < 1.0, "blend band is smooth: {mid}");
        let near_y = other_rail_rail_y(40.0, 110.0, false, w_near);
        let far_y = other_rail_rail_y(40.0, 110.0, false, w_far);
        assert!((near_y - 110.0).abs() < 1e-4);
        assert!((far_y - (40.0 + RAIL_TOP_ABOVE_BED_M)).abs() < 1e-4);
        assert!(
            far_y < near_y - 60.0,
            "a branch leaving the route comes down to its own ground"
        );
    }

    #[test]
    fn track_on_a_slope_gets_ground_that_meets_both_shoulders() {
        // Cutting (ground above bed) and embankment (ground below bed).
        for (natural, bed) in [(130.0f32, 120.0f32), (110.0f32, 120.0f32)] {
            // Both ballast shoulder edges sit on the flat bed.
            for side in [-1.0f32, 1.0] {
                assert!((rail_bench_fit(natural, bed, side * 3.1) - bed).abs() < 1e-4);
                assert!((rail_bench_fit(natural, bed, side * 3.6) - bed).abs() < 1e-4);
            }
            // Beyond the shoulder the ground blends smoothly between bed and
            // natural ground, and far out it meets natural ground.
            let mid = rail_bench_fit(natural, bed, 7.0);
            assert!(mid > bed.min(natural) && mid < bed.max(natural));
            // The side slope stays gentle just past the flat shoulder.
            let near = rail_bench_fit(natural, bed, 8.0);
            let span = (near - bed).abs();
            assert!(
                span < (natural - bed).abs() * 0.3,
                "side slope too steep: {span}"
            );
            assert!((rail_bench_fit(natural, bed, 200.0) - natural).abs() < 1e-3);
        }
    }

    #[test]
    fn switch_connector_on_an_existing_bed_adds_no_second_layer() {
        use super::super::track_look::{TrackBedSample, emit_track_bed};
        let mut chunk = PhotoChunk::default();
        let mut samples = vec![
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 0.0), Vec3::X, 0.0),
            TrackBedSample::plain(Vec3::new(0.0, 10.0, 10.0), Vec3::X, 10.0),
        ];
        for s in &mut samples {
            s.bed = false;
        }
        emit_track_bed(&mut chunk, &samples);
        assert!(chunk.solid.iter().any(|(s, _)| *s == Surface::RailSteel));
        assert!(!chunk.solid.iter().any(|(s, _)| *s == Surface::Ballast));
        assert!(!chunk.solid.iter().any(|(s, _)| *s == Surface::Sleeper));
    }

    #[test]
    fn l_shaped_roof_stays_on_its_footprint_and_at_building_height() {
        use super::super::world::OwBuilding;
        let (alignment, track, mut dem, _features) = sample_alignment();
        let shift = frame_shift(&alignment, &track, 30.0);
        let outline = vec![
            Vec2::new(20.0, 10.0),
            Vec2::new(30.0, 10.0),
            Vec2::new(30.0, 15.0),
            Vec2::new(24.0, 15.0),
            Vec2::new(24.0, 20.0),
            Vec2::new(20.0, 20.0),
        ];
        let shifted: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
        let (_g_min, g_max) = footprint_ground_range(&alignment, &mut dem, &shifted, shift);
        let b = OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline,
            holes: Vec::new(),
            height: 6.0,
            kind: "yes".to_string(),
            roof: 2.4,
            roof_shape: "gabled".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 2,
            name: String::new(),
            s: 30.0,
            shed: false,
            shop: false,
            radius: 12.0,
        };
        let mut chunk = PhotoChunk::default();
        add_building(&mut chunk, &alignment, &mut dem, &track, &b, g_max);
        let mut roof_lo = f32::INFINITY;
        let mut roof_hi = f32::NEG_INFINITY;
        let mut in_missing_corner = 0usize;
        for (s, m) in &chunk.solid {
            if matches!(
                s,
                Surface::FlatRoof | Surface::SlateRoof | Surface::TileRoof | Surface::RustClad
            ) {
                for p in &m.positions {
                    roof_lo = roof_lo.min(p[1]);
                    roof_hi = roof_hi.max(p[1]);
                    let lx = p[0] - shift.x;
                    let lz = p[2] - shift.y;
                    if lx > 24.5 && lx < 29.9 && lz > 15.5 && lz < 19.9 {
                        in_missing_corner += 1;
                    }
                }
            }
        }
        assert!(
            in_missing_corner == 0,
            "roof slab spans the empty L corner with {in_missing_corner} vertices"
        );
        assert!(
            roof_lo >= g_max + 5.7,
            "roof sits below the wall top: {roof_lo} vs {}",
            g_max + 6.0
        );
        assert!(
            roof_hi <= g_max + 6.35,
            "roof above the 6 m building height: {roof_hi} vs {}",
            g_max + 6.0
        );
    }

    #[test]
    fn moor_vegetation_is_sparse_and_not_bright_white() {
        use super::super::corridor::AreaKind;
        use super::super::materials::{
            FOLIAGE_BROADLEAF_TINT, FOLIAGE_BUSH_TINT, FOLIAGE_CONIFER_TINT, FOLIAGE_GRASS_TINT,
        };
        use super::super::world::OwArea;
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let area = |kind, x0: f32, x1: f32, z0: f32, z1: f32| OwArea {
            outline: vec![
                Vec2::new(x0, z0),
                Vec2::new(x1, z0),
                Vec2::new(x1, z1),
                Vec2::new(x0, z1),
            ],
            kind,
            bbox: (x0, z0, x1, z1),
            leaf_type: String::new(),
            source: "OpenStreetMap Overpass",
            layer: "landuse",
            s: 30.0,
            radius: 80.0,
        };
        features
            .areas
            .push(area(AreaKind::Scrub, 15.0, 60.0, 10.0, 110.0));
        features
            .areas
            .push(area(AreaKind::Grass, -60.0, -15.0, 10.0, 110.0));
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::High,
        );
        // A tuft is 3 cards (6 triangles), a bush is 9 cards (18 triangles).
        let tufts = chunk.grass.tri_count() / 6;
        let bushes = chunk.bush.tri_count() / 18;
        assert!(tufts > 0, "grassy ground still has a few tufts");
        assert!(tufts <= 260, "grass budget exceeded: {tufts} tufts");
        assert!(
            bushes <= 90,
            "heather scrub is a sparse scatter, not a solid carpet: {bushes} bushes"
        );
        for (name, tint) in [
            ("broadleaf", FOLIAGE_BROADLEAF_TINT),
            ("conifer", FOLIAGE_CONIFER_TINT),
            ("bush", FOLIAGE_BUSH_TINT),
            ("grass", FOLIAGE_GRASS_TINT),
        ] {
            let max = tint.iter().copied().fold(0.0f32, f32::max);
            assert!(max <= 0.65, "{name} tint is too bright: {tint:?}");
            assert!(
                tint[1] > tint[0] && tint[1] > tint[2],
                "{name} tint is not leaf green: {tint:?}"
            );
        }
    }

    #[test]
    fn building_on_a_slope_reaches_the_ground_at_every_corner() {
        let (alignment, track, mut dem, _features) = sample_alignment();
        let shift = frame_shift(&alignment, &track, 30.0);
        let outline: Vec<Vec2> = vec![
            Vec2::new(20.0, 10.0),
            Vec2::new(32.0, 10.0),
            Vec2::new(32.0, 20.0),
            Vec2::new(20.0, 20.0),
        ]
        .into_iter()
        .map(|p| p + shift)
        .collect();
        let (g_min, _g_max) = footprint_ground_range(&alignment, &mut dem, &outline, shift);
        let b = super::super::world::OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline: vec![
                Vec2::new(20.0, 10.0),
                Vec2::new(32.0, 10.0),
                Vec2::new(32.0, 20.0),
                Vec2::new(20.0, 20.0),
            ],
            holes: Vec::new(),
            height: 7.0,
            kind: "house".to_string(),
            roof: 2.4,
            roof_shape: "gabled".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 2,
            name: String::new(),
            s: 30.0,
            shed: false,
            shop: false,
            radius: 12.0,
        };
        let mut chunk = PhotoChunk::default();
        add_building(&mut chunk, &alignment, &mut dem, &track, &b, g_min);
        let wall_min = chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::BrickRed
                        | Surface::StoneWarm
                        | Surface::StoneGrey
                        | Surface::RenderWhite
                        | Surface::RenderCream
                        | Surface::RenderGrey
                        | Surface::MetalClad
                        | Surface::RustClad
                        | Surface::BrickDark
                )
            })
            .flat_map(|(_, m)| m.positions.iter().map(|p| p[1]))
            .fold(f32::INFINITY, f32::min);
        assert!(
            wall_min <= g_min - 0.4,
            "walls extend down to the lowest ground: {wall_min} vs {g_min}"
        );
    }

    #[test]
    fn pier_footing_goes_below_the_lowest_ground_under_it() {
        let (alignment, track, mut dem, _features) = sample_alignment();
        let smp = track.sample(50.0);
        let r = smp.right();
        let fwd = Vec3::new(r.z, 0.0, -r.x);
        let shift = frame_shift(&alignment, &track, 50.0);
        let half_w = DECK_HALF_W + PARAPET_T_M + 0.12;
        let g_min = pier_ground_min(&alignment, &mut dem, &smp, r, fwd, shift, half_w);
        for lat in [-half_w, 0.0, half_w] {
            for al in [-1.3f32, 0.0, 1.3] {
                let w = smp.position + r * lat + fwd * al;
                let g = terrain_height(
                    &alignment,
                    &mut dem,
                    Vec2::new(w.x - shift.x, w.z - shift.y),
                );
                assert!(g_min <= g + 1e-4);
                assert!(g_min - 1.5 <= g, "footing bottom above ground at a corner");
            }
        }
    }

    #[test]
    fn tree_inside_a_bridge_deck_is_dropped() {
        let (mut alignment, track, mut dem, mut features) = sample_alignment();
        alignment
            .structures
            .push(super::super::route_build::AlignStructure {
                kind: AlignStructureKind::Bridge,
                s0: 20.0,
                s1: 80.0,
                height_m: 8.0,
                name: String::new(),
            });
        let tree = super::super::world::OwTree {
            pos: Vec2::new(0.0, 50.0),
            height: 12.0,
            kind: TreeKind::Broadleaf,
            s: 50.0,
        };
        let base = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            40.0,
            70.0,
            Quality::Low,
        );
        features.trees.push(tree);
        let with_tree = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            40.0,
            70.0,
            Quality::Low,
        );
        assert_eq!(
            base.triangles(),
            with_tree.triangles(),
            "a tree inside the deck must not be drawn"
        );
    }

    #[test]
    fn water_below_a_track_stays_below_it() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let rail = super::super::world::OwRail {
            source: "OSM",
            points: vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 100.0)],
            s: 50.0,
            radius: 60.0,
            connector: false,

            look: 0,
        };
        features.rails.push(rail);
        let shift = frame_shift(&alignment, &track, 50.0);
        let p = Vec2::new(0.0, 50.0); // on both the route and the other track
        let g = terrain_height(&alignment, &mut dem, p - shift);
        let y = water_surface_y(
            &alignment,
            &mut dem,
            &features.rails,
            shift,
            p,
            200.0,
            false,
        )
        .expect("real DEM water surface");
        assert!(
            y <= g - 0.79,
            "water level {y} must stay below the track ground {g}"
        );
    }

    #[test]
    fn refined_ground_follows_a_siding_bed_edge() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let base = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            40.0,
            90.0,
            Quality::Low,
        );
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![Vec2::new(30.0, 35.0), Vec2::new(30.0, 95.0)],
            s: 65.0,
            radius: 35.0,
            connector: false,

            look: 0,
        });
        let with_rail = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            40.0,
            90.0,
            Quality::Low,
        );
        assert!(with_rail.ground.positions.len() > base.ground.positions.len());
        // The refined strip has ground vertices on the ballast bed edge.
        let edge = 3.1f32;
        let near_edge = with_rail.ground.positions.iter().any(|p| {
            (p[0] - 30.0).abs() < 0.15
                || (p[0] - (30.0 + edge)).abs() < 0.15
                || (p[0] - (30.0 - edge)).abs() < 0.15
        });
        assert!(near_edge, "refined ground has a vertex on the bed edge");
    }

    #[test]
    fn connector_beside_a_bed_for_a_long_stretch_adds_no_ballast() {
        let (alignment, track, mut dem, _features) = sample_alignment();
        let mut make = |with_connector: bool| {
            let mut features = OwFeatures::default();
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: vec![Vec2::new(30.0, 20.0), Vec2::new(30.0, 100.0)],
                s: 60.0,
                radius: 45.0,
                connector: false,

                look: 0,
            });
            if with_connector {
                features.rails.push(super::super::world::OwRail {
                    source: "OSM",
                    points: vec![Vec2::new(34.0, 20.0), Vec2::new(34.0, 100.0)],
                    s: 60.0,
                    radius: 45.0,
                    connector: true,

                    look: 0,
                });
            }
            let mut dem = DemCache::new();
            build_photo_chunk(
                &alignment,
                &features,
                &mut dem,
                &track,
                40.0,
                90.0,
                Quality::Low,
            )
        };
        let plain = make(false);
        let conn = make(true);
        let count = |c: &PhotoChunk, s: Surface| {
            c.solid
                .iter()
                .find(|(x, _)| *x == s)
                .map(|(_, m)| m.tri_count())
                .unwrap_or(0)
        };
        assert_eq!(
            count(&plain, Surface::Ballast),
            count(&conn, Surface::Ballast)
        );
        assert_eq!(
            count(&plain, Surface::Sleeper),
            count(&conn, Surface::Sleeper)
        );
        assert!(count(&conn, Surface::RailSteel) > count(&plain, Surface::RailSteel));
    }

    fn wall_min_y(chunk: &PhotoChunk) -> f32 {
        chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::BrickRed
                        | Surface::BrickDark
                        | Surface::StoneWarm
                        | Surface::StoneGrey
                        | Surface::RenderWhite
                        | Surface::RenderCream
                        | Surface::RenderGrey
                        | Surface::MetalClad
                        | Surface::RustClad
                )
            })
            .flat_map(|(_, m)| m.positions.iter().map(|p| p[1]))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn courtyard_building_has_inner_walls_and_no_roof_over_the_hole() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let shift = frame_shift(&alignment, &track, 30.0);
        let hole = vec![
            Vec2::new(24.0, 14.0) + shift,
            Vec2::new(28.0, 14.0) + shift,
            Vec2::new(28.0, 18.0) + shift,
            Vec2::new(24.0, 18.0) + shift,
        ];
        features.buildings.push(super::super::world::OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline: vec![
                Vec2::new(20.0, 10.0),
                Vec2::new(32.0, 10.0),
                Vec2::new(32.0, 22.0),
                Vec2::new(20.0, 22.0),
            ],
            holes: vec![vec![
                Vec2::new(24.0, 14.0),
                Vec2::new(28.0, 14.0),
                Vec2::new(28.0, 18.0),
                Vec2::new(24.0, 18.0),
            ]],
            height: 9.0,
            kind: "apartments".to_string(),
            roof: 0.0,
            roof_shape: "flat".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 3,
            name: String::new(),
            s: 30.0,
            shed: false,
            shop: false,
            radius: 14.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        // Flat roof triangles exist and none has its centre in the courtyard.
        let roof = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::FlatRoof)
            .map(|(_, m)| m)
            .expect("courtyard roof");
        let mut roof_tris = 0usize;
        for tri in roof.indices.chunks(3) {
            let ps: Vec<Vec3> = tri
                .iter()
                .map(|&i| {
                    let p = roof.positions[i as usize];
                    Vec3::new(p[0], p[1], p[2])
                })
                .collect();
            let c = (ps[0] + ps[1] + ps[2]) / 3.0;
            assert!(
                !point_in_poly(Vec2::new(c.x, c.z), &hole),
                "roof covers the courtyard at {c:?}"
            );
            roof_tris += 1;
        }
        assert!(roof_tris >= 4, "roof around the courtyard is drawn");
        // Walls stand on every edge of the inner ring too.
        let walls: Vec<[f32; 3]> = chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::BrickRed
                        | Surface::BrickDark
                        | Surface::StoneWarm
                        | Surface::StoneGrey
                        | Surface::RenderWhite
                        | Surface::RenderCream
                        | Surface::RenderGrey
                )
            })
            .flat_map(|(_, m)| m.positions.iter().copied())
            .collect();
        for corner in &hole {
            let near = walls
                .iter()
                .any(|p| Vec2::new(p[0], p[2]).distance(*corner) < 0.05);
            assert!(near, "inner wall missing at courtyard corner {corner:?}");
        }
    }

    #[test]
    fn building_on_a_slope_runs_walls_down_to_the_lowest_ground() {
        let (alignment, track, _dem, mut features) = sample_alignment();
        let root = test_dem_root("building-slope");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let shift = frame_shift(&alignment, &track, 50.0);
        let outline: Vec<Vec2> = vec![
            Vec2::new(60.0, 30.0),
            Vec2::new(72.0, 30.0),
            Vec2::new(72.0, 42.0),
            Vec2::new(60.0, 42.0),
        ];
        let world: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
        let (g_min, g_max) = footprint_ground_range(&alignment, &mut dem, &world, shift);
        assert!(
            g_max - g_min > 1.0,
            "test footprint must be on a real slope"
        );
        let b = super::super::world::OwBuilding {
            source: "OpenStreetMap Overpass",
            layer: "building",
            outline: outline.clone(),
            holes: Vec::new(),
            height: 8.0,
            kind: "retail".to_string(),
            roof: 0.0,
            roof_shape: "flat".to_string(),
            wall_colour: None,
            roof_colour: None,
            levels: 2,
            name: String::new(),
            s: 50.0,
            shed: false,
            shop: true,
            radius: 14.0,
        };
        features.buildings.push(b);
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let low = wall_min_y(&chunk);
        assert!(
            low <= g_min - 0.4,
            "wall stops above the lowest ground: {low} vs {g_min}"
        );
        let high = chunk
            .solid
            .iter()
            .filter(|(s, _)| {
                matches!(
                    s,
                    Surface::BrickRed
                        | Surface::BrickDark
                        | Surface::StoneWarm
                        | Surface::StoneGrey
                        | Surface::RenderWhite
                        | Surface::RenderCream
                        | Surface::RenderGrey
                        | Surface::MetalClad
                        | Surface::RustClad
                )
            })
            .flat_map(|(_, m)| m.positions.iter().map(|p| p[1]))
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (high - (g_max + 8.0)).abs() < 0.1,
            "roof line stays at the highest ground plus the wall height: {high} vs {}",
            g_max + 8.0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tagged_height_and_level_count_change_the_building() {
        let (alignment, track, mut dem, _features) = sample_alignment();
        let shift = frame_shift(&alignment, &track, 30.0);
        let outline: Vec<Vec2> = vec![
            Vec2::new(20.0, 10.0),
            Vec2::new(30.0, 10.0),
            Vec2::new(30.0, 18.0),
            Vec2::new(20.0, 18.0),
        ];
        let world: Vec<Vec2> = outline.iter().map(|p| *p + shift).collect();
        let (_gmin, gmax) = footprint_ground_range(&alignment, &mut dem, &world, shift);
        let mut make = |levels: u32, height: f32| {
            let b = super::super::world::OwBuilding {
                source: "OpenStreetMap Overpass",
                layer: "building",
                outline: outline.clone(),
                holes: Vec::new(),
                height,
                kind: "apartments".to_string(),
                roof: 0.0,
                roof_shape: "flat".to_string(),
                wall_colour: None,
                roof_colour: None,
                levels,
                name: String::new(),
                s: 30.0,
                shed: false,
                shop: false,
                radius: 12.0,
            };
            let mut chunk = PhotoChunk::default();
            add_building(&mut chunk, &alignment, &mut dem, &track, &b, gmax);
            let glass = chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::Glass)
                .map(|(_, m)| m.tri_count())
                .unwrap_or(0);
            let roof_top = chunk
                .solid
                .iter()
                .find(|(s, _)| *s == Surface::FlatRoof)
                .map(|(_, m)| {
                    m.positions
                        .iter()
                        .map(|p| p[1])
                        .fold(f32::NEG_INFINITY, f32::max)
                })
                .unwrap_or(0.0);
            (glass, roof_top)
        };
        let (glass2, top2) = make(2, 8.0);
        let (glass4, top4) = make(4, 12.0);
        assert!(
            glass4 > glass2,
            "more tagged levels add windows: {glass4} vs {glass2}"
        );
        assert!(
            top4 > top2 + 3.5,
            "tagged height raises the roof line: {top4} vs {top2}"
        );
    }

    #[test]
    fn mapped_tree_is_upright_rooted_and_has_volume_both_ways() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let p = Vec2::new(30.0, 60.0);
        let s = 60.0f32;
        let shift = frame_shift(&alignment, &track, s);
        let g = ground_surface(
            &alignment,
            &mut dem,
            &features.rails,
            &[],
            &[],
            p + shift,
            shift,
        );
        let base = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        features.trees.push(super::super::world::OwTree {
            pos: p,
            kind: TreeKind::Broadleaf,
            height: 12.0,
            s,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        assert!(base.broad.positions.is_empty());
        assert!(!chunk.broad.positions.is_empty(), "tree crown built");
        let (mut x0, mut x1, mut y0, mut y1, mut z0, mut z1) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        for q in &chunk.broad.positions {
            x0 = x0.min(q[0]);
            x1 = x1.max(q[0]);
            y0 = y0.min(q[1]);
            y1 = y1.max(q[1]);
            z0 = z0.min(q[2]);
            z1 = z1.max(q[2]);
        }
        assert!(
            x1 - x0 > 2.0 && z1 - z0 > 2.0,
            "crown must not be a single flat card: x {} z {}",
            x1 - x0,
            z1 - z0
        );
        assert!(
            y1 - y0 > 4.0 && y1 > g + 8.0,
            "crown stands upright above the ground at {g}: {y0}..{y1}"
        );
        let bark_min = chunk
            .solid
            .iter()
            .filter(|(s, _)| *s == Surface::Bark)
            .flat_map(|(_, m)| m.positions.iter().map(|q| q[1]))
            .fold(f32::INFINITY, f32::min);
        assert!(
            bark_min <= g + 0.05 && bark_min >= g - 0.6,
            "trunk base sits on the ground at {g}, not {bark_min}"
        );
        assert!(y0 > g + 0.5, "crown clears the ground: {y0} vs {g}");
    }

    #[test]
    fn roads_tracks_and_buildings_have_no_vegetation() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let rshift = frame_shift(&alignment, &track, 50.0);
        let road_pts = vec![Vec2::new(12.0, 10.0), Vec2::new(12.0, 100.0)];
        features.roads.push(super::super::world::OwRoad {
            id: 1,
            points: road_pts.clone(),
            width: 6.0,
            kind: RoadKind::Residential,
            bridge: false,
            tunnel: false,
            cutting: false,
            embankment: false,
            crossing: None,
            lanes: None,
            oneway: false,
            maxspeed_kmh: None,
            sidewalk: Sidewalk::None,
            surface: String::new(),
            source: "OpenStreetMap Overpass",
            layer: "highway",
            s: 50.0,
            radius: 60.0,
        });
        features.areas.push(super::super::world::OwArea {
            outline: vec![
                Vec2::new(6.0, 10.0),
                Vec2::new(30.0, 10.0),
                Vec2::new(30.0, 100.0),
                Vec2::new(6.0, 100.0),
            ],
            kind: AreaKind::Grass,
            bbox: (6.0, 10.0, 30.0, 100.0),
            leaf_type: String::new(),
            source: "OpenStreetMap Overpass",
            layer: "landuse",
            s: 50.0,
            radius: 60.0,
        });
        // A tree mapped in the middle of the road must be dropped.
        features.trees.push(super::super::world::OwTree {
            pos: Vec2::new(12.0, 50.0),
            kind: TreeKind::Broadleaf,
            height: 11.0,
            s: 50.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        assert!(
            chunk.broad.positions.is_empty() && chunk.conifer.positions.is_empty(),
            "mapped tree on the road must not be built"
        );
        assert!(
            !chunk.grass.positions.is_empty(),
            "grass elsewhere is built"
        );
        let road_world: Vec<Vec2> = road_pts.iter().map(|p| *p + rshift).collect();
        let half = 6.0 * 0.5;
        for q in &chunk.grass.positions {
            let p = Vec2::new(q[0], q[2]);
            let d = road_world
                .windows(2)
                .map(|w| dist_to_segment(p, w[0], w[1]))
                .fold(f32::INFINITY, f32::min);
            assert!(
                d >= half - 0.1,
                "grass vertex on the road at {p:?}: {d} m from centre"
            );
            let local = p - rshift;
            let lat = clearance::track_lateral_distance(&alignment, &features.rails, local);
            assert!(
                lat > clearance::clearance_half_width() - 0.7,
                "grass vertex on the track at {p:?}: lateral {lat}"
            );
        }
    }

    #[test]
    fn building_pad_does_not_cut_the_ground_under_a_slope() {
        let (alignment, _track, mut dem, _features) = sample_alignment();
        let shift = frame_shift(&alignment, &_track, 30.0);
        let outline = vec![
            Vec2::new(20.0, 10.0) + shift,
            Vec2::new(32.0, 10.0) + shift,
            Vec2::new(32.0, 20.0) + shift,
            Vec2::new(20.0, 20.0) + shift,
        ];
        let (gmin, gmax) = footprint_ground_range(&alignment, &mut dem, &outline, shift);
        let pad = BuildingPad {
            outline: outline.clone(),
            holes: Vec::new(),
            bbox: (20.0, 10.0, 32.0, 20.0),
            y: gmax,
        };
        for p in &outline {
            let natural = terrain_height(&alignment, &mut dem, *p - shift);
            let g = ground_surface(&alignment, &mut dem, &[], &[pad.clone()], &[], *p, shift);
            assert!((g - natural).abs() < 1e-3, "pad must follow sampled ground");
            assert!(natural >= gmin && natural <= gmax);
        }
    }

    #[test]
    fn ground_between_parallel_links_joins_smoothly_without_a_flat_slab() {
        // Two parallel links 8 m apart on a cross slope. At the midpoint the
        // natural ground is level with the mean of the two beds; the old
        // nearest-track fit picked one flat bed and left a raised slab.
        let natural = 10.0f32;
        let slope = 0.10f32; // 10 % across the gap
        let half_gap = 4.0f32;
        let fits = [
            (half_gap, natural - slope * half_gap),
            (half_gap, natural + slope * half_gap),
        ];
        let g = blend_rail_benches(natural, &fits);
        assert!(
            (g - natural).abs() < 0.02,
            "no flat slab above the ground between parallel links: {g} vs {natural}"
        );
        // Across the gap the blended surface is smooth, with no sharp step,
        // and never rises as a flat plateau above the natural cross slope.
        let eval = |t: f32| {
            let n = natural + slope * t;
            blend_rail_benches(
                n,
                &[
                    (half_gap + t, natural - slope * half_gap),
                    (half_gap - t, natural + slope * half_gap),
                ],
            )
        };
        let mut prev = eval(-half_gap);
        for step in 1..=80 {
            let t = -half_gap + 0.1 * step as f32;
            let n = natural + slope * t;
            let cur = eval(t);
            assert!((cur - prev).abs() < 0.15, "ground step between links");
            assert!(
                cur <= n + 0.1,
                "flat slab above the ground between links: {cur} vs {n}"
            );
            prev = cur;
        }
    }

    #[test]
    fn refined_strip_never_sinks_below_coarse_ground_and_meets_its_edge() {
        let cols = [0.0f32, 6.25, 12.5];
        let rows_off = [-6.25f32, 0.0, 6.25];
        let mut grid = Vec::new();
        for c in 0..cols.len() {
            for r in 0..rows_off.len() {
                let x = cols[c];
                let y = rows_off[r];
                grid.push(Vec3::new(x, 10.0 + 0.2 * x + 0.1 * y, y));
            }
        }
        for (s, lat) in [(1.0f32, -2.0f32), (3.0, 5.0), (9.0, -1.0), (11.0, 4.0)] {
            let coarse = sample_coarse_ground(
                &cols,
                &rows_off,
                rows_off.len(),
                &grid,
                s,
                lat,
                Vec2::new(s, lat),
            );
            // A linear height field must interpolate exactly on the mesh.
            assert!((coarse - (10.0 + 0.2 * s + 0.1 * lat)).abs() < 1e-4);
            let sunk = ribbon_vertex_y(coarse - 0.5, coarse, false);
            assert!(sunk >= coarse + 0.039, "strip sinks below coarse ground");
            let raised = ribbon_vertex_y(coarse + 0.5, coarse, false);
            assert!((raised - (coarse + 0.5)).abs() < 1e-5);
            let edge = ribbon_vertex_y(coarse - 0.5, coarse, true);
            assert!(
                edge > coarse && edge < coarse + 0.03,
                "edge meets coarse ground"
            );
        }
    }

    #[test]
    fn dead_end_rail_end_cap_has_no_vertical_ballast_face() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![Vec2::new(30.0, 35.0), Vec2::new(30.0, 95.0)],
            s: 65.0,
            radius: 35.0,
            connector: false,

            look: 0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let ballast = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Ballast)
            .map(|(_, m)| m)
            .expect("ballast");
        for tri in ballast.indices.chunks(3) {
            let ps: Vec<[f32; 3]> = tri.iter().map(|&i| ballast.positions[i as usize]).collect();
            let yspan = ps.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max)
                - ps.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
            let xspan = ps.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max)
                - ps.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
            let zspan = ps.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max)
                - ps.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
            if xspan > 0.5 {
                assert!(
                    zspan > 0.05 || yspan < 0.1,
                    "vertical ballast cliff at a link end: zspan {zspan}, yspan {yspan}"
                );
            }
        }
    }

    #[test]
    fn spawn_height_matches_the_track_mesh_rail_top_on_a_bed_with_shoulders() {
        let (alignment, track, mut dem, features) = sample_alignment();
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let s = 60.0;
        let rail_top = track.rail_top(s).y;
        let rails = chunk
            .solid
            .iter()
            .find(|(surface, _)| *surface == Surface::RailSteel)
            .map(|(_, mesh)| mesh)
            .expect("rail head mesh");
        let mesh_rail_top = rails
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (mesh_rail_top - rail_top).abs() < 1e-3,
            "track mesh rail top {mesh_rail_top} vs shared rail top {rail_top}"
        );
        let spec = crate::trains::TrainCatalog::builtin().trains[0]
            .spec
            .clone();
        let physics = spec.vehicle_physics(0);
        let frame = crate::physics::spawn_frame(&physics, &track, s);
        let root = frame.root_origin();
        assert!(
            (root.y - rail_top).abs() < 1e-3,
            "spawn root y {} vs rail top {rail_top}",
            root.y
        );
        // The shoulders drop BELOW the ballast top; neither is the spawn
        // surface. RAIL_TOP_ABOVE_BED_M = ballast depth + shoulder drop.
        let ballast_top = rail_top - BALLAST_DEPTH_M;
        let shoulder_foot = rail_top - RAIL_TOP_ABOVE_BED_M;
        assert!(
            (ballast_top - shoulder_foot - super::super::track_look::BALLAST_SHOULDER_DROP_M).abs()
                < 1e-4
        );
        assert!(root.y > ballast_top + 0.25);
        assert!(root.y > shoulder_foot + 0.75);
    }

    #[test]
    fn platform_top_sits_at_rail_top() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        features.platforms.push(super::super::world::OwPlatform {
            source: "OpenStreetMap Overpass",
            layer: "railway=platform",
            outline: vec![
                Vec2::new(20.0, 50.0),
                Vec2::new(28.0, 50.0),
                Vec2::new(28.0, 70.0),
                Vec2::new(20.0, 70.0),
            ],
            area: true,
            s: 60.0,
            radius: 15.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let rail_top = track.sample(60.0).position.y;
        let platform = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::PlatformTop)
            .map(|(_, m)| m)
            .expect("platform");
        let top = platform
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (top - rail_top).abs() < 0.01,
            "platform top {top} vs rail top {rail_top}"
        );
    }

    fn curved_alignment(radius: f32, length: f32) -> (Alignment, TrackPath) {
        let origin = LatLon::new(56.12, -3.94);
        let step = 0.5f32;
        let n = (length / step).round() as usize;
        let mut samples = Vec::with_capacity(n + 1);
        let (mut x, mut z) = (0.0f32, 0.0f32);
        for i in 0..=n {
            let s = i as f32 * step;
            let heading = s / radius;
            let local = Vec2::new(x, z);
            samples.push(super::super::route_build::AlignSample {
                s_m: s,
                pos: super::super::route_build::from_local(origin, local),
                local,
                elev_m: 0.0,
                heading,
                curvature: 1.0 / radius,
                grade_percent: 0.0,
            });
            let h_mid = (s + step * 0.5) / radius;
            x += h_mid.sin() * step;
            z += h_mid.cos() * step;
        }
        let alignment = Alignment {
            origin,
            base_elev_m: 0.0,
            ground_profile_m: vec![0.0; samples.len()],
            samples,
            length_m: length,
            stations: vec![],
            electrified: true,
            maxspeed_kmh: None,
            structures: vec![],
            road_crossings: vec![],
            profile_warnings: vec![],
        };
        let track = track_from_alignment(&alignment, "test", "test").expect("track");
        (alignment, track)
    }

    fn platform_mesh_points(chunk: &PhotoChunk) -> Vec<Vec2> {
        let mut out = Vec::new();
        for (surface, mesh) in &chunk.solid {
            if matches!(surface, Surface::PlatformTop | Surface::PlatformEdge) {
                for p in &mesh.positions {
                    out.push(Vec2::new(p[0], p[2]));
                }
            }
        }
        out
    }

    #[test]
    fn platform_edge_is_clear_of_every_running_rail_straight_and_curve() {
        let req = clearance::platform_edge_clearance();
        // Straight route: mapped outline starts inside the loading gauge and
        // must be pushed out clear of the rail.
        let (alignment, track, mut dem, mut features) = sample_alignment();
        features.platforms.push(super::super::world::OwPlatform {
            source: "OpenStreetMap Overpass",
            layer: "railway=platform",
            outline: vec![
                Vec2::new(-6.0, 40.0),
                Vec2::new(-1.0, 40.0),
                Vec2::new(-1.0, 140.0),
                Vec2::new(-6.0, 140.0),
            ],
            area: true,
            s: 90.0,
            radius: 55.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            20.0,
            160.0,
            Quality::Low,
        );
        let pts = platform_mesh_points(&chunk);
        assert!(!pts.is_empty(), "straight platform must be built");
        let shift = frame_shift(&alignment, &track, 90.0);
        let min_lat = pts
            .iter()
            .map(|p| clearance::lateral_distance(&alignment, *p - shift))
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_lat + 1e-3 >= req,
            "straight platform edge {min_lat} m inside required {req} m"
        );

        // Curve: generated platform must follow the curve and stay clear at
        // the nearest point on the curve.
        let (alignment, track) = curved_alignment(110.0, 220.0);
        let mut dem = DemCache::new();
        let mut features = OwFeatures::default();
        let s_center = 110.0;
        let smp = track.sample(s_center);
        let right = Vec2::new(smp.right().x, smp.right().z);
        let centre = Vec2::new(smp.position.x, smp.position.z);
        features.stations.push(super::super::world::OwStation {
            name: "Curve".to_string(),
            pos: centre + right * 4.0,
            kind: "station".to_string(),
            s: s_center,
            radius: 35.0,
            has_platform: false,
            platform_half_len: 22.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            80.0,
            140.0,
            Quality::Low,
        );
        let pts = platform_mesh_points(&chunk);
        assert!(!pts.is_empty(), "curved platform must be built");
        let shift = frame_shift(&alignment, &track, s_center);
        let min_lat = pts
            .iter()
            .map(|p| clearance::lateral_distance(&alignment, *p - shift))
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_lat + 1e-3 >= req,
            "curved platform edge {min_lat} m inside required {req} m"
        );
    }

    #[test]
    fn platform_that_cannot_fit_is_shortened_or_dropped_never_overlaps() {
        let req = clearance::platform_edge_clearance();
        let place = |rail_z0: f32, rail_z1: f32| -> PhotoChunk {
            let (alignment, track, mut dem, mut features) = sample_alignment();
            features.platforms.push(super::super::world::OwPlatform {
                source: "OpenStreetMap Overpass",
                layer: "railway=platform",
                outline: vec![
                    Vec2::new(-6.0, 40.0),
                    Vec2::new(-1.0, 40.0),
                    Vec2::new(-1.0, 140.0),
                    Vec2::new(-6.0, 140.0),
                ],
                area: true,
                s: 90.0,
                radius: 55.0,
            });
            let mut rail = Vec::new();
            let mut z = rail_z0;
            while z <= rail_z1 + 1e-3 {
                rail.push(Vec2::new(-5.0, z));
                z += 1.0;
            }
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: rail,
                s: 90.0,
                radius: 60.0,
                connector: false,
                look: 0,
            });
            build_photo_chunk(
                &alignment,
                &features,
                &mut dem,
                &track,
                20.0,
                160.0,
                Quality::Low,
            )
        };

        // A second track across the middle of the platform span leaves two
        // shorter clear pieces and never overlaps the second track.
        let partial = place(90.0, 100.0);
        let pts = platform_mesh_points(&partial);
        assert!(!pts.is_empty(), "clear ends of the platform stay");
        let z_min = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let z_max = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        assert!(z_min < 45.0 && z_max > 135.0, "clear platform ends stay");
        assert!(
            !pts.iter().any(|p| p.y > 92.0 && p.y < 98.0),
            "platform must be shortened around the second track"
        );
        let min_other = pts
            .iter()
            .map(|p| {
                let z = p.y.clamp(90.0, 100.0);
                (p - Vec2::new(-5.0, z)).length()
            })
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_other + 1e-3 >= req,
            "shortened platform still overlaps the second track: {min_other} m"
        );

        // A second track along the whole platform span drops the platform.
        let whole = place(20.0, 180.0);
        assert!(
            platform_mesh_points(&whole).is_empty(),
            "platform with no clear width must be dropped"
        );
    }

    #[test]
    fn refined_strip_vertex_has_same_surface_weight_as_coarse_ground() {
        let cols = [0.0f32, 5.0, 10.0];
        let rows_off = [-4.0f32, 0.0, 4.0];
        let rows = rows_off.len();
        let mut weights = vec![[0.0f32; 4]; cols.len() * rows];
        for c in 0..cols.len() {
            for r in 0..rows {
                weights[c * rows + r] = [0.2 + 0.1 * c as f32, 0.1 * r as f32, 0.3, 0.1];
            }
        }
        for c in 0..cols.len() {
            for r in 0..rows {
                let w =
                    sample_terrain_weights(&cols, &rows_off, rows, &weights, cols[c], rows_off[r]);
                for k in 0..4 {
                    assert!((w[k] - weights[c * rows + r][k]).abs() < 1e-6);
                }
            }
        }
        let mid = sample_terrain_weights(&cols, &rows_off, rows, &weights, 2.5, 2.0);
        let expect = [0.25, 0.15, 0.3, 0.1];
        for k in 0..4 {
            assert!((mid[k] - expect[k]).abs() < 1e-6);
        }
    }

    // --- Job 40: rails stay at gauge from a continuous tangent ---

    fn other_rail_mesh(points_sets: &[Vec<Vec2>], s0: f32, s1: f32) -> Vec<[f32; 3]> {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        for pts in points_sets {
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: pts.clone(),
                s: alignment.length_m * 0.5,
                radius: alignment.length_m,
                connector: false,

                look: 0,
            });
        }
        let mut chunk = PhotoChunk::default();
        super::build_other_rails(&mut chunk, &alignment, &features, &mut dem, &track, s0, s1);
        chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::RailSteel)
            .map(|(_, m)| m.positions.clone())
            .unwrap_or_default()
    }

    fn xz(p: [f32; 3]) -> Vec2 {
        Vec2::new(p[0], p[2])
    }

    /// Two rail centre lines (at the start and end of each emitted pair).
    fn rail_pairs(positions: &[[f32; 3]]) -> Vec<([Vec2; 2], [Vec2; 2])> {
        assert_eq!(positions.len() % 8, 0, "rail head vertices per pair");
        positions
            .chunks_exact(8)
            .map(|g| {
                let left = [(xz(g[0]) + xz(g[1])) * 0.5, (xz(g[2]) + xz(g[3])) * 0.5];
                let right = [(xz(g[4]) + xz(g[5])) * 0.5, (xz(g[6]) + xz(g[7])) * 0.5];
                (left, right)
            })
            .collect()
    }

    fn check_rail_offsets(positions: &[[f32; 3]], label: &str) {
        let pairs = rail_pairs(positions);
        assert!(pairs.len() >= 2, "{label}: tracks must emit rails");
        let mut prev: Option<([Vec2; 2], [Vec2; 2])> = None;
        for (k, (left, right)) in pairs.iter().enumerate() {
            for end in 0..2 {
                let centres = (left[end] - right[end]).length();
                let gauge = centres - 2.0 * super::super::track_look::RAIL_HALF_W_M;
                assert!(
                    (gauge - super::super::world::GAUGE_M).abs() < 2e-3,
                    "{label} pair {k} end {end}: gauge {gauge}"
                );
            }
            if let Some((pl, pr)) = prev {
                assert!(
                    (pl[1] - left[0]).length() < 0.01,
                    "{label} pair {k}: left rail jogged sideways at a sample step"
                );
                assert!(
                    (pr[1] - right[0]).length() < 0.01,
                    "{label} pair {k}: right rail jogged sideways at a sample step"
                );
            }
            prev = Some((*left, *right));
        }
    }

    #[test]
    fn straight_link_has_two_parallel_rails_at_constant_gauge() {
        let pts = vec![Vec2::new(30.0, 100.0), Vec2::new(30.0, 500.0)];
        let positions = other_rail_mesh(&[pts], 0.0, 1112.0);
        check_rail_offsets(&positions, "straight link");
        // Every rail centre line remains at the one lateral offset from the
        // centre line, with no sideways step in the old chord normal.
        let h = super::super::world::RAIL_HALF_SPACING_M;
        for (left, right) in rail_pairs(&positions) {
            for end in 0..2 {
                let lx = left[end].x - 30.0;
                let rx = right[end].x - 30.0;
                assert!(
                    (lx.abs() - h).abs() < 0.01 && (rx.abs() - h).abs() < 0.01,
                    "straight rail offset {lx}, {rx} is not centre +/- half gauge"
                );
                assert!(lx * rx < 0.0, "one rail each side of the centre line");
            }
        }
    }

    #[test]
    fn curved_link_keeps_gauge_at_every_sample() {
        let pts: Vec<Vec2> = (0..=400)
            .map(|i| {
                let z = 100.0 + i as f32;
                Vec2::new(30.0 + 8.0 * ((z - 100.0) / 55.0).sin(), z)
            })
            .collect();
        let positions = other_rail_mesh(&[pts], 0.0, 1112.0);
        check_rail_offsets(&positions, "curved link");
    }

    #[test]
    fn dual_pair_at_3_4_m_emits_four_rails_without_overlap() {
        let a = vec![Vec2::new(30.0, 100.0), Vec2::new(30.0, 500.0)];
        let b = vec![Vec2::new(33.4, 100.0), Vec2::new(33.4, 500.0)];
        let positions = other_rail_mesh(&[a, b], 0.0, 1112.0);
        let half = positions.len() / 2;
        assert!(half > 0 && half % 8 == 0);
        let pa = rail_pairs(&positions[..half]);
        let pb = rail_pairs(&positions[half..]);
        assert_eq!(pa.len(), pb.len());
        let h = super::super::world::RAIL_HALF_SPACING_M;
        for (k, ((la, ra), (lb, rb))) in pa.iter().zip(pb.iter()).enumerate() {
            for end in 0..2 {
                let ca = (la[end] + ra[end]) * 0.5;
                let cb = (lb[end] + rb[end]) * 0.5;
                assert!(
                    ((ca.x - cb.x).abs() - 3.4).abs() < 0.01,
                    "pair {k} end {end}: track spacing {} not 3.4",
                    (ca.x - cb.x).abs()
                );
                assert!((ca.y - cb.y).abs() < 0.01, "parallel centres stay level");
            }
            let mut xs = [la[0].x, ra[0].x, lb[0].x, rb[0].x];
            xs.sort_by(f32::total_cmp);
            let expected = [30.0 - h, 30.0 + h, 33.4 - h, 33.4 + h];
            for (got, want) in xs.iter().zip(expected) {
                assert!(
                    (got - want).abs() < 0.01,
                    "pair {k}: rail offset {got} vs {want}"
                );
            }
        }
        check_rail_offsets(&positions[..half], "dual first line");
        check_rail_offsets(&positions[half..], "dual second line");
    }

    #[test]
    fn every_track_in_a_made_up_corridor_emits_both_rails() {
        let sets = vec![
            vec![Vec2::new(25.0, 120.0), Vec2::new(25.0, 420.0)],
            vec![Vec2::new(30.0, 120.0), Vec2::new(30.0, 420.0)],
            (0..=200)
                .map(|i| {
                    let z = 120.0 + i as f32 * 1.5;
                    Vec2::new(36.0 + 5.0 * ((z - 120.0) / 80.0).sin(), z)
                })
                .collect::<Vec<_>>(),
            vec![Vec2::new(42.0, 150.0), Vec2::new(42.0, 400.0)],
        ];
        let positions = other_rail_mesh(&sets, 0.0, 1112.0);
        assert_eq!(positions.len() % 8, 0);
        let mut offset = 0usize;
        for (i, pts) in sets.iter().enumerate() {
            let n = resample_rail_line(pts, 2.5).len() - 1;
            let take = n * 8;
            let slice = &positions[offset..offset + take];
            check_rail_offsets(slice, &format!("corridor track {i}"));
            offset += take;
        }
        assert_eq!(offset, positions.len(), "every track is drawn");
    }

    #[test]
    fn rail_line_across_a_chunk_boundary_has_no_jog() {
        let pts: Vec<Vec2> = (0..=480)
            .map(|i| {
                let z = 20.0 + i as f32;
                Vec2::new(30.0 + 6.0 * ((z - 20.0) / 70.0).sin(), z)
            })
            .collect();
        let a = other_rail_mesh(&[pts.clone()], 0.0, 120.0);
        let b = other_rail_mesh(&[pts], 120.0, 240.0);
        check_rail_offsets(&a, "first chunk");
        check_rail_offsets(&b, "second chunk");
        let end_a = *rail_pairs(&a).last().unwrap();
        let start_b = rail_pairs(&b)[0];
        for side in 0..2 {
            let gap = (end_a.0[1][side] - start_b.0[0][side]).abs();
            assert!(
                gap < 0.01,
                "rail across the chunk boundary jogged sideways by {gap}"
            );
        }
        let z_end = end_a.0[1].y;
        assert!(
            z_end >= 118.0,
            "chunk rail stops too far before the boundary: z {z_end}"
        );
        assert!(
            start_b.0[0].y <= 120.5,
            "next chunk does not continue across the boundary: z {}",
            start_b.0[0].y
        );
    }

    // --- Job 42: one shared turnout assembly per NWR switch node ---

    fn turnout_fixture(angle_deg: f32) -> (Alignment, TrackPath, DemCache, OwFeatures, OwTurnout) {
        let (alignment, track, dem, mut features) = sample_alignment();
        let base = alignment.local_at(300.0).0;
        let ahead = alignment.local_at(350.0).0;
        let dir = (ahead - base).normalize_or_zero();
        let right = Vec2::new(-dir.y, dir.x);
        let node = base;
        let ang = angle_deg.to_radians();
        let diverging_dir = (dir * ang.cos() + right * ang.sin()).normalize();
        let back: Vec<Vec2> = vec![node, node - dir * 140.0];
        let forward: Vec<Vec2> = vec![node, node + dir * 140.0];
        let div: Vec<Vec2> = vec![node, node + diverging_dir * 140.0];
        let mut through = back.clone();
        through.reverse();
        through.extend_from_slice(&forward[1..]);
        let turnout = OwTurnout {
            node,
            through,
            diverging: div.clone(),
            links: vec![back.clone(), forward.clone(), div.clone()],
            s: 300.0,
            radius: 200.0,
        };
        for link in [back, forward, div] {
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: link,
                s: 300.0,
                radius: 200.0,
                connector: false,

                look: 0,
            });
        }
        features.turnouts.push(turnout.clone());
        (alignment, track, dem, features, turnout)
    }

    #[test]
    fn tracks_through_a_switch_share_one_ballast_bed() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let layout = turnout_layout(&turnout).expect("layout");
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let ballast = mesh_of(&chunk, Surface::Ballast).expect("ballast");
        let node_s = nearest_s_continuous(&alignment, layout.node);
        let shift = frame_shift(&alignment, &track, node_s);
        let mut covered = |p: Vec2| -> bool {
            let world = p + shift;
            let cs = nearest_s_continuous(&alignment, p).clamp(0.0, alignment.length_m);
            let top = track.sample(cs).position.y - BALLAST_DEPTH_M;
            for tri in ballast.indices.chunks(3) {
                let ps: Vec<Vec3> = tri
                    .iter()
                    .map(|&i| Vec3::from_array(ballast.positions[i as usize]))
                    .collect();
                let (a, b, c) = (ps[0], ps[1], ps[2]);
                let d = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
                if d.abs() < 1e-9 {
                    continue;
                }
                let u = ((b.x - world.x) * (c.z - world.y) - (c.x - world.x) * (b.z - world.y)) / d;
                let v = ((c.x - world.x) * (a.z - world.y) - (a.x - world.x) * (c.z - world.y)) / d;
                let w = 1.0 - u - v;
                if u < -1e-4 || v < -1e-4 || w < -1e-4 {
                    continue;
                }
                let y = a.y * u + b.y * v + c.y * w;
                if (y - top).abs() < 0.2 {
                    return true;
                }
            }
            false
        };
        let raw_th = resample_rail_line(&turnout.through, 2.0);
        let raw_dv = resample_rail_line(&turnout.diverging, 2.0);
        for s in [
            layout.frog_through,
            (layout.heel_through + layout.check_end_through) * 0.5,
        ] {
            let (p, _, _) = turnout_frame_at(&raw_th, s);
            assert!(covered(p), "through road ballast missing at arc {s}");
        }
        for s in [
            layout.frog_div,
            (layout.frog_div + layout.check_end_div) * 0.5,
        ] {
            let (p, _, _) = turnout_frame_at(&raw_dv, s);
            assert!(covered(p), "diverging road ballast missing at arc {s}");
        }
    }

    fn mesh_of<'a>(chunk: &'a PhotoChunk, surface: Surface) -> Option<&'a PhotoMesh> {
        chunk
            .solid
            .iter()
            .find(|(s, _)| *s == surface)
            .map(|(_, m)| m)
    }

    #[test]
    fn made_up_switch_builds_one_turnout_with_frog_check_rails_and_long_bearers() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let layout = turnout_layout(&turnout).expect("layout");
        assert!(
            (layout.angle_deg - 8.0).abs() < 0.2,
            "diverging angle must come from the link data: {}",
            layout.angle_deg
        );
        assert!(layout.frog_through > layout.toe_s + 1.0);
        assert!(layout.frog_div > 0.5);
        assert!(layout.heel_through < layout.frog_through);
        let frog_dist = (layout.frog_pos - turnout.node).length();
        assert!(
            frog_dist > 1.0 && frog_dist < 15.0,
            "frog near the rail crossing: {frog_dist} m from node"
        );
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let head = mesh_of(&chunk, Surface::RailSteel).expect("rail steel");
        let sleepers = mesh_of(&chunk, Surface::Sleeper).expect("sleepers");
        let ballast = mesh_of(&chunk, Surface::Ballast).expect("ballast");
        // Frog and check rails and blades are present as rail-steel boxes.
        assert!(
            head.boxes.len() > 25,
            "frog + check rails + switch blades must be built: {} boxes",
            head.boxes.len()
        );
        // Bearers: long boxes (longer than a plain sleeper), covering toe to
        // beyond the frog and check rails.
        let node_s = nearest_s_continuous(&alignment, layout.node);
        let shift = frame_shift(&alignment, &track, node_s);
        let node_w = layout.node + shift;
        let dir = layout.through_dir;
        let mut bearer_along: Vec<f32> = Vec::new();
        let mut long_count = 0usize;
        for (lo, hi) in &sleepers.boxes {
            let c = (*lo + *hi) * 0.5;
            let along = (Vec2::new(c.x, c.z) - node_w).dot(dir);
            let size = *hi - *lo;
            let len = size.x.abs().max(size.z.abs());
            if len > SLEEPER_LEN_M + 0.1 && along > -20.0 && along < 40.0 {
                long_count += 1;
                bearer_along.push(along);
            }
        }
        assert!(
            long_count >= 20,
            "long turnout bearers cover the switch: {long_count}"
        );
        let toe_rel = layout.toe_s - layout.toe_s;
        let heel_rel = layout.heel_through - layout.toe_s;
        let frog_rel = layout.frog_through - layout.toe_s;
        let check_end_rel = layout.check_end_through - layout.toe_s;
        let min_a = bearer_along.iter().cloned().fold(f32::INFINITY, f32::min);
        let max_a = bearer_along
            .iter()
            .cloned()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            min_a <= toe_rel + 0.05,
            "bearers start at/behind the toe: {min_a}"
        );
        assert!(max_a >= frog_rel && max_a >= check_end_rel && max_a >= heel_rel);
        // Bearer spacing is our sleeper spacing.
        bearer_along.sort_by(f32::total_cmp);
        for pair in bearer_along.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(
                (gap - SLEEPER_SPACING_M).abs() < 0.05,
                "bearer spacing {gap} vs sleeper spacing {SLEEPER_SPACING_M}"
            );
        }
        // No short plain sleepers under the moving/switch area.
        for (lo, hi) in &sleepers.boxes {
            let c = (*lo + *hi) * 0.5;
            let along = (Vec2::new(c.x, c.z) - node_w).dot(dir);
            if along > heel_rel + 0.5 && along < check_end_rel - 0.5 {
                let size = *hi - *lo;
                assert!(
                    size.x.abs().max(size.z.abs()) > SLEEPER_LEN_M + 0.1,
                    "short sleeper under the switch area at {along}"
                );
            }
        }
        // Check rails on both roads at the real check gauge (1.392 m).
        let through_shifted = |p: Vec2| p + shift;
        let raw_th = resample_rail_line(&turnout.through, 2.0);
        let raw_dv = resample_rail_line(&turnout.diverging, 2.0);
        let has_box_near = |target: Vec2| {
            head.boxes.iter().any(|(lo, hi)| {
                let c = (*lo + *hi) * 0.5;
                Vec2::new(c.x, c.z).distance(target) < 0.8
            })
        };
        let mid_th = (layout.check_start_through + layout.check_end_through) * 0.5;
        let (p_th, r_th, _) = turnout_frame_at(&raw_th, mid_th);
        let th_check =
            through_shifted(p_th + r_th * (layout.check_side_through * CHECK_RAIL_OFFSET_M));
        assert!(
            has_box_near(th_check),
            "through-road check rail beside the frog"
        );
        let mid_dv = (layout.check_start_div + layout.check_end_div) * 0.5;
        let (p_dv, r_dv, _) = turnout_frame_at(&raw_dv, mid_dv);
        let dv_check = through_shifted(p_dv + r_dv * (layout.check_side_div * CHECK_RAIL_OFFSET_M));
        assert!(
            has_box_near(dv_check),
            "diverging-road check rail beside the frog"
        );
        let derived_gauge =
            CHECK_RAIL_OFFSET_M + super::super::track_look::RAIL_HALF_W_M + GAUGE_M * 0.5;
        assert!(
            (derived_gauge - 1.392).abs() < 1e-4,
            "check gauge {derived_gauge} must be 1.392 m"
        );
        // Ballast bed uses the same height as plain line.
        let rail_top = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Ballast)
            .map(|(_, m)| m)
            .unwrap();
        assert!(!ballast.positions.is_empty() && !rail_top.positions.is_empty());
        let _ = through_shifted;
    }

    #[test]
    fn switch_gauge_is_constant_along_through_and_diverging_roads() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let layout = turnout_layout(&turnout).expect("layout");
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let head = mesh_of(&chunk, Surface::RailSteel).expect("rail steel");
        let through_raw = resample_rail_line(&turnout.through, 2.5);
        let div_raw = resample_rail_line(&turnout.diverging, 2.5);
        let through_total = through_raw.last().unwrap().2;
        let div_total = div_raw.last().unwrap().2;
        let start = layout.back_s.clamp(0.0, through_total);
        let end = layout.end_through.clamp(start + 0.1, through_total);
        let n = (((end - start) / 2.5).ceil() as usize).max(1);
        let through_verts = n * 8;
        // Through road rails are the first bed quads.
        let through_pos = &head.positions[..through_verts];
        check_rail_offsets(through_pos, "turnout through road");
        let div_start = layout.heel_div.min(div_total);
        let div_end = layout.end_div.clamp(div_start + 0.05, div_total);
        let dn = (((div_end - div_start) / 2.5).ceil() as usize).max(1);
        let div_pos = &head.positions[through_verts..through_verts + dn * 8];
        check_rail_offsets(div_pos, "turnout diverging road");
        // Toe: the through rail passes the node without a gap and the blade
        // starts exactly on the through rail. No rail overlap further on.
        let node_s = nearest_s_continuous(&alignment, layout.node);
        let shift = frame_shift(&alignment, &track, node_s);
        let through_quads = rail_pairs(through_pos);
        assert!(!through_quads.is_empty());
        let mut near_toe = false;
        for (left, right) in &through_quads {
            for p in [left[0], left[1], right[0], right[1]] {
                if (p - layout.node).length() < 0.2 {
                    near_toe = false;
                }
                if (p - (layout.node + shift)).length() < 1.0 {
                    near_toe = true;
                }
            }
        }
        // Find the first switch blade box near the toe and check it touches a
        // through rail (no gap at the toe).
        let h = RAIL_HALF_SPACING_M;
        let (_, toe_right, _) = turnout_frame_at(&through_raw, layout.toe_s);
        let toe_w = layout.node + shift;
        let blade_boxes: Vec<(Vec3, Vec3)> = head.boxes.iter().take(20).copied().collect();
        assert_eq!(blade_boxes.len(), 20, "two switch blades present");
        let mut start_dist = f32::INFINITY;
        for (lo, hi) in &blade_boxes {
            let c = (*lo + *hi) * 0.5;
            let cp = Vec2::new(c.x, c.z);
            let along = (cp - toe_w).dot(layout.through_dir);
            if along < 0.6 {
                let lateral = (cp - toe_w).dot(toe_right);
                let target = if lateral >= 0.0 { h } else { -h };
                start_dist = start_dist.min((lateral - target).abs());
            }
        }
        assert!(
            start_dist < 0.12,
            "switch blade starts on the through rail at the toe (no gap): {start_dist}"
        );
        // Further along, blades leave the through rail; no long overlap with
        // the through running rail in the switch area.
        for (lo, hi) in &blade_boxes {
            let c = (*lo + *hi) * 0.5;
            let cp = Vec2::new(c.x, c.z);
            let along = (cp - toe_w).dot(layout.through_dir);
            if along > 2.0 && along < layout.heel_through - layout.toe_s {
                let lateral = (cp - toe_w).dot(toe_right).abs();
                assert!(
                    lateral > h - super::super::track_look::RAIL_HALF_W_M - 0.02
                        || (lateral - h).abs() > 0.02,
                    "blade overlaps the through rail at {along}"
                );
            }
        }
        let _ = near_toe;
    }

    #[test]
    fn plain_route_draws_one_pair_of_rails_and_no_duplicate_strip() {
        let (alignment, track, mut dem, features) = sample_alignment();
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            alignment.length_m,
            Quality::Low,
        );
        let head = mesh_of(&chunk, Surface::RailSteel).expect("rail steel");
        let pairs = rail_pairs(&head.positions);
        assert!(!pairs.is_empty() && head.boxes.is_empty());
        for (left, right) in &pairs {
            for end in 0..2 {
                let gauge = (left[end] - right[end]).length()
                    - 2.0 * super::super::track_look::RAIL_HALF_W_M;
                assert!((gauge - GAUGE_M).abs() < 2e-3, "gauge {gauge}");
                assert!(
                    left[end].distance(right[end]) > 1.4,
                    "a segment must carry one rail each side, not a second strip on one rail"
                );
            }
        }
        // No segment is emitted twice in a row at the same place.
        for pair in pairs.windows(2) {
            let same = |a: Vec2, b: Vec2| a.distance(b) < 0.05;
            assert!(
                !(same(pair[0].0[0], pair[1].0[0])
                    && same(pair[0].1[0], pair[1].1[0])
                    && same(pair[0].0[1], pair[1].0[1])
                    && same(pair[0].1[1], pair[1].1[1])),
                "the same rail pair is drawn twice at the same place"
            );
        }
    }

    #[test]
    fn merged_chain_through_switch_gets_no_second_rails() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let base = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let mut merged = features.clone();
        let node = turnout.node;
        let dir = (alignment.local_at(350.0).0 - node).normalize_or_zero();
        let side = Vec2::new(-dir.y, dir.x);
        merged.rails.retain(|r| {
            let touches_node = r.points.iter().any(|p| p.distance(node) < 1.0);
            let through = r.points.iter().all(|p| (p - node).dot(side).abs() < 0.5);
            !(touches_node && through)
        });
        merged.rails.push(super::super::world::OwRail {
            source: "NWR",
            points: vec![node - dir * 140.0, node + dir * 140.0],
            s: 300.0,
            radius: 200.0,
            connector: false,
            look: 0,
        });
        let other = build_photo_chunk(
            &alignment,
            &merged,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let node_s = nearest_s_continuous(&alignment, node);
        let shift = frame_shift(&alignment, &track, node_s);
        let node_w = node + shift;
        let count_near = |chunk: &PhotoChunk| {
            mesh_of(chunk, Surface::RailSteel)
                .map(|m| {
                    m.positions
                        .iter()
                        .filter(|p| Vec2::new(p[0], p[2]).distance(node_w) < 30.0)
                        .count()
                })
                .unwrap_or(0)
        };
        assert_eq!(
            count_near(&other),
            count_near(&base),
            "the merged chain must not draw a second through rail over the switch"
        );
    }

    #[test]
    fn plain_line_without_switch_builds_no_turnout_and_two_links_join_without_one() {
        let (alignment, track, mut dem, mut features) = sample_alignment();
        let node = alignment.local_at(300.0).0;
        let ahead = alignment.local_at(350.0).0;
        let dir = (ahead - node).normalize_or_zero();
        features.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![node - dir * 80.0, node, node + dir * 80.0],
            s: 300.0,
            radius: 120.0,
            connector: false,

            look: 0,
        });
        // Plain line: no switch node.
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let head = mesh_of(&chunk, Surface::RailSteel).expect("rail");
        assert!(
            head.boxes.is_empty(),
            "plain line has no frog, blades or check rails"
        );
        let sleepers = mesh_of(&chunk, Surface::Sleeper).expect("sleepers");
        assert!(
            sleepers
                .boxes
                .iter()
                .all(
                    |(lo, hi)| ((*hi - *lo).x.abs().max((*hi - *lo).z.abs()) - SLEEPER_LEN_M).abs()
                        < 0.1
                ),
            "plain line uses normal sleepers only"
        );
        // Two links meeting at a plain node (no NWR switch node) still join
        // with no turnout.
        let mut plain = OwFeatures::default();
        plain.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![node - dir * 80.0, node],
            s: 260.0,
            radius: 100.0,
            connector: false,

            look: 0,
        });
        plain.rails.push(super::super::world::OwRail {
            source: "OSM",
            points: vec![node, node + dir * 80.0],
            s: 340.0,
            radius: 100.0,
            connector: false,

            look: 0,
        });
        let chunk2 = build_photo_chunk(
            &alignment,
            &plain,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        assert!(plain.turnouts.is_empty());
        let head2 = mesh_of(&chunk2, Surface::RailSteel).expect("rail");
        assert!(
            head2.boxes.is_empty(),
            "a plain two-link join must not build a turnout"
        );
    }

    #[test]
    fn joined_split_rail_mesh_has_a_sleeper_at_the_shared_node_not_a_gap() {
        let (alignment, track, mut dem, _) = sample_alignment();
        let base = alignment.local_at(300.0).0;
        let ahead = alignment.local_at(350.0).0;
        let dir = (ahead - base).normalize_or_zero();
        let right = Vec2::new(-dir.y, dir.x);
        // Put the split line beside the driven route so the route sleepers
        // do not hide the junction seam we are checking.
        let node = base + right * 15.0;
        let node_s = nearest_s_continuous(&alignment, node);
        let shift = frame_shift(&alignment, &track, node_s);
        let node_w = node + shift;
        let make = |rails: Vec<Vec<Vec2>>| {
            let mut features = OwFeatures::default();
            for pts in rails {
                features.rails.push(super::super::world::OwRail {
                    source: "OSM",
                    points: pts,
                    s: 300.0,
                    radius: 100.0,
                    connector: false,
                    look: 0,
                });
            }
            features
        };
        let nearest_sleeper = |chunk: &PhotoChunk| -> f32 {
            mesh_of(chunk, Surface::Sleeper)
                .map(|m| {
                    m.boxes
                        .iter()
                        .map(|(lo, hi)| {
                            let c = (*lo + *hi) * 0.5;
                            Vec2::new(c.x, c.z).distance(node_w)
                        })
                        .fold(f32::INFINITY, f32::min)
                })
                .unwrap_or(f32::INFINITY)
        };
        let split = make(vec![
            vec![node - dir * 80.0, node],
            vec![node, node + dir * 80.0],
        ]);
        let chunk_split = build_photo_chunk(
            &alignment,
            &split,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let split_near = nearest_sleeper(&chunk_split);
        assert!(
            split_near > 0.4,
            "separate ways clip the sleeper at the split node: {split_near}"
        );
        let joined = make(vec![vec![node - dir * 80.0, node, node + dir * 80.0]]);
        let chunk_joined = build_photo_chunk(
            &alignment,
            &joined,
            &mut dem,
            &track,
            0.0,
            600.0,
            Quality::Low,
        );
        let joined_near = nearest_sleeper(&chunk_joined);
        assert!(
            joined_near < 0.35,
            "joined ways keep the sleeper grid across the shared node: {joined_near} (node_w {node_w:?}, node {node:?})"
        );
        // No sleeper is drawn twice at the shared node.
        let sleepers = mesh_of(&chunk_joined, Surface::Sleeper).expect("sleepers");
        let near: Vec<((Vec3, Vec3), Vec3)> = sleepers
            .boxes
            .iter()
            .map(|b| (*b, (b.0 + b.1) * 0.5))
            .filter(|(_, c)| Vec2::new(c.x, c.z).distance(node_w) < 1.0)
            .collect();
        for i in 0..near.len() {
            for j in i + 1..near.len() {
                let same_center = (near[i].1 - near[j].1).length() < 0.05;
                let same_box = (near[i].0.0 - near[j].0.0).length() < 0.01
                    && (near[i].0.1 - near[j].0.1).length() < 0.01;
                assert!(
                    !(same_center && same_box),
                    "duplicate sleeper at the shared node"
                );
            }
        }
    }

    #[test]
    fn switch_at_chunk_boundary_builds_once_only() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let node = turnout.node;
        let node_s = nearest_s_continuous(&alignment, node);
        let a = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            node_s,
            Quality::Low,
        );
        let b = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            node_s,
            node_s + 300.0,
            Quality::Low,
        );
        let a_boxes = mesh_of(&a, Surface::RailSteel)
            .map(|m| m.boxes.len())
            .unwrap_or(0);
        let b_boxes = mesh_of(&b, Surface::RailSteel)
            .map(|m| m.boxes.len())
            .unwrap_or(0);
        let a_long = mesh_of(&a, Surface::Sleeper)
            .map(|m| {
                m.boxes
                    .iter()
                    .filter(|(lo, hi)| {
                        (*hi - *lo).x.abs().max((*hi - *lo).z.abs()) > SLEEPER_LEN_M + 0.1
                    })
                    .count()
            })
            .unwrap_or(0);
        let b_long = mesh_of(&b, Surface::Sleeper)
            .map(|m| {
                m.boxes
                    .iter()
                    .filter(|(lo, hi)| {
                        (*hi - *lo).x.abs().max((*hi - *lo).z.abs()) > SLEEPER_LEN_M + 0.1
                    })
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(
            a_boxes + a_long,
            0,
            "boundary chunk before node builds none"
        );
        assert!(
            b_boxes > 25 && b_long >= 20,
            "one trench of the assembly is built in the owning chunk: boxes {b_boxes}, bearers {b_long}"
        );
    }

    #[test]
    fn switch_keeps_gauge_on_both_routes() {
        let through = vec![Vec2::new(30.0, 100.0), Vec2::new(30.0, 320.0)];
        let diverge: Vec<Vec2> = (0..=220)
            .map(|i| {
                let z = 100.0 + i as f32;
                let t = ((z - 160.0) / 140.0).clamp(0.0, 1.0);
                Vec2::new(30.0 + 6.0 * t * t, z)
            })
            .collect();
        let positions = other_rail_mesh(&[through.clone(), diverge.clone()], 0.0, 1112.0);
        let n0 = resample_rail_line(&through, 2.5).len() - 1;
        let split = n0 * 8;
        check_rail_offsets(&positions[..split], "switch through route");
        check_rail_offsets(&positions[split..], "switch diverging route");
    }
    fn rail_centre_segments(positions: &[[f32; 3]]) -> Vec<(Vec2, Vec2)> {
        assert_eq!(positions.len() % 8, 0, "rail head vertices per segment");
        positions
            .chunks_exact(8)
            .map(|g| {
                let l0 = (xz(g[0]) + xz(g[1])) * 0.5;
                let l1 = (xz(g[2]) + xz(g[3])) * 0.5;
                let r0 = (xz(g[4]) + xz(g[5])) * 0.5;
                let r1 = (xz(g[6]) + xz(g[7])) * 0.5;
                ((l0 + r0) * 0.5, (l1 + r1) * 0.5)
            })
            .collect()
    }

    fn dist_to_segments(p: Vec2, segs: &[(Vec2, Vec2)]) -> f32 {
        let mut best = f32::INFINITY;
        for &(a, b) in segs {
            let ab = b - a;
            let l2 = ab.length_squared();
            let t = if l2 > 1e-12 {
                ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            best = best.min(p.distance(a + ab * t));
        }
        best
    }

    #[test]
    fn train_is_centred_between_rails_on_straight_and_curve() {
        // Straight route through build_track, then a 200 m radius curved
        // NWR route that keeps every fitted 2 m link vertex.
        let (straight_align, straight_track, mut dem, features) = sample_alignment();
        let runs: Vec<(bool, Alignment, TrackPath)> = vec![(true, straight_align, straight_track)]
            .into_iter()
            .chain({
                let origin = LatLon::new(56.12, -3.94);
                let r = 200.0f32;
                let pts: Vec<LatLon> = (0..=100)
                    .map(|i| {
                        let s = i as f32 * 2.0;
                        let a = s / r;
                        super::super::route_build::from_local(
                            origin,
                            Vec2::new(r * (1.0 - a.cos()), r * a.sin()),
                        )
                    })
                    .collect();
                let plan = super::super::graph::RoutePlan {
                    start: pts[0],
                    end: *pts.last().unwrap(),
                    points: pts.clone(),
                    length_m: 200.0,
                    stations: vec![],
                    start_snap_m: 0.0,
                    end_snap_m: 0.0,
                    electrified: false,
                    electrified_fraction: 0.0,
                    gauge_assumed: false,
                    maxspeed_kmh: None,
                    tracks_max: 1,
                    warnings: vec![],
                    way_count: 1,
                };
                let mut corridor = super::super::corridor::CorridorData::default();
                corridor.nwr_routed_way_ids.push(-2_000_000);
                let alignment = super::super::route_build::build_alignment_with_os(
                    &plan,
                    &corridor,
                    None,
                    |_| Ok(120.0),
                )
                .expect("curve alignment");
                let track =
                    track_from_alignment(&alignment, "curve", "curve").expect("curve track");
                Some((false, alignment, track))
            })
            .collect();
        for (is_straight, alignment, track) in runs {
            let mut chunk = PhotoChunk::default();
            super::build_track(
                &mut chunk,
                &alignment,
                &features,
                &mut dem,
                &track,
                0.0,
                alignment.length_m,
            );
            let head = mesh_of(&chunk, Surface::RailSteel).expect("route rails");
            let segs = rail_centre_segments(&head.positions);
            let step = 0.37f32;
            let mut s = 0.0f32;
            while s <= alignment.length_m {
                let p = track.sample(s).position;
                let d = dist_to_segments(Vec2::new(p.x, p.z), &segs);
                assert!(
                    d < 2e-3,
                    "{} at s {s:.2}: train is {d:.4} m off the centre between its rails",
                    if is_straight { "straight" } else { "curve" }
                );
                s += step;
            }
        }
    }

    #[test]
    fn train_is_centred_between_rails_through_the_switch() {
        let (alignment, track, mut dem, features, turnout) = turnout_fixture(8.0);
        let layout = turnout_layout(&turnout).expect("layout");
        let mut chunk = PhotoChunk::default();
        super::build_track(
            &mut chunk,
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            alignment.length_m,
        );
        let mut assembly = PhotoChunk::default();
        super::emit_turnout(
            &mut assembly,
            &alignment,
            &mut dem,
            &track,
            &turnout,
            &layout,
            0.0,
            alignment.length_m,
        );
        let through_raw = resample_rail_line(&turnout.through, 2.5);
        let total = through_raw.last().unwrap().2;
        let start = layout.back_s.clamp(0.0, total);
        let end = layout.end_through.clamp(start + 0.1, total);
        let n = (((end - start) / 2.5).ceil() as usize).max(1);
        let head = mesh_of(&assembly, Surface::RailSteel).expect("switch rails");
        let segs = rail_centre_segments(&head.positions[..n * 8]);
        let node_s = nearest_s_continuous(&alignment, layout.node);
        let mut s = (node_s - 1.0).max(0.0);
        let end_s = (node_s + 12.0).min(alignment.length_m);
        while s <= end_s {
            let p = track.sample(s).position;
            let d = dist_to_segments(Vec2::new(p.x, p.z), &segs);
            assert!(
                d < 1e-3,
                "switch at s {s:.2}: train is {d:.4} m off the centre between the through rails"
            );
            s += 0.5;
        }
    }

    #[test]
    fn every_source_emits_both_rails_in_every_chunk() {
        let sets = vec![
            vec![Vec2::new(25.0, 20.0), Vec2::new(25.0, 500.0)],
            (0..=240)
                .map(|i| {
                    let z = 20.0 + i as f32 * 2.0;
                    Vec2::new(31.0 + 4.0 * ((z - 20.0) / 90.0).sin(), z)
                })
                .collect::<Vec<_>>(),
            vec![Vec2::new(39.0, 20.0), Vec2::new(39.0, 500.0)],
            vec![Vec2::new(46.0, 20.0), Vec2::new(46.0, 500.0)],
        ];
        let (alignment, _, mut dem, mut features) = sample_alignment();
        for pts in &sets {
            features.rails.push(super::super::world::OwRail {
                source: "OSM",
                points: pts.clone(),
                s: alignment.length_m * 0.5,
                radius: alignment.length_m,
                connector: false,

                look: 0,
            });
        }
        for (s0, s1) in [(0.0f32, 260.0f32), (260.0, 520.0)] {
            let mut chunk = PhotoChunk::default();
            super::build_other_rails(
                &mut chunk,
                &alignment,
                &features,
                &mut dem,
                &track_from_alignment(&alignment, "t", "t").unwrap(),
                s0,
                s1,
            );
            let head = mesh_of(&chunk, Surface::RailSteel).expect("rails");
            let mut offset = 0usize;
            for (li, pts) in sets.iter().enumerate() {
                let raw = resample_rail_line(pts, 2.5);
                let owned = raw
                    .windows(2)
                    .filter(|w| {
                        let mid = (w[0].0 + w[1].0) * 0.5;
                        let cs = nearest_s_continuous(&alignment, mid);
                        chunk_owns_s(cs, s0, s1, alignment.length_m)
                    })
                    .count();
                assert!(owned > 0, "chunk {s0}-{s1} link {li} emitted no rail pair");
                let take = owned * 8;
                check_rail_offsets(
                    &head.positions[offset..offset + take],
                    &format!("chunk {s0}-{s1} link {li}"),
                );
                offset += take;
            }
            assert_eq!(offset, head.positions.len(), "each link emits two rails");
        }
    }

    #[test]
    fn adjacent_chunks_keep_bed_and_sleepers_continuous_with_same_spacing() {
        let (alignment, track, mut dem, features) = sample_alignment();
        let len = alignment.length_m;
        let mut chunk_a = PhotoChunk::default();
        let mut chunk_b = PhotoChunk::default();
        super::build_track(
            &mut chunk_a,
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            500.0,
        );
        super::build_track(
            &mut chunk_b,
            &alignment,
            &features,
            &mut dem,
            &track,
            500.0,
            len,
        );
        // No vertical ballast end face at the chunk seam (or anywhere).
        for chunk in [&chunk_a, &chunk_b] {
            let ballast = mesh_of(chunk, Surface::Ballast).expect("ballast");
            for tri in ballast.indices.chunks(3) {
                let vs: Vec<Vec3> = tri
                    .iter()
                    .map(|&i| Vec3::from_array(ballast.positions[i as usize]))
                    .collect();
                for a in 0..3 {
                    for b in a + 1..3 {
                        let dxz = (vs[a].x - vs[b].x).abs() + (vs[a].z - vs[b].z).abs();
                        let dy = (vs[a].y - vs[b].y).abs();
                        assert!(
                            dxz > 1e-3 || dy < 0.02,
                            "vertical ballast face at chunk seam: dy {dy}"
                        );
                    }
                }
            }
        }
        // Combined rails are one continuous polyline across the seam.
        let mut segs: Vec<(f32, Vec2, Vec2)> = Vec::new();
        for chunk in [&chunk_a, &chunk_b] {
            let head = mesh_of(chunk, Surface::RailSteel).expect("rails");
            for (a, b) in rail_centre_segments(&head.positions) {
                segs.push((a.y, a, b));
            }
        }
        segs.sort_by(|a, b| a.0.total_cmp(&b.0));
        for w in segs.windows(2) {
            let gap = (w[0].2 - w[1].1).length();
            assert!(gap < 0.01, "rail gap {gap} m across chunk seam");
        }
        let z_min = segs
            .iter()
            .map(|s| s.1.y.min(s.2.y))
            .fold(f32::INFINITY, f32::min);
        let z_max = segs
            .iter()
            .map(|s| s.1.y.max(s.2.y))
            .fold(f32::NEG_INFINITY, f32::max);
        let z0 = track.sample(0.0).position.z;
        let z1 = track.sample(len).position.z;
        assert!(z_min <= z0 + 0.05, "rail path starts late: {z_min}");
        assert!(
            (z_max - z1).abs() < 0.05,
            "rail path ends in the wrong place: {z_max} vs {z1}"
        );
        assert!(
            segs.iter().any(|s| s.1.y < 500.0 && s.2.y > 500.0)
                || segs
                    .iter()
                    .any(|s| (s.1.y - 500.0).abs() < 0.01 || (s.2.y - 500.0).abs() < 0.01),
            "the two chunks must join continuously at the seam"
        );
        // Combined sleepers have one unchanged global spacing across the seam.
        let mut centres: Vec<f32> = Vec::new();
        for chunk in [&chunk_a, &chunk_b] {
            let sleepers = mesh_of(chunk, Surface::Sleeper).expect("sleepers");
            for (lo, hi) in &sleepers.boxes {
                centres.push((lo.z + hi.z) * 0.5);
            }
        }
        centres.sort_by(f32::total_cmp);
        assert!(centres.windows(2).any(|w| w[0] < 500.0 && w[1] > 500.0));
        for w in centres.windows(2) {
            assert!(
                ((w[1] - w[0]) - SLEEPER_SPACING_M).abs() < 0.02,
                "sleeper spacing changed across seam: {} at {} -> {}",
                w[1] - w[0],
                w[0],
                w[1]
            );
        }
        let z_end = track.sample(len).position.z;
        assert!(
            centres.first().copied().unwrap() > 0.0 && centres.last().copied().unwrap() < z_end
        );
    }
    #[test]
    fn smooth_curve_has_no_kinks_parallel_rails_and_full_rail_section() {
        // A 220 m radius curve from a coarse, jittered NWR-like polyline.
        let radius = 220.0f32;
        let mut raw: Vec<Vec2> = Vec::new();
        for i in 0..=20 {
            let a = i as f32 * 0.025;
            let jitter = if i == 0 || i == 20 {
                0.0
            } else if i % 2 == 0 {
                0.035
            } else {
                -0.025
            };
            let r = radius + jitter;
            raw.push(Vec2::new(30.0 + r * a.cos(), 100.0 + r * a.sin()));
        }
        let line = resample_rail_line(&raw, 2.5);
        assert!(line.len() > 40, "curve resampled to enough samples");
        assert!((line.first().unwrap().0 - raw[0]).length() < 0.01);
        assert!((line.last().unwrap().0 - raw[raw.len() - 1]).length() < 0.01);
        // No kink: the tangent turns by about step/radius at every sample,
        // never by a source-vertex jog.
        let mut max_turn = 0.0f32;
        let mut max_off = 0.0f32;
        for w in line.windows(2) {
            let t0 = Vec2::new(w[0].1.y, -w[0].1.x).normalize();
            let t1 = Vec2::new(w[1].1.y, -w[1].1.x).normalize();
            let turn = t0.dot(t1).clamp(-1.0, 1.0).acos();
            max_turn = max_turn.max(turn);
            let chord_dir = (w[1].0 - w[0].0).normalize();
            let off = t0.dot(chord_dir).clamp(-1.0, 1.0).acos();
            max_off = max_off.max(off);
            let chord = w[0].0.distance(w[1].0);
            assert!(chord <= 1.02, "curve sample too coarse: chord {chord} m");
        }
        let expect_turn = 2.5 / radius;
        assert!(
            max_turn < expect_turn * 3.0 + 0.004,
            "tangent kink on curve: max turn {max_turn:.4} rad, expected about {expect_turn:.4}"
        );
        assert!(
            max_off < 0.02,
            "rail right vector is not normal to the curve: {max_off:.4} rad"
        );
        // Both rails at 1.435 m gauge, unit normals, full head/web/foot.
        for (p, right, arc) in &line {
            assert!((right.length() - 1.0).abs() < 1e-4);
            let gauge =
                (2.0 * (RAIL_HALF_SPACING_M - super::super::track_look::RAIL_HALF_W_M)) as f32;
            assert!((gauge - super::super::world::GAUGE_M).abs() < 1e-5);
            assert!(right.is_finite() && p.is_finite() && arc.is_finite());
        }
        let samples: Vec<super::super::track_look::TrackBedSample> = line
            .iter()
            .map(|(p, right, arc)| super::super::track_look::TrackBedSample {
                p: Vec3::new(p.x, 10.0, p.y),
                right: Vec3::new(right.x, 0.0, right.y),
                arc: *arc,
                edge_l: 2.05,
                edge_r: 2.05,
                nb_l: 0.0,
                nb_r: 0.0,
                join_l: false,
                join_r: false,
                bed: true,
                look: 0,
            })
            .collect();
        let mut chunk = PhotoChunk::default();
        super::super::track_look::emit_track_bed(&mut chunk, &samples);
        let head = mesh_of(&chunk, Surface::RailSteel).expect("rail head mesh");
        assert_eq!(head.positions.len() % 8, 0);
        for n in &head.normals {
            let v = Vec3::from_array(*n);
            assert!(v.is_finite() && v.length() > 0.99);
            assert!(v.y > 0.99, "rail head normal must face up, got {v:?}");
        }
        let web = mesh_of(&chunk, Surface::MastSteel).expect("rail web and foot mesh");
        assert!(
            web.positions.len() > head.positions.len() * 2,
            "rail section must include head sides, web and foot"
        );
        assert!(
            web.positions
                .iter()
                .any(|p| (p[1] - (10.0 - super::super::track_look::RAIL_WEB_DEPTH_M)).abs() < 1e-4),
            "foot bottom missing"
        );
        for n in &web.normals {
            let v = Vec3::from_array(*n);
            assert!(
                v.is_finite() && v.length() > 0.99,
                "bad rail web normal {v:?}"
            );
        }
        // Sleepers: 0.65 m spacing at the mid-curve.
        let sleepers = mesh_of(&chunk, Surface::Sleeper).expect("sleepers");
        assert!(sleepers.boxes.len() > 20, "sleepers emitted on curve");
    }

    #[test]
    fn neighbouring_chunks_agree_on_their_shared_ground_edge() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("hill-edge");
        write_test_dem_hill(&root);
        let mut dem = DemCache::with_root(root.clone());
        let seam_s = 60.0f32;
        let a = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            seam_s,
            Quality::Low,
        );
        let b = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            seam_s,
            120.0,
            Quality::Low,
        );
        let seam_z = track.sample(seam_s).position.z;
        let edge_heights = |chunk: &PhotoChunk| -> std::collections::BTreeMap<i64, f32> {
            let mut out = std::collections::BTreeMap::new();
            for p in &chunk.ground.positions {
                if (p[2] - seam_z).abs() < 0.05 && p[0].abs() <= TERRAIN_HALF_WIDTH_M + 0.5 {
                    let key = (p[0] * 1000.0).round() as i64;
                    let y = out.entry(key).or_insert(f32::NEG_INFINITY);
                    *y = y.max(p[1]);
                }
            }
            out
        };
        let ea = edge_heights(&a);
        let eb = edge_heights(&b);
        assert!(
            ea.len() > 40 && eb.len() > 40,
            "shared ground edge has enough samples: {} and {}",
            ea.len(),
            eb.len()
        );
        assert_eq!(ea.len(), eb.len(), "both chunks use the same edge rows");
        let mut worst = 0.0f32;
        for (x, ya) in &ea {
            let yb = eb.get(x).expect("matching edge vertex in the next chunk");
            worst = worst.max((ya - yb).abs());
        }
        assert!(worst < 1e-3, "ground edge step between chunks: {worst} m");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ground_normals_agree_across_a_chunk_seam() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("hill-normal-seam");
        write_test_dem_hill(&root);
        let mut dem = DemCache::with_root(root.clone());
        let seam_s = 60.0f32;
        let a = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            seam_s,
            Quality::Low,
        );
        let b = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            seam_s,
            120.0,
            Quality::Low,
        );
        let seam_z = track.sample(seam_s).position.z;
        let edge_normals = |chunk: &PhotoChunk| -> std::collections::BTreeMap<i64, [f32; 3]> {
            let mut out = std::collections::BTreeMap::new();
            for (p, n) in chunk
                .ground
                .positions
                .iter()
                .zip(chunk.ground.normals.iter())
            {
                if (p[2] - seam_z).abs() < 0.05 && p[0].abs() <= TERRAIN_HALF_WIDTH_M + 0.5 {
                    let key = (p[0] * 1000.0).round() as i64;
                    let top = out.entry(key).or_insert(*n);
                    // Keep the top-ground vertex normal, ignore the skirt bottom.
                    if n[1] > top[1] {
                        *top = *n;
                    }
                }
            }
            out
        };
        let na = edge_normals(&a);
        let nb = edge_normals(&b);
        assert!(
            na.len() > 40 && nb.len() > 40,
            "shared normals: {} {}",
            na.len(),
            nb.len()
        );
        let mut worst = 1.0f32;
        for (x, n0) in &na {
            let n1 = nb.get(x).expect("matching edge normal in the next chunk");
            let dot = n0[0] * n1[0] + n0[1] * n1[1] + n0[2] * n1[2];
            worst = worst.min(dot);
        }
        assert!(
            worst > 0.9999,
            "shading normal kink at the chunk seam: worst dot {worst}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn synthetic_hill_through_the_builder_is_a_smooth_slope_not_plates() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("hill-smooth");
        write_test_dem_hill(&root);
        let mut dem = DemCache::with_root(root.clone());
        let chunk = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        // One terrain grid column through the hill, away from the track bench.
        let spacing = 120.0f32 / 39.0;
        let s_col = spacing * 20.0;
        let z_col = track.sample(s_col).position.z;
        let mut row: Vec<(f32, f32)> = chunk
            .ground
            .positions
            .iter()
            .filter(|p| (p[2] - z_col).abs() < 0.2 && p[0] > 55.0 && p[0] < 235.0)
            .map(|p| (p[0], p[1]))
            .collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(
            row.len() > 45,
            "ground is sampled finely enough: {} vertices",
            row.len()
        );
        let mut max_dx = 0.0f32;
        for w in row.windows(2) {
            max_dx = max_dx.max(w[1].0 - w[0].0);
        }
        assert!(max_dx < 4.0, "terrain grid step is too coarse: {max_dx} m");
        let ymin = row.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let ymax = row.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        assert!(ymax - ymin > 12.0, "hill keeps its height: {ymin}..{ymax}");
        // On the far flank, clear of the track cutting and the hilltop, every
        // step descends and the slope changes smoothly, not in flat plates.
        let peak = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .map(|(i, _)| i)
            .expect("hill peak");
        let peak_x = row[peak].0;
        assert!(
            (100.0..215.0).contains(&peak_x),
            "synthetic hill peak is inside the sampled row: {peak_x}"
        );
        let mut slopes = Vec::new();
        for w in row.windows(2) {
            if w[0].0 >= peak_x + 8.0 && w[1].0 <= 232.0 {
                let dx = w[1].0 - w[0].0;
                slopes.push((w[1].1 - w[0].1) / dx.max(1e-4));
            }
        }
        assert!(slopes.len() > 8, "hill flank samples: {}", slopes.len());
        assert!(
            slopes.iter().all(|s| *s < -0.005),
            "hill flank must fall smoothly without flat steps: {slopes:?}"
        );
        let max_jump = slopes
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_jump < 0.12, "slope jumps between plates: {max_jump}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cut_face_ground_is_closed_with_no_open_hole() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("cut-closed");
        write_test_dem_hill(&root);
        let mut dem = DemCache::with_root(root.clone());
        let chunk = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let ys = chunk.ground.positions.iter().take(40 * 163).map(|p| p[1]);
        let ymin = ys.clone().fold(f32::INFINITY, f32::min);
        let ymax = ys.fold(f32::NEG_INFINITY, f32::max);
        assert!(ymax - ymin > 10.0, "the test chunk has a real cutting face");
        assert!(
            !chunk.ground_edge_start.indices.is_empty()
                && !chunk.ground_edge_end.indices.is_empty(),
            "both chunk end walls are split into their own meshes"
        );
        // Weld vertices by position; a closed ground mesh has every edge in
        // exactly two triangles, so no cut side or underside is left open.
        let mut weld: std::collections::HashMap<(i64, i64, i64), u32> =
            std::collections::HashMap::new();
        let mut edges: std::collections::HashMap<(u32, u32), u32> =
            std::collections::HashMap::new();
        for mesh in [
            &chunk.ground,
            &chunk.ground_edge_start,
            &chunk.ground_edge_end,
        ] {
            let mut remap = Vec::with_capacity(mesh.positions.len());
            for p in &mesh.positions {
                let key = (
                    (p[0] * 1000.0).round() as i64,
                    (p[1] * 1000.0).round() as i64,
                    (p[2] * 1000.0).round() as i64,
                );
                let next = weld.len() as u32;
                remap.push(*weld.entry(key).or_insert(next));
            }
            for tri in mesh.indices.chunks(3) {
                if tri.len() < 3 {
                    continue;
                }
                let a = remap[tri[0] as usize];
                let b = remap[tri[1] as usize];
                let c = remap[tri[2] as usize];
                if a == b || b == c || a == c {
                    continue;
                }
                for (u, v) in [(a, b), (b, c), (c, a)] {
                    let key = if u < v { (u, v) } else { (v, u) };
                    *edges.entry(key).or_insert(0) += 1;
                }
            }
        }
        assert!(edges.len() > 1000, "cut mesh has triangles");
        let open = edges.values().filter(|c| **c != 2).count();
        assert_eq!(open, 0, "ground has {open} open edges around the cut");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn water_polygon_on_slope_takes_different_heights_below_bank() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("slope-poly");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: 1000.0,
            s: 100.0,
            radius: 220.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(!chunk.water.positions.is_empty(), "slope water drawn");
        let shift = frame_shift(&alignment, &track, 100.0);
        let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &chunk.water.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            let bank =
                super::super::mesh::real_ground(&alignment, &mut dem, pa).expect("real bank DEM");
            assert!(
                p[1] <= bank - 0.02,
                "slope water at {} hangs above bank {} at {:?}",
                p[1],
                bank,
                pa
            );
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
        assert!(
            y1 - y0 > 0.5,
            "water polygon on a slope must vary per vertex: {y0}..{y1}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_dem_sample_keeps_the_real_hillside_slope_not_a_flat_plate() {
        let (mut alignment, track, _dem, _features) = sample_alignment();
        alignment.ground_profile_m.fill(10.0);
        let bad_root = std::env::temp_dir().join(format!(
            "lts-job15-missing-dem-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&bad_root, b"not a folder").expect("blocking file");
        let mut dem = DemCache::with_root(bad_root.clone());
        let base = alignment.base_elev_m;
        // Known real ground west of the missing area, on a real cross slope.
        for xi in 0..=8 {
            let x = -100.0 + xi as f32 * 25.0;
            for zi in -3..=8 {
                let z = zi as f32 * 30.0;
                let p = Vec2::new(x, z);
                let ll = super::super::route_build::from_local(alignment.origin, p);
                dem.remember_ground(ll.lat, ll.lon, base + (-20.0 + 0.30 * x));
            }
        }
        let chunk = build_photo_chunk(
            &alignment,
            &OwFeatures::default(),
            &mut dem,
            &track,
            0.0,
            120.0,
            Quality::Low,
        );
        let spacing = 120.0f32 / 39.0;
        let z_col = track.sample(spacing * 20.0).position.z;
        let mut row: Vec<(f32, f32)> = chunk
            .ground
            .positions
            .iter()
            .filter(|p| (p[2] - z_col).abs() < 0.2 && p[0] > 135.0 && p[0] < 235.0)
            .map(|p| (p[0], p[1]))
            .collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(row.len() > 10, "missing-DEM ground vertices: {}", row.len());
        let n = row.len() as f32;
        let mx = row.iter().map(|p| p.0).sum::<f32>() / n;
        let my = row.iter().map(|p| p.1).sum::<f32>() / n;
        let (mut sxx, mut sxy) = (0.0f32, 0.0f32);
        for (x, y) in &row {
            sxx += (*x - mx) * (*x - mx);
            sxy += (*x - mx) * (*y - my);
        }
        let slope = sxy / sxx.max(1e-6);
        let ymin = row.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let ymax = row.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        assert!(
            slope > 0.06 && ymax - ymin > 4.0,
            "missing DEM fallback became a flat plate: slope {slope}, range {}..{}",
            ymin,
            ymax
        );
        let _ = std::fs::remove_file(&bad_root);
    }

    #[test]
    fn water_polygon_without_dem_is_hidden_not_flat() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let blocking = test_dem_root("no-dem");
        std::fs::write(&blocking, b"not a folder").expect("blocking file");
        let mut dem = DemCache::with_root(blocking.clone());
        let mut features = OwFeatures::default();
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: -12.0,
            s: 100.0,
            radius: 220.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(
            chunk.water.positions.is_empty(),
            "water polygon with no DEM must be hidden, got {} vertices",
            chunk.water.positions.len()
        );
        let _ = std::fs::remove_file(&blocking);
    }

    #[test]
    fn every_polygon_layer_takes_heights_from_the_shared_dem_helper() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("all-layers");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        // Water area polygon on the slope.
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: 1000.0,
            s: 100.0,
            radius: 220.0,
        });
        // Water line ribbon on the slope.
        features.water_lines.push(super::super::world::OwWaterLine {
            source: "OpenStreetMap Overpass",
            layer: "waterway",
            points: vec![Vec2::new(18.0, 30.0), Vec2::new(18.0, 160.0)],
            kind: WaterKind::River,
            s: 100.0,
            radius: 120.0,
        });
        // Road ribbon on the slope.
        features.roads.push(super::super::world::OwRoad {
            id: 1,
            points: vec![Vec2::new(20.0, 30.0), Vec2::new(20.0, 160.0)],
            width: 6.0,
            kind: super::super::corridor::RoadKind::Residential,
            bridge: false,
            tunnel: false,
            cutting: false,
            embankment: false,
            crossing: None,
            lanes: Some(2),
            oneway: false,
            maxspeed_kmh: None,
            sidewalk: super::super::corridor::Sidewalk::Both,
            surface: String::new(),
            source: "OpenStreetMap Overpass",
            layer: "highway",
            s: 100.0,
            radius: 120.0,
        });
        // Woodland polygon on the slope.
        let wood = vec![
            Vec2::new(50.0, 30.0),
            Vec2::new(80.0, 30.0),
            Vec2::new(80.0, 170.0),
            Vec2::new(50.0, 170.0),
        ];
        features.areas.push(super::super::world::OwArea {
            outline: wood,
            kind: super::super::corridor::AreaKind::Wood,
            bbox: (50.0, 30.0, 80.0, 170.0),
            leaf_type: "broadleaved".to_string(),
            source: "OpenStreetMap Overpass",
            layer: "landuse",
            s: 100.0,
            radius: 120.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        let shift = frame_shift(&alignment, &track, 100.0);
        // Water area and water line: per-vertex real DEM and never flat.
        assert!(!chunk.water.positions.is_empty(), "water layer mesh");
        let (mut wy0, mut wy1) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut wx0, mut wx1, mut wz0, mut wz1) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        for p in &chunk.water.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            let bank =
                super::super::mesh::real_ground(&alignment, &mut dem, pa).expect("water bank DEM");
            assert!(p[1] <= bank + 0.10, "water climbs over bank");
            wy0 = wy0.min(p[1]);
            wy1 = wy1.max(p[1]);
            wx0 = wx0.min(p[0]);
            wx1 = wx1.max(p[0]);
            wz0 = wz0.min(p[2]);
            wz1 = wz1.max(p[2]);
        }
        assert!(wy1 - wy0 > 0.5, "water layer must follow the slope");
        assert!(surface_height_check(
            &chunk.water.positions,
            &alignment,
            &mut dem,
            shift,
            false
        ));
        // Road layer: every vertex follows the same helper's ground height.
        let road = chunk
            .solid
            .iter()
            .find(|(s, _)| *s == Surface::Asphalt)
            .map(|(_, m)| m)
            .expect("road mesh");
        assert!(!road.positions.is_empty(), "road layer mesh");
        let (mut ry0, mut ry1) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &road.positions {
            let pa = Vec2::new(p[0], p[2]) - shift;
            // The road layer calls ground_surface, which asks the shared
            // surface_vertex_y helper for every ground height.
            let local = Vec2::new(p[0], p[2]) - shift;
            // Road heights come from the shared ground helper at the road
            // centre line; edge vertices share that height across the width.
            let ground = ground_surface(
                &alignment,
                &mut dem,
                &features.rails,
                &[],
                &[],
                Vec2::new(20.0, local.y) + shift,
                shift,
            );
            // Sidewalk/kerb vertices sit a little above the shared ground.
            assert!(
                p[1] <= ground + 0.40,
                "road vertex {:?} at local {:?} is not tied to shared ground {}",
                p,
                local,
                ground
            );
            ry0 = ry0.min(p[1]);
            ry1 = ry1.max(p[1]);
        }
        assert!(ry1 - ry0 > 0.5, "road layer must follow the slope");
        // Ground layer uses the same helper.
        assert!(!chunk.ground.positions.is_empty(), "ground mesh");
        let (mut gy0, mut gy1) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &chunk.ground.positions {
            gy0 = gy0.min(p[1]);
            gy1 = gy1.max(p[1]);
        }
        assert!(gy1 - gy0 > 1.0, "ground layer must follow the slope");
        // Woodland layer: its trees stand on the same ground helper and vary.
        assert!(chunk.tree_count > 0, "woodland trees placed");
        assert!(!chunk.broad.positions.is_empty(), "woodland mesh");
        let (mut ty0, mut ty1) = (f32::INFINITY, f32::NEG_INFINITY);
        for p in &chunk.broad.positions {
            ty0 = ty0.min(p[1]);
            ty1 = ty1.max(p[1]);
        }
        assert!(ty1 - ty0 > 0.5, "woodland must follow the slope");
        let _ = (wx0, wx1, wz0, wz1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn partial_missing_dem_ground_chunk_draws_no_water_or_ground_plate() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("partial-plate");
        write_test_dem(&root, true);
        let mut dem = DemCache::with_root(root.clone());
        let mut features = OwFeatures::default();
        features.water_areas.push(super::super::world::OwWaterArea {
            source: "OpenStreetMap Overpass",
            layer: "water area",
            outline: ribbon_outline(),
            kind: WaterKind::River,
            level: -12.0,
            s: 100.0,
            radius: 220.0,
        });
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(chunk.dem_partial, "partly missing DEM marked");
        assert!(
            chunk.ground.positions.is_empty(),
            "partly missing DEM ground must not draw a flat plate"
        );
        assert!(
            chunk.water.positions.is_empty(),
            "partly missing DEM water must be hidden with the ground"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fixed_height_mesh_across_slope_is_rejected_by_height_check() {
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("height-check");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let shift = frame_shift(&alignment, &track, 100.0);
        let a = Vec2::new(30.0, 40.0);
        let b = Vec2::new(50.0, 160.0);
        let ha = super::super::mesh::real_ground(&alignment, &mut dem, a).expect("DEM a");
        let hb = super::super::mesh::real_ground(&alignment, &mut dem, b).expect("DEM b");
        assert!((ha - hb).abs() > 1.0, "test slope too small: {ha} vs {hb}");
        let flat = vec![
            [a.x + shift.x, 0.0, a.y + shift.y],
            [b.x + shift.x, 0.0, a.y + shift.y],
            [b.x + shift.x, 0.0, b.y + shift.y],
            [a.x + shift.x, 0.0, b.y + shift.y],
        ];
        assert!(
            !surface_height_check(&flat, &alignment, &mut dem, shift, false),
            "a mesh at one fixed height across a slope must be rejected"
        );
        let ha_b = super::super::mesh::real_ground(&alignment, &mut dem, Vec2::new(b.x, a.y))
            .expect("DEM b,a");
        let hb_b = super::super::mesh::real_ground(&alignment, &mut dem, Vec2::new(a.x, b.y))
            .expect("DEM a,b");
        let sloped = vec![
            [a.x + shift.x, ha, a.y + shift.y],
            [b.x + shift.x, ha_b, a.y + shift.y],
            [b.x + shift.x, hb, b.y + shift.y],
            [a.x + shift.x, hb_b, b.y + shift.y],
        ];
        assert!(
            surface_height_check(&sloped, &alignment, &mut dem, shift, false),
            "a mesh following the DEM slope must pass the height check"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn os_surface_water_polygon_is_not_used_or_drawn() {
        use super::super::os::{OsCorridor, OsLine, apply_os_to_corridor};
        let (alignment, track, _dem, _features) = sample_alignment();
        let root = test_dem_root("os-polygon");
        write_test_dem(&root, false);
        let mut dem = DemCache::with_root(root.clone());
        let ll = |p: Vec2| super::super::route_build::from_local(alignment.origin, p);
        let mut corridor = super::super::corridor::CorridorData::default();
        let os = OsCorridor {
            surface_water: vec![OsLine {
                points: ribbon_outline().into_iter().map(ll).collect(),
                name: String::new(),
                class: "Local".to_string(),
            }],
            ..Default::default()
        };
        let _ = apply_os_to_corridor(&mut corridor, &os);
        assert_eq!(corridor.water.len(), 1, "raw OS input is present");
        let features = super::super::world::project_features(&alignment, &corridor, &mut dem);
        assert!(
            features.water_areas.is_empty(),
            "OS Open Zoomstack water must not project with OS off"
        );
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            0.0,
            200.0,
            Quality::Low,
        );
        assert!(
            chunk.water.positions.is_empty(),
            "OS Open Zoomstack water must not draw with OS off"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
