//! Ground height for Open World Mode from Copernicus DEM GLO-30.
//!
//! Source: the public Copernicus DEM GLO-30 Cloud Optimised GeoTIFF tiles on
//! the AWS Open Data bucket `copernicus-dem-30m`. Each 1 degree by 1 degree
//! tile is read with HTTP range requests: only the header and the 1024 x 1024
//! sub-tiles that touch the requested corridor are downloaded. Every fetched
//! sub-tile is cached under the user's data folder, so a second run reads
//! only local files.
//!
//! Data: © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018,
//! provided under COPERNICUS by the European Union and ESA; all rights
//! reserved. See CREDITS.md.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::data_dir;

/// Public read-only bucket with the Copernicus DEM GLO-30 GeoTIFF tiles.
pub const DEM_BUCKET: &str = "https://copernicus-dem-30m.s3.amazonaws.com";

/// A small user agent is required by the bucket. No contact data is sent.
pub const DEM_USER_AGENT: &str = "linux-trainsim/0.2.0 (Open World Mode DEM fetch)";

/// Bytes of the TIFF header that are read first. This also holds the tile
/// offset and byte-count tables for GLO-30 tiles.
const HEAD_BYTES: u64 = 65_536;

/// Parsed GeoTIFF header of one DEM tile.
#[derive(Debug, Clone)]
pub struct CogHeader {
    pub width: u32,
    pub height: u32,
    pub tile_w: u32,
    pub tile_h: u32,
    pub predictor: u16,
    pub compression: u16,
    /// West edge of the tile in degrees (longitude).
    pub west: f64,
    /// North edge of the tile in degrees (latitude).
    pub north: f64,
    /// Longitude step per pixel in degrees.
    pub scale_x: f64,
    /// Latitude step per pixel in degrees.
    pub scale_y: f64,
    /// Byte offset of each sub-tile in the GeoTIFF, row-major from the top left.
    pub offsets: Vec<u64>,
    /// Compressed byte count of each sub-tile.
    pub counts: Vec<u64>,
}

impl CogHeader {
    pub fn tiles_x(&self) -> usize {
        self.width.div_ceil(self.tile_w) as usize
    }

    pub fn tiles_y(&self) -> usize {
        self.height.div_ceil(self.tile_h) as usize
    }

    pub fn tile_count(&self) -> usize {
        self.tiles_x() * self.tiles_y()
    }
}

/// URL-safe name of the GLO-30 tile that holds a latitude and longitude.
/// `north` is the integer south edge named in the file name (for example 56
/// for the tile that covers latitudes 56 to 57) and `west` the integer west
/// edge (for example -4 for 4 degrees west).
pub fn tile_name(north: i32, west: i32) -> String {
    let ns = if north >= 0 { 'N' } else { 'S' };
    let ew = if west >= 0 { 'E' } else { 'W' };
    let name = format!("{ns}{:02}_00_{ew}{:03}_00_DEM", north.abs(), west.abs());
    format!("Copernicus_DSM_COG_10_{name}")
}

/// Download URL for the GLO-30 tile with the given north and west edges.
pub fn tile_url(north: i32, west: i32) -> String {
    let name = tile_name(north, west);
    format!("{DEM_BUCKET}/{name}/{name}.tif")
}

fn rd_u16(d: &[u8], at: usize, le: bool) -> Option<u16> {
    let b = d.get(at..at + 2)?;
    Some(if le {
        u16::from_le_bytes([b[0], b[1]])
    } else {
        u16::from_be_bytes([b[0], b[1]])
    })
}

fn rd_u32(d: &[u8], at: usize, le: bool) -> Option<u32> {
    let b = d.get(at..at + 4)?;
    Some(if le {
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    } else {
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    })
}

fn rd_u64(d: &[u8], at: usize, le: bool) -> Option<u64> {
    let b = d.get(at..at + 8)?;
    Some(if le {
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    } else {
        u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    })
}

fn rd_f64(d: &[u8], at: usize, le: bool) -> Option<f64> {
    Some(f64::from_bits(rd_u64(d, at, le)?))
}

/// Parse the first image directory of a GLO-30 GeoTIFF from its first bytes.
pub fn parse_header(head: &[u8]) -> Result<CogHeader, String> {
    if head.len() < 16 {
        return Err("DEM header is too short".to_string());
    }
    let le = match &head[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err("DEM is not a TIFF file".to_string()),
    };
    if rd_u16(head, 2, le) != Some(42) {
        return Err("DEM is not a classic TIFF file".to_string());
    }
    let ifd = rd_u32(head, 4, le).ok_or("DEM header has no IFD offset")? as usize;
    let entries = rd_u16(head, ifd, le).ok_or("DEM IFD is outside the header")? as usize;

    let mut width = 0;
    let mut height = 0;
    let mut tile_w = 0;
    let mut tile_h = 0;
    let mut predictor = 1u16;
    let mut compression = 1u16;
    let mut offsets: Vec<u64> = Vec::new();
    let mut counts: Vec<u64> = Vec::new();
    let mut scale_x = 0.0;
    let mut scale_y = 0.0;
    let mut west = 0.0;
    let mut north = 0.0;

    for i in 0..entries {
        let e = ifd + 2 + i * 12;
        let (Some(tag), Some(typ), Some(cnt)) = (
            rd_u16(head, e, le),
            rd_u16(head, e + 2, le),
            rd_u32(head, e + 4, le),
        ) else {
            return Err("DEM IFD entry is outside the header".to_string());
        };
        let cnt = cnt as usize;
        // Size in bytes of one element of this type.
        let size = match typ {
            1 | 2 | 6 | 7 => 1usize,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            16 | 17 | 18 => 8,
            _ => 1,
        };
        // Data lives inline in the entry when it fits in 4 bytes.
        let inline = cnt * size <= 4;
        let data_at = if inline {
            e + 8
        } else {
            rd_u32(head, e + 8, le).unwrap_or(0) as usize
        };
        let read_u64 = |k: usize| -> Option<u64> {
            let at = data_at + k * size;
            match typ {
                4 => rd_u32(head, at, le).map(|v| v as u64),
                16 => rd_u64(head, at, le),
                _ => None,
            }
        };
        match tag {
            256 => width = rd_u32(head, data_at, le).unwrap_or(0),
            257 => height = rd_u32(head, data_at, le).unwrap_or(0),
            259 => compression = rd_u16(head, data_at, le).unwrap_or(1),
            317 => predictor = rd_u16(head, data_at, le).unwrap_or(1),
            322 => tile_w = rd_u32(head, data_at, le).unwrap_or(0),
            323 => tile_h = rd_u32(head, data_at, le).unwrap_or(0),
            324 => {
                if !inline && data_at + cnt * size > head.len() {
                    return Err("DEM tile offset table is outside the first header read".into());
                }
                offsets = (0..cnt).filter_map(&read_u64).collect();
            }
            325 => {
                if !inline && data_at + cnt * size > head.len() {
                    return Err("DEM tile count table is outside the first header read".into());
                }
                counts = (0..cnt).filter_map(&read_u64).collect();
            }
            33550 => {
                // ModelPixelScale: x scale, y scale, z scale.
                scale_x = rd_f64(head, data_at, le).unwrap_or(0.0);
                scale_y = rd_f64(head, data_at + 8, le).unwrap_or(0.0);
            }
            33922 => {
                // ModelTiepoint: i, j, k, x, y, z. GLO-30 uses the top left.
                west = rd_f64(head, data_at + 24, le).unwrap_or(0.0);
                north = rd_f64(head, data_at + 32, le).unwrap_or(0.0);
            }
            _ => {}
        }
    }
    if width == 0 || height == 0 || tile_w == 0 || tile_h == 0 {
        return Err("DEM header has no raster size or tile size".to_string());
    }
    if offsets.len() != counts.len() || offsets.is_empty() {
        return Err("DEM header has no tile table".to_string());
    }
    if scale_x <= 0.0 || scale_y <= 0.0 {
        return Err("DEM header has no pixel scale".to_string());
    }
    Ok(CogHeader {
        width,
        height,
        tile_w,
        tile_h,
        predictor,
        compression,
        west,
        north,
        scale_x,
        scale_y,
        offsets,
        counts,
    })
}

/// Decode one deflate-compressed, big-endian f32 sub-tile of a GLO-30
/// GeoTIFF. Rows are returned top to bottom, left to right, in metres.
pub fn decode_tile(
    bytes: &[u8],
    tile_w: usize,
    tile_h: usize,
    predictor: u16,
) -> Result<Vec<f32>, String> {
    if tile_w == 0 || tile_h == 0 {
        return Err("DEM sub-tile has zero size".to_string());
    }
    let stride = tile_w * 4;
    let mut z = flate2::read::ZlibDecoder::new(bytes);
    let mut raw = Vec::with_capacity(stride * tile_h);
    z.read_to_end(&mut raw)
        .map_err(|e| format!("DEM sub-tile inflate failed: {e}"))?;
    if raw.len() < stride * tile_h {
        return Err(format!(
            "DEM sub-tile inflated to {} bytes, expected {}",
            raw.len(),
            stride * tile_h
        ));
    }
    let mut out = vec![0.0f32; tile_w * tile_h];
    let mut row = vec![0u8; stride];
    for r in 0..tile_h {
        row.copy_from_slice(&raw[r * stride..(r + 1) * stride]);
        if predictor == 3 {
            // Floating point predictor: byte delta across the whole row,
            // then bytes stored in planes, most significant plane first.
            for i in 1..stride {
                row[i] = row[i].wrapping_add(row[i - 1]);
            }
            for x in 0..tile_w {
                let b = [
                    row[x],
                    row[tile_w + x],
                    row[2 * tile_w + x],
                    row[3 * tile_w + x],
                ];
                out[r * tile_w + x] = f32::from_be_bytes(b);
            }
        } else {
            for x in 0..tile_w {
                let b = [row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]];
                out[r * tile_w + x] = f32::from_be_bytes(b);
            }
        }
    }
    Ok(out)
}

/// Plain player-facing message for a failed ground height fetch. It names
/// the ground height source and the exact URL that failed.
pub fn dem_source_error(error: &str) -> String {
    format!(
        "Could not load ground heights from Copernicus DEM ({DEM_BUCKET}): {error}. Check your internet connection and try again."
    )
}

fn http_range(url: &str, start: u64, end: u64) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .user_agent(DEM_USER_AGENT)
        .build();
    let range = format!("bytes={start}-{end}");
    let reply = agent
        .get(url)
        .set("Range", &range)
        .call()
        .map_err(|e| format!("Copernicus DEM download failed for {url}: {e}"))?;
    let mut bytes = Vec::new();
    reply
        .into_reader()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Copernicus DEM download read failed for {url}: {e}"))?;
    if bytes.len() as u64 != end - start + 1 {
        return Err(format!(
            "Copernicus DEM server sent {} bytes for range {start}-{end} from {url}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

/// One 1 degree by 1 degree DEM tile. Sub-tiles are decoded on demand and
/// kept in memory once loaded.
pub struct DemTile {
    pub north: i32,
    pub west: i32,
    pub header: CogHeader,
    cache: PathBuf,
    url: String,
    /// Decoded sub-tiles by index. A vector, not a map: `pixel()` looks
    /// here on every bilinear tap and an array index is much cheaper.
    loaded: Vec<Option<Vec<f32>>>,
    /// Sub-tiles whose download failed in this build. Keeps a missing DEM
    /// source from retrying a slow request for every terrain vertex.
    failed: Vec<bool>,
}

impl DemTile {
    fn open(cache_root: &Path, north: i32, west: i32) -> Result<DemTile, String> {
        let cache = cache_root.join("dem").join(tile_name(north, west));
        fs::create_dir_all(&cache).map_err(|e| format!("DEM cache folder: {e}"))?;
        let url = tile_url(north, west);
        let head_path = cache.join("head.bin");
        let head = if let Ok(bytes) = fs::read(&head_path) {
            bytes
        } else {
            let end = HEAD_BYTES - 1;
            let bytes = http_range(&url, 0, end)?;
            // A short read (small file on another source) is still usable.
            let _ = fs::write(&head_path, &bytes);
            bytes
        };
        let header = parse_header(&head)
            .map_err(|e| format!("Copernicus DEM tile {url} is not usable: {e}"))?;
        let subtiles = header.tile_count();
        Ok(DemTile {
            north,
            west,
            header,
            cache,
            url,
            loaded: vec![None; subtiles],
            failed: vec![false; subtiles],
        })
    }

    fn subtile_path(&self, index: usize) -> PathBuf {
        self.cache.join(format!("tile_{index}.bin"))
    }

    /// Byte range of a sub-tile in the GeoTIFF, if the index is valid.
    pub fn subtile_range(&self, index: usize) -> Option<(u64, u64)> {
        let off = *self.header.offsets.get(index)?;
        let count = *self.header.counts.get(index)?;
        (count > 0).then(|| (off, off + count - 1))
    }

    /// Make sure a sub-tile is decoded in memory, downloading it on first use.
    fn ensure_subtile(&mut self, index: usize) -> Result<&Vec<f32>, String> {
        if self.loaded.get(index).is_none_or(|v| v.is_none()) {
            let path = self.subtile_path(index);
            let bytes = match fs::read(&path) {
                Ok(bytes) if !bytes.is_empty() => bytes,
                _ => {
                    let (a, b) = self
                        .subtile_range(index)
                        .ok_or("DEM sub-tile index out of range")?;
                    if self.failed.get(index).copied().unwrap_or(false) {
                        return Err(format!(
                            "Copernicus DEM sub-tile {index} is not cached and the last download failed for {}",
                            self.url
                        ));
                    }
                    match http_range(&self.url, a, b) {
                        Ok(bytes) => {
                            let _ = fs::write(&path, &bytes);
                            bytes
                        }
                        Err(error) => {
                            if let Some(slot) = self.failed.get_mut(index) {
                                *slot = true;
                            }
                            return Err(error);
                        }
                    }
                }
            };
            let h = &self.header;
            let values = decode_tile(&bytes, h.tile_w as usize, h.tile_h as usize, h.predictor)?;
            self.loaded[index] = Some(values);
        }
        Ok(self.loaded[index].as_ref().unwrap())
    }

    /// Drop decoded sub-tiles that do not touch a latitude/longitude box.
    fn clear_outside(&mut self, south: f64, west: f64, north: f64, east: f64) {
        let h = &self.header;
        let x_of = |lon: f64| ((lon - h.west) / h.scale_x).clamp(0.0, h.width as f64 - 1.0);
        let y_of = |lat: f64| ((h.north - lat) / h.scale_y).clamp(0.0, h.height as f64 - 1.0);
        let xa = x_of(west) as usize / h.tile_w as usize;
        let xb = x_of(east) as usize / h.tile_w as usize;
        let ya = y_of(north) as usize / h.tile_h as usize;
        let yb = y_of(south) as usize / h.tile_h as usize;
        let txs = h.tiles_x();
        let (x0, x1) = (xa.min(xb), xa.max(xb));
        let (y0, y1) = (ya.min(yb), ya.max(yb));
        for (i, slot) in self.loaded.iter_mut().enumerate() {
            let (tx, ty) = (i % txs, i / txs);
            if tx < x0 || tx > x1 || ty < y0 || ty > y1 {
                *slot = None;
            }
        }
    }

    /// Height at one raster column and row of the full tile (0, 0 = north
    /// west corner pixel). Values outside the raster are clamped.
    fn pixel(&mut self, px: i64, py: i64) -> Result<f32, String> {
        let width = self.header.width as i64;
        let height = self.header.height as i64;
        let tw = self.header.tile_w as usize;
        let th = self.header.tile_h as usize;
        let txs = self.header.tiles_x();
        let px = px.clamp(0, width - 1) as usize;
        let py = py.clamp(0, height - 1) as usize;
        let index = (py / th) * txs + (px / tw);
        let (lx, ly) = (px % tw, py % th);
        let values = self.ensure_subtile(index)?;
        Ok(values[ly * tw + lx])
    }
}

/// All DEM tiles loaded in this session, shared by the map and the world
/// builder. The cache folder keeps only the header and the sub-tiles that
/// were really needed.
/// Cell size for the last-good ground map, about 67 m at mid latitudes.
const KNOWN_GROUND_CELL_DEG: f64 = 0.0006;

pub struct DemCache {
    root: PathBuf,
    tiles: HashMap<(i32, i32), DemTile>,
    /// Tiles whose open failed in this build, with the last error.
    failed_tiles: HashMap<(i32, i32), String>,
    /// Last good natural ground heights on a coarse cell map. A missing DEM
    /// lookup uses these nearby heights so fallback ground blends into real
    /// terrain at the edge of the data.
    known_ground: HashMap<(i64, i64), f32>,
}

impl DemCache {
    /// Bytes held by open DEM tiles and their decoded sub-tiles.
    pub fn memory_bytes(&self) -> usize {
        let mut bytes = 0usize;
        for tile in self.tiles.values() {
            bytes += tile.header.offsets.capacity() * std::mem::size_of::<u64>();
            bytes += tile.header.counts.capacity() * std::mem::size_of::<u64>();
            bytes += tile.loaded.capacity() * std::mem::size_of::<Option<Vec<f32>>>();
            for sub in tile.loaded.iter().flatten() {
                bytes += sub.capacity() * std::mem::size_of::<f32>();
            }
        }
        bytes
    }

    pub fn new() -> Self {
        Self::with_root(data_dir())
    }

    pub fn with_root(root: PathBuf) -> Self {
        Self {
            root,
            tiles: HashMap::new(),
            failed_tiles: HashMap::new(),
            known_ground: HashMap::new(),
        }
    }

    /// 1 degree tile key for a position: (south edge, west edge), which are
    /// the integers in the Copernicus file name.
    pub fn tile_key(lat: f64, lon: f64) -> (i32, i32) {
        (lat.floor() as i32, lon.floor() as i32)
    }

    fn tile_mut(&mut self, north: i32, west: i32) -> Result<&mut DemTile, String> {
        self.tile_for_height(north, west)
    }

    /// Forget transient DEM download failures so the next build gets one
    /// fresh attempt per missing tile or sub-tile.
    pub fn clear_failures(&mut self) {
        self.failed_tiles.clear();
        for tile in self.tiles.values_mut() {
            tile.failed.fill(false);
        }
    }

    /// Remember one good natural ground height for fallback blending.
    pub fn remember_ground(&mut self, lat: f64, lon: f64, height: f32) {
        let key = (
            (lat / KNOWN_GROUND_CELL_DEG).floor() as i64,
            (lon / KNOWN_GROUND_CELL_DEG).floor() as i64,
        );
        self.known_ground.entry(key).or_insert(height);
    }

    /// Last good natural ground near a point: local plane height and distance
    /// to the nearest known cell, within `within_m` metres. A plane keeps the
    /// real hillside slope through a missing DEM sample instead of clamping
    /// the fallback to one flat height.
    pub fn known_ground_near(&self, lat: f64, lon: f64, within_m: f32) -> Option<(f32, f32)> {
        let (mx, mz) = super::route_build::metres_per_deg(lat);
        let cell_m = KNOWN_GROUND_CELL_DEG * mz.max(1.0);
        let reach = (within_m as f64 / cell_m).ceil() as i64 + 1;
        let cx = (lon / KNOWN_GROUND_CELL_DEG).floor() as i64;
        let cy = (lat / KNOWN_GROUND_CELL_DEG).floor() as i64;
        let mut pts: Vec<(f64, f64, f64, f64)> = Vec::new();
        let mut sum = 0.0f64;
        let mut weight = 0.0f64;
        let mut nearest = f32::INFINITY;
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let Some(h) = self.known_ground.get(&(cy + dz, cx + dx)) else {
                    continue;
                };
                let clat = (cy + dz) as f64 * KNOWN_GROUND_CELL_DEG;
                let clon = (cx + dx) as f64 * KNOWN_GROUND_CELL_DEG;
                let dy = (lat - clat) * mz;
                let dxm = (lon - clon) * mx;
                let d = (dxm * dxm + dy * dy).sqrt();
                if d > within_m as f64 {
                    continue;
                }
                let w = 1.0 / (d + 10.0).powi(2);
                pts.push((dxm, dy, *h as f64, w));
                sum += *h as f64 * w;
                weight += w;
                nearest = nearest.min(d as f32);
            }
        }
        if weight <= 0.0 {
            return None;
        }
        let mean = (sum / weight) as f32;
        if pts.len() < 3 {
            return Some((mean, nearest));
        }
        // Weighted least squares plane h = c + ax + bz. Its value at the
        // missing point (x = z = 0) is c, which follows the nearby slope.
        let (mut s0, mut sx, mut sy, mut sxx, mut sxy, mut syy) =
            (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let (mut sh, mut sxh, mut syh) = (0.0f64, 0.0f64, 0.0f64);
        for &(x, z, h, w) in &pts {
            s0 += w;
            sx += w * x;
            sy += w * z;
            sxx += w * x * x;
            sxy += w * x * z;
            syy += w * z * z;
            sh += w * h;
            sxh += w * x * h;
            syh += w * z * h;
        }
        let det =
            s0 * (sxx * syy - sxy * sxy) - sx * (sx * syy - sxy * sy) + sy * (sx * sxy - sxx * sy);
        if det.abs() < 1e-12 {
            return Some((mean, nearest));
        }
        let det_c = sh * (sxx * syy - sxy * sxy) - sx * (sxh * syy - sxy * syh)
            + sy * (sxh * sxy - sxx * syh);
        let c = (det_c / det) as f32;
        if c.is_finite() {
            Some((c, nearest))
        } else {
            Some((mean, nearest))
        }
    }

    /// One tile lookup without the header clone: `height` is called tens of
    /// thousands of times per chunk, and cloning the header (two vectors)
    /// cost more than the height lookup itself.
    fn tile_for_height(&mut self, north: i32, west: i32) -> Result<&mut DemTile, String> {
        let key = (north, west);
        if self.tiles.contains_key(&key) {
            return Ok(self.tiles.get_mut(&key).unwrap());
        }
        if let Some(error) = self.failed_tiles.get(&key) {
            return Err(error.clone());
        }
        match DemTile::open(&self.root, north, west) {
            Ok(tile) => {
                self.tiles.insert(key, tile);
                Ok(self.tiles.get_mut(&key).unwrap())
            }
            Err(error) => {
                self.failed_tiles.insert(key, error.clone());
                Err(error)
            }
        }
    }

    /// Last error recorded for the DEM tile at a latitude and longitude.
    pub fn last_error(&self, lat: f64, lon: f64) -> Option<String> {
        let key = Self::tile_key(lat, lon);
        self.failed_tiles.get(&key).cloned().or_else(|| {
            self.tiles
                .get(&key)
                .map(|tile| format!("Copernicus DEM tile {} has no height here", tile.url))
        })
    }

    /// Bilinear ground height in metres at a latitude and longitude.
    pub fn height(&mut self, lat: f64, lon: f64) -> Result<f32, String> {
        let (north, west) = Self::tile_key(lat, lon);
        let tile = self.tile_for_height(north, west)?;
        let (west_e, north_e, scale_x, scale_y) = (
            tile.header.west,
            tile.header.north,
            tile.header.scale_x,
            tile.header.scale_y,
        );
        let fx = (lon - west_e) / scale_x - 0.5;
        let fy = (north_e - lat) / scale_y - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = (fx - x0) as f32;
        let ty = (fy - y0) as f32;
        let x0 = x0 as i64;
        let y0 = y0 as i64;
        let h00 = tile.pixel(x0, y0)?;
        let h10 = tile.pixel(x0 + 1, y0)?;
        let h01 = tile.pixel(x0, y0 + 1)?;
        let h11 = tile.pixel(x0 + 1, y0 + 1)?;
        let top = h00 + (h10 - h00) * tx;
        let bottom = h01 + (h11 - h01) * tx;
        Ok(top + (bottom - top) * ty)
    }

    /// Download and cache every sub-tile that touches a latitude and
    /// longitude box (south, west, north, east). Returns the number of
    /// sub-tiles that were decoded to cover the box.
    pub fn warm_bbox(
        &mut self,
        south: f64,
        west: f64,
        north: f64,
        east: f64,
    ) -> Result<usize, String> {
        let n0 = north.floor() as i32;
        let n1 = south.floor() as i32;
        let w0 = west.floor() as i32;
        let w1 = east.floor() as i32;
        let mut count = 0;
        for tn in (n1.min(n0)..=n0.max(n1)).rev() {
            for tw in w0.min(w1)..=w0.max(w1) {
                let tile = self.tile_mut(tn, tw)?;
                let h = tile.header.clone();
                let x_of = |lon: f64| ((lon - h.west) / h.scale_x).clamp(0.0, h.width as f64 - 1.0);
                let y_of =
                    |lat: f64| ((h.north - lat) / h.scale_y).clamp(0.0, h.height as f64 - 1.0);
                let xa = x_of(west) as usize / h.tile_w as usize;
                let xb = x_of(east) as usize / h.tile_w as usize;
                let ya = y_of(north) as usize / h.tile_h as usize;
                let yb = y_of(south) as usize / h.tile_h as usize;
                let txs = h.tiles_x();
                for ty in ya.min(yb)..=ya.max(yb) {
                    for tx in xa.min(xb)..=xa.max(xb) {
                        let index = ty * txs + tx;
                        if index < h.tile_count() {
                            tile.ensure_subtile(index)?;
                            count += 1;
                        }
                    }
                }
            }
        }
        Ok(count)
    }

    /// Release DEM tiles and decoded sub-tiles outside a latitude/longitude
    /// box (south, west, north, east), keeping only the loaded chunks' ground.
    pub fn retain_bbox(&mut self, south: f64, west: f64, north: f64, east: f64) {
        let drop_keys: Vec<(i32, i32)> = self
            .tiles
            .keys()
            .copied()
            .filter(|(tn, tw)| {
                let tile_north = *tn as f64 + 1.0;
                let tile_east = *tw as f64 + 1.0;
                !(tile_north > south
                    && (*tn as f64) < north
                    && tile_east > west
                    && (*tw as f64) < east)
            })
            .collect();
        for key in drop_keys {
            self.tiles.remove(&key);
        }
        for tile in self.tiles.values_mut() {
            tile.clear_outside(south, west, north, east);
        }
        let cell = |v: f64| (v / KNOWN_GROUND_CELL_DEG).floor() as i64;
        let (s, w, n, e) = (south - 0.01, west - 0.01, north + 0.01, east + 0.01);
        self.known_ground.retain(|(cy, cx), _| {
            let lat = *cy as f64 * KNOWN_GROUND_CELL_DEG;
            let lon = *cx as f64 * KNOWN_GROUND_CELL_DEG;
            lat >= cell(s) as f64 * KNOWN_GROUND_CELL_DEG
                && lat <= cell(n) as f64 * KNOWN_GROUND_CELL_DEG
                && lon >= cell(w) as f64 * KNOWN_GROUND_CELL_DEG
                && lon <= cell(e) as f64 * KNOWN_GROUND_CELL_DEG
        });
    }

    /// Number of 1 degree tiles open in memory.
    pub fn open_tiles(&self) -> usize {
        self.tiles.len()
    }
}

impl Default for DemCache {
    fn default() -> Self {
        Self::new()
    }
}
