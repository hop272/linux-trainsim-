//! Raster map background for the Open World map screen.
//!
//! Ordinary OpenStreetMap slippy tiles are downloaded with the
//! `bevy_slippy_tiles` crate into the user cache folder and painted under the
//! rail overlay. The painter reads tiles from that disk cache on its own
//! worker thread, so pan and zoom paint at once from cached tiles while
//! missing tiles are fetched in the background. Map tiles are raster PNG, so
//! route planning uses cached OSM rail data instead of vector tiles.

use bevy::prelude::*;
use bevy_slippy_tiles::{
    Coordinates, DownloadSlippyTilesMessage, Radius, SlippyTileDownloadedMessage,
    SlippyTilesSettings, TileSize, ZoomLevel,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::menu::MenuScreen;
use crate::openworld::map::{MAP_H, MAP_W, OpenWorldUi, View, map_timing};

pub const TILE_PIXELS: u32 = 256;
pub const MAX_TILE_ZOOM: u8 = 18;

/// One slippy tile key (zoom, x, y).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

/// Directory of the cached tile PNG files.
pub fn tiles_dir() -> PathBuf {
    super::fetch::cache_root().join("tiles")
}

/// Path of one cached tile. The file name matches `bevy_slippy_tiles`
/// (`<zoom>.<x>.<y>.<pixels>.tile.png`), so the crate writes straight into
/// this cache folder.
pub fn tile_path_in(dir: &Path, z: u8, x: u32, y: u32) -> PathBuf {
    dir.join(format!("{z}.{x}.{y}.{TILE_PIXELS}.tile.png"))
}

pub fn tile_path(z: u8, x: u32, y: u32) -> PathBuf {
    tile_path_in(&tiles_dir(), z, x, y)
}

/// Settings for the slippy tile downloader. The tiles folder is the user
/// cache, never the repository.
pub fn slippy_settings() -> SlippyTilesSettings {
    let dir = tiles_dir();
    let mut text = dir.to_string_lossy().into_owned();
    if !text.ends_with('/') {
        text.push('/');
    }
    SlippyTilesSettings {
        endpoint: "https://tile.openstreetmap.org".to_string(),
        tiles_directory: PathBuf::from(text),
        max_concurrent_downloads: 4,
        max_retries: 1,
        rate_limit_requests: 8,
        rate_limit_window: std::time::Duration::from_secs(1),
    }
}

/// Slippy zoom level for a map view. The 1024 px map image is 4 x 256 px, so
/// the Web Mercator zoom of the view is the slippy tile zoom.
pub fn view_tile_zoom(zoom: f64) -> u8 {
    zoom.round().clamp(0.0, MAX_TILE_ZOOM as f64) as u8
}

fn zoom_level(z: u8) -> ZoomLevel {
    ZoomLevel::try_from(z.min(MAX_TILE_ZOOM)).unwrap_or(ZoomLevel::L0)
}

/// Download message for one tile at zoom z.
pub fn tile_message(key: TileKey) -> DownloadSlippyTilesMessage {
    DownloadSlippyTilesMessage {
        tile_size: TileSize::Normal,
        zoom_level: zoom_level(key.z),
        coordinates: Coordinates::from_slippy_tile_coordinates(key.x, key.y),
        radius: Radius(0),
        use_cache: true,
    }
}

/// Tiles that cover the current map view, capped so a very low zoom never
/// asks for the whole planet at once.
pub fn visible_tiles(view: &View) -> Vec<TileKey> {
    let z = view_tile_zoom(view.zoom);
    let n = 1u64 << z;
    let span = view.span();
    let aspect = MAP_H as f64 / MAP_W as f64;
    let left = view.center.0 - span * 0.5;
    let right = view.center.0 + span * 0.5;
    let top = view.center.1 - span * aspect * 0.5;
    let bottom = view.center.1 + span * aspect * 0.5;
    let x0 = (left * n as f64).floor().clamp(0.0, (n - 1) as f64) as u32;
    let x1 = (right * n as f64).floor().clamp(0.0, (n - 1) as f64) as u32;
    let y0 = (top * n as f64).floor().clamp(0.0, (n - 1) as f64) as u32;
    let y1 = (bottom * n as f64).floor().clamp(0.0, (n - 1) as f64) as u32;
    let mut out = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            out.push(TileKey { z, x, y });
            if out.len() >= 64 {
                return out;
            }
        }
    }
    out
}

/// Decoded tile images kept in memory. One store is shared between the UI
/// thread (which only asks whether a file exists) and the paint worker.
pub struct TileStore {
    dir: PathBuf,
    images: Mutex<HashMap<TileKey, Arc<image::RgbaImage>>>,
}

impl std::fmt::Debug for TileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TileStore").field("dir", &self.dir).finish()
    }
}

impl TileStore {
    pub fn new() -> Self {
        Self::new_in(tiles_dir())
    }

    pub fn new_in(dir: PathBuf) -> Self {
        Self {
            dir,
            images: Mutex::new(HashMap::new()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// True when the tile is already decoded or its PNG is on disk.
    pub fn has_tile(&self, key: TileKey) -> bool {
        if let Ok(map) = self.images.lock() {
            if map.contains_key(&key) {
                return true;
            }
        }
        tile_path_in(&self.dir, key.z, key.x, key.y).is_file()
    }

    /// Load one tile from the disk cache. A missing or broken file gives
    /// `None`; it is not kept as a failure so a later download is picked up.
    pub fn image(&self, key: TileKey) -> Option<Arc<image::RgbaImage>> {
        if let Ok(map) = self.images.lock() {
            if let Some(img) = map.get(&key) {
                return Some(img.clone());
            }
        }
        let path = tile_path_in(&self.dir, key.z, key.x, key.y);
        let bytes = std::fs::read(&path).ok()?;
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let img = Arc::new(img);
        if let Ok(mut map) = self.images.lock() {
            map.insert(key, img.clone());
        }
        Some(img)
    }

    /// Drop decoded images for other zooms so memory stays small.
    pub fn keep_zoom(&self, z: u8) {
        if let Ok(mut map) = self.images.lock() {
            map.retain(|k, _| k.z == z);
        }
    }
}

impl Default for TileStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Map background resource: shared tile store plus the throttle state for
/// tile download requests.
#[derive(Resource)]
pub struct MapTiles {
    pub store: Arc<TileStore>,
    pub requested: HashSet<TileKey>,
    last_sig: Option<(u8, u32, u32, u32, u32)>,
    last_retry: f64,
}

impl Default for MapTiles {
    fn default() -> Self {
        Self {
            store: Arc::new(TileStore::new()),
            requested: HashSet::new(),
            last_sig: None,
            last_retry: 0.0,
        }
    }
}

/// Ask the slippy tile crate for visible tiles that are not on disk yet.
/// Runs every menu frame, drains download messages and repaints the map when
/// a tile arrives. A second load finds every file on disk and asks for
/// nothing.
pub fn tile_frame(
    time: Res<Time>,
    screen: Res<MenuScreen>,
    mut ui: ResMut<OpenWorldUi>,
    mut tiles: ResMut<MapTiles>,
    mut requests: MessageWriter<DownloadSlippyTilesMessage>,
    mut done: MessageReader<SlippyTileDownloadedMessage>,
) {
    let mut arrived = false;
    for _ in done.read() {
        arrived = true;
    }
    if *screen != MenuScreen::OpenWorldMap {
        return;
    }
    if arrived {
        ui.image_dirty = true;
    }
    let now = time.elapsed_secs_f64();
    if now - ui.last_view_change < 0.12 {
        return;
    }
    let visible = visible_tiles(&ui.view);
    let Some(first) = visible.first().copied() else {
        return;
    };
    let mut sig = (first.z, first.x, first.y, first.x, first.y);
    for k in &visible {
        sig.1 = sig.1.min(k.x);
        sig.2 = sig.2.min(k.y);
        sig.3 = sig.3.max(k.x);
        sig.4 = sig.4.max(k.y);
    }
    if tiles.last_sig != Some(sig) {
        tiles.last_sig = Some(sig);
        tiles.requested.clear();
        // Keep only the decoded tiles of this zoom in memory.
        tiles.store.keep_zoom(first.z);
    }
    if now - tiles.last_retry > 8.0 {
        tiles.requested.clear();
        tiles.last_retry = now;
    }
    for key in visible {
        if tiles.store.has_tile(key) {
            continue;
        }
        if tiles.requested.insert(key) {
            requests.write(tile_message(key));
            map_timing(&format!("tile request {}/{}/{}", key.z, key.x, key.y));
        }
    }
}

/// Paint cached tiles over the map buffer. Returns how many tiles were
/// drawn. Pixels without a cached tile keep the fallback basemap colour.
pub fn paint_background(view: &View, store: &TileStore, out: &mut [u8]) -> usize {
    let w = MAP_W as i32;
    let h = MAP_H as i32;
    let span = view.span();
    let aspect = MAP_H as f64 / MAP_W as f64;
    let left = view.center.0 - span * 0.5;
    let top = view.center.1 - span * aspect * 0.5;
    let scale = MAP_W as f64 / span;
    let mut drawn = 0;
    for key in visible_tiles(view) {
        let Some(img) = store.image(key) else {
            continue;
        };
        let n = (1u64 << key.z) as f64;
        let tile_world_w = 1.0 / n;
        let x0 = (key.x as f64 * tile_world_w - left) * scale;
        let y0 = (key.y as f64 * tile_world_w - top) * scale;
        let size = tile_world_w * scale;
        let sx = img.width() as f64 / size;
        let sy = img.height() as f64 / size;
        let px0 = x0.floor().max(0.0) as i32;
        let py0 = y0.floor().max(0.0) as i32;
        let px1 = (x0 + size).ceil().min(w as f64) as i32;
        let py1 = (y0 + size).ceil().min(h as f64) as i32;
        if px1 <= px0 || py1 <= py0 {
            continue;
        }
        let raw = img.as_raw();
        let iw = img.width() as i32;
        let ih = img.height() as i32;
        let iw_us = iw as usize;
        let w_us = w as usize;
        // Fixed-point source step per destination pixel, so the inner loop
        // does integer adds instead of a float multiply for every pixel.
        let fstep = (sx * 65536.0).round() as i64;
        let fstart = ((px0 as f64 + 0.5 - x0) * sx * 65536.0).floor() as i64;
        for py in py0..py1 {
            let ty = (((py as f64 + 0.5 - y0) * sy) as i32).clamp(0, ih - 1);
            let row = ty as usize * iw_us * 4;
            let dst_row = py as usize * w_us * 4;
            let mut fx = fstart;
            for px in px0..px1 {
                let tx = (fx >> 16).clamp(0, (iw - 1) as i64) as usize;
                let si = row + tx * 4;
                let di = dst_row + px as usize * 4;
                fx += fstep;
                let a = raw[si + 3] as u32;
                if a == 0 {
                    continue;
                }
                if a == 255 {
                    out[di] = raw[si];
                    out[di + 1] = raw[si + 1];
                    out[di + 2] = raw[si + 2];
                    out[di + 3] = 255;
                } else {
                    let inv = 255 - a;
                    out[di] = ((raw[si] as u32 * a + out[di] as u32 * inv) / 255) as u8;
                    out[di + 1] = ((raw[si + 1] as u32 * a + out[di + 1] as u32 * inv) / 255) as u8;
                    out[di + 2] = ((raw[si + 2] as u32 * a + out[di + 2] as u32 * inv) / 255) as u8;
                    out[di + 3] = 255;
                }
            }
        }
        drawn += 1;
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "linux-trainsim-tiles-{name}-{}-{t}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_tile(dir: &Path, key: TileKey, rgb: [u8; 3]) {
        let mut img = image::RgbaImage::new(TILE_PIXELS, TILE_PIXELS);
        for p in img.pixels_mut() {
            *p = image::Rgba([rgb[0], rgb[1], rgb[2], 255]);
        }
        let path = tile_path_in(dir, key.z, key.x, key.y);
        img.save(&path).unwrap();
    }

    #[test]
    fn tiles_cache_and_reload_from_disk() {
        let dir = temp_dir("reload");
        let key = TileKey {
            z: 11,
            x: 1003,
            y: 651,
        };
        // The file name follows the bevy_slippy_tiles pattern.
        let path = tile_path_in(&dir, key.z, key.x, key.y);
        assert!(path.ends_with("11.1003.651.256.tile.png"));
        write_tile(&dir, key, [20, 180, 60]);
        let store = TileStore::new_in(dir.clone());
        assert!(store.has_tile(key));
        let img = store.image(key).expect("cached tile loads from disk");
        assert_eq!(img.get_pixel(0, 0).0, [20, 180, 60, 255]);
        // A new store (a later launch) reloads the same tile from disk with
        // no download.
        let again = TileStore::new_in(dir.clone());
        assert!(again.has_tile(key));
        let img2 = again.image(key).expect("tile reloads on a later launch");
        assert_eq!(img2.get_pixel(10, 10).0, [20, 180, 60, 255]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cached_tile_paints_as_the_map_background() {
        let dir = temp_dir("paint");
        let view = View {
            center: (0.5, 0.4),
            zoom: 0.0,
        };
        // At zoom 0 the whole world is one tile (0/0/0), and the view covers
        // the world width, so the tile fills the map image.
        let key = TileKey { z: 0, x: 0, y: 0 };
        write_tile(&dir, key, [30, 90, 170]);
        let store = TileStore::new_in(dir.clone());
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        let drawn = paint_background(&view, &store, &mut out);
        assert!(drawn >= 1);
        let i = ((MAP_H / 2) * MAP_W + MAP_W / 2) * 4;
        assert_eq!(&out[i..i + 3], &[30, 90, 170]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
