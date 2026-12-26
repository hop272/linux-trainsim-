//! Network fetch and local cache for Open World map data.
//!
//! All HTTP runs on one worker thread, one request at a time. The render
//! thread only sends requests and polls results. Every response is cached
//! under the user's data folder (never in the repository) and reused for the
//! same request. Tests never touch the network: they use fixtures and the
//! pure parse functions here.

use bevy::prelude::Resource;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::openworld::LatLon;
use crate::openworld::data_dir;
use crate::openworld::graph::RoutePlan;
use crate::openworld::map_data::{
    Bbox, Place, RailData, RailTags, RailWay, STATION_ON_DEAD_LINE_M, SearchResult, Station,
    StationIndex, TILE_DEG, hangs_only_on_dead_line, is_bridge_tag, is_rail_line_kind,
    is_tunnel_tag, parse_gauge_mm, parse_height_m, parse_maxspeed_kmh, rail_feature_is_live,
};

pub const USER_AGENT: &str =
    "linux-trainsim/0.2.0 (Open World Mode; https://github.com/hop272/linux-trainsim-)";
/// Overpass mirrors in the order they are tried. Measured from this
/// machine: the German mirror answers a small tile in about a second but
/// often says "at capacity" (HTTP 502) on a second request in a row; the
/// Russian mirror answers in about four seconds and is steady; the kumi
/// mirror answers with an HTML page; the French mirror often times out.
pub const OVERPASS_ENDPOINTS: &[&str] = &[
    // Fastest answering, checked 24 Dec
    "https://overpass.osm.lat/api/interpreter",
    "https://z.overpass-api.de/api/interpreter",
    "https://overpass-api.de/api/interpreter",
    "https://overpass.openstreetmap.fr/api/interpreter",
    "https://overpass.atownsend.org.uk/api/interpreter",
    // Dresel regional instances
    "https://ovp.dresel.systems/api-sa/interpreter",
    "https://ovp.dresel.systems/api-ca/interpreter",
    "https://ovp.dresel.systems/api-af/interpreter",
    "https://ovp.dresel.systems/api-oc/interpreter",
    "https://ovp.dresel.systems/api-na/interpreter",
    "https://ovp.dresel.systems/api/interpreter",
    "https://ovp.dresel.systems/api-as/interpreter",
    // Europe
    "https://overpass-ber.bbbike.org/v1.0/osm-001/api/interpreter",
    "https://ethiopia.overpass.openplaceguide.org/api/interpreter",
    // Slow
    "https://overpass.maprva.org/api/interpreter",
    // Down on 24 Dec, kept as last hope
    "https://overpass.private.coffee/api/interpreter",
    "https://maps.vk.com/osm/tools/overpass/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
    "https://lz4.overpass-api.de/api/interpreter",
    "https://overpass.osm.ch/api/interpreter",
];

pub const NOMINATIM_URL: &str = "https://nominatim.openstreetmap.org/search";

/// Limits for one Overpass request. Small rail tiles stay fast; the full
/// corridor download gets its own long timeout that matches `[timeout:90]`
/// in `corridor_query`.
#[derive(Debug, Clone, Copy)]
pub struct OverpassLimits {
    pub connect: Duration,
    /// Longest wait for more body bytes (a stalled or hanging mirror).
    pub read: Duration,
    /// Longest time for the whole request, including the body download.
    pub total: Duration,
    /// Largest reply body that is accepted from one mirror.
    pub max_bytes: u64,
    /// Retry the first mirrors after a short wait when every mirror failed.
    pub retry: bool,
}

/// Small rail tiles for the map overlay and the route preview: keep these
/// fast, a few seconds at most.
pub const SMALL_OVERPASS_LIMITS: OverpassLimits = OverpassLimits {
    connect: Duration::from_secs(2),
    read: Duration::from_secs(3),
    total: Duration::from_secs(4),
    max_bytes: 128 * 1024 * 1024,
    // Small requests try each mirror once; the Retry button starts a fresh
    // pass. A slow or empty mirror drops out after a few seconds so the next
    // mirror is tried at once.
    retry: false,
};

/// Full corridor download: a 10 km line inside a town is about 55 MB and a
/// 53 km corridor about 85 MB, so the reply needs up to 90 s to arrive. The
/// read timeout drops a hanging mirror after 20 s without data and moves on.
pub const CORRIDOR_OVERPASS_LIMITS: OverpassLimits = OverpassLimits {
    connect: Duration::from_secs(10),
    read: Duration::from_secs(20),
    total: Duration::from_secs(90),
    max_bytes: 256 * 1024 * 1024,
    retry: false,
};

/// Progress callback for a download: fraction 0..1 and a player-facing line.
pub type DownloadProgress<'a> = &'a dyn Fn(f32, &str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchPurpose {
    /// Rail overlay for the visible map.
    Map,
    /// Rail data for the route preview between start and end.
    Preview,
}

#[derive(Debug, Clone)]
pub enum NetJob {
    Rail {
        bbox: Bbox,
        purpose: FetchPurpose,
    },
    Search {
        query: String,
    },
    /// Station-only data for the visible map area (stations and place names
    /// for the area labels; never roads, shops or other places as results).
    Stations {
        bbox: Bbox,
    },
}

#[derive(Debug, Clone)]
pub enum FetchResult {
    Rail {
        bbox: Bbox,
        purpose: FetchPurpose,
        result: Result<RailData, String>,
        cached: bool,
    },
    Search {
        query: String,
        result: Result<Vec<SearchResult>, String>,
        cached: bool,
    },
    Stations {
        bbox: Bbox,
        result: Result<RailData, String>,
        cached: bool,
    },
}

/// The background fetch worker. Route preview and search jobs go on the
/// high lane and jump ahead of map overlay tiles on the low lane, so the
/// route (and the START DRIVING button) never waits behind map decoration.
#[derive(Resource)]
pub struct NetClient {
    jobs: Sender<NetJob>,
    map_jobs: Sender<NetJob>,
    results: Mutex<Receiver<FetchResult>>,
    /// Station-only search index: built on a worker from cached rail tiles
    /// and updated by the fetch worker whenever new rail data arrives.
    stations: Arc<Mutex<StationIndex>>,
}

/// Run one network job and send its result to the UI thread. Returns false
/// when the UI side has gone away.
fn run_net_job(
    job: NetJob,
    worker_index: &Arc<Mutex<StationIndex>>,
    res_tx: &Sender<FetchResult>,
) -> bool {
    let t_job = std::time::Instant::now();
    let result = match &job {
        NetJob::Rail { bbox, purpose } => {
            let (data, cached) = fetch_rail(*bbox, *purpose);
            FetchResult::Rail {
                bbox: *bbox,
                purpose: *purpose,
                result: data,
                cached,
            }
        }
        NetJob::Search { query } => {
            let (data, cached) = fetch_search(query);
            FetchResult::Search {
                query: query.clone(),
                result: data,
                cached,
            }
        }
        NetJob::Stations { bbox } => {
            let (data, cached) = fetch_stations(*bbox);
            FetchResult::Stations {
                bbox: *bbox,
                result: data,
                cached,
            }
        }
    };
    let ms = t_job.elapsed().as_secs_f32() * 1000.0;
    match &result {
        FetchResult::Rail {
            purpose,
            cached,
            result: Ok(data),
            ..
        } => {
            if let Ok(mut idx) = worker_index.lock() {
                idx.insert_from(data);
            }
            crate::openworld::map::map_timing(&format!(
                "fetch job rail ({:?}) cached={} took {:.1} ms",
                purpose, cached, ms
            ));
        }
        FetchResult::Rail {
            purpose, cached, ..
        } => {
            crate::openworld::map::map_timing(&format!(
                "fetch job rail ({:?}) cached={} took {:.1} ms",
                purpose, cached, ms
            ));
        }
        FetchResult::Search { cached, .. } => {
            crate::openworld::map::map_timing(&format!(
                "fetch job search cached={} took {:.1} ms",
                cached, ms
            ));
        }
        FetchResult::Stations {
            cached,
            result: Ok(data),
            ..
        } => {
            if let Ok(mut idx) = worker_index.lock() {
                idx.insert_from(data);
            }
            crate::openworld::map::map_timing(&format!(
                "fetch job stations cached={} took {:.1} ms (stations {})",
                cached,
                ms,
                data.stations.len()
            ));
        }
        FetchResult::Stations { cached, .. } => {
            crate::openworld::map::map_timing(&format!(
                "fetch job stations cached={} took {:.1} ms",
                cached, ms
            ));
        }
    }
    res_tx.send(result).is_ok()
}

impl NetClient {
    pub fn start() -> Self {
        let (job_tx, job_rx) = channel::<NetJob>();
        let (map_tx, map_rx) = channel::<NetJob>();
        let (res_tx, res_rx) = channel::<FetchResult>();
        let stations = Arc::new(Mutex::new(StationIndex::default()));
        {
            let index = stations.clone();
            let _ = std::thread::Builder::new()
                .name("ow-stations".to_string())
                .spawn(move || {
                    let mut loaded = StationIndex::default();
                    for folder in ["rail", "stations"] {
                        let Ok(dir) = std::fs::read_dir(cache_root().join(folder)) else {
                            continue;
                        };
                        for entry in dir.flatten() {
                            let path = entry.path();
                            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                                continue;
                            }
                            if let Ok(body) = std::fs::read_to_string(&path) {
                                if let Ok(data) = parse_overpass_rail(&body, Bbox::default()) {
                                    loaded.insert_from(&data);
                                }
                            }
                        }
                    }
                    // OS Open Zoomstack is off for Open World: never read its station layer.
                    if crate::openworld::world::OPENWORLD_USE_OS {
                        if let Some(Ok(store)) = crate::openworld::os::OsStore::open_if_present() {
                            if let Ok(stations) =
                                store.stations_in(Bbox::new(-90.0, -180.0, 90.0, 180.0))
                            {
                                loaded.insert_stations(&stations);
                            }
                        }
                    }
                    if let Ok(mut idx) = index.lock() {
                        idx.merge_from(loaded);
                    }
                });
        }
        // Two workers: high lane (preview rail, search, stations) and low
        // lane (map overlay tiles). A slow Overpass mirror on the map overlay
        // can never hold up a route fetch or a station search.
        {
            let worker_index = stations.clone();
            let res = res_tx.clone();
            std::thread::Builder::new()
                .name("openworld-fetch".to_string())
                .spawn(move || {
                    while let Ok(job) = job_rx.recv() {
                        if !run_net_job(job, &worker_index, &res) {
                            break;
                        }
                    }
                })
                .expect("openworld fetch thread");
        }
        {
            let worker_index = stations.clone();
            let res = res_tx;
            std::thread::Builder::new()
                .name("openworld-fetch-map".to_string())
                .spawn(move || {
                    while let Ok(job) = map_rx.recv() {
                        if !run_net_job(job, &worker_index, &res) {
                            break;
                        }
                    }
                })
                .expect("openworld map fetch thread");
        }
        Self {
            jobs: job_tx,
            map_jobs: map_tx,
            results: Mutex::new(res_rx),
            stations,
        }
    }

    /// Ranked station-only search. Never touches the network: it uses the
    /// station index built from cached and already loaded rail tiles.
    /// Returns (results, nearest_fallback, stations_known).
    pub fn search_stations(
        &self,
        query: &str,
        center: LatLon,
        limit: usize,
    ) -> (Vec<SearchResult>, bool, usize) {
        let idx = self.stations.lock().unwrap_or_else(|e| e.into_inner());
        let known = idx.len();
        let (results, fallback) = idx.search(query, center, limit);
        (results, fallback, known)
    }

    pub fn send(&self, job: NetJob) {
        let tx = match &job {
            NetJob::Rail {
                purpose: FetchPurpose::Map,
                ..
            } => &self.map_jobs,
            _ => &self.jobs,
        };
        let _ = tx.send(job);
    }

    /// Take every finished result without blocking.
    pub fn poll(&self) -> Vec<FetchResult> {
        let mut out = Vec::new();
        if let Ok(rx) = self.results.lock() {
            while let Ok(r) = rx.try_recv() {
                out.push(r);
            }
        }
        out
    }
}

// --- Cache -----------------------------------------------------------------

/// FNV-1a 64-bit hash, hex encoded. Stable across runs and platforms.
pub fn cache_key(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Small JSON files per area live in the user cache folder
/// (`~/.cache/linux-trainsim/openworld/map`), so a later launch or an
/// offline start shows the same rails at once.
pub(crate) fn cache_root() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".cache")
        });
    base.join("linux-trainsim").join("openworld").join("map")
}

fn cache_read_at(root: &Path, folder: &str, key: &str) -> Option<String> {
    std::fs::read_to_string(root.join(folder).join(format!("{key}.json"))).ok()
}

pub(crate) fn cache_read(folder: &str, key: &str) -> Option<String> {
    cache_read_at(&cache_root(), folder, key)
}

/// Size cap for the whole map cache folder (rail tiles, station data,
/// basemap and old search files). The oldest files are pruned first.
pub(crate) const CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const CACHE_MAX_FILES: usize = 4000;

fn cache_write_at(root: &Path, folder: &str, key: &str, body: &str) {
    let dir = root.join(folder);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let tmp = dir.join(format!("{key}.json.tmp{}", std::process::id()));
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(format!("{key}.json")));
    }
}

pub(crate) fn cache_write(folder: &str, key: &str, body: &str) {
    cache_write_at(&cache_root(), folder, key, body);
    prune_cache();
}

pub(crate) fn cache_read_bytes(folder: &str, key: &str) -> Option<Vec<u8>> {
    std::fs::read(cache_root().join(folder).join(format!("{key}.bin"))).ok()
}

pub(crate) fn cache_write_bytes(folder: &str, key: &str, body: &[u8]) {
    let dir = cache_root().join(folder);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let tmp = dir.join(format!("{key}.bin.tmp{}", std::process::id()));
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(format!("{key}.bin")));
        prune_cache();
    }
}

/// How many of the oldest files to remove to bring the cache under both
/// limits. `files` is newest first or any order; sorting happens here.
pub(crate) fn files_to_prune(
    files: &mut Vec<(u64, u64)>,
    cap_bytes: u64,
    max_files: usize,
) -> usize {
    files.sort_by_key(|f| f.0);
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    let mut count = files.len();
    let mut remove = 0;
    while (total > cap_bytes || count > max_files) && remove < files.len() {
        total = total.saturating_sub(files[remove].1);
        count -= 1;
        remove += 1;
    }
    remove
}

pub(crate) fn prune_cache_public() {
    prune_cache();
}

fn prune_cache() {
    prune_cache_at(&cache_root(), CACHE_MAX_BYTES, CACHE_MAX_FILES);
}

fn prune_cache_at(root: &Path, cap_bytes: u64, max_files: usize) {
    let mut files: Vec<(u64, u64, PathBuf)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.contains(".tmp") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            files.push((modified, meta.len(), path));
        }
    }
    let mut summary: Vec<(u64, u64)> = files.iter().map(|f| (f.0, f.1)).collect();
    let remove = files_to_prune(&mut summary, cap_bytes, max_files);
    if remove == 0 {
        return;
    }
    files.sort_by_key(|f| f.0);
    for (_, _, path) in files.into_iter().take(remove) {
        let _ = std::fs::remove_file(path);
    }
}

// --- Overpass --------------------------------------------------------------

/// Overpass QL for the rail overlay and route preview: railway lines with
/// all tags and geometry, stations and halts, and towns and villages for
/// the map labels.
pub fn rail_query(bbox: Bbox) -> String {
    format!(
        "[out:json][timeout:12];(way[\"railway\"~\"^(rail|light_rail|narrow_gauge|tram|subway|disused|abandoned|dismantled|razed|preserved|construction)$\"]({:.5},{:.5},{:.5},{:.5});node[\"railway\"~\"^(station|halt)$\"]({:.5},{:.5},{:.5},{:.5});node[\"place\"~\"^(city|town|village|suburb|hamlet)$\"]({:.5},{:.5},{:.5},{:.5}););out tags geom;",
        bbox.south,
        bbox.west,
        bbox.north,
        bbox.east,
        bbox.south,
        bbox.west,
        bbox.north,
        bbox.east,
        bbox.south,
        bbox.west,
        bbox.north,
        bbox.east
    )
}

fn rail_cache_key(bbox: Bbox) -> String {
    format!(
        "rail:{:.4},{:.4},{:.4},{:.4}",
        bbox.south, bbox.west, bbox.north, bbox.east
    )
}

/// Blocking rail fetch for the proof-shot harness.
pub fn fetch_rail_for_auto(bbox: Bbox, purpose: FetchPurpose) -> (Result<RailData, String>, bool) {
    fetch_rail(bbox, purpose)
}

fn load_cached_rail_at(root: &Path, bbox: Bbox) -> Option<RailData> {
    let tile = bbox.snap_out(TILE_DEG);
    let key = rail_cache_key(tile);
    let body = cache_read_at(root, "rail", &key)?;
    let mut data = parse_overpass_rail(&body, tile).ok()?;
    // A valid cached tile with no ways is a known-empty area. Keep it so a
    // later view or route does not fetch the same empty tile again.
    data.boxes = vec![tile];
    Some(data)
}

/// Load one rail tile from the disk cache only. Used by route planning so a
/// cached area plans with no network at all.
pub fn load_cached_rail(bbox: Bbox) -> Option<RailData> {
    load_cached_rail_at(&cache_root(), bbox)
}

/// True when the rail tile is already in the disk cache and parses,
/// including a cached tile that is known to hold no railway.
pub fn rail_tile_is_cached(bbox: Bbox) -> bool {
    load_cached_rail(bbox).is_some()
}

/// Stable key for a planned route built from the rail cache files on disk:
/// endpoints plus the size and time of each rail tile the job needs. It can
/// be computed without parsing any rail JSON, so a cached plan is found fast.
pub(crate) fn plan_cache_key_tiles(from: LatLon, to: LatLon, tiles: &[Bbox]) -> String {
    let root = cache_root();
    let mut boxes: Vec<Bbox> = tiles.iter().map(|b| b.snap_out(TILE_DEG)).collect();
    boxes.sort_by_key(|b| b.key());
    boxes.dedup_by_key(|b| b.key());
    let mut sig = String::new();
    for tile in boxes {
        let path = root
            .join("rail")
            .join(format!("{}.json", rail_cache_key(tile)));
        let meta = std::fs::metadata(&path).ok();
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        sig.push_str(&format!("{:?}=>{}:{};", tile.key(), len, mtime));
    }
    format!(
        "plan2:{:.5},{:.5}:{:.5},{:.5}:{sig}",
        from.lat, from.lon, to.lat, to.lon
    )
}

fn load_cached_plan_at(root: &Path, key: &str) -> Option<RoutePlan> {
    let body = cache_read_at(root, "plans", key)?;
    serde_json::from_str(&body).ok()
}

pub(crate) fn load_cached_plan(key: &str) -> Option<RoutePlan> {
    load_cached_plan_at(&cache_root(), key)
}

fn store_cached_plan_at(root: &Path, key: &str, plan: &RoutePlan) {
    if let Ok(body) = serde_json::to_string(plan) {
        cache_write_at(root, "plans", key, &body);
    }
}

pub(crate) fn store_cached_plan(key: &str, plan: &RoutePlan) {
    store_cached_plan_at(&cache_root(), key, plan);
    prune_cache();
}

fn fetch_rail(bbox: Bbox, _purpose: FetchPurpose) -> (Result<RailData, String>, bool) {
    let proof_started = std::time::Instant::now();
    let start = format!("{:.4},{:.4}", bbox.south, bbox.west);
    let end = format!("{:.4},{:.4}", bbox.north, bbox.east);
    let result = fetch_rail_inner(bbox, _purpose);
    super::proof_load(
        "map.rail_fetch",
        &start,
        &end,
        proof_started,
        match &result.0 {
            Ok(data) => Ok(format!(
                "cached={} ways={} stations={}",
                result.1,
                data.ways.len(),
                data.stations.len()
            )),
            Err(error) => Err(format!("source=OpenStreetMap Overpass error={error}")),
        },
    );
    result
}

fn fetch_rail_inner(bbox: Bbox, _purpose: FetchPurpose) -> (Result<RailData, String>, bool) {
    if let Ok(file) = std::env::var("OW_PROOF_CORRIDOR_FILE") {
        if let Ok(body) = std::fs::read_to_string(&file) {
            if let Ok(mut data) = parse_overpass_rail(&body, bbox) {
                if !data.ways.is_empty() {
                    data.boxes = vec![bbox];
                    return (Ok(data), true);
                }
            }
        }
    }
    // Snap the request outward to the tile grid: the same place always gives
    // the same tile and so the same cache file.
    let tile = bbox.snap_out(TILE_DEG);
    let key = rail_cache_key(tile);
    if let Some(data) = load_cached_rail_at(&cache_root(), tile) {
        super::timing(&format!(
            "rail cache hit ({}/{} ways)",
            data.ways.len(),
            data.stations.len()
        ));
        return (Ok(data), true);
    }
    let query = rail_query(tile);
    let body = match http_post_overpass(&query) {
        Ok(b) => b,
        Err(e) if all_mirrors_returned_empty(&e) => {
            // Every mirror gave valid JSON with no elements: the area truly
            // has no railway data. Cache that fact so it is not fetched again.
            let data = RailData {
                boxes: vec![tile],
                ..Default::default()
            };
            cache_write("rail", &key, "{\"elements\":[]}");
            return (Ok(data), false);
        }
        Err(e) => return (Err(e), false),
    };
    match parse_overpass_rail(&body, tile) {
        Ok(mut data) => {
            data.boxes = vec![tile];
            cache_write("rail", &key, &body);
            (Ok(data), false)
        }
        Err(e) => (Err(e), false),
    }
}

/// True when every mirror failed only because it returned valid JSON with an
/// empty `elements` list. Any timeout, HTTP error or bad JSON makes this false.
fn all_mirrors_returned_empty(error: &str) -> bool {
    const PREFIX: &str = "OpenStreetMap Overpass fetch failed: all mirrors failed: ";
    let Some(rest) = error.strip_prefix(PREFIX) else {
        return false;
    };
    let mut any = false;
    for part in rest.split("; ") {
        if part.trim().is_empty() {
            continue;
        }
        if part.contains(": empty Overpass reply") {
            any = true;
        } else {
            return false;
        }
    }
    any
}

/// Small Overpass request (rail overlay and route preview tiles). Failover:
/// one quick try on each mirror in turn, then one short pause and a second
/// try on the first two mirrors only.
pub(crate) fn http_post_overpass(query: &str) -> Result<String, String> {
    overpass_attempts(query, SMALL_OVERPASS_LIMITS, &|_, _| {}, |reader, _| {
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .map_err(|e| format!("read error: {e}"))?;
        validate_overpass_reply(&text)?;
        Ok(text)
    })
}

/// Only a JSON body with a non-empty `elements` list counts as success.
/// Some public mirrors answer 200 with an HTML error page, and an empty
/// answer for our queries is a sign of an unhealthy mirror.
pub(crate) fn validate_overpass_reply(text: &str) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| "reply was not Overpass JSON (an HTML page?)".to_string())?;
    let empty = value
        .get("elements")
        .and_then(|e| e.as_array())
        .map(|a| a.is_empty())
        .unwrap_or(true);
    if empty {
        return Err("empty Overpass reply".to_string());
    }
    Ok(())
}

/// Display name of a mirror (its host name).
fn endpoint_name(url: &str) -> &str {
    url.trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or(url)
}

/// Read wrapper that counts body bytes, enforces the reply size limit and
/// reports download progress to the loading screen.
struct ProgressReader<'a> {
    inner: Box<dyn Read + Send + Sync + 'static>,
    bytes: u64,
    max: u64,
    progress: DownloadProgress<'a>,
    host: &'a str,
    total_hint: Option<u64>,
    /// Overall fraction range that this mirror attempt covers.
    base: f32,
    span: f32,
    last_report: std::time::Instant,
    last_bytes: u64,
}

impl Read for ProgressReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Ok(0);
        }
        self.bytes += n as u64;
        if self.bytes > self.max {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "reply is larger than the {} MB limit",
                    self.max / (1024 * 1024)
                ),
            ));
        }
        if self.bytes - self.last_bytes >= 512 * 1024
            || self.last_report.elapsed() >= Duration::from_millis(250)
        {
            self.last_report = std::time::Instant::now();
            self.last_bytes = self.bytes;
            let mb = self.bytes as f64 / 1_048_576.0;
            let frac = match self.total_hint {
                Some(total) if total > 0 => (self.bytes as f32 / total as f32).clamp(0.0, 0.95),
                _ => (0.05 + mb as f32 / 100.0 * 0.9).clamp(0.05, 0.95),
            };
            let message = match self.total_hint {
                Some(total) if total > 0 => format!(
                    "Downloading map data from {}: {:.1} of {:.1} MB...",
                    self.host,
                    mb,
                    total as f64 / 1_048_576.0
                ),
                _ => format!("Downloading map data from {}: {:.1} MB...", self.host, mb),
            };
            (self.progress)(self.base + self.span * frac, &message);
        }
        Ok(n)
    }
}

/// One mirror HTTP reply, already opened but not yet read.
pub(crate) struct OverpassReply {
    pub content_type: String,
    pub content_length: Option<u64>,
    pub reader: Box<dyn Read + Send + Sync>,
}

fn ureq_post(endpoint: &str, body: &str, limits: OverpassLimits) -> Result<OverpassReply, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(limits.connect)
        .timeout_read(limits.read)
        .timeout(limits.total)
        .user_agent(USER_AGENT)
        .build();
    let response = agent
        .post(endpoint)
        .set("Accept", "application/json")
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(body);
    match response {
        Ok(resp) => {
            let content_type = resp
                .header("Content-Type")
                .unwrap_or("")
                .to_ascii_lowercase();
            let content_length = resp
                .header("Content-Length")
                .and_then(|v| v.trim().parse::<u64>().ok());
            Ok(OverpassReply {
                content_type,
                content_length,
                reader: resp.into_reader(),
            })
        }
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(ureq::Error::Transport(t)) => Err(format!("network error: {t}")),
    }
}

/// Try the Overpass mirrors in turn until one gives a usable reply. A slow
/// mirror hits its read or total timeout, an error, an empty reply or an
/// HTML page is rejected, and the next mirror starts cleanly. `consume` reads
/// the body once; an `Err` from it means the reply is not usable and failover
/// goes on.
pub(crate) fn overpass_attempts<T, F>(
    query: &str,
    limits: OverpassLimits,
    progress: DownloadProgress<'_>,
    consume: F,
) -> Result<T, String>
where
    F: FnMut(&mut dyn Read, Option<u64>) -> Result<T, String>,
{
    overpass_attempts_via(
        query,
        limits,
        progress,
        consume,
        OVERPASS_ENDPOINTS,
        ureq_post,
    )
}

/// Same mirror loop with an injectable mirror list and transport, so an
/// offline test can prove that an empty reply or a timeout moves on to the
/// next mirror.
pub(crate) fn overpass_attempts_via<T, F, P>(
    query: &str,
    limits: OverpassLimits,
    progress: DownloadProgress<'_>,
    mut consume: F,
    endpoints: &[&str],
    mut post: P,
) -> Result<T, String>
where
    F: FnMut(&mut dyn Read, Option<u64>) -> Result<T, String>,
    P: FnMut(&str, &str, OverpassLimits) -> Result<OverpassReply, String>,
{
    let body = format!("data={}", url_encode(query));
    let debug = std::env::var_os("OPENWORLD_HTTP_DEBUG").is_some();
    let rounds = if limits.retry { 2 } else { 1 };
    let total_slots = if limits.retry {
        endpoints.len() + 2
    } else {
        endpoints.len().max(1)
    };
    let mut failures: Vec<String> = Vec::new();
    for round in 0..rounds {
        if round == 1 {
            std::thread::sleep(backoff_delay(0) / 2);
        }
        for (attempt, endpoint) in endpoints.iter().enumerate() {
            if round == 1 && attempt >= 2 {
                break;
            }
            let host = endpoint_name(endpoint);
            let next_host = endpoints.get(attempt + 1).map(|e| endpoint_name(e));
            let slot = if round == 0 {
                attempt
            } else {
                endpoints.len() + attempt
            };
            let base = slot as f32 / total_slots as f32;
            let span = 1.0 / total_slots as f32;
            (progress)(
                base,
                &format!(
                    "Downloading map data from {host} (server {} of {})...",
                    attempt + 1,
                    endpoints.len()
                ),
            );
            let started = std::time::Instant::now();
            let failure = match post(endpoint, &body, limits) {
                Ok(reply) => {
                    let content_type = reply.content_type;
                    if content_type.contains("html") {
                        Some(format!(
                            "HTML page, not JSON (Content-Type: {content_type})"
                        ))
                    } else {
                        let total_hint = reply.content_length;
                        let mut reader = ProgressReader {
                            inner: reply.reader,
                            bytes: 0,
                            max: limits.max_bytes,
                            progress,
                            host,
                            total_hint,
                            base,
                            span,
                            last_report: std::time::Instant::now(),
                            last_bytes: 0,
                        };
                        let result = consume(&mut reader, total_hint);
                        let bytes = reader.bytes;
                        match result {
                            Ok(value) => {
                                let secs = started.elapsed().as_secs_f32();
                                super::timing(&format!(
                                    "overpass ok: mirror {} ({host}) in {:.2} s, {} bytes",
                                    attempt + 1,
                                    secs,
                                    bytes
                                ));
                                if debug {
                                    eprintln!(
                                        "[http] {endpoint} round {round}: ok, {bytes} bytes, {secs:.2} s"
                                    );
                                }
                                (progress)(
                                    1.0,
                                    &format!(
                                        "Map data downloaded from {host}: {:.1} MB in {secs:.1} s",
                                        bytes as f64 / 1_048_576.0
                                    ),
                                );
                                return Ok(value);
                            }
                            Err(reason) => Some(reason),
                        }
                    }
                }
                Err(reason) => Some(reason),
            };
            if let Some(reason) = failure {
                let secs = started.elapsed().as_secs_f32();
                let reason = if reason.contains("bad Overpass JSON") {
                    format!("not Overpass JSON ({reason})")
                } else {
                    reason
                };
                super::timing(&format!(
                    "overpass fail: mirror {} ({host}) in {:.2} s: {reason}",
                    attempt + 1,
                    secs
                ));
                if debug {
                    eprintln!("[http] {endpoint} round {round}: {reason}, {secs:.2} s");
                }
                failures.push(format!("{endpoint}: {reason}"));
                let tail = match next_host {
                    Some(next) => format!("Trying {next}..."),
                    None => "No more mirrors.".to_string(),
                };
                (progress)(
                    base + span,
                    &format!("Map server {host} failed ({reason}). {tail}"),
                );
            }
        }
    }
    if failures.is_empty() {
        Err("OpenStreetMap Overpass fetch failed: no mirror answered".to_string())
    } else {
        Err(format!(
            "OpenStreetMap Overpass fetch failed: all mirrors failed: {}",
            failures.join("; ")
        ))
    }
}

/// Backoff before the next attempt: 2 s, then 5 s.
/// Plain player-facing message for a failed map fetch. It names the map
/// source and keeps the exact error so the player knows what is missing.
pub fn map_source_error(error: &str) -> String {
    format!(
        "Could not load map data from OpenStreetMap: {error}. Check your internet connection and try again."
    )
}

/// Plain message for a failed map or rail fetch, as shown on the map screen.
/// It says one of three things: no rail data here, not connected, or the map
/// service did not answer.
pub fn plain_map_error(error: &str) -> String {
    let low = error.to_ascii_lowercase();
    if low.contains("no rail data") || low.contains("no railway data") {
        return crate::openworld::map::NO_RAIL_DATA_PREFIX.to_string();
    }
    if low.contains("timed out")
        || low.contains("timeout")
        || low.contains("no mirror answered")
        || low.contains("all mirrors failed")
        || low.contains("empty overpass")
        || low.contains("not overpass json")
        || low.contains("http ")
        || low.contains("html")
    {
        return "The map service did not answer. Check your internet connection, then click Retry."
            .to_string();
    }
    if low.contains("network error")
        || low.contains("connect")
        || low.contains("dns")
        || low.contains("refused")
    {
        return "You are not connected to the internet. Check your connection, then click Retry."
            .to_string();
    }
    "The map service did not answer. Check your internet connection, then click Retry.".to_string()
}

pub fn backoff_delay(attempt: usize) -> Duration {
    Duration::from_secs(match attempt {
        0 => 2,
        _ => 5,
    })
}

pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(crate) fn tag<'a>(
    tags: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<&'a str> {
    tags.get(key).and_then(|v| v.as_str())
}

pub(crate) fn parse_layer(text: Option<&str>) -> i32 {
    text.and_then(|t| t.trim().parse::<i32>().ok()).unwrap_or(0)
}

pub(crate) fn is_yes(text: Option<&str>) -> bool {
    matches!(text, Some(v) if v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true") || v == "1")
}

/// Parse an Overpass `out tags geom` JSON response into rail data.
pub fn parse_overpass_rail(json: &str, bbox: Bbox) -> Result<RailData, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("bad Overpass JSON: {e}"))?;
    let elements = root
        .get("elements")
        .and_then(|e| e.as_array())
        .ok_or_else(|| "Overpass response has no elements".to_string())?;
    let mut data = RailData::default();
    let mut dead_lines: Vec<Vec<LatLon>> = Vec::new();
    for el in elements {
        let kind = el.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let id = el.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let Some(tags) = el.get("tags").and_then(|v| v.as_object()) else {
            continue;
        };
        if kind == "way" {
            let Some(railway) = tag(tags, "railway") else {
                continue;
            };
            let rail_line = is_rail_line_kind(railway);
            let Some(geometry) = el.get("geometry").and_then(|g| g.as_array()) else {
                if rail_line {
                    bevy::log::warn!(
                        "Open World OSM rail way {id}: missing node or broken geometry; way skipped"
                    );
                }
                continue;
            };
            let mut points = Vec::with_capacity(geometry.len());
            let mut broken_geometry = false;
            for p in geometry {
                if let (Some(lat), Some(lon)) = (
                    p.get("lat").and_then(|v| v.as_f64()),
                    p.get("lon").and_then(|v| v.as_f64()),
                ) {
                    if lat.is_finite() && lon.is_finite() {
                        points.push(LatLon::new(lat, lon));
                    } else {
                        broken_geometry = true;
                    }
                } else {
                    broken_geometry = true;
                }
            }
            if points.len() < 2 || broken_geometry {
                if rail_line {
                    bevy::log::warn!(
                        "Open World OSM rail way {id}: missing node or broken geometry; way skipped"
                    );
                }
                continue;
            }
            // Shared filter: a line that is not in use never loads. Keep
            // its geometry so the station labels that belong only to it are
            // dropped as well.
            if !rail_feature_is_live(|k| tag(tags, k)) {
                dead_lines.push(points);
                continue;
            }
            // A platform, signal or other rail feature is not a line: only
            // line kinds become map rail ways.
            if !is_rail_line_kind(railway) {
                continue;
            }
            let (gauge_mm, gauge_odd) = match tag(tags, "gauge") {
                Some(g) => parse_gauge_mm(g),
                None => (None, false),
            };
            let tracks = tag(tags, "tracks").and_then(|t| {
                t.trim()
                    .split(|c| c == ';' || c == ' ')
                    .next()
                    .and_then(|v| v.parse::<u32>().ok())
            });
            let maxspeed_kmh = tag(tags, "maxspeed").and_then(parse_maxspeed_kmh);
            let rt = RailTags {
                railway: railway.to_string(),
                name: tag(tags, "name").unwrap_or("").to_string(),
                gauge_mm,
                gauge_odd,
                electrified: tag(tags, "electrified").unwrap_or("").to_string(),
                tracks,
                maxspeed_kmh,
                usage: tag(tags, "usage").unwrap_or("").to_string(),
                service: tag(tags, "service").unwrap_or("").to_string(),
                bridge: is_bridge_tag(tag(tags, "bridge"))
                    || tag(tags, "man_made") == Some("bridge"),
                tunnel: is_tunnel_tag(tag(tags, "tunnel")) || is_yes(tag(tags, "covered")),
                cutting: is_yes(tag(tags, "cutting")),
                embankment: is_yes(tag(tags, "embankment")),
                height_m: parse_height_m(tag(tags, "height"))
                    .or_else(|| parse_height_m(tag(tags, "bridge:height"))),
                layer: parse_layer(tag(tags, "layer")),
                way_id: id,
            };
            data.ways.push(RailWay { tags: rt, points });
        } else if kind == "node" {
            let (Some(lat), Some(lon)) = (
                el.get("lat").and_then(|v| v.as_f64()),
                el.get("lon").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            if let Some(railway) = tag(tags, "railway") {
                if (railway == "station" || railway == "halt")
                    && rail_feature_is_live(|k| tag(tags, k))
                {
                    data.stations.push(Station {
                        name: tag(tags, "name").unwrap_or("Station").to_string(),
                        pos: LatLon::new(lat, lon),
                        kind: railway.to_string(),
                    });
                }
                continue;
            }
            if let Some(place) = tag(tags, "place") {
                let rank = match place {
                    "city" => 0,
                    "town" => 1,
                    "village" | "suburb" => 2,
                    "hamlet" => 3,
                    _ => continue,
                };
                let name = tag(tags, "name").unwrap_or("").trim().to_string();
                if !name.is_empty() {
                    data.places.push(Place {
                        name,
                        pos: LatLon::new(lat, lon),
                        rank,
                    });
                }
            }
        }
    }
    // Station labels that sit only on a dead line are dropped: an open
    // station has a live track within reach and stays.
    if !dead_lines.is_empty() {
        data.stations.retain(|s| {
            !hangs_only_on_dead_line(s.pos, &dead_lines, &data.ways, STATION_ON_DEAD_LINE_M)
        });
    }
    data.boxes = vec![bbox];
    Ok(data)
}

/// Overpass query for station-only search seed data: station/halt nodes and
/// settlement nodes for the area label. No roads, shops or other places.
pub fn station_query(bbox: Bbox) -> String {
    format!(
        "[out:json][timeout:12];(node[\"railway\"~\"^(station|halt)$\"]({:.5},{:.5},{:.5},{:.5});node[\"place\"~\"^(city|town|village|suburb|hamlet)$\"]({:.5},{:.5},{:.5},{:.5}););out;",
        bbox.south, bbox.west, bbox.north, bbox.east, bbox.south, bbox.west, bbox.north, bbox.east
    )
}

fn stations_cache_key(bbox: Bbox) -> String {
    format!(
        "stations:{:.2},{:.2},{:.2},{:.2}",
        bbox.south, bbox.west, bbox.north, bbox.east
    )
}

fn append_os_stations(data: &mut RailData, bbox: Bbox) {
    if !crate::openworld::world::OPENWORLD_USE_OS {
        return;
    }
    if let Some(Ok(store)) = crate::openworld::os::OsStore::open_if_present() {
        if let Ok(stations) = store.stations_in(bbox) {
            data.stations.extend(stations);
        }
    }
}

fn fetch_stations(bbox: Bbox) -> (Result<RailData, String>, bool) {
    let proof_started = std::time::Instant::now();
    let result = fetch_stations_inner(bbox);
    super::proof_load(
        "map.station_seed",
        &format!("{:.4},{:.4}", bbox.south, bbox.west),
        &format!("{:.4},{:.4}", bbox.north, bbox.east),
        proof_started,
        match &result.0 {
            Ok(data) => Ok(format!(
                "cached={} stations={}",
                result.1,
                data.stations.len()
            )),
            Err(error) => Err(format!("source=OpenStreetMap Overpass error={error}")),
        },
    );
    result
}

fn fetch_stations_inner(bbox: Bbox) -> (Result<RailData, String>, bool) {
    let key = stations_cache_key(bbox);
    if let Some(body) = cache_read("stations", &key) {
        if let Ok(mut data) = parse_overpass_rail(&body, bbox) {
            data.boxes = vec![bbox];
            append_os_stations(&mut data, bbox);
            return (Ok(data), true);
        }
    }
    let query = station_query(bbox);
    let body = match http_post_overpass(&query) {
        Ok(b) => b,
        Err(e) if all_mirrors_returned_empty(&e) => {
            let mut data = RailData {
                boxes: vec![bbox],
                ..Default::default()
            };
            append_os_stations(&mut data, bbox);
            cache_write("stations", &key, "{\"elements\":[]}");
            return (Ok(data), false);
        }
        Err(e) => return (Err(e), false),
    };
    match parse_overpass_rail(&body, bbox) {
        Ok(mut data) => {
            data.boxes = vec![bbox];
            append_os_stations(&mut data, bbox);
            cache_write("stations", &key, &body);
            (Ok(data), false)
        }
        Err(e) => (Err(e), false),
    }
}

// --- Nominatim search ------------------------------------------------------

fn search_cache_key(query: &str) -> String {
    format!("search:{}", query.trim().to_ascii_lowercase())
}

pub fn nominatim_url(query: &str) -> String {
    format!(
        "{}?format=jsonv2&limit=8&addressdetails=0&q={}",
        NOMINATIM_URL,
        url_encode(query.trim())
    )
}

fn fetch_search(query: &str) -> (Result<Vec<SearchResult>, String>, bool) {
    let proof_started = std::time::Instant::now();
    let result = fetch_search_inner(query);
    super::proof_load(
        "map.search",
        query,
        query,
        proof_started,
        match &result.0 {
            Ok(results) => Ok(format!("cached={} results={}", result.1, results.len())),
            Err(error) => Err(format!(
                "source=Nominatim url={} error={error}",
                nominatim_url(query)
            )),
        },
    );
    result
}

fn fetch_search_inner(query: &str) -> (Result<Vec<SearchResult>, String>, bool) {
    let key = search_cache_key(query);
    if let Some(body) = cache_read("search", &key) {
        if let Ok(results) = parse_nominatim(&body) {
            return (Ok(results), true);
        }
    }
    let url = nominatim_url(query);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build();
    let body = match agent.get(&url).set("Accept", "application/json").call() {
        Ok(resp) => match resp.into_string() {
            Ok(text) => text,
            Err(e) => return (Err(format!("Search read error: {e}")), false),
        },
        Err(ureq::Error::Status(code, _)) => {
            return (Err(format!("Place search failed: HTTP {code}")), false);
        }
        Err(ureq::Error::Transport(t)) => {
            return (Err(format!("Place search failed: {t}")), false);
        }
    };
    match parse_nominatim(&body) {
        Ok(results) => {
            cache_write("search", &key, &body);
            (Ok(results), false)
        }
        Err(e) => (Err(e), false),
    }
}

/// Parse a Nominatim `jsonv2` response.
pub fn parse_nominatim(json: &str) -> Result<Vec<SearchResult>, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("bad search JSON: {e}"))?;
    let arr = root
        .as_array()
        .ok_or_else(|| "search response is not a list".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        let (Some(lat), Some(lon)) = (
            item.get("lat")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok()),
            item.get("lon")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok()),
        ) else {
            continue;
        };
        let display_name = item
            .get("display_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                display_name
                    .split(',')
                    .next()
                    .unwrap_or("Place")
                    .trim()
                    .to_string()
            });
        let kind = item
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        // Map search is station-only: drop towns, streets, track nodes and
        // any other place type from an old search response.
        if !matches!(
            kind.to_ascii_lowercase().as_str(),
            "station" | "halt" | "train_station" | "railway_station"
        ) {
            continue;
        }
        out.push(SearchResult {
            name,
            display_name,
            pos: LatLon::new(lat, lon),
            kind,
            distance_m: 0.0,
        });
    }
    Ok(out)
}

/// Read a URL body with the game's user agent. Kept for tests and tools that
/// need a tiny HTTP reader.
#[allow(dead_code)]
pub fn read_url(url: &str) -> Result<String, String> {
    match ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        .user_agent(USER_AGENT)
        .build()
        .get(url)
        .call()
    {
        Ok(resp) => {
            let mut text = String::new();
            resp.into_reader()
                .take(8 * 1024 * 1024)
                .read_to_string(&mut text)
                .map_err(|e| format!("read error: {e}"))?;
            Ok(text)
        }
        Err(e) => Err(format!("{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn parses_overpass_rail_with_tags_and_geometry() {
        let json = r#"{"elements":[
            {"type":"way","id":42,"tags":{"railway":"rail","name":"Test Line","gauge":"1435","electrified":"contact_line","tracks":"2","maxspeed":"60 mph","usage":"main","bridge":"yes"},
             "geometry":[{"lat":56.0,"lon":-3.0},{"lat":56.05,"lon":-3.01}]},
            {"type":"node","id":7,"lat":56.001,"lon":-3.0,"tags":{"railway":"station","name":"Alpha"}},
            {"type":"way","id":43,"tags":{"railway":"disused"},
             "geometry":[{"lat":56.3,"lon":-3.8},{"lat":56.35,"lon":-3.85}]}
        ]}"#;
        let bbox = Bbox::new(55.9, -3.1, 56.1, -2.9);
        let data = parse_overpass_rail(json, bbox).unwrap();
        // The disused way (id 43) is dropped by the shared filter.
        assert_eq!(data.ways.len(), 1);
        assert!(data.ways.iter().all(|w| w.tags.way_id != 43));
        let w = &data.ways[0];
        assert_eq!(w.tags.name, "Test Line");
        assert_eq!(w.tags.gauge_mm, Some(1435.0));
        assert!(w.tags.is_drivable());
        assert!(w.tags.is_electrified());
        assert_eq!(w.tags.tracks, Some(2));
        assert_eq!(w.tags.maxspeed_kmh.unwrap().round(), 97.0);
        assert!(w.tags.bridge);
        assert_eq!(data.stations.len(), 1);
        assert_eq!(data.stations[0].name, "Alpha");
        assert!(data.covers(&bbox));
    }

    #[test]
    fn parses_nominatim_results() {
        let json = r#"[
            {"lat":"56.1195","lon":"-3.9355","display_name":"Stirling, Scotland, United Kingdom","name":"Stirling","type":"town"},
            {"lat":"56.1190","lon":"-3.9340","display_name":"Stirling station, Scotland","name":"Stirling","type":"station"},
            {"lat":56.1200,"lon":-3.9360,"display_name":"A track node","name":"Node","type":"railway"}
        ]"#;
        let results = parse_nominatim(json).unwrap();
        assert_eq!(
            results.len(),
            1,
            "only station results are kept: {results:?}"
        );
        assert_eq!(results[0].name, "Stirling");
        assert!((results[0].pos.lat - 56.1190).abs() < 1e-6);
        assert!(parse_nominatim("{}").is_err());
    }

    #[test]
    fn query_contains_bbox_and_rail_filter() {
        let q = rail_query(Bbox::new(56.0, -4.0, 56.3, -3.8));
        assert!(q.contains("way[\"railway\""));
        assert!(q.contains("56.00000,-4.00000,56.30000,-3.80000"));
        assert!(q.contains("node[\"railway\"~\"^(station|halt)$\"]"));
        assert!(q.contains("out tags geom"));
    }

    #[test]
    fn cache_keys_are_stable_and_distinct() {
        assert_eq!(cache_key("abc"), cache_key("abc"));
        assert_ne!(cache_key("abc"), cache_key("abd"));
        let a = Bbox::new(56.0, -4.0, 56.3, -3.8);
        let b = Bbox::new(56.01, -4.0, 56.3, -3.8);
        assert_ne!(rail_query(a), rail_query(b));
        assert_eq!(backoff_delay(0), Duration::from_secs(2));
        assert_eq!(backoff_delay(5), Duration::from_secs(5));
    }

    #[test]
    fn url_encoding_escapes_reserved_characters() {
        assert_eq!(url_encode("a b&c=d"), "a%20b%26c%3Dd");
        assert!(nominatim_url("Stirling station").contains("q=Stirling%20station"));
    }

    #[test]
    fn overpass_reply_validation_rejects_html_and_empty() {
        assert!(validate_overpass_reply("<html><body>502 Bad Gateway</body></html>").is_err());
        assert!(validate_overpass_reply("{\"elements\":[]}").is_err());
        assert!(validate_overpass_reply("{\"remark\":\"runtime error\"}").is_err());
        assert!(validate_overpass_reply("{\"elements\":[{\"type\":\"node\"}]}").is_ok());
    }

    #[test]
    fn station_query_requests_station_nodes_only() {
        let q = station_query(Bbox::new(56.0, -4.0, 56.3, -3.8));
        assert!(q.contains("node[\"railway\"~\"^(station|halt)$\"]"));
        assert!(q.contains("node[\"place\"~\"^(city|town|village|suburb|hamlet)$\"]"));
        assert!(!q.contains("way["));
        assert!(!q.contains("shop"));
        assert!(!q.contains("highway"));
    }

    #[test]
    fn empty_overpass_reply_moves_to_the_next_mirror() {
        let mut tried: Vec<String> = Vec::new();
        let endpoints = [
            "https://first.invalid/api/interpreter",
            "https://second.invalid/api/interpreter",
        ];
        let mut call = 0;
        let body = overpass_attempts_via(
            "node(1);out;",
            SMALL_OVERPASS_LIMITS,
            &|_, _| {},
            |reader, _| {
                let mut text = String::new();
                reader
                    .read_to_string(&mut text)
                    .map_err(|e| format!("read error: {e}"))?;
                validate_overpass_reply(&text)?;
                Ok(text)
            },
            &endpoints,
            |endpoint, _body, _limits| {
                tried.push(endpoint.to_string());
                call += 1;
                let payload: &[u8] = if call == 1 {
                    b"{\"elements\":[]}"
                } else {
                    b"{\"elements\":[{\"type\":\"node\"}]}"
                };
                Ok(OverpassReply {
                    content_type: "application/json".to_string(),
                    content_length: Some(payload.len() as u64),
                    reader: Box::new(std::io::Cursor::new(payload.to_vec())),
                })
            },
        )
        .expect("second mirror answers after an empty reply");
        assert_eq!(tried, endpoints, "the empty mirror must fail over");
        assert!(body.contains("\"node\""));
    }

    #[test]
    fn timed_out_and_failed_mirrors_move_to_the_next_mirror() {
        let mut tried: Vec<String> = Vec::new();
        let endpoints = [
            "https://slow.invalid/api/interpreter",
            "https://down.invalid/api/interpreter",
            "https://good.invalid/api/interpreter",
        ];
        let body = overpass_attempts_via(
            "node(1);out;",
            SMALL_OVERPASS_LIMITS,
            &|_, _| {},
            |reader, _| {
                let mut text = String::new();
                reader
                    .read_to_string(&mut text)
                    .map_err(|e| format!("read error: {e}"))?;
                validate_overpass_reply(&text)?;
                Ok(text)
            },
            &endpoints,
            |endpoint, _body, _limits| {
                tried.push(endpoint.to_string());
                match endpoint {
                    e if e.contains("slow") => Err("network error: timed out".to_string()),
                    e if e.contains("down") => Err("HTTP 502".to_string()),
                    _ => {
                        let payload = b"{\"elements\":[{\"type\":\"node\"}]}";
                        Ok(OverpassReply {
                            content_type: "application/json".to_string(),
                            content_length: Some(payload.len() as u64),
                            reader: Box::new(std::io::Cursor::new(payload.to_vec())),
                        })
                    }
                }
            },
        )
        .expect("third mirror answers");
        assert_eq!(tried, endpoints);
        assert!(body.contains("\"node\""));
    }

    #[test]
    fn plain_map_errors_are_short_and_actionable() {
        let net = plain_map_error("network error: dns failure");
        assert!(net.contains("not connected"), "{net}");
        let service =
            plain_map_error("OpenStreetMap Overpass fetch failed: all mirrors failed: timed out");
        assert!(service.contains("map service did not answer"), "{service}");
        let rail = plain_map_error("No rail data for this area yet. Click Retry.");
        assert!(rail.contains("no railway data for this area"), "{rail}");
    }

    #[test]
    fn all_empty_overpass_mirrors_mean_a_known_empty_area() {
        assert!(all_mirrors_returned_empty(
            "OpenStreetMap Overpass fetch failed: all mirrors failed: https://a.invalid: empty Overpass reply; https://b.invalid: empty Overpass reply"
        ));
        assert!(!all_mirrors_returned_empty(
            "OpenStreetMap Overpass fetch failed: all mirrors failed: https://a.invalid: empty Overpass reply; https://b.invalid: network error: timed out"
        ));
        assert!(!all_mirrors_returned_empty("network error: dns failure"));
    }

    #[test]
    fn cached_empty_area_is_covered_and_not_fetched_again() {
        let dir = std::env::temp_dir().join(format!(
            "linux-trainsim-empty-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let tile = Bbox::new(47.0, 8.0, 47.25, 8.25);
        cache_write_at(&dir, "rail", &rail_cache_key(tile), "{\"elements\":[]}");
        let rail = load_cached_rail_at(&dir, tile).expect("empty cached tile is valid data");
        assert!(rail.covers(&tile));
        assert!(rail.ways.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_prune_deletes_oldest_files_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "linux-trainsim-prune-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let old_dir = dir.join("rail");
        std::fs::create_dir_all(&old_dir).unwrap();
        let make = |name: &str, size: usize, secs: u64| {
            let path = old_dir.join(name);
            std::fs::write(&path, vec![b'x'; size]).unwrap();
            let f = std::fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
            path
        };
        let oldest = make("oldest.json", 60, 10);
        let middle = make("middle.json", 30, 20);
        let newest = make("newest.json", 20, 30);
        prune_cache_at(&dir, 60, 10);
        assert!(!oldest.exists(), "oldest file is trimmed first");
        assert!(middle.exists());
        assert!(newest.exists());
        prune_cache_at(&dir, 1000, 1);
        assert!(!middle.exists(), "oldest remaining file is trimmed next");
        assert!(newest.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_area_plans_with_no_network_and_plan_is_cached_on_disk() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "linux-trainsim-fetch-cache-{}-{t}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let from = LatLon::new(56.0, -3.0);
        let to = LatLon::new(56.05, -3.0);
        let tile = Bbox::tile_at(from.lat, from.lon, TILE_DEG);
        let json = r#"{"elements":[
            {"type":"way","id":1,"tags":{"railway":"rail","gauge":"1435","usage":"main"},
             "geometry":[{"lat":56.0,"lon":-3.0},{"lat":56.05,"lon":-3.0}]},
            {"type":"node","id":2,"lat":56.01,"lon":-3.0,"tags":{"railway":"station","name":"Alpha"}}
        ]}"#;
        cache_write_at(&dir, "rail", &rail_cache_key(tile), json);
        let rail = load_cached_rail_at(&dir, tile).expect("cached rail tile loads");
        assert!(!rail.ways.is_empty());
        let plan = crate::openworld::graph::plan_route(&rail, from, to, "Alpha", "Beta")
            .expect("route plans from cached rails with no network");
        assert!(plan.length_km() > 4.0);
        let key = plan_cache_key_tiles(from, to, &[tile]);
        store_cached_plan_at(&dir, &key, &plan);
        let again = load_cached_plan_at(&dir, &key).expect("plan cache reloads from disk");
        assert_eq!(again.length_m, plan.length_m);
        assert_eq!(again.points, plan.points);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_prune_removes_oldest_files_over_the_cap() {
        // Three files: oldest has size 60, newer 30, newest 20.
        let mut files = vec![(10u64, 60u64), (30, 20), (20, 30)];
        // Under both limits: nothing is pruned.
        assert_eq!(files_to_prune(&mut files, 200, 10), 0);
        // Over the byte cap: the oldest file is removed first.
        assert_eq!(files_to_prune(&mut files, 60, 10), 1);
        // Over the file count: the oldest files are removed as well.
        assert_eq!(files_to_prune(&mut files, 1000, 1), 2);
    }
}
