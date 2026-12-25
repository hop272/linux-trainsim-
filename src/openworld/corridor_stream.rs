//! Chunked corridor fetching and its disk cache.
//!
//! The route is cut into chunks of about 500 m along the line. Each chunk is
//! fetched and stored on its own, so the chunk under the train can be ready
//! while the rest of the route is still being fetched. The cache lives in
//! the user cache folder, never in the repository.

use std::collections::HashSet;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::LatLon;
use super::corridor::{
    CorridorData, corridor_query, parse_overpass_corridor, parse_overpass_corridor_reader,
};
use super::fetch::{self, CORRIDOR_OVERPASS_LIMITS, DownloadProgress, overpass_attempts};
use super::map_data::{Bbox, haversine_m};
use super::route_build::metres_per_deg;

/// Length of one corridor fetch chunk along the line, metres.
pub const CORRIDOR_CHUNK_LEN_M: f32 = 500.0;
/// Look-ahead in seconds of travel at the fastest normal speed.
pub const CORRIDOR_LOOKAHEAD_SECONDS: f32 = 60.0;
/// 140 mph in m/s. The look-ahead is measured in time, so at 140 mph it is
/// about 3.8 km.
pub const CORRIDOR_LOOKAHEAD_REF_SPEED_MPS: f32 = 62.6;
/// Half width of the corridor fetched around each chunk, metres.
pub const CORRIDOR_HALF_WIDTH_M: f32 = 380.0;
/// Cache format version. Raise this when the stored data shape changes.
pub const CORRIDOR_CACHE_VERSION: u32 = 1;
/// Source name stored in the cache for OpenStreetMap Overpass replies.
pub const CORRIDOR_SOURCE_OVERPASS: &str = "overpass";
/// The train stops this far before the end of the contiguous fetched chunks.
pub const CORRIDOR_STOP_MARGIN_M: f32 = 25.0;

/// One chunk of the corridor along the route.
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorChunkSpec {
    pub index: i32,
    pub s0: f32,
    pub s1: f32,
    pub bbox: Bbox,
}

impl CorridorChunkSpec {
    /// Stable key for the chunk position, data source and cache version.
    pub fn cache_key(&self, source: &str, version: u32) -> String {
        corridor_chunk_cache_key(self, source, version)
    }
}

/// Cut the route polyline into chunks of `chunk_len` metres along the line.
/// Each chunk gets a box around its own part of the route, wide enough for
/// the terrain and lineside features.
pub fn plan_corridor_chunks(points: &[LatLon], chunk_len: f32) -> Vec<CorridorChunkSpec> {
    if points.is_empty() || chunk_len <= 0.0 {
        return Vec::new();
    }
    let chunk_len = chunk_len.max(1.0);
    if points.len() == 1 {
        return vec![CorridorChunkSpec {
            index: 0,
            s0: 0.0,
            s1: 0.0,
            bbox: chunk_bbox(&points[..1]),
        }];
    }
    let mut cum = vec![0.0f64];
    for w in points.windows(2) {
        cum.push(cum.last().copied().unwrap_or(0.0) + haversine_m(w[0], w[1]));
    }
    let total = *cum.last().unwrap_or(&0.0) as f32;
    let mut count = ((total / chunk_len).ceil() as usize).max(1);
    // Ignore a tiny tail from rounding: it belongs to the last chunk, so
    // keep every chunk about `chunk_len` long.
    if count > 1 && total - (count - 1) as f32 * chunk_len < chunk_len * 0.1 {
        count -= 1;
    }
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        let s0 = k as f32 * chunk_len;
        let s1 = ((k + 1) as f32 * chunk_len).min(total);
        let mut pts = Vec::new();
        for i in 0..points.len() {
            let s = cum[i] as f32;
            if s > s0 - 1e-3 && s < s1 + 1e-3 {
                pts.push(points[i]);
            }
        }
        for s in [s0, s1] {
            if let Some(p) = interpolate_at(points, &cum, s) {
                pts.push(p);
            }
        }
        if pts.is_empty() {
            continue;
        }
        out.push(CorridorChunkSpec {
            index: k as i32,
            s0,
            s1,
            bbox: chunk_bbox(&pts),
        });
    }
    out
}

fn interpolate_at(points: &[LatLon], cum: &[f64], s: f32) -> Option<LatLon> {
    let s = s as f64;
    if points.len() < 2 {
        return points.first().copied();
    }
    for i in 0..points.len() - 1 {
        let a = cum[i];
        let b = cum[i + 1];
        if s >= a - 1e-6 && s <= b + 1e-6 {
            let t = if b > a + 1e-9 { (s - a) / (b - a) } else { 0.0 };
            return Some(LatLon::new(
                points[i].lat + (points[i + 1].lat - points[i].lat) * t,
                points[i].lon + (points[i + 1].lon - points[i].lon) * t,
            ));
        }
    }
    points.last().copied()
}

fn chunk_bbox(pts: &[LatLon]) -> Bbox {
    let (mut south, mut north, mut west, mut east) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for p in pts {
        south = south.min(p.lat);
        north = north.max(p.lat);
        west = west.min(p.lon);
        east = east.max(p.lon);
    }
    let mid = (south + north) * 0.5;
    let (mx, mz) = metres_per_deg(mid);
    let dlat = CORRIDOR_HALF_WIDTH_M as f64 / mz.max(1.0);
    let dlon = CORRIDOR_HALF_WIDTH_M as f64 / mx.max(1.0);
    let round5 = |v: f64| (v * 1e5).round() / 1e5;
    Bbox::new(
        round5(south - dlat),
        round5(west - dlon),
        round5(north + dlat),
        round5(east + dlon),
    )
}

fn sanitize_source(source: &str) -> String {
    source
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// FNV-1a 64-bit hash, hex encoded.
fn hash_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Cache key for one chunk. It carries the chunk position, the data source
/// and the cache version, so a different source or version never reuses a
/// file written by another one.
pub fn corridor_chunk_cache_key(spec: &CorridorChunkSpec, source: &str, version: u32) -> String {
    let position = format!(
        "{:.5},{:.5},{:.5},{:.5}",
        spec.bbox.south, spec.bbox.west, spec.bbox.north, spec.bbox.east
    );
    let text = format!("corridor|v{version}|{source}|{position}");
    format!(
        "v{version}_{}_{}",
        sanitize_source(source),
        hash_text(&text)
    )
}

/// Cache folder inside the user cache folder, not the repository.
pub fn corridor_chunk_cache_dir() -> PathBuf {
    fetch::cache_root().join("corridor_chunks")
}

/// One cached chunk: its compressed Overpass reply plus a small metadata
/// record carrying the source and version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct ChunkCacheMeta {
    key: String,
    version: u32,
    source: String,
    chunk_index: i32,
    bbox: [f64; 4],
}

fn cache_paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{key}.zjson")),
        dir.join(format!("{key}.meta.json")),
    )
}

fn cache_meta_matches(
    meta: &ChunkCacheMeta,
    spec: &CorridorChunkSpec,
    source: &str,
    version: u32,
    key: &str,
) -> bool {
    meta.key == key
        && meta.version == version
        && meta.source == source
        && meta.chunk_index == spec.index
        && (meta.bbox[0] - spec.bbox.south).abs() < 1e-4
        && (meta.bbox[1] - spec.bbox.west).abs() < 1e-4
        && (meta.bbox[2] - spec.bbox.north).abs() < 1e-4
        && (meta.bbox[3] - spec.bbox.east).abs() < 1e-4
}

fn parse_cached_chunk(
    dir: &Path,
    spec: &CorridorChunkSpec,
    source: &str,
    version: u32,
    key: &str,
) -> Option<CorridorData> {
    let (data_path, meta_path) = cache_paths(dir, key);
    let meta_text = std::fs::read_to_string(&meta_path).ok()?;
    let meta: ChunkCacheMeta = serde_json::from_str(&meta_text).ok()?;
    if !cache_meta_matches(&meta, spec, source, version, key) {
        return None;
    }
    let file = std::fs::File::open(&data_path).ok()?;
    let decoder = flate2::read::ZlibDecoder::new(BufReader::new(file));
    let mut limited = std::io::Read::take(decoder, 128 * 1024 * 1024);
    let (parsed, elements) = parse_overpass_corridor_reader(&mut limited, spec.bbox).ok()?;
    if elements == 0 {
        return None;
    }
    let _ = std::fs::OpenOptions::new().write(true).open(&data_path);
    Some(parsed)
}

fn write_cached_chunk(
    dir: &Path,
    spec: &CorridorChunkSpec,
    source: &str,
    version: u32,
    key: &str,
    raw_json: &str,
) -> Option<()> {
    std::fs::create_dir_all(dir).ok()?;
    let (data_path, meta_path) = cache_paths(dir, key);
    let tmp = dir.join(format!("{key}.zjson.tmp{}", std::process::id()));
    let file = std::fs::File::create(&tmp).ok()?;
    let mut encoder = flate2::write::ZlibEncoder::new(
        std::io::BufWriter::new(file),
        flate2::Compression::default(),
    );
    if encoder.write_all(raw_json.as_bytes()).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if encoder.finish().is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, &data_path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let meta = ChunkCacheMeta {
        key: key.to_string(),
        version,
        source: source.to_string(),
        chunk_index: spec.index,
        bbox: [
            spec.bbox.south,
            spec.bbox.west,
            spec.bbox.north,
            spec.bbox.east,
        ],
    };
    let meta_tmp = dir.join(format!("{key}.meta.json.tmp{}", std::process::id()));
    if let Ok(text) = serde_json::to_string(&meta) {
        if std::fs::write(&meta_tmp, text).is_ok() {
            if std::fs::rename(&meta_tmp, &meta_path).is_err() {
                let _ = std::fs::remove_file(&meta_tmp);
                let _ = std::fs::remove_file(&data_path);
                return None;
            }
        } else {
            let _ = std::fs::remove_file(&meta_tmp);
            let _ = std::fs::remove_file(&data_path);
            return None;
        }
    }
    Some(())
}

/// Fetch one Overpass reply as text (used by the chunk cache fetcher).
pub fn fetch_corridor_reply(bbox: Bbox, progress: DownloadProgress<'_>) -> Result<String, String> {
    if let Ok(file) = std::env::var("OW_PROOF_CORRIDOR_FILE") {
        if let Ok(text) = std::fs::read_to_string(&file) {
            if parse_overpass_corridor(&text, bbox).is_ok() {
                return Ok(text);
            }
        }
    }
    let query = corridor_query(bbox);
    overpass_attempts(
        &query,
        CORRIDOR_OVERPASS_LIMITS,
        progress,
        |reader, _total| {
            let mut text = String::new();
            std::io::Read::read_to_string(reader, &mut text)
                .map_err(|e| format!("read error: {e}"))?;
            // A mirror that answers with no map objects is not usable: try
            // the next mirror instead of accepting an empty reply.
            fetch::validate_overpass_reply(&text)?;
            Ok(text)
        },
    )
}

/// Load one corridor chunk from the cache at `dir`, or fetch it with `fetch`
/// and store it on success. A failed or empty reply is never stored.
pub fn load_corridor_chunk_cached_in<F>(
    dir: &Path,
    spec: &CorridorChunkSpec,
    source: &str,
    version: u32,
    mut fetch: F,
) -> (Result<CorridorData, String>, bool)
where
    F: FnMut(Bbox) -> Result<String, String>,
{
    let key = corridor_chunk_cache_key(spec, source, version);
    if let Some(parsed) = parse_cached_chunk(dir, spec, source, version, &key) {
        return (Ok(parsed), true);
    }
    let raw = match fetch(spec.bbox) {
        Ok(raw) => raw,
        Err(error) => return (Err(error), false),
    };
    let parsed = match parse_overpass_corridor_reader(raw.as_bytes(), spec.bbox) {
        Ok((parsed, elements)) if elements > 0 => parsed,
        Ok(_) => return (Err("empty corridor reply".to_string()), false),
        Err(error) => return (Err(error), false),
    };
    let _ = write_cached_chunk(dir, spec, source, version, &key, &raw);
    // Keep the shared map cache within its size and file limits.
    let _ = fetch::prune_cache_public();
    (Ok(parsed), false)
}

/// Clear the corridor chunk cache safely: only files in the cache folder
/// with a cache extension are removed, and a missing folder is fine. The
/// game may be running; the next visit fetches those chunks again.
pub fn clear_corridor_chunk_cache() -> Result<(), String> {
    let dir = corridor_chunk_cache_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read {}: {e}", dir.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_file()
            && (name.ends_with(".zjson") || name.ends_with(".meta.json") || name.contains(".tmp"))
        {
            std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Load one chunk from the user cache folder. A cache hit makes no network
/// call.
pub fn load_corridor_chunk_cached<F>(
    spec: &CorridorChunkSpec,
    source: &str,
    version: u32,
    fetch: F,
) -> (Result<CorridorData, String>, bool)
where
    F: FnMut(Bbox) -> Result<String, String>,
{
    load_corridor_chunk_cached_in(&corridor_chunk_cache_dir(), spec, source, version, fetch)
}

/// What came back for one chunk in a stream update.
pub struct ChunkFetchOutcome {
    pub spec: CorridorChunkSpec,
    pub data: CorridorData,
    pub cached: bool,
}

/// Streaming state for corridor chunks along one route.
pub struct CorridorStream {
    pub chunks: Vec<CorridorChunkSpec>,
    pub length_m: f32,
    /// Chunks fetched and ready to build (they form a prefix from the start).
    pub fetched: HashSet<i32>,
    /// Next chunk to fetch; it stays here after a failure so it is retried.
    pub cursor: usize,
    /// End distance of the contiguous fetched chunks from the route start.
    pub contiguous_until_s: f32,
}

impl CorridorStream {
    pub fn new(points: &[LatLon], chunk_len_m: f32) -> Self {
        let chunks = plan_corridor_chunks(points, chunk_len_m);
        let length_m = chunks.last().map(|c| c.s1).unwrap_or(0.0);
        Self {
            chunks,
            length_m,
            fetched: HashSet::new(),
            cursor: 0,
            contiguous_until_s: 0.0,
        }
    }

    /// Distance needed ahead of the train at this speed: 60 seconds of travel,
    /// with a floor of the 140 mph reference so the start still has look-ahead.
    pub fn lookahead_m(speed_mps: f32) -> f32 {
        let speed = speed_mps.abs().max(CORRIDOR_LOOKAHEAD_REF_SPEED_MPS);
        CORRIDOR_LOOKAHEAD_SECONDS * speed
    }

    /// The train may not go past this distance: the end of the contiguous
    /// fetched chunks, less a small margin.
    pub fn drive_limit_s(&self) -> f32 {
        (self.contiguous_until_s - CORRIDOR_STOP_MARGIN_M).max(0.0)
    }

    /// Keep the train before unbuilt corridor chunks.
    pub fn clamp_train_s(&self, requested_s: f32) -> f32 {
        requested_s.min(self.drive_limit_s())
    }

    /// Fetch every chunk due within the time look-ahead. Stops at the first
    /// failed chunk so it is retried on the next call; later chunks wait.
    pub fn update<F>(
        &mut self,
        train_s: f32,
        speed_mps: f32,
        max_fetches: usize,
        dir: &Path,
        source: &str,
        version: u32,
        mut fetch: F,
    ) -> (Vec<ChunkFetchOutcome>, Option<String>)
    where
        F: FnMut(Bbox) -> Result<String, String>,
    {
        let needed_s = train_s + Self::lookahead_m(speed_mps);
        let mut out = Vec::new();
        let mut fetched_this_call = 0usize;
        while self.cursor < self.chunks.len() && fetched_this_call < max_fetches {
            let spec = self.chunks[self.cursor].clone();
            if spec.s0 > needed_s {
                break;
            }
            let (result, cached) =
                load_corridor_chunk_cached_in(dir, &spec, source, version, &mut fetch);
            match result {
                Ok(data) => {
                    self.fetched.insert(spec.index);
                    self.contiguous_until_s = spec.s1;
                    self.cursor += 1;
                    fetched_this_call += 1;
                    out.push(ChunkFetchOutcome { spec, data, cached });
                }
                Err(error) => return (out, Some(error)),
            }
        }
        (out, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lts-corridor-stream-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn station_reply(lat: f64, lon: f64) -> String {
        format!(
            r#"{{"elements":[{{"type":"node","id":1,"lat":{lat},"lon":{lon},"tags":{{"railway":"station","name":"Test Station"}}}}]}}"#
        )
    }

    fn route_points(count: usize, step_m: f64) -> Vec<LatLon> {
        // Latitudes spaced so the haversine step is exactly `step_m`.
        let mz = 111_195.0;
        (0..=count)
            .map(|i| LatLon::new(56.0 + (i as f64 * step_m) / mz, -3.0))
            .collect()
    }

    #[test]
    fn cache_hit_makes_no_network_call() {
        let dir = temp_dir("hit");
        let points = route_points(2, 250.0);
        let spec = plan_corridor_chunks(&points, 500.0)[0].clone();
        let calls = Rc::new(RefCell::new(0usize));
        let reply = station_reply(56.001, -3.0);
        let mut fetch = |_bbox: Bbox| {
            *calls.borrow_mut() += 1;
            Ok(reply.clone())
        };
        let (first, cached) = load_corridor_chunk_cached_in(
            &dir,
            &spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(first.is_ok());
        assert!(!cached);
        assert_eq!(*calls.borrow(), 1);
        let (second, cached) = load_corridor_chunk_cached_in(
            &dir,
            &spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(second.is_ok());
        assert!(cached, "second visit comes from the disk cache");
        assert_eq!(*calls.borrow(), 1, "no network call on a cache hit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_fetch_is_not_cached_and_is_retried() {
        let dir = temp_dir("fail");
        let points = route_points(2, 250.0);
        let spec = plan_corridor_chunks(&points, 500.0)[0].clone();
        let calls = Rc::new(RefCell::new(0usize));
        let reply = station_reply(56.001, -3.0);
        let fail = Rc::new(RefCell::new(true));
        let mut fetch = |_bbox: Bbox| {
            *calls.borrow_mut() += 1;
            if *fail.borrow() {
                Err("network down".to_string())
            } else {
                Ok(reply.clone())
            }
        };
        let (first, cached) = load_corridor_chunk_cached_in(
            &dir,
            &spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(first.is_err());
        assert!(!cached);
        assert_eq!(*calls.borrow(), 1);
        let key = corridor_chunk_cache_key(&spec, CORRIDOR_SOURCE_OVERPASS, CORRIDOR_CACHE_VERSION);
        let (data_path, meta_path) = cache_paths(&dir, &key);
        assert!(
            !data_path.exists(),
            "failed fetch writes no data cache file"
        );
        assert!(!meta_path.exists(), "failed fetch writes no metadata file");
        *fail.borrow_mut() = false;
        let (second, cached) = load_corridor_chunk_cached_in(
            &dir,
            &spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(second.is_ok());
        assert!(!cached);
        assert_eq!(*calls.borrow(), 2, "the failed chunk is retried");
        let (third, cached) = load_corridor_chunk_cached_in(
            &dir,
            &spec,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(third.is_ok());
        assert!(cached);
        assert_eq!(*calls.borrow(), 2, "now served from the cache");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_key_changes_with_version_and_source() {
        let points = route_points(2, 250.0);
        let spec = plan_corridor_chunks(&points, 500.0)[0].clone();
        let key1 = corridor_chunk_cache_key(&spec, CORRIDOR_SOURCE_OVERPASS, 1);
        let key2 = corridor_chunk_cache_key(&spec, CORRIDOR_SOURCE_OVERPASS, 2);
        let key3 = corridor_chunk_cache_key(&spec, "other-source", 1);
        assert_ne!(key1, key2, "version is part of the key");
        assert_ne!(key1, key3, "source is part of the key");
        assert!(key2.starts_with("v2_"));
    }

    #[test]
    fn long_corridor_starts_with_first_chunks_and_adds_more_as_train_moves() {
        let dir = temp_dir("stream");
        // 12 km route: 24 chunks of 500 m.
        let points = route_points(24, 500.0);
        let chunks = plan_corridor_chunks(&points, CORRIDOR_CHUNK_LEN_M);
        assert_eq!(chunks.len(), 24);
        let mut stream = CorridorStream::new(&points, CORRIDOR_CHUNK_LEN_M);
        let calls = Rc::new(RefCell::new(0usize));
        let reply = station_reply(56.001, -3.0);
        let mut fetch = |_bbox: Bbox| {
            *calls.borrow_mut() += 1;
            Ok(reply.clone())
        };
        // At rest the 140 mph 60 s look-ahead covers about 3.8 km: 8 chunks.
        let (first, error) = stream.update(
            0.0,
            0.0,
            100,
            &dir,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(error.is_none());
        assert_eq!(first.len(), 8, "only the first chunks are fetched at start");
        assert_eq!(stream.fetched.len(), 8);
        assert!(
            stream.fetched.len() < stream.chunks.len(),
            "rest is not built yet"
        );
        let limit = stream.drive_limit_s();
        assert!(limit > 0.0 && limit < stream.length_m);
        assert!(stream.clamp_train_s(5000.0) <= limit);

        // Drive on. The train is held before unbuilt track, then more chunks
        // arrive as the look-ahead moves.
        let (more, error) = stream.update(
            3000.0,
            62.6,
            100,
            &dir,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(error.is_none());
        assert!(!more.is_empty(), "more chunks fetch as the train moves");
        assert!(
            stream.drive_limit_s() > limit || stream.fetched.len() > 8,
            "the built end moves ahead"
        );
        assert!(stream.fetched.len() < stream.chunks.len());
        // Drive further: the whole route can become fetched.
        let (_, error) = stream.update(
            10_000.0,
            62.6,
            100,
            &dir,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(error.is_none());
        assert_eq!(stream.fetched.len(), stream.chunks.len());
        assert!((stream.drive_limit_s() - (stream.length_m - CORRIDOR_STOP_MARGIN_M)).abs() < 0.1);

        // A second visit to the same route is served from cache with no
        // network calls.
        let calls_before = *calls.borrow();
        let mut again = CorridorStream::new(&points, CORRIDOR_CHUNK_LEN_M);
        let (all, error) = again.update(
            10_000.0,
            62.6,
            100,
            &dir,
            CORRIDOR_SOURCE_OVERPASS,
            CORRIDOR_CACHE_VERSION,
            &mut fetch,
        );
        assert!(error.is_none());
        assert_eq!(all.len(), 24);
        assert!(all.iter().all(|o| o.cached));
        assert_eq!(
            *calls.borrow(),
            calls_before,
            "cache visit makes no network call"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn train_stays_before_unbuilt_track_when_a_chunk_is_late() {
        let points = route_points(24, 500.0);
        let mut stream = CorridorStream::new(&points, CORRIDOR_CHUNK_LEN_M);
        let mut train_s = 0.0f32;
        // No chunk has arrived yet: the train may not move.
        assert_eq!(stream.clamp_train_s(100.0), 0.0);
        // Simulate very fast driving with a slow fetcher: only a few chunks
        // arrive at a time, but the train stays behind the fetched end.
        let dir = temp_dir("late");
        let reply = station_reply(56.001, -3.0);
        let mut fetch = |_bbox: Bbox| Ok(reply.clone());
        for step in 0..8 {
            let (_, error) = stream.update(
                train_s,
                62.6,
                1,
                &dir,
                CORRIDOR_SOURCE_OVERPASS,
                CORRIDOR_CACHE_VERSION,
                &mut fetch,
            );
            assert!(error.is_none());
            let requested = train_s + 900.0;
            train_s = stream.clamp_train_s(requested);
            assert!(
                train_s <= stream.drive_limit_s() + 1e-3,
                "step {step}: train {train_s} is before unbuilt track {}",
                stream.drive_limit_s()
            );
            assert!(
                train_s < stream.contiguous_until_s,
                "step {step}: train never reaches the unbuilt chunk"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
