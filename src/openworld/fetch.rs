//! Network fetch and local cache for Open World map data.
//!
//! All HTTP runs on one worker thread, one request at a time. The render
//! thread only sends requests and polls results. Every response is cached
//! under the user's data folder (never in the repository) and reused for the
//! same request. Tests never touch the network: they use fixtures and the
//! pure parse functions here.

use bevy::prelude::Resource;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use crate::openworld::LatLon;
use crate::openworld::data_dir;
use crate::openworld::map_data::{
    Bbox, Place, RailData, RailTags, RailWay, STATION_ON_DEAD_LINE_M, SearchResult, Station,
    TILE_DEG, hangs_only_on_dead_line, is_bridge_tag, is_rail_line_kind, is_tunnel_tag,
    parse_gauge_mm, parse_height_m, parse_maxspeed_kmh, rail_feature_is_live,
};

pub const USER_AGENT: &str =
    "linux-trainsim/0.2.0 (Open World Mode; https://github.com/hop272/linux-trainsim-)";
/// Overpass mirrors in the order they are tried. Measured from this
/// machine: the German mirror answers a small tile in about a second but
/// often says "at capacity" (HTTP 502) on a second request in a row; the
/// Russian mirror answers in about four seconds and is steady; the kumi
/// mirror answers with an HTML page; the French mirror often times out.
pub const OVERPASS_ENDPOINTS: [&str; 4] = [
    "https://overpass-api.de/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
    "https://overpass.openstreetmap.fr/api/interpreter",
];
pub const NOMINATIM_URL: &str = "https://nominatim.openstreetmap.org/search";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchPurpose {
    /// Rail overlay for the visible map.
    Map,
    /// Rail data for the route preview between start and end.
    Preview,
}

#[derive(Debug, Clone)]
pub enum NetJob {
    Rail { bbox: Bbox, purpose: FetchPurpose },
    Search { query: String },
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
}

/// The background fetch worker. Route preview and search jobs go on the
/// high lane and jump ahead of map overlay tiles on the low lane, so the
/// route (and the START DRIVING button) never waits behind map decoration.
#[derive(Resource)]
pub struct NetClient {
    jobs: Sender<NetJob>,
    map_jobs: Sender<NetJob>,
    results: Mutex<Receiver<FetchResult>>,
}

impl NetClient {
    pub fn start() -> Self {
        let (job_tx, job_rx) = channel::<NetJob>();
        let (map_tx, map_rx) = channel::<NetJob>();
        let (res_tx, res_rx) = channel::<FetchResult>();
        std::thread::Builder::new()
            .name("openworld-fetch".to_string())
            .spawn(move || {
                loop {
                    // High lane first (preview, search), then map tiles.
                    let job = match job_rx.try_recv() {
                        Ok(j) => j,
                        Err(_) => match map_rx.recv_timeout(Duration::from_millis(25)) {
                            Ok(j) => j,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        },
                    };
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
                    };
                    if res_tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .expect("openworld fetch thread");
        Self {
            jobs: job_tx,
            map_jobs: map_tx,
            results: Mutex::new(res_rx),
        }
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
fn cache_root() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".cache")
        });
    base.join("linux-trainsim").join("openworld").join("map")
}

pub(crate) fn cache_read(folder: &str, key: &str) -> Option<String> {
    std::fs::read_to_string(cache_root().join(folder).join(format!("{key}.json"))).ok()
}

pub(crate) fn cache_write(folder: &str, key: &str, body: &str) {
    let dir = cache_root().join(folder);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let tmp = dir.join(format!("{key}.json.tmp{}", std::process::id()));
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(format!("{key}.json")));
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

fn fetch_rail(bbox: Bbox, _purpose: FetchPurpose) -> (Result<RailData, String>, bool) {
    // Snap the request outward to the tile grid: the same place always gives
    // the same tile and so the same cache file.
    let tile = bbox.snap_out(TILE_DEG);
    let key = rail_cache_key(tile);
    if let Some(body) = cache_read("rail", &key) {
        match parse_overpass_rail(&body, tile) {
            Ok(mut data) => {
                if !data.ways.is_empty() {
                    data.boxes = vec![tile];
                    super::timing(&format!(
                        "rail cache hit ({}/{} ways)",
                        data.ways.len(),
                        data.stations.len()
                    ));
                    return (Ok(data), true);
                }
            }
            Err(_) => { /* stale cache: fetch again */ }
        }
    }
    let query = rail_query(tile);
    let body = match http_post_overpass(&query) {
        Ok(b) => b,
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

pub(crate) fn http_post_overpass(query: &str) -> Result<String, String> {
    let body = format!("data={}", url_encode(query));
    let mut last_error = String::from("Overpass request failed");
    // Fast failover: one quick try on each mirror in turn, then one short
    // pause and a second try on the first two mirrors only. Each request
    // gives up after 10 s, so a dead mirror costs one timeout and not
    // minutes.
    for round in 0..2 {
        if round == 1 {
            std::thread::sleep(backoff_delay(0) / 2);
        }
        for (attempt, endpoint) in OVERPASS_ENDPOINTS.iter().enumerate() {
            if round == 1 && attempt >= 2 {
                break;
            }
            let started = std::time::Instant::now();
            let result = http_post(endpoint, &body);
            let secs = started.elapsed().as_secs_f32();
            match &result {
                Err((code, message)) => super::timing(&format!(
                    "overpass fail: mirror {} in {:.2} s: {message} (code {code})",
                    attempt + 1,
                    secs
                )),
                Ok(text) => {
                    let valid = serde_json::from_str::<serde_json::Value>(text)
                        .ok()
                        .and_then(|v| v.get("elements").and_then(|e| e.as_array()).cloned())
                        .map(|a| !a.is_empty())
                        .unwrap_or(false);
                    if !valid {
                        super::timing(&format!(
                            "overpass rejected: mirror {} in {:.2} s: not a usable JSON reply ({} bytes)",
                            attempt + 1,
                            secs,
                            text.len()
                        ));
                    }
                }
            }
            if std::env::var_os("OPENWORLD_HTTP_DEBUG").is_some() {
                match &result {
                    Ok(text) => eprintln!(
                        "[http] {endpoint} round {round}: ok, {} bytes, {secs:.1} s",
                        text.len()
                    ),
                    Err((code, message)) => eprintln!(
                        "[http] {endpoint} round {round}: {message} (code {code}), {secs:.1} s"
                    ),
                }
            }
            match result {
                Ok(text) => {
                    // Some public mirrors answer 200 with an HTML error page.
                    // Only a JSON body with `elements` counts as success.
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                        // An empty `elements` list is not a valid answer for
                        // our queries (they always ask for rail ways and
                        // places), so a mirror that sends one is unhealthy:
                        // try the next mirror instead of caching the nothing.
                        let empty = value
                            .get("elements")
                            .and_then(|e| e.as_array())
                            .map(|a| a.is_empty())
                            .unwrap_or(true);
                        if !empty {
                            super::timing(&format!(
                                "overpass ok: mirror {} in {:.2} s, {} bytes",
                                attempt + 1,
                                secs,
                                text.len()
                            ));
                            return Ok(text);
                        }
                        last_error = "empty Overpass reply".to_string();
                    } else {
                        last_error = "reply was not an Overpass JSON result".to_string();
                    }
                }
                Err((code, message)) => {
                    last_error = message;
                    // Do not retry other errors (bad request, not found).
                    let retryable =
                        code == 0 || code == 429 || code == 502 || code == 504 || code == 503;
                    if !retryable {
                        return Err(format!("OpenStreetMap Overpass fetch failed: {last_error}"));
                    }
                }
            }
        }
    }
    Err(format!("OpenStreetMap Overpass fetch failed: {last_error}"))
}

/// Backoff before the next attempt: 2 s, then 5 s.
pub fn backoff_delay(attempt: usize) -> Duration {
    Duration::from_secs(match attempt {
        0 => 2,
        _ => 5,
    })
}

fn http_post(url: &str, body: &str) -> Result<String, (u16, String)> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout(Duration::from_secs(10))
        .user_agent(USER_AGENT)
        .build();
    match agent
        .post(url)
        .set("Accept", "application/json")
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(body)
    {
        Ok(resp) => {
            // `into_string` refuses replies over 10 MB; a full corridor
            // reply is larger, so read with an explicit cap.
            let mut text = String::new();
            resp.into_reader()
                .take(128 * 1024 * 1024)
                .read_to_string(&mut text)
                .map_err(|e| (0u16, format!("read error: {e}")))?;
            Ok(text)
        }
        Err(ureq::Error::Status(code, _)) => Err((code, format!("HTTP {code}"))),
        Err(ureq::Error::Transport(t)) => Err((0, format!("network error: {t}"))),
    }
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
            let Some(geometry) = el.get("geometry").and_then(|g| g.as_array()) else {
                continue;
            };
            let mut points = Vec::with_capacity(geometry.len());
            for p in geometry {
                if let (Some(lat), Some(lon)) = (
                    p.get("lat").and_then(|v| v.as_f64()),
                    p.get("lon").and_then(|v| v.as_f64()),
                ) {
                    points.push(LatLon::new(lat, lon));
                }
            }
            if points.len() < 2 {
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
        out.push(SearchResult {
            name,
            display_name,
            pos: LatLon::new(lat, lon),
            kind,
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
        let json = r#"[{"lat":"56.1195","lon":"-3.9355","display_name":"Stirling, Scotland, United Kingdom","name":"Stirling","type":"town"}]"#;
        let results = parse_nominatim(json).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "Stirling");
        assert!((results[0].pos.lat - 56.1195).abs() < 1e-6);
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
}
