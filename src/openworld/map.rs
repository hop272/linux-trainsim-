//! Map projection, view state and the CPU map painter for Open World Mode.
//!
//! The map uses Web Mercator. Pan and zoom change only the view; the painter
//! redraws the map image (Natural Earth land, lakes and borders plus OSM
//! railways, stations, the chosen route and pins) into a small RGBA image.

use bevy::prelude::*;
use std::sync::Arc;

use crate::openworld::basemap::Basemap;
use crate::openworld::graph::RoutePlan;
use crate::openworld::map_data::{Bbox, RailData, SearchResult};
use crate::openworld::{LatLon, PlacePoint};

pub const MAP_W: usize = 1024;
pub const MAP_H: usize = 640;
pub const MIN_ZOOM: f64 = 0.0;
pub const MAX_ZOOM: f64 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickTarget {
    Start,
    End,
}

#[derive(Debug, Clone)]
pub enum PreviewState {
    Idle,
    Loading,
    Ready(RoutePlan),
    Failed(String),
}

/// Map view: centre in normalised Web Mercator units and a zoom level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// (x, y) in 0..1 Web Mercator units, y down.
    pub center: (f64, f64),
    pub zoom: f64,
}

impl Default for View {
    fn default() -> Self {
        // Open on the area of the last route, so the map starts where the
        // player is about to drive rather than on a fixed country view.
        if let Some(v) = crate::openworld::load_last_area() {
            return v;
        }
        // First launch: fit the default corridor (Stirling to Dunblane) so
        // the map opens on the line about to be driven, not on a country
        // view.
        Self::fit_lonlat(LatLon::new(56.1195, -3.9368), LatLon::new(56.1882, -3.9645))
    }
}

/// Mercator units covered by the map image width at a zoom level. Zoom 0
/// shows the whole world; zoom 18 shows a few hundred metres.
pub fn zoom_to_span(zoom: f64) -> f64 {
    (4.0 / 2.0_f64.powf(zoom.clamp(MIN_ZOOM, MAX_ZOOM))).min(1.0)
}

pub fn span_to_zoom(span: f64) -> f64 {
    (4.0 / span.max(1e-9)).log2().clamp(MIN_ZOOM, MAX_ZOOM)
}

pub fn lonlat_to_merc(lon: f64, lat: f64) -> (f64, f64) {
    let lat = lat.clamp(-85.05112878, 85.05112878);
    let x = (lon + 180.0) / 360.0;
    let sin = lat.to_radians().sin();
    let y = 0.5 - (((1.0 + sin) / (1.0 - sin)).ln()) / (4.0 * std::f64::consts::PI);
    (x, y)
}

pub fn merc_to_lonlat(x: f64, y: f64) -> (f64, f64) {
    let lon = x * 360.0 - 180.0;
    let n = std::f64::consts::PI * (1.0 - 2.0 * y);
    let lat = n.sinh().atan().to_degrees();
    (lon, lat)
}

pub fn clamp_center(center: (f64, f64), span: f64) -> (f64, f64) {
    let half_x = (span * 0.5).min(0.5);
    // The map image height in world units depends on aspect; keep y inside
    // 0..1 with a small margin.
    let half_y = (span * 0.5).min(0.5);
    let x = if span >= 1.0 {
        0.5
    } else {
        center.0.clamp(half_x, 1.0 - half_x)
    };
    let y = center.1.clamp(half_y.min(0.5), 1.0 - half_y.min(0.5));
    (x, y)
}

impl View {
    /// A view that fits the lon/lat box (two opposite corners) with a small
    /// margin, so the whole route is on screen.
    pub fn fit_lonlat(a: LatLon, b: LatLon) -> Self {
        let (x0, y0) = lonlat_to_merc(a.lon, a.lat);
        let (x1, y1) = lonlat_to_merc(b.lon, b.lat);
        let aspect = MAP_H as f64 / MAP_W as f64;
        let need_w = ((x1 - x0).abs() * 1.20).max(1e-6);
        let need_h = ((y1 - y0).abs() * 1.20 / aspect).max(1e-6);
        let span = need_w.max(need_h).max(zoom_to_span(13.0));
        let zoom = span_to_zoom(span).clamp(7.5, 13.0);
        Self {
            center: clamp_center(((x0 + x1) * 0.5, (y0 + y1) * 0.5), zoom_to_span(zoom)),
            zoom,
        }
    }

    pub fn span(&self) -> f64 {
        zoom_to_span(self.zoom)
    }

    /// Normalised (0..1) position on the map image to lon/lat.
    pub fn lonlat_at_norm(&self, u: f64, v: f64) -> LatLon {
        let span = self.span();
        // Image aspect follows MAP_W / MAP_H.
        let aspect = MAP_H as f64 / MAP_W as f64;
        let x = self.center.0 + (u - 0.5) * span;
        let y = self.center.1 + (v - 0.5) * span * aspect;
        let (lon, lat) = merc_to_lonlat(x, y);
        LatLon::new(lat, lon)
    }

    /// lon/lat to normalised (0..1) position on the map image.
    pub fn norm_at_lonlat(&self, p: LatLon) -> (f32, f32) {
        let (x, y) = lonlat_to_merc(p.lon, p.lat);
        let span = self.span();
        let aspect = MAP_H as f64 / MAP_W as f64;
        (
            ((x - self.center.0) / span + 0.5) as f32,
            ((y - self.center.1) / (span * aspect) + 0.5) as f32,
        )
    }

    /// Move the view by a drag in normalised image units (u right, v down).
    pub fn pan_norm(&mut self, du: f64, dv: f64) {
        let span = self.span();
        let aspect = MAP_H as f64 / MAP_W as f64;
        self.center.0 -= du * span;
        self.center.1 -= dv * span * aspect;
        self.center = clamp_center(self.center, span);
    }

    /// Zoom by `delta` keeping the world point under `anchor` (normalised
    /// image position) in place.
    pub fn zoom_at(&mut self, delta: f64, anchor: Option<(f64, f64)>) {
        let before = anchor.map(|(u, v)| self.lonlat_at_norm(u, v));
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
        if let (Some(p), Some((u, v))) = (before, anchor) {
            let span = self.span();
            let aspect = MAP_H as f64 / MAP_W as f64;
            let (x, y) = lonlat_to_merc(p.lon, p.lat);
            self.center.0 = x - (u - 0.5) * span;
            self.center.1 = y - (v - 0.5) * span * aspect;
        }
        self.center = clamp_center(self.center, self.span());
    }

    /// Geodetic box visible in the map image.
    pub fn visible_bbox(&self) -> Bbox {
        let tl = self.lonlat_at_norm(0.0, 0.0);
        let br = self.lonlat_at_norm(1.0, 1.0);
        Bbox::new(br.lat, tl.lon, tl.lat, br.lon)
    }
}

/// UI state of the Open World map screen.
#[derive(Resource)]
pub struct OpenWorldUi {
    pub view: View,
    pub start: Option<PlacePoint>,
    pub end: Option<PlacePoint>,
    pub pick: Option<PickTarget>,
    pub search_query: String,
    pub search_active: bool,
    pub search_loading: bool,
    pub search_results: Vec<SearchResult>,
    pub search_marker: Option<LatLon>,
    pub search_error: String,
    /// Rail data for the map overlay and preview.
    pub rail: RailData,
    pub rail_loading: bool,
    pub rail_error: String,
    pub map_rail_key: Option<(i64, i64, i64, i64)>,
    pub map_rail_pending: bool,
    pub rail_failures: u32,
    pub last_view_change: f64,
    pub preview: PreviewState,
    pub preview_key: Option<(i64, i64, i64, i64, i64)>,
    pub preview_pending: bool,
    pub preview_rail: RailData,
    pub single_preview: bool,
    pub status: String,
    /// UI text changed; labels need a refresh.
    pub dirty_text: bool,
    pub image_dirty: bool,
    /// Time of the last map image repaint, to keep dragging smooth.
    pub last_paint: f64,
    pub image: Option<Handle<Image>>,
    /// Map viewport rectangle in logical window pixels: (x0, y0, x1, y1).
    pub map_rect: Option<(f32, f32, f32, f32)>,
    /// (press position, last position, moved past the click threshold)
    pub dragging: Option<(Vec2, Vec2, bool)>,
    pub pins: Vec<crate::openworld::AreaPin>,
    pub credit_index: usize,
}

impl Default for OpenWorldUi {
    fn default() -> Self {
        Self {
            view: View::default(),
            start: None,
            end: None,
            pick: None,
            search_query: String::new(),
            search_active: false,
            search_loading: false,
            search_results: Vec::new(),
            search_marker: None,
            search_error: String::new(),
            rail: RailData::default(),
            rail_loading: false,
            rail_error: String::new(),
            map_rail_key: None,
            map_rail_pending: false,
            rail_failures: 0,
            last_view_change: 0.0,
            preview: PreviewState::Idle,
            preview_key: None,
            preview_pending: false,
            preview_rail: RailData::default(),
            single_preview: false,
            status: String::new(),
            dirty_text: true,
            image_dirty: true,
            last_paint: 0.0,
            image: None,
            map_rect: None,
            dragging: None,
            pins: Vec::new(),
            credit_index: 0,
        }
    }
}

impl PreviewState {
    pub fn plan(&self) -> Option<&RoutePlan> {
        match self {
            PreviewState::Ready(plan) => Some(plan),
            _ => None,
        }
    }
}

impl OpenWorldUi {
    pub fn can_start(&self, trains_available: bool) -> bool {
        trains_available && matches!(&self.preview, PreviewState::Ready(plan) if plan.can_drive())
    }

    /// Stop a start request with a clear message on the map screen.
    pub fn fail_start(&mut self, message: String) {
        self.status = message;
        self.dirty_text = true;
    }

    /// Set the active start or end point from a map click. The point snaps
    /// to the nearest railway when rail data is loaded.
    pub fn set_point(&mut self, target: PickTarget, picked: LatLon) {
        let snapped = self.snap_hint(picked);
        let point = match snapped {
            Some((pos, name, dist)) => PlacePoint {
                picked,
                snapped: pos,
                name,
                snap_m: dist,
            },
            None => PlacePoint {
                picked,
                snapped: picked,
                name: String::new(),
                snap_m: f64::NAN,
            },
        };
        match target {
            PickTarget::Start => self.start = Some(point),
            PickTarget::End => self.end = Some(point),
        }
        self.pick = None;
        self.preview_key = None;
        self.dirty_text = true;
        self.image_dirty = true;
    }

    fn snap_hint(&self, p: LatLon) -> Option<(LatLon, String, f64)> {
        use crate::openworld::map_data::haversine_m;
        let mut station: Option<(LatLon, String, f64)> = None;
        for s in &self.rail.stations {
            let d = haversine_m(p, s.pos);
            if d <= 2000.0 && station.as_ref().map(|b| d < b.2).unwrap_or(true) {
                station = Some((s.pos, s.name.clone(), d));
            }
        }
        if let Some(s) = station {
            return Some(s);
        }
        let mut best: Option<(LatLon, f64)> = None;
        for w in &self.rail.ways {
            if !w.tags.is_drivable() {
                continue;
            }
            let (q, d, _, _) =
                crate::openworld::map_data::nearest_point_on_polyline_m(p, &w.points);
            if d <= 500.0 && best.map(|b| d < b.1).unwrap_or(true) {
                best = Some((q, d));
            }
        }
        best.map(|(pos, d)| (pos, String::new(), d))
    }
}

// --- Painting ---------------------------------------------------------------

const SEA: [u8; 3] = [24, 52, 86];
const LAND: [u8; 3] = [36, 54, 50];
const LAKE: [u8; 3] = [30, 66, 104];
const BORDER: [u8; 3] = [92, 104, 112];
const RAIL_MAIN: [u8; 3] = [232, 196, 120];
const RAIL_LIGHT: [u8; 3] = [240, 150, 70];
const RAIL_GREY: [u8; 3] = [130, 138, 146];
/// Bridge casing: the dark outline drawn under a rail across a bridge.
const RAIL_CASING: [u8; 3] = [8, 14, 20];
/// A tunnel line is darker and dashed.
const RAIL_TUNNEL: [u8; 3] = [52, 60, 74];
const ROUTE: [u8; 3] = [70, 210, 255];
const PIN_START: [u8; 3] = [80, 230, 120];
const PIN_END: [u8; 3] = [255, 90, 80];
const MARKER: [u8; 3] = [255, 240, 120];

struct Canvas<'a> {
    px: &'a mut [u8],
    w: usize,
    h: usize,
}

impl Canvas<'_> {
    #[inline]
    fn put(&mut self, x: i32, y: i32, c: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 4;
        if alpha >= 255 {
            self.px[i] = c[0];
            self.px[i + 1] = c[1];
            self.px[i + 2] = c[2];
        } else {
            let a = alpha as u32;
            for k in 0..3 {
                self.px[i + k] =
                    ((self.px[i + k] as u32 * (255 - a) + c[k] as u32 * a) / 255) as u8;
            }
        }
        self.px[i + 3] = 255;
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), c: [u8; 3], width: f32) {
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let steps = dx.abs().max(dy.abs()).ceil() as i32;
        if steps <= 0 {
            self.stamp(a.0, a.1, c, width);
            return;
        }
        let steps = steps.min(4096);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.stamp(a.0 + dx * t, a.1 + dy * t, c, width);
        }
    }

    fn stamp(&mut self, x: f32, y: f32, c: [u8; 3], width: f32) {
        let r = (width * 0.5).max(0.5);
        if r < 0.8 {
            self.put(x.round() as i32, y.round() as i32, c, 255);
            return;
        }
        let ri = r.ceil() as i32;
        let cx = x.round() as i32;
        let cy = y.round() as i32;
        for oy in -ri..=ri {
            for ox in -ri..=ri {
                let d = ((ox * ox + oy * oy) as f32).sqrt();
                if d <= r + 0.3 {
                    let alpha = ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                    self.put(cx + ox, cy + oy, c, alpha);
                }
            }
        }
    }

    fn disc(&mut self, x: f32, y: f32, r: f32, c: [u8; 3], alpha: u8) {
        let ri = r.ceil() as i32;
        let cx = x.round() as i32;
        let cy = y.round() as i32;
        for oy in -ri..=ri {
            for ox in -ri..=ri {
                if (ox * ox + oy * oy) as f32 <= r * r {
                    self.put(cx + ox, cy + oy, c, alpha);
                }
            }
        }
    }

    /// Even-odd scanline fill of a polygon (all rings together).
    fn fill_polygon(&mut self, rings: &[Vec<(f32, f32)>], c: [u8; 3]) {
        let mut ymin = f32::INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        for ring in rings {
            for p in ring {
                ymin = ymin.min(p.1);
                ymax = ymax.max(p.1);
            }
        }
        let y0 = (ymin.floor().max(0.0)) as i32;
        let y1 = (ymax.ceil().min(self.h as f32)) as i32;
        let mut xs: Vec<f32> = Vec::new();
        for y in y0..y1 {
            let sy = y as f32 + 0.5;
            xs.clear();
            for ring in rings {
                if ring.len() < 2 {
                    continue;
                }
                for i in 0..ring.len() {
                    let a = ring[i];
                    let b = ring[(i + 1) % ring.len()];
                    if (a.1 <= sy && b.1 > sy) || (b.1 <= sy && a.1 > sy) {
                        let t = (sy - a.1) / (b.1 - a.1);
                        xs.push(a.0 + t * (b.0 - a.0));
                    }
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut i = 0;
            while i + 1 < xs.len() {
                let xa = xs[i].ceil().max(0.0) as i32;
                let xb = xs[i + 1].floor().min((self.w - 1) as f32) as i32;
                for x in xa..=xb {
                    self.put(x, y, c, 255);
                }
                i += 2;
            }
        }
    }
}

/// Draw a polyline as a dashed line: `dash` pixels on, `gap` pixels off,
/// with the dash phase carried along the whole line.
fn dashed_polyline(
    c: &mut Canvas<'_>,
    pts: &[(f32, f32)],
    colour: [u8; 3],
    width: f32,
    dash: f32,
    gap: f32,
) {
    let period = (dash + gap).max(0.5);
    let mut acc = 0.0f32;
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.01 {
            continue;
        }
        let mut t0 = 0.0f32;
        while t0 < len {
            let phase = (acc + t0) % period;
            let (t1, on) = if phase < dash {
                ((t0 + (dash - phase)).min(len), true)
            } else {
                ((t0 + (period - phase)).min(len), false)
            };
            if on {
                let p0 = (a.0 + dx * (t0 / len), a.1 + dy * (t0 / len));
                let p1 = (a.0 + dx * (t1 / len), a.1 + dy * (t1 / len));
                c.line(p0, p1, colour, width);
            }
            if t1 <= t0 {
                break;
            }
            t0 = t1;
        }
        acc += len;
    }
}

fn project(view: &View, p: (f32, f32)) -> (f32, f32) {
    let (x, y) = lonlat_to_merc(p.0 as f64, p.1 as f64);
    let span = view.span();
    let aspect = MAP_H as f64 / MAP_W as f64;
    (
        (((x - view.center.0) / span + 0.5) * MAP_W as f64) as f32,
        (((y - view.center.1) / (span * aspect) + 0.5) * MAP_H as f64) as f32,
    )
}

fn offscreen_box(points: &[(f32, f32)], margin: f32) -> bool {
    let mut xmin = f32::INFINITY;
    let mut xmax = f32::NEG_INFINITY;
    let mut ymin = f32::INFINITY;
    let mut ymax = f32::NEG_INFINITY;
    for p in points {
        xmin = xmin.min(p.0);
        xmax = xmax.max(p.0);
        ymin = ymin.min(p.1);
        ymax = ymax.max(p.1);
    }
    xmax < -margin || xmin > MAP_W as f32 + margin || ymax < -margin || ymin > MAP_H as f32 + margin
}

/// Detached copy of everything the map painter reads. Building it is cheap
/// (shared handles), so the pixel work can run on a worker thread while the
/// UI thread keeps handling pan and zoom.
#[derive(Clone)]
pub struct MapScene {
    pub view: View,
    pub base: Option<Arc<Basemap>>,
    pub rail: Arc<RailData>,
    /// Route preview: the driven path and the names of its stations.
    pub preview: Option<Arc<RoutePlan>>,
    pub start: Option<LatLon>,
    pub end: Option<LatLon>,
    pub marker: Option<LatLon>,
}

/// Paint the map into an RGBA8 buffer of `MAP_W * MAP_H` pixels.
pub fn paint(scene: &MapScene, out: &mut [u8]) {
    let w = MAP_W;
    let h = MAP_H;
    debug_assert_eq!(out.len(), w * h * 4);
    let mut c = Canvas { px: out, w, h };
    for i in 0..w * h {
        c.px[i * 4] = SEA[0];
        c.px[i * 4 + 1] = SEA[1];
        c.px[i * 4 + 2] = SEA[2];
        c.px[i * 4 + 3] = 255;
    }
    let view = &scene.view;
    if let Some(base) = &scene.base {
        for poly in &base.land {
            let projected: Vec<Vec<(f32, f32)>> = poly
                .iter()
                .map(|ring| ring.iter().map(|p| project(view, *p)).collect())
                .collect();
            if projected
                .first()
                .map(|r| offscreen_box(r, 8.0))
                .unwrap_or(true)
            {
                continue;
            }
            c.fill_polygon(&projected, LAND);
        }
        for poly in &base.lakes {
            let projected: Vec<Vec<(f32, f32)>> = poly
                .iter()
                .map(|ring| ring.iter().map(|p| project(view, *p)).collect())
                .collect();
            if projected
                .first()
                .map(|r| offscreen_box(r, 8.0))
                .unwrap_or(true)
            {
                continue;
            }
            c.fill_polygon(&projected, LAKE);
        }
        let zoom = view.zoom;
        if zoom >= 2.5 {
            for line in &base.borders {
                let pts: Vec<(f32, f32)> = line.iter().map(|p| project(view, *p)).collect();
                for pair in pts.windows(2) {
                    if (pair[0].0 - pair[1].0).abs() > MAP_W as f32
                        && (pair[0].1 - pair[1].1).abs() > MAP_H as f32
                    {
                        continue; // wrapped around the antimeridian
                    }
                    c.line(pair[0], pair[1], BORDER, 0.9);
                }
            }
        }
    }
    // OSM railway lines.
    let zoom = view.zoom;
    if zoom >= 4.0 {
        for way in &scene.rail.ways {
            // Shared filter: a line that is not in use is never drawn, even
            // if it reached the scene from another source.
            if !way.tags.is_live() {
                continue;
            }
            let pts: Vec<(f32, f32)> = way
                .points
                .iter()
                .map(|p| project(view, (p.lon as f32, p.lat as f32)))
                .collect();
            let (colour, width) = match way.tags.railway.as_str() {
                "rail" => {
                    if way.tags.service == "spur"
                        || way.tags.service == "siding"
                        || way.tags.service == "yard"
                    {
                        (RAIL_GREY, 1.0)
                    } else if way.tags.is_drivable() {
                        (RAIL_MAIN, 1.4)
                    } else {
                        (RAIL_GREY, 1.1)
                    }
                }
                "light_rail" => (RAIL_LIGHT, 1.3),
                "tram" | "subway" | "narrow_gauge" => (RAIL_GREY, 0.9),
                _ => (RAIL_GREY, 0.9),
            };
            let tunnel = way.tags.is_tunnel();
            let bridge = way.tags.is_bridge();
            if bridge && !tunnel {
                for pair in pts.windows(2) {
                    c.line(pair[0], pair[1], RAIL_CASING, width + 3.2);
                }
            }
            if tunnel {
                dashed_polyline(&mut c, &pts, RAIL_TUNNEL, width, 6.0, 4.0);
            } else {
                for pair in pts.windows(2) {
                    c.line(pair[0], pair[1], colour, width);
                }
            }
        }
    }
    // Preview route highlight with a dark halo.
    if let Some(plan) = &scene.preview {
        let pts: Vec<(f32, f32)> = plan
            .points
            .iter()
            .map(|p| project(view, (p.lon as f32, p.lat as f32)))
            .collect();
        for pair in pts.windows(2) {
            c.line(pair[0], pair[1], [8, 20, 30], 6.0);
        }
        for pair in pts.windows(2) {
            c.line(pair[0], pair[1], ROUTE, 3.4);
        }
    }
    // Labels: towns and villages first, then stations. A label is skipped
    // when its box would overlap a label already placed, so the map stays
    // clear at every zoom. The text scale grows with the zoom in use.
    let mut placed: Vec<(f32, f32, f32, f32)> = Vec::new();
    let overlaps = |placed: &Vec<(f32, f32, f32, f32)>, x: f32, y: f32, tw: f32, th: f32| {
        placed
            .iter()
            .any(|b| x < b.2 + 7.0 && x + tw + 7.0 > b.0 && y < b.3 + 5.0 && y + th + 5.0 > b.1)
    };
    if zoom >= 6.5 {
        let mut places: Vec<&crate::openworld::map_data::Place> =
            scene.rail.places.iter().collect();
        places.sort_by_key(|p| p.rank);
        for p in places {
            let min_zoom = match p.rank {
                0 => 6.5,
                1 => 8.5,
                2 => 11.0,
                _ => 13.0,
            };
            if zoom < min_zoom {
                continue;
            }
            let (x, y) = project(view, (p.pos.lon as f32, p.pos.lat as f32));
            // Town labels: 21 px tall for the main towns (rank 0), 14 px for
            // the rest, on the 1024 px canvas. Larger labels crowd together
            // at the corridor zoom and overrun the panel edge.
            let scale = match p.rank {
                0 => 3,
                _ => 2,
            };
            let (tw, th) = text_size(&p.name, scale);
            if x < -tw || y < -th || x > w as f32 + tw || y > h as f32 + th {
                continue;
            }
            // Keep the whole label on the canvas: a name at the right or
            // left edge slides inward instead of being cut by the panel.
            let lx = (x - tw * 0.5).clamp(3.0, (w as f32 - tw - 3.0).max(3.0));
            let ly = (y - th * 0.5).clamp(3.0, (h as f32 - th - 3.0).max(3.0));
            if overlaps(&placed, lx, ly, tw, th) {
                continue;
            }
            placed.push((lx, ly, lx + tw, ly + th));
            if p.rank <= 1 {
                c.disc(x, y, 2.2, [240, 236, 222], 255);
            }
            draw_text(&mut c, lx, ly, &p.name, [246, 242, 228], scale, true);
        }
    }
    if zoom >= 9.0 {
        let st_scale = if zoom >= 13.0 { 3 } else { 2 };
        for s in &scene.rail.stations {
            let (x, y) = project(view, (s.pos.lon as f32, s.pos.lat as f32));
            if x < -10.0 || y < -10.0 || x > w as f32 + 10.0 || y > h as f32 + 10.0 {
                continue;
            }
            c.disc(x, y, 3.4, [12, 20, 28], 230);
            c.disc(x, y, 2.3, [250, 250, 250], 255);
            if s.name.is_empty() {
                continue;
            }
            let (tw, th) = text_size(&s.name, st_scale);
            let mut ly = y - th * 0.5;
            let mut lx = x + 6.0;
            if overlaps(&placed, lx, ly, tw, th) {
                lx = x - 6.0 - tw;
                if overlaps(&placed, lx, ly, tw, th) {
                    continue;
                }
            }
            lx = lx.clamp(3.0, (w as f32 - tw - 3.0).max(3.0));
            ly = ly.clamp(3.0, (h as f32 - th - 3.0).max(3.0));
            if overlaps(&placed, lx, ly, tw, th) {
                continue;
            }
            placed.push((lx, ly, lx + tw, ly + th));
            let on_route = scene
                .preview
                .as_ref()
                .map(|plan| plan.stations.iter().any(|n| n == &s.name))
                .unwrap_or(false);
            let colour = if on_route {
                [255, 222, 128]
            } else {
                [232, 237, 244]
            };
            draw_text(&mut c, lx, ly, &s.name, colour, st_scale, true);
        }
    }
    // Pins.
    if let Some(ll) = &scene.start {
        let (x, y) = project(view, (ll.lon as f32, ll.lat as f32));
        c.disc(x, y, 7.5, [10, 16, 22], 240);
        c.disc(x, y, 5.5, PIN_START, 255);
        draw_text(&mut c, x - 2.6, y - 3.5, "A", [8, 24, 12], 1, true);
    }
    if let Some(ll) = &scene.end {
        let (x, y) = project(view, (ll.lon as f32, ll.lat as f32));
        c.disc(x, y, 7.5, [10, 16, 22], 240);
        c.disc(x, y, 5.5, PIN_END, 255);
        draw_text(&mut c, x - 2.6, y - 3.5, "B", [30, 8, 8], 1, true);
    }
    if let Some(m) = scene.marker {
        let (x, y) = project(view, (m.lon as f32, m.lat as f32));
        c.disc(x, y, 5.0, MARKER, 230);
        c.disc(x, y, 2.0, [30, 30, 30], 255);
    }
}

// --- Tiny 5x7 bitmap font ---------------------------------------------------

/// Width and height in pixels of a label at a text scale.
pub fn text_size(text: &str, scale: i32) -> (f32, f32) {
    let n = text.chars().take(48).count() as i32;
    (((n * 6 - 1).max(0) * scale) as f32, (7 * scale) as f32)
}

fn glyph(ch: char) -> Option<[u8; 7]> {
    // Common accented letters map to their plain capital so place names in
    // any Latin-script country stay readable.
    let up = match ch {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'A',
        'Ç' | 'ç' => 'C',
        'È' | 'É' | 'Ê' | 'Ë' | 'è' | 'é' | 'ê' | 'ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' | 'ì' | 'í' | 'î' | 'ï' => 'I',
        'Ñ' | 'ñ' => 'N',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'ù' | 'ú' | 'û' | 'ü' => 'U',
        'Ý' | 'Ÿ' | 'ý' | 'ÿ' => 'Y',
        'Ž' | 'ž' => 'Z',
        'Š' | 'š' => 'S',
        'Ł' | 'ł' => 'L',
        other => other.to_ascii_uppercase(),
    };
    let g = match up {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ' ' => [0x00; 7],
        _ => return None,
    };
    Some(g)
}

/// Draw a short bitmap label with a dark halo so it reads on any background.
pub fn draw_text(
    c: &mut impl TextSink,
    x: f32,
    y: f32,
    text: &str,
    colour: [u8; 3],
    scale: i32,
    halo: bool,
) {
    let mut cx = x;
    for ch in text.chars().take(48) {
        if let Some(rows) = glyph(ch) {
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5 {
                    if bits & (0x10 >> col) != 0 {
                        let px = cx + (col as i32 * scale) as f32;
                        let py = y + (row as i32 * scale) as f32;
                        if halo {
                            for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                                c.text_pixel(px + ox as f32, py + oy as f32, scale, [8, 12, 18]);
                            }
                        }
                        c.text_pixel(px, py, scale, colour);
                    }
                }
            }
        }
        cx += (6 * scale) as f32;
    }
}

/// Pixel drawing target used by [`draw_text`].
pub trait TextSink {
    fn text_pixel(&mut self, x: f32, y: f32, scale: i32, colour: [u8; 3]);
}

impl TextSink for Canvas<'_> {
    fn text_pixel(&mut self, x: f32, y: f32, scale: i32, colour: [u8; 3]) {
        for oy in 0..scale {
            for ox in 0..scale {
                self.put(x as i32 + ox, y as i32 + oy, colour, 235);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mercator_round_trips() {
        for (lon, lat) in [
            (-3.9355, 56.1195),
            (0.0, 51.5),
            (-120.0, -33.9),
            (10.0, 0.0),
        ] {
            let (x, y) = lonlat_to_merc(lon, lat);
            let (lon2, lat2) = merc_to_lonlat(x, y);
            assert!((lon - lon2).abs() < 1e-9, "{lon} vs {lon2}");
            assert!((lat - lat2).abs() < 1e-9, "{lat} vs {lat2}");
        }
    }

    #[test]
    fn view_pixel_and_lonlat_round_trip() {
        let p = LatLon::new(56.11965, -3.93430);
        let mut view = View::default();
        view.zoom = 12.0;
        view.center = lonlat_to_merc(p.lon, p.lat);
        let (u, v) = view.norm_at_lonlat(p);
        let back = view.lonlat_at_norm(u as f64, v as f64);
        assert!((back.lat - p.lat).abs() < 1e-5);
        assert!((back.lon - p.lon).abs() < 1e-5);
        assert!(u > 0.0 && u < 1.0 && v > 0.0 && v < 1.0);
    }

    #[test]
    fn zoom_clamps_and_keeps_anchor_point() {
        let mut view = View::default();
        view.zoom = 10.0;
        let anchor = (0.7, 0.3);
        let before = view.lonlat_at_norm(anchor.0, anchor.1);
        view.zoom_at(2.0, Some(anchor));
        let after = view.lonlat_at_norm(anchor.0, anchor.1);
        assert!((before.lat - after.lat).abs() < 1e-5);
        assert!((before.lon - after.lon).abs() < 1e-5);
        view.zoom_at(100.0, None);
        assert_eq!(view.zoom, MAX_ZOOM);
        view.zoom_at(-100.0, None);
        assert_eq!(view.zoom, MIN_ZOOM);
    }

    #[test]
    fn pan_stays_inside_world() {
        let mut view = View::default();
        view.zoom = 3.0;
        view.pan_norm(100.0, 100.0);
        let span = view.span();
        assert!(
            view.center.0 >= 0.0 && view.center.0 <= 1.0,
            "{:?}",
            view.center
        );
        assert!(
            (view.center.0 - span * 0.5).abs() < 1e-6,
            "{:?} {span}",
            view.center
        );
    }

    #[test]
    fn visible_bbox_contains_center_point() {
        let mut view = View::default();
        view.zoom = 9.0;
        let c = view.lonlat_at_norm(0.5, 0.5);
        let bbox = view.visible_bbox();
        assert!(bbox.contains(c));
        assert!(bbox.north > bbox.south && bbox.east > bbox.west);
    }

    #[test]
    fn painter_draws_sea_and_land() {
        let ui = OpenWorldUi::default();
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let scene = MapScene {
            view: ui.view,
            base: None,
            rail: Arc::new(ui.rail.clone()),
            preview: None,
            start: ui.start.as_ref().map(|s| s.snapped),
            end: ui.end.as_ref().map(|s| s.snapped),
            marker: ui.search_marker,
        };
        paint(&scene, &mut out);
        assert!(out.chunks(4).all(|p| p[3] == 255));
        assert_eq!(&out[0..3], &SEA);
        // text helper does not panic on unknown characters
        let mut c = Canvas {
            px: &mut out,
            w: MAP_W,
            h: MAP_H,
        };
        draw_text(
            &mut c,
            10.0,
            10.0,
            "Stirling (UK) & Dunblane",
            [255, 255, 255],
            1,
            true,
        );
    }
}
