//! OS Open Zoomstack data: download button state, zip unpack, read-only
//! GeoPackage reader and helpers that feed the OS rail, station, road and
//! contour data into the Open World builder.
//!
//! The big file is never stored in the repository; `localdata/` is ignored.
//! When the file is missing every helper returns no data and Open World
//! works from OpenStreetMap alone.

use bevy::prelude::Resource;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use super::corridor::{CorridorData, Road, RoadKind, Water, WaterKind};
use super::map_data::{Bbox, RailTags, RailWay, Station};
use super::{LatLon, data_dir};

/// Credit line shown wherever OS data is used.
pub const OS_CREDIT: &str = "Contains OS data © Crown copyright and database right";

/// The exact OS Open Zoomstack download link.
pub const OS_DOWNLOAD_URL: &str = "https://api.os.uk/downloads/v1/products/OpenZoomstack/downloads?area=GB&format=GeoPackage&redirect";

/// Logical layers read from the GeoPackage and the table names used by
/// the OS Open Zoomstack GeoPackage schema (lowercase snake_case). The
/// older vector-tile names are also accepted. Table name matching ignores
/// case, spaces and underscores. Roads and buildings can span several
/// tables, and all matching tables are read together.
pub const OS_LAYER_TABLES: [(&str, &[&str]); 7] = [
    ("Rail", &["Rail", "rail"]),
    (
        "Railway Stations",
        &["Railway Stations", "railway_stations"],
    ),
    (
        "Roads",
        &["Roads", "roads_local", "roads_regional", "roads_national"],
    ),
    (
        "Building",
        &["Building", "local_buildings", "district_buildings"],
    ),
    ("Woodland", &["Woodland", "woodland"]),
    ("Contours", &["Contours", "contours"]),
    ("Surface Water", &["Surface Water", "surfacewater"]),
];

/// Table names that must exist for a file to count as an OS Open Zoomstack
/// GeoPackage: rail, railway stations and at least one roads table.
const OS_REQUIRED_TABLES: [&[&str]; 3] = [
    OS_LAYER_TABLES[0].1,
    OS_LAYER_TABLES[1].1,
    OS_LAYER_TABLES[2].1,
];

/// Normalise a table name by ignoring case, spaces and underscores.
fn normalize_layer_name(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

// --- Paths ------------------------------------------------------------------

/// The repository root when the program is run from the repository.
pub fn repo_root_from(cwd: &Path) -> Option<PathBuf> {
    if cwd.join("Cargo.toml").is_file() && cwd.join("src").is_dir() {
        Some(cwd.to_path_buf())
    } else {
        None
    }
}

/// Data folder: `localdata/os` under the repository when run from it,
/// otherwise under the user data folder.
pub fn os_data_dir_from(cwd: &Path, user_data: &Path) -> PathBuf {
    match repo_root_from(cwd) {
        Some(root) => root.join("localdata").join("os"),
        None => user_data.join("localdata").join("os"),
    }
}

pub fn os_data_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    os_data_dir_from(&cwd, &data_dir())
}

pub fn os_zip_path_in(dir: &Path) -> PathBuf {
    dir.join("zoomstack.zip")
}

pub fn os_part_path_in(dir: &Path) -> PathBuf {
    dir.join("zoomstack.zip.part")
}

pub fn os_zip_path() -> PathBuf {
    os_zip_path_in(&os_data_dir())
}

pub fn os_part_path() -> PathBuf {
    os_part_path_in(&os_data_dir())
}

/// True when a real OS Open Zoomstack GeoPackage is found in the data folder.
pub fn os_data_present() -> bool {
    find_os_gpkg().is_some()
}

/// Every `.gpkg` file under `dir`, including subfolders, in stable sorted
/// order. The file name and the folder depth do not matter.
fn gpkg_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_gpkg_files(dir, &mut out);
    out.sort();
    out
}

fn collect_gpkg_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_gpkg_files(&path, out);
        } else if file_type.is_file() {
            let is_gpkg = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("gpkg"))
                .unwrap_or(false);
            if is_gpkg {
                out.push(path);
            }
        }
    }
}

/// True when `path` opens read-only as a SQLite GeoPackage with the
/// Zoomstack tables (old or real names).
fn is_zoomstack_gpkg(path: &Path) -> bool {
    match OsStore::open(path) {
        Ok(store) => {
            let tables: Vec<String> = store
                .all_tables()
                .iter()
                .map(|name| normalize_layer_name(name))
                .collect();
            OS_REQUIRED_TABLES.iter().all(|aliases| {
                aliases.iter().any(|alias| {
                    let normalized = normalize_layer_name(alias);
                    tables.iter().any(|table| table == &normalized)
                })
            })
        }
        Err(_) => false,
    }
}

/// Find the first real OS Open Zoomstack GeoPackage in `dir` and its
/// subfolders. Files are tried in stable sorted order.
pub fn find_os_gpkg_in(dir: &Path) -> Option<PathBuf> {
    gpkg_files_in(dir)
        .into_iter()
        .find(|path| is_zoomstack_gpkg(path))
}

/// Find the installed OS Open Zoomstack GeoPackage in the data folder.
pub fn find_os_gpkg() -> Option<PathBuf> {
    find_os_gpkg_in(&os_data_dir())
}

/// Put a zip entry name under `dir`, keeping its subfolders. Returns None
/// for names that would leave `dir` or point at an empty path.
fn safe_unpack_path(dir: &Path, entry_name: &str) -> Option<PathBuf> {
    let normalized = entry_name.replace('\\', "/");
    let mut rel = PathBuf::new();
    for part in Path::new(&normalized).components() {
        match part {
            Component::Normal(p) => rel.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if rel.as_os_str().is_empty() {
        None
    } else {
        Some(dir.join(rel))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1.0e9 {
        format!("{:.2} GB", b / 1.0e9)
    } else if b >= 1.0e6 {
        format!("{:.1} MB", b / 1.0e6)
    } else if b >= 1.0e3 {
        format!("{:.1} KB", b / 1.0e3)
    } else {
        format!("{bytes} B")
    }
}

// --- Download and unpack state ---------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum OsPhase {
    Idle,
    Probing,
    /// Size is known and the user has not yet agreed to start.
    Confirm {
        total: u64,
        existing: u64,
    },
    Downloading,
    Stopped,
    Unpacking,
    Done {
        path: String,
    },
    Failed {
        message: String,
        can_resume: bool,
    },
}

#[derive(Debug, Clone)]
pub struct OsStatus {
    pub phase: OsPhase,
    pub total: u64,
    pub done: u64,
    /// Bytes per second.
    pub speed: f64,
    pub message: String,
}

impl Default for OsStatus {
    fn default() -> Self {
        Self {
            phase: OsPhase::Idle,
            total: 0,
            done: 0,
            speed: 0.0,
            message: String::new(),
        }
    }
}

struct OsShared {
    status: Mutex<OsStatus>,
    revision: Mutex<u64>,
    stop: AtomicBool,
    confirm: (Mutex<Option<bool>>, Condvar),
    busy: AtomicBool,
}

impl OsShared {
    fn new() -> Self {
        Self {
            status: Mutex::new(OsStatus::default()),
            revision: Mutex::new(0),
            stop: AtomicBool::new(false),
            confirm: (Mutex::new(None), Condvar::new()),
            busy: AtomicBool::new(false),
        }
    }

    fn update(&self, status: OsStatus) {
        if let Ok(mut s) = self.status.lock() {
            *s = status;
        }
        if let Ok(mut r) = self.revision.lock() {
            *r += 1;
        }
    }

    fn set_progress(&self, phase: OsPhase, total: u64, done: u64, speed: f64) {
        if let Ok(mut s) = self.status.lock() {
            s.phase = phase;
            s.total = total;
            s.done = done;
            s.speed = speed;
            if let Ok(mut r) = self.revision.lock() {
                *r += 1;
            }
        }
    }
}

/// Bevy resource and handle for the OS Download button.
#[derive(Resource, Clone)]
pub struct OsDownload {
    shared: Arc<OsShared>,
    seen_revision: u64,
    last_revision: u64,
}

impl Default for OsDownload {
    fn default() -> Self {
        Self::new()
    }
}

impl OsDownload {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(OsShared::new()),
            seen_revision: 0,
            last_revision: 0,
        }
    }

    /// Current state for the Options screen.
    pub fn status(&self) -> OsStatus {
        self.shared
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// True when the state changed since the last call. The menu uses it to
    /// rebuild the Options screen buttons.
    pub fn poll_changed(&mut self) -> bool {
        let current = *self
            .shared
            .revision
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let changed = current != self.last_revision;
        self.last_revision = current;
        let _ = &mut self.seen_revision;
        changed
    }

    /// Check the size on the server and ask before the download starts.
    pub fn start(&self) {
        if self.shared.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.stop.store(false, Ordering::SeqCst);
        if let Ok(mut c) = self.shared.confirm.0.lock() {
            *c = None;
        }
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let result = download_worker(&shared, false);
            if let Err(message) = result {
                let can_resume = os_part_path()
                    .metadata()
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
                shared.update(OsStatus {
                    phase: OsPhase::Failed {
                        message,
                        can_resume,
                    },
                    ..Default::default()
                });
            }
            shared.busy.store(false, Ordering::SeqCst);
        });
    }

    /// The user agreed to the shown size; begin or continue the download.
    pub fn confirm(&self) {
        if let Ok(mut c) = self.shared.confirm.0.lock() {
            *c = Some(true);
        }
        self.shared.confirm.1.notify_all();
    }

    /// The user said no before the download began.
    pub fn cancel(&self) {
        if let Ok(mut c) = self.shared.confirm.0.lock() {
            *c = Some(false);
        }
        self.shared.confirm.1.notify_all();
    }

    /// Stop a running download. The partial file stays for Resume.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }

    /// Continue from the partial file or restart after a failed check.
    pub fn resume(&self) {
        if self.shared.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.stop.store(false, Ordering::SeqCst);
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let result = download_worker(&shared, true);
            if let Err(message) = result {
                let can_resume = os_part_path()
                    .metadata()
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
                shared.update(OsStatus {
                    phase: OsPhase::Failed {
                        message,
                        can_resume,
                    },
                    ..Default::default()
                });
            }
            shared.busy.store(false, Ordering::SeqCst);
        });
    }
}

/// Text for the OS maps data row in Options, with the size before download,
/// progress, speed, remaining size, errors and the credit line.
impl OsDownload {
    pub fn status_text(&self) -> String {
        let s = self.status();
        let dir = os_data_dir();
        let pct = if s.total > 0 {
            (s.done.min(s.total) as f64 / s.total as f64 * 100.0) as u32
        } else {
            0
        };
        let mut text = match &s.phase {
            OsPhase::Idle => idle_status_text_in(&dir),
            OsPhase::Probing => "Checking the OS maps download size...".to_string(),
            OsPhase::Confirm { total, existing } => {
                let more = if *existing > 0 {
                    format!(
                        " {} is already downloaded and will be kept.",
                        format_bytes(*existing)
                    )
                } else {
                    String::new()
                };
                format!(
                    "Download OS Open Zoomstack data? Size: {}. It unpacks to about 12 GB, to {}.{more} Click Yes, download to agree, or Cancel.",
                    format_bytes(*total),
                    dir.display()
                )
            }
            OsPhase::Downloading => format!(
                "Downloading OS maps data: {pct}% · {} of {} · {}/s · {} left. Click Stop to keep the part and resume later.",
                format_bytes(s.done),
                format_bytes(s.total),
                format_bytes(s.speed.max(0.0) as u64),
                format_bytes(s.total.saturating_sub(s.done))
            ),
            OsPhase::Unpacking => format!(
                "Unpacking OS maps data: {pct}% · {} of {} · {}/s · {} left.",
                format_bytes(s.done),
                format_bytes(s.total),
                format_bytes(s.speed.max(0.0) as u64),
                format_bytes(s.total.saturating_sub(s.done))
            ),
            OsPhase::Stopped => format!("{} {OS_CREDIT}", s.message),
            OsPhase::Done { .. } => format!("{} {OS_CREDIT}", s.message),
            OsPhase::Failed { message, .. } => message.clone(),
        };
        text
    }
}

/// Text for the OS maps data row while no download is in progress.
fn idle_status_text_in(dir: &Path) -> String {
    if let Some(path) = find_os_gpkg_in(dir) {
        format!(
            "OS maps data is ready at {}. The sim will use it. {OS_CREDIT}",
            path.display()
        )
    } else {
        let part = os_part_path_in(dir);
        if part.is_file() {
            format!(
                "OS maps data: no OS GeoPackage was found in the folder {}. A partial download ({}) is kept at {}. Click Download OS maps data to check its size and continue.",
                dir.display(),
                format_bytes(fs::metadata(&part).map(|m| m.len()).unwrap_or(0)),
                part.display()
            )
        } else {
            format!(
                "OS maps data: no OS GeoPackage was found in the folder {}. The sim will use OpenStreetMap only. Click Download OS maps data to check its size.",
                dir.display()
            )
        }
    }
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(12)
        .timeout_connect(Duration::from_secs(30))
        .build()
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse::<u64>().ok()
}

/// Ask the server for the archive size without downloading it.
fn probe_size(agent: &ureq::Agent) -> Result<u64, String> {
    if let Ok(resp) = agent.head(OS_DOWNLOAD_URL).call() {
        if let Some(n) = resp
            .header("content-length")
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            if n > 0 {
                return Ok(n);
            }
        }
    }
    // Some redirects answer HEAD without a length. Ask for one byte then.
    match agent.get(OS_DOWNLOAD_URL).set("Range", "bytes=0-0").call() {
        Ok(resp) => {
            if let Some(n) = resp
                .header("content-range")
                .and_then(parse_content_range_total)
            {
                return Ok(n);
            }
            if let Some(n) = resp
                .header("content-length")
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                if n > 1 {
                    return Ok(n);
                }
            }
            Err("the OS server did not give a file size".to_string())
        }
        Err(e) => Err(format!(
            "could not reach the OS server: {}",
            describe_http_error(&e)
        )),
    }
}

fn describe_http_error(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, _) => format!("HTTP error {code}"),
        ureq::Error::Transport(t) => t.to_string(),
    }
}

fn wait_for_confirm(shared: &OsShared) -> bool {
    let (lock, cvar) = &shared.confirm;
    let Ok(mut answer) = lock.lock() else {
        return false;
    };
    while answer.is_none() {
        match cvar.wait(answer) {
            Ok(guard) => answer = guard,
            Err(_) => return false,
        }
    }
    *answer == Some(true)
}

fn download_worker(shared: &OsShared, skip_probe: bool) -> Result<(), String> {
    let dir = os_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let part = os_part_path();
    let zip_path = os_zip_path();
    let agent = http_agent();

    let mut total = 0u64;
    let mut existing = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let mut have_zip = false;
    if skip_probe {
        // Resume from a partial file, or unpack a complete zip left after a
        // failed unpack without downloading it again.
        if existing == 0 {
            if let Ok(meta) = fs::metadata(&zip_path) {
                if meta.is_file() && meta.len() > 0 {
                    total = meta.len();
                    existing = total;
                    have_zip = true;
                }
            }
        }
    }
    if !have_zip && (existing == 0 || total == 0) {
        shared.update(OsStatus {
            phase: OsPhase::Probing,
            message: "Checking the OS maps download size...".to_string(),
            ..Default::default()
        });
        total = probe_size(&agent)?;
        existing = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    }
    if existing > total && !have_zip {
        let _ = fs::remove_file(&part);
        existing = 0;
    }
    if !skip_probe {
        shared.update(OsStatus {
            phase: OsPhase::Confirm { total, existing },
            total,
            done: existing,
            message: format!(
                "Download OS Open Zoomstack data? Size: {}. It unpacks to about 12 GB. The file goes to {}.",
                format_bytes(total),
                dir.display()
            ),
            ..Default::default()
        });
        if !wait_for_confirm(shared) {
            shared.update(OsStatus {
                phase: OsPhase::Idle,
                message: "Download cancelled. Nothing was downloaded.".to_string(),
                ..Default::default()
            });
            return Ok(());
        }
    }

    // If the complete zip is already here, skip the download.
    if existing < total {
        let mut request = agent.get(OS_DOWNLOAD_URL);
        if existing > 0 {
            request = request.set("Range", &format!("bytes={existing}-"));
        }
        let resp = match request.call() {
            Ok(resp) => resp,
            Err(e) => {
                return Err(format!(
                    "Download failed: {}. Partial file kept ({}) - click Resume to continue.",
                    describe_http_error(&e),
                    format_bytes(existing)
                ));
            }
        };
        let status = resp.status();
        let mut done = existing;
        let mut file = if status == 206 && existing > 0 {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part)
                .map_err(|e| format!("cannot open partial file: {e}"))?
        } else {
            if let Some(n) = resp
                .header("content-range")
                .and_then(parse_content_range_total)
            {
                total = n;
            } else if let Some(n) = resp
                .header("content-length")
                .and_then(|v| v.trim().parse::<u64>().ok())
            {
                if n > 0 {
                    total = n;
                }
            }
            done = 0;
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part)
                .map_err(|e| format!("cannot create download file: {e}"))?
        };
        shared.update(OsStatus {
            phase: OsPhase::Downloading,
            total,
            done,
            speed: 0.0,
            message: format!("Downloading OS maps data... {}", format_bytes(done)),
        });
        let mut reader = resp.into_reader();
        let mut buf = vec![0u8; 128 * 1024];
        let started = Instant::now();
        let start_done = done;
        let mut last_log = Instant::now();
        let mut last_bytes = done;
        let mut speed = 0.0f64;
        loop {
            if shared.stop.load(Ordering::SeqCst) {
                let _ = file.flush();
                drop(file);
                shared.update(OsStatus {
                    phase: OsPhase::Stopped,
                    total,
                    done,
                    speed,
                    message: format!(
                        "Download stopped. Partial file kept ({}) - click Resume to continue.",
                        format_bytes(done)
                    ),
                });
                return Ok(());
            }
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = file.flush();
                    drop(file);
                    return Err(format!(
                        "Download failed: {e}. Partial file kept ({}) - click Resume to continue.",
                        format_bytes(done)
                    ));
                }
            };
            if let Err(e) = file.write_all(&buf[..n]) {
                let _ = file.flush();
                drop(file);
                return Err(format!(
                    "Cannot write the partial file: {e}. Partial file kept ({}) - click Resume to continue.",
                    format_bytes(done)
                ));
            }
            done += n as u64;
            if last_log.elapsed() >= Duration::from_millis(250) {
                let dt = last_log.elapsed().as_secs_f64().max(1e-6);
                let instant_speed = (done - last_bytes) as f64 / dt;
                speed = if speed <= 0.0 {
                    instant_speed
                } else {
                    speed * 0.65 + instant_speed * 0.35
                };
                last_log = Instant::now();
                last_bytes = done;
                shared.set_progress(OsPhase::Downloading, total, done, speed);
            }
        }
        let _ = file.flush();
        drop(file);
        let elapsed = started.elapsed().as_secs_f64().max(1e-6);
        speed = (done.saturating_sub(start_done)) as f64 / elapsed;
        if total > 0 && done < total {
            shared.update(OsStatus {
                phase: OsPhase::Stopped,
                total,
                done,
                speed,
                message: format!(
                    "Download ended early. Partial file kept ({}) - click Resume to continue.",
                    format_bytes(done)
                ),
            });
            return Ok(());
        }
    }

    // A zip always starts with a PK signature. Say so plainly when it does
    // not, before any unpack attempt.
    let source = if have_zip {
        zip_path.clone()
    } else {
        part.clone()
    };
    let head = {
        let mut f = File::open(&source).map_err(|e| format!("cannot open download: {e}"))?;
        let mut head = [0u8; 4];
        let n = f.read(&mut head).unwrap_or(0);
        head[..n].to_vec()
    };
    let looks_zip = head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06");
    let archive = if looks_zip {
        ZipArchive::new(File::open(&source).map_err(|e| format!("cannot open download: {e}"))?)
    } else {
        Err(zip::result::ZipError::InvalidArchive(
            std::borrow::Cow::Borrowed("not a zip file"),
        ))
    };
    let mut archive = match archive {
        Ok(a) => a,
        Err(_) => {
            let _ = fs::remove_file(&source);
            return Err(
                "The downloaded file is not a zip archive. It was not unpacked. Click Download OS maps data to try again."
                    .to_string(),
            );
        }
    };
    if !have_zip {
        let _ = fs::rename(&part, &zip_path);
    }
    let mut gpkg_index = None;
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        if let Ok(name) = entry.name() {
            if name.to_ascii_lowercase().ends_with(".gpkg") {
                gpkg_index = Some(i);
                break;
            }
        }
    }
    let Some(gpkg_index) = gpkg_index else {
        let _ = fs::remove_file(&zip_path);
        return Err(
            "The downloaded zip has no .gpkg file inside. It was not unpacked. Click Download OS maps data to try again."
                .to_string(),
        );
    };
    let entry = archive
        .by_index(gpkg_index)
        .map_err(|e| format!("cannot read the zip archive: {e}"))?;
    let total = entry.size();
    let entry_name = entry.name().unwrap_or_default().to_string();
    // Keep the name and subfolders from the zip. The scan finds it later.
    let target = safe_unpack_path(&dir, &entry_name).unwrap_or_else(|| dir.join("zoomstack.gpkg"));
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let tmp = target.with_extension("gpkg.part");
    let out = File::create(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let mut out = BufWriter::new(out);
    let mut reader = ProgressReader {
        inner: entry,
        shared,
        total,
        done: 0,
        started: Instant::now(),
        last: Instant::now(),
        speed: 0.0,
    };
    shared.update(OsStatus {
        phase: OsPhase::Unpacking,
        total,
        done: 0,
        speed: 0.0,
        message: "Unpacking OS maps data...".to_string(),
    });
    let copy_result = std::io::copy(&mut reader, &mut out);
    let _ = out.flush();
    drop(out);
    if let Err(e) = copy_result {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "Unpacking failed: {e}. The downloaded zip is kept at {} - click Resume to unpack it again.",
            zip_path.display()
        ));
    }
    // The unpacked file must open as an OS Open Zoomstack GeoPackage.
    if !is_zoomstack_gpkg(&tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(
            "The file inside the zip is not an OS Open Zoomstack GeoPackage. It was not installed."
                .to_string(),
        );
    }
    fs::rename(&tmp, &target).map_err(|e| format!("cannot move the GeoPackage into place: {e}"))?;
    let _ = fs::remove_file(&zip_path);
    // Find the installed file the same way as the Options screen: scan the
    // folder and subfolders for a real Zoomstack GeoPackage.
    let installed = find_os_gpkg_in(&dir).unwrap_or(target);
    shared.update(OsStatus {
        phase: OsPhase::Done {
            path: installed.display().to_string(),
        },
        total,
        done: total,
        speed: reader.speed,
        message: format!(
            "OS maps data is ready at {}. The sim will use it. {OS_CREDIT}",
            installed.display()
        ),
    });
    Ok(())
}

struct ProgressReader<'a, R: Read> {
    inner: R,
    shared: &'a OsShared,
    total: u64,
    done: u64,
    started: Instant,
    last: Instant,
    speed: f64,
}

impl<R: Read> Read for ProgressReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if self.last.elapsed() >= Duration::from_millis(250) {
            let dt = self.last.elapsed().as_secs_f64().max(1e-6);
            let instant = (self.done as f64) / self.started.elapsed().as_secs_f64().max(1e-6);
            self.speed = if self.speed <= 0.0 {
                instant
            } else {
                self.speed * 0.65 + instant * 0.35
            };
            let _ = dt;
            self.last = Instant::now();
            self.shared
                .set_progress(OsPhase::Unpacking, self.total, self.done, self.speed);
        }
        Ok(n)
    }
}

// --- Coordinate transforms -------------------------------------------------

const AIRY_A: f64 = 6_377_563.396;
const AIRY_B: f64 = 6_356_256.909;
const WGS_A: f64 = 6_378_137.0;
const WGS_F: f64 = 1.0 / 298.257223563;

/// British National Grid (EPSG:27700) easting/northing to WGS84.
pub fn osgb36_to_wgs84(easting: f64, northing: f64) -> (f64, f64) {
    let a = AIRY_A;
    let b = AIRY_B;
    let e2 = (a * a - b * b) / (a * a);
    let n = (a - b) / (a + b);
    let f0 = 0.9996012717;
    let lat0 = 49.0f64.to_radians();
    let lon0 = (-2.0f64).to_radians();
    let n0 = -100_000.0;
    let e0 = 400_000.0;
    let m = |lat: f64| -> f64 {
        let d = lat - lat0;
        b * f0
            * ((1.0 + n + 1.25 * n * n + 1.25 * n * n * n) * d
                - (3.0 * n + 3.0 * n * n + 2.625 * n * n * n) * d.sin() * (lat + lat0).cos()
                + (1.875 * n * n + 1.875 * n * n * n)
                    * (2.0 * d).sin()
                    * (2.0 * (lat + lat0)).cos()
                - (35.0 / 24.0) * n * n * n * (3.0 * d).sin() * (3.0 * (lat + lat0)).cos())
    };
    let mut lat = (northing - n0) / (a * f0) + lat0;
    let mut guard = 0;
    loop {
        let dm = northing - n0 - m(lat);
        lat += dm / (a * f0);
        guard += 1;
        if dm.abs() < 1e-7 || guard > 20 {
            break;
        }
    }
    let sin = lat.sin();
    let cos = lat.cos();
    let tan = lat.tan();
    let nu = a * f0 / (1.0 - e2 * sin * sin).sqrt();
    let rho = a * f0 * (1.0 - e2) / (1.0 - e2 * sin * sin).powf(1.5);
    let eta2 = nu / rho - 1.0;
    let sec = 1.0 / cos;
    let vii = tan / (2.0 * rho * nu);
    let viii =
        tan / (24.0 * rho * nu.powi(3)) * (5.0 + 3.0 * tan * tan + eta2 - 9.0 * tan * tan * eta2);
    let ix = tan / (720.0 * rho * nu.powi(5)) * (61.0 + 90.0 * tan * tan + 45.0 * tan.powi(4));
    let x = sec / nu;
    let xi = sec / (6.0 * nu.powi(3)) * (nu / rho + 2.0 * tan * tan);
    let xii = sec / (120.0 * nu.powi(5)) * (5.0 + 28.0 * tan * tan + 24.0 * tan.powi(4));
    let xiia = sec / (5040.0 * nu.powi(7))
        * (61.0 + 662.0 * tan * tan + 1320.0 * tan.powi(4) + 720.0 * tan.powi(6));
    let de = easting - e0;
    lat = lat - vii * de * de + viii * de.powi(4) - ix * de.powi(6);
    let lon = lon0 + x * de - xi * de.powi(3) + xii * de.powi(5) - xiia * de.powi(7);

    // Helmert shift OSGB36 to WGS84 (7 parameters).
    let (x1, y1, z1) = geodetic_to_ecef(lat, lon, a, e2);
    let tx = 446.448;
    let ty = -125.157;
    let tz = 542.060;
    let s = 20.4894e-6;
    let rx = 0.1502f64.to_radians() / 3600.0;
    let ry = 0.2470f64.to_radians() / 3600.0;
    let rz = 0.8421f64.to_radians() / 3600.0;
    let x2 = tx + (1.0 + s) * (x1 - rz * y1 + ry * z1);
    let y2 = ty + (1.0 + s) * (rz * x1 + y1 - rx * z1);
    let z2 = tz + (1.0 + s) * (-ry * x1 + rx * y1 + z1);
    let wgs_e2 = WGS_F * (2.0 - WGS_F);
    let (lat_w, lon_w) = ecef_to_geodetic(x2, y2, z2, WGS_A, wgs_e2);
    (lat_w.to_degrees(), lon_w.to_degrees())
}

/// WGS84 to British National Grid easting/northing.
pub fn wgs84_to_osgb36(lat_deg: f64, lon_deg: f64) -> (f64, f64) {
    let wgs_e2 = WGS_F * (2.0 - WGS_F);
    let lat = lat_deg.to_radians();
    let lon = lon_deg.to_radians();
    let (x1, y1, z1) = geodetic_to_ecef(lat, lon, WGS_A, wgs_e2);
    let tx = -446.448;
    let ty = 125.157;
    let tz = -542.060;
    let s = -20.4894e-6;
    let rx = -0.1502f64.to_radians() / 3600.0;
    let ry = -0.2470f64.to_radians() / 3600.0;
    let rz = -0.8421f64.to_radians() / 3600.0;
    let x2 = tx + (1.0 + s) * (x1 - rz * y1 + ry * z1);
    let y2 = ty + (1.0 + s) * (rz * x1 + y1 - rx * z1);
    let z2 = tz + (1.0 + s) * (-ry * x1 + rx * y1 + z1);
    let a = AIRY_A;
    let b = AIRY_B;
    let e2 = (a * a - b * b) / (a * a);
    let (lat, lon) = ecef_to_geodetic(x2, y2, z2, a, e2);
    let n = (a - b) / (a + b);
    let f0 = 0.9996012717;
    let lat0 = 49.0f64.to_radians();
    let lon0 = (-2.0f64).to_radians();
    let sin = lat.sin();
    let cos = lat.cos();
    let tan = lat.tan();
    let nu = a * f0 / (1.0 - e2 * sin * sin).sqrt();
    let rho = a * f0 * (1.0 - e2) / (1.0 - e2 * sin * sin).powf(1.5);
    let eta2 = nu / rho - 1.0;
    let d = lat - lat0;
    let m = b
        * f0
        * ((1.0 + n + 1.25 * n * n + 1.25 * n * n * n) * d
            - (3.0 * n + 3.0 * n * n + 2.625 * n * n * n) * d.sin() * (lat + lat0).cos()
            + (1.875 * n * n + 1.875 * n * n * n) * (2.0 * d).sin() * (2.0 * (lat + lat0)).cos()
            - (35.0 / 24.0) * n * n * n * (3.0 * d).sin() * (3.0 * (lat + lat0)).cos());
    let i = m + -100_000.0;
    let ii = nu / 2.0 * sin * cos;
    let iii = nu / 24.0 * sin * cos.powi(3) * (5.0 - tan * tan + 9.0 * eta2);
    let iiia = nu / 720.0 * sin * cos.powi(5) * (61.0 - 58.0 * tan * tan + tan.powi(4));
    let iv = nu * cos;
    let v = nu / 6.0 * cos.powi(3) * (nu / rho - tan * tan);
    let vi = nu / 120.0
        * cos.powi(5)
        * (5.0 - 18.0 * tan * tan + tan.powi(4) + 14.0 * eta2 - 58.0 * tan * tan * eta2);
    let dl = lon - lon0;
    let northing = i + ii * dl * dl + iii * dl.powi(4) + iiia * dl.powi(6);
    let easting = 400_000.0 + iv * dl + v * dl.powi(3) + vi * dl.powi(5);
    (easting, northing)
}

fn geodetic_to_ecef(lat: f64, lon: f64, a: f64, e2: f64) -> (f64, f64, f64) {
    let sin = lat.sin();
    let cos = lat.cos();
    let nu = a / (1.0 - e2 * sin * sin).sqrt();
    (
        nu * cos * lon.cos(),
        nu * cos * lon.sin(),
        nu * (1.0 - e2) * sin,
    )
}

fn ecef_to_geodetic(x: f64, y: f64, z: f64, a: f64, e2: f64) -> (f64, f64) {
    let p = (x * x + y * y).sqrt();
    let mut lat = (z / p).atan2(1.0 - e2);
    for _ in 0..8 {
        let sin = lat.sin();
        let nu = a / (1.0 - e2 * sin * sin).sqrt();
        lat = (z + e2 * nu * sin).atan2(p);
    }
    (lat, y.atan2(x))
}

fn transform_point(srs: i64, x: f64, y: f64) -> Result<LatLon, String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("bad coordinate".to_string());
    }
    match srs {
        4326 => Ok(LatLon::new(y, x)),
        27700 => {
            let (lat, lon) = osgb36_to_wgs84(x, y);
            Ok(LatLon::new(lat, lon))
        }
        3857 => {
            let lon = x / 6_378_137.0f64.to_radians();
            let lat = 2.0 * (y / 6_378_137.0).exp().atan() - std::f64::consts::FRAC_PI_2;
            Ok(LatLon::new(lat, lon))
        }
        other => Err(format!("unsupported coordinate system EPSG:{other}")),
    }
}

// --- GeoPackage reading ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsLine {
    pub points: Vec<LatLon>,
    pub name: String,
    pub class: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsStation {
    pub name: String,
    pub pos: LatLon,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsContour {
    pub height_m: f32,
    pub points: Vec<LatLon>,
}

/// OS features that fall inside the corridor box.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OsCorridor {
    pub rail: Vec<OsLine>,
    pub stations: Vec<OsStation>,
    pub roads: Vec<OsLine>,
    pub contours: Vec<OsContour>,
    pub buildings: Vec<OsLine>,
    pub woodland: Vec<OsLine>,
    pub surface_water: Vec<OsLine>,
}

impl OsCorridor {
    pub fn summary(&self) -> String {
        format!(
            "{} OS rail line(s), {} OS station(s), {} OS road(s), {} OS contour(s), {} OS building(s), {} OS woodland area(s), {} OS water area(s)",
            self.rail.len(),
            self.stations.len(),
            self.roads.len(),
            self.contours.len(),
            self.buildings.len(),
            self.woodland.len(),
            self.surface_water.len()
        )
    }

    /// Stable, general station list for the corridor.
    pub fn station_list(&self) -> Vec<Station> {
        self.stations
            .iter()
            .map(|s| Station {
                name: s.name.clone(),
                pos: s.pos,
                kind: "station".to_string(),
            })
            .collect()
    }

    /// Stable, general rail ways for the corridor and the map overlay.
    pub fn rail_ways(&self) -> Vec<RailWay> {
        self.rail
            .iter()
            .enumerate()
            .filter(|(_, line)| line.points.len() >= 2)
            .map(|(i, line)| RailWay {
                points: line.points.clone(),
                tags: RailTags {
                    railway: "rail".to_string(),
                    name: line.name.clone(),
                    tracks: None,
                    electrified: String::new(),
                    maxspeed_kmh: None,
                    usage: String::new(),
                    service: String::new(),
                    bridge: false,
                    tunnel: false,
                    cutting: false,
                    embankment: false,
                    gauge_mm: None,
                    gauge_odd: false,
                    height_m: None,
                    layer: 0,
                    way_id: -(i as i64 + 1),
                },
            })
            .collect()
    }

    /// OS roads with general road classes and widths.
    pub fn road_list(&self) -> Vec<Road> {
        self.roads
            .iter()
            .enumerate()
            .filter(|(_, r)| r.points.len() >= 2)
            .map(|(i, line)| Road {
                id: -(i as i64 + 1),
                points: line.points.clone(),
                kind: road_kind_from_class(&line.class),
                name: line.name.clone(),
                bridge: false,
                tunnel: false,
                cutting: false,
                embankment: false,
                layer: 0,
                height_m: None,
                width_m: None,
                lanes: None,
                oneway: false,
                oneway_reverse: false,
                maxspeed_kmh: None,
                sidewalk: Default::default(),
                surface: String::new(),
            })
            .collect()
    }

    /// Blend a DEM height toward the nearest OS contour height, so contours
    /// steady the profile. Returns None when no contour is close.
    pub fn steady_height(&self, p: LatLon, dem_m: f32) -> Option<f32> {
        let mut best = (f64::INFINITY, 0.0f32);
        for c in &self.contours {
            let d = distance_to_polyline_m(p, &c.points);
            if d < best.0 {
                best = (d, c.height_m);
            }
        }
        let (dist, h) = best;
        if !dist.is_finite() || dist > 250.0 {
            return None;
        }
        let w = (1.0 - dist / 250.0).powi(2) * 0.55;
        let delta = (h - dem_m).clamp(-30.0, 30.0);
        Some(dem_m + delta * w as f32)
    }
}

fn road_kind_from_class(class: &str) -> RoadKind {
    let c = class.to_ascii_lowercase();
    if c.contains("motorway") {
        RoadKind::Motorway
    } else if c.contains("primary") || c == "a road" || c.starts_with("a ") {
        RoadKind::Primary
    } else if c.contains("secondary") || c == "b road" || c.starts_with("b ") {
        RoadKind::Secondary
    } else if c.contains("minor") || c.contains("tertiary") || c.contains("classified") {
        RoadKind::Tertiary
    } else if c.contains("local") || c.contains("street") || c.contains("residential") {
        RoadKind::Residential
    } else if c.contains("track") || c.contains("path") || c.contains("foot") {
        RoadKind::Path
    } else if c.contains("service") {
        RoadKind::Service
    } else {
        RoadKind::Residential
    }
}

fn distance_to_polyline_m(p: LatLon, pts: &[LatLon]) -> f64 {
    if pts.is_empty() {
        return f64::INFINITY;
    }
    let (mx, mz) = (111_320.0 * p.lat.to_radians().cos(), 110_574.0);
    let local = |q: LatLon| ((q.lon - p.lon) * mx, (q.lat - p.lat) * mz);
    if pts.len() == 1 {
        let (x, y) = local(pts[0]);
        return (x * x + y * y).sqrt();
    }
    let mut best = f64::INFINITY;
    for pair in pts.windows(2) {
        let (ax, ay) = local(pair[0]);
        let (bx, by) = local(pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-9 {
            ((-ax * dx - ay * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (qx, qy) = (ax + dx * t, ay + dy * t);
        best = best.min((qx * qx + qy * qy).sqrt());
    }
    best
}

/// Read-only GeoPackage reader.
pub struct OsStore {
    conn: Connection,
    path: PathBuf,
}

impl OsStore {
    /// Open the OS Open Zoomstack GeoPackage in the data folder. Returns
    /// None when no real Zoomstack GeoPackage is found.
    pub fn open_if_present() -> Option<Result<Self, String>> {
        let path = find_os_gpkg()?;
        Some(Self::open(&path))
    }

    /// Open a GeoPackage read-only.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut head = [0u8; 16];
        let mut file = File::open(path)
            .map_err(|e| format!("cannot open OS maps file {}: {e}", path.display()))?;
        file.read_exact(&mut head)
            .map_err(|_| format!("{} is not a SQLite GeoPackage", path.display()))?;
        if &head != b"SQLite format 3\0" {
            return Err(format!("{} is not a SQLite GeoPackage", path.display()));
        }
        drop(file);
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("cannot open OS maps file {}: {e}", path.display()))?;
        let _ = conn.execute_batch("PRAGMA query_only = ON;");
        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn layer_exists(&self, layer: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name = ?1",
                [layer],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// All tables and views in the file, in stable sorted order.
    fn all_tables(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(mut stmt) = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type IN ('table','view')")
        else {
            return out;
        };
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for name in rows.flatten() {
                out.push(name);
            }
        }
        out.sort();
        out
    }

    /// Real table names in this file that match any of the alias names,
    /// ignoring case, spaces and underscores. All matches are returned so
    /// that split tables (roads, buildings) are read together.
    fn find_tables(&self, names: &[&str]) -> Vec<String> {
        let wanted: Vec<String> = names.iter().map(|n| normalize_layer_name(n)).collect();
        self.all_tables()
            .into_iter()
            .filter(|table| wanted.contains(&normalize_layer_name(table)))
            .collect()
    }

    fn geometry_info(&self, layer: &str) -> (String, i64) {
        let row: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT column_name, srs_id FROM gpkg_geometry_columns WHERE table_name = ?1",
                [layer],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(info) = row {
            return info;
        }
        // Fallback: look for a BLOB column whose name looks like a geometry.
        let sql = format!("PRAGMA table_info({})", quote_ident(layer));
        let mut geom = "geom".to_string();
        if let Ok(mut stmt) = self.conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map([], |r| {
                let name: String = r.get(1)?;
                let ty: String = r.get(2)?;
                Ok((name, ty))
            }) {
                for (name, ty) in rows.flatten() {
                    let l = name.to_ascii_lowercase();
                    if l.contains("geom") || ty.to_ascii_uppercase().contains("BLOB") {
                        geom = name;
                        break;
                    }
                }
            }
        }
        (geom, 4326)
    }

    fn layer_columns(&self, layer: &str) -> Vec<String> {
        let sql = format!("PRAGMA table_info({})", quote_ident(layer));
        let mut cols = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
                for c in rows.flatten() {
                    cols.push(c);
                }
            }
        }
        cols
    }

    fn has_rtree(&self, layer: &str, geom: &str) -> bool {
        let name = format!("rtree_{}_{}", layer, geom);
        self.conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    fn bbox_in_srs(bbox: Bbox, srs: i64) -> Option<(f64, f64, f64, f64)> {
        match srs {
            4326 => Some((bbox.west, bbox.east, bbox.south, bbox.north)),
            27700 => {
                let pad = 0.01;
                let corners = [
                    (bbox.south - pad, bbox.west - pad),
                    (bbox.south - pad, bbox.east + pad),
                    (bbox.north + pad, bbox.west - pad),
                    (bbox.north + pad, bbox.east + pad),
                ];
                let mut minx = f64::INFINITY;
                let mut maxx = f64::NEG_INFINITY;
                let mut miny = f64::INFINITY;
                let mut maxy = f64::NEG_INFINITY;
                for (lat, lon) in corners {
                    let (e, n) = wgs84_to_osgb36(lat, lon);
                    minx = minx.min(e);
                    maxx = maxx.max(e);
                    miny = miny.min(n);
                    maxy = maxy.max(n);
                }
                Some((minx, maxx, miny, maxy))
            }
            3857 => {
                let lon_scale = 6_378_137.0f64.to_radians();
                let merc = |lat: f64| {
                    6_378_137.0
                        * ((std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0).tan()).ln()
                };
                Some((
                    bbox.west * lon_scale,
                    bbox.east * lon_scale,
                    merc(bbox.south),
                    merc(bbox.north),
                ))
            }
            _ => None,
        }
    }

    fn read_layer(&self, layer: &str, bbox: Bbox) -> Result<Vec<OsFeature>, String> {
        if !self.layer_exists(layer) {
            return Err(format!("OS maps file has no '{layer}' layer"));
        }
        let (geom_col, srs) = self.geometry_info(layer);
        let cols = self.layer_columns(layer);
        if cols.is_empty() {
            return Err(format!("OS layer '{layer}' has no columns"));
        }
        let geom_idx = cols.iter().position(|c| c == &geom_col).unwrap_or(0);
        let table_ident = quote_ident(layer);
        let use_rtree = self.has_rtree(layer, &geom_col);
        let srs_box = Self::bbox_in_srs(bbox, srs);
        let sql = if use_rtree {
            if let Some(_) = srs_box {
                format!(
                    "SELECT * FROM {table_ident} WHERE rowid IN (SELECT id FROM {} WHERE maxx >= ?1 AND minx <= ?2 AND maxy >= ?3 AND miny <= ?4)",
                    quote_ident(&format!("rtree_{layer}_{geom_col}"))
                )
            } else {
                format!("SELECT * FROM {table_ident}")
            }
        } else {
            format!("SELECT * FROM {table_ident}")
        };
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("cannot read OS layer '{layer}': {e}"))?;
        let names: Vec<String> = stmt
            .column_names()
            .into_iter()
            .map(|s| s.to_string())
            .collect();
        let mut out = Vec::new();
        let mut rows = if use_rtree && srs_box.is_some() {
            let (minx, maxx, miny, maxy) = srs_box.unwrap();
            stmt.query(rusqlite::params![minx, maxx, miny, maxy])
                .map_err(|e| format!("cannot query OS layer '{layer}': {e}"))?
        } else {
            stmt.query([])
                .map_err(|e| format!("cannot query OS layer '{layer}': {e}"))?
        };
        while let Some(row) = rows
            .next()
            .map_err(|e| format!("cannot read OS row in '{layer}': {e}"))?
        {
            let geom_val = row.get_ref(geom_idx).map_err(|e| e.to_string())?;
            let blob: &[u8] = match geom_val {
                rusqlite::types::ValueRef::Blob(b) => b,
                rusqlite::types::ValueRef::Text(t) => t,
                _ => continue,
            };
            let lines = match parse_gpkg_geometry(blob, srs) {
                Ok(l) => l,
                Err(_) => continue,
            };
            if lines.is_empty() || !geometry_overlaps_bbox(&lines, bbox) {
                continue;
            }
            let mut name = String::new();
            let mut class = String::new();
            let mut height: Option<f32> = None;
            for (i, col) in names.iter().enumerate() {
                if i == geom_idx {
                    continue;
                }
                let key = col.to_ascii_lowercase();
                let value = match row.get_ref(i) {
                    Ok(rusqlite::types::ValueRef::Null) | Err(_) => continue,
                    Ok(v) => v,
                };
                let text = value_to_string(value);
                if text.is_empty() {
                    continue;
                }
                if name.is_empty() && key == "name" {
                    name = text.clone();
                }
                if class.is_empty()
                    && matches!(
                        key.as_str(),
                        "classification" | "class" | "type" | "category" | "legend"
                    )
                {
                    class = text.clone();
                }
                if height.is_none()
                    && (key.contains("height")
                        || key.contains("elev")
                        || key.contains("contour")
                        || key.contains("level"))
                {
                    if let Some(v) = value_to_f32(value) {
                        if v.abs() < 10_000.0 {
                            height = Some(v);
                        }
                    }
                }
            }
            if name.is_empty() {
                for (i, col) in names.iter().enumerate() {
                    if i == geom_idx {
                        continue;
                    }
                    if col.to_ascii_lowercase().contains("name") {
                        if let Ok(v) = row.get_ref(i) {
                            let s = value_to_string(v);
                            if !s.is_empty() {
                                name = s;
                                break;
                            }
                        }
                    }
                }
            }
            if class.is_empty() && normalize_layer_name(layer) == "rail" {
                class = "rail".to_string();
            }
            if let Some(pts) = lines.first() {
                let _ = pts;
            }
            out.push(OsFeature {
                lines,
                name,
                class,
                height,
            });
        }
        Ok(out)
    }

    /// Read only the OS railway_stations layer inside `bbox`.
    pub fn stations_in(&self, bbox: Bbox) -> Result<Vec<Station>, String> {
        let mut out = Vec::new();
        for table in self.find_tables(OS_LAYER_TABLES[1].1) {
            for f in self.read_layer(&table, bbox)? {
                for points in f.lines {
                    for pos in points {
                        out.push(Station {
                            name: if f.name.is_empty() {
                                "Station".to_string()
                            } else {
                                f.name.clone()
                            },
                            pos,
                            kind: "station".to_string(),
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Read every logical layer for a corridor box, using the real table
    /// names in the GeoPackage or the older names. Split tables (all road
    /// tables, both building tables) are read together.
    pub fn read_corridor(&self, bbox: Bbox) -> Result<OsCorridor, String> {
        self.read_corridor_with_progress(bbox, |_, _, _| {})
    }

    /// Read the spatially indexed corridor layers and report each completed
    /// layer so callers can show measurable progress.
    pub fn read_corridor_with_progress(
        &self,
        bbox: Bbox,
        mut progress: impl FnMut(usize, usize, &str),
    ) -> Result<OsCorridor, String> {
        let mut out = OsCorridor::default();
        let mut missing = Vec::new();
        for (label, names) in OS_LAYER_TABLES {
            if self.find_tables(names).is_empty() {
                missing.push(label);
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "OS maps file is missing layer(s): {}",
                missing.join(", ")
            ));
        }
        let read = |names: &[&str]| -> Result<Vec<OsFeature>, String> {
            let mut features = Vec::new();
            for table in self.find_tables(names) {
                features.extend(self.read_layer(&table, bbox)?);
            }
            Ok(features)
        };
        let total = OS_LAYER_TABLES.len();
        for f in read(OS_LAYER_TABLES[0].1)? {
            for points in f.lines {
                out.rail.push(OsLine {
                    points,
                    name: f.name.clone(),
                    class: f.class.clone(),
                });
            }
        }
        progress(1, total, OS_LAYER_TABLES[0].0);
        for f in read(OS_LAYER_TABLES[1].1)? {
            for points in f.lines {
                for pos in points {
                    out.stations.push(OsStation {
                        name: if f.name.is_empty() {
                            "Station".to_string()
                        } else {
                            f.name.clone()
                        },
                        pos,
                    });
                }
            }
        }
        progress(2, total, OS_LAYER_TABLES[1].0);
        for f in read(OS_LAYER_TABLES[2].1)? {
            for points in f.lines {
                out.roads.push(OsLine {
                    points,
                    name: f.name.clone(),
                    class: f.class.clone(),
                });
            }
        }
        progress(3, total, OS_LAYER_TABLES[2].0);
        for f in read(OS_LAYER_TABLES[5].1)? {
            let height = f.height.unwrap_or(0.0);
            for points in f.lines {
                out.contours.push(OsContour {
                    height_m: height,
                    points,
                });
            }
        }
        progress(4, total, OS_LAYER_TABLES[5].0);
        for f in read(OS_LAYER_TABLES[3].1)? {
            for points in f.lines {
                out.buildings.push(OsLine {
                    points,
                    name: f.name.clone(),
                    class: f.class.clone(),
                });
            }
        }
        progress(5, total, OS_LAYER_TABLES[3].0);
        for f in read(OS_LAYER_TABLES[4].1)? {
            for points in f.lines {
                out.woodland.push(OsLine {
                    points,
                    name: f.name.clone(),
                    class: f.class.clone(),
                });
            }
        }
        progress(6, total, OS_LAYER_TABLES[4].0);
        for f in read(OS_LAYER_TABLES[6].1)? {
            for points in f.lines {
                out.surface_water.push(OsLine {
                    points,
                    name: f.name.clone(),
                    class: f.class.clone(),
                });
            }
        }
        progress(7, total, OS_LAYER_TABLES[6].0);
        Ok(out)
    }

    /// Read a corridor from the local compressed cache, or spatially query
    /// the GeoPackage and cache the result for the next visit.
    pub fn read_corridor_cached(
        &self,
        bbox: Bbox,
        progress: impl FnMut(usize, usize, &str),
    ) -> Result<(OsCorridor, bool), String> {
        let cache_dir = super::fetch::cache_root()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("os_corridors");
        self.read_corridor_cached_in(bbox, &cache_dir, progress)
    }

    fn read_corridor_cached_in(
        &self,
        bbox: Bbox,
        cache_dir: &Path,
        progress: impl FnMut(usize, usize, &str),
    ) -> Result<(OsCorridor, bool), String> {
        let metadata = self
            .path
            .metadata()
            .map_err(|e| format!("cannot inspect OS maps file {}: {e}", self.path.display()))?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|time| time.as_nanos())
            .unwrap_or_default();
        let key = cache_hash(&format!(
            "{}|{}|{}|{:.5},{:.5},{:.5},{:.5}",
            self.path.display(),
            metadata.len(),
            modified,
            bbox.south,
            bbox.west,
            bbox.north,
            bbox.east
        ));
        let cache_path = cache_dir.join(format!("{key}.json.z"));
        if let Ok(file) = File::open(&cache_path) {
            let decoder = flate2::read::ZlibDecoder::new(file);
            match serde_json::from_reader(decoder) {
                Ok(corridor) => return Ok((corridor, true)),
                Err(error) => {
                    bevy::log::warn!(
                        "OS corridor cache {} is invalid: {error}; reading GeoPackage",
                        cache_path.display()
                    );
                }
            }
        }
        let corridor = self.read_corridor_with_progress(bbox, progress)?;
        if let Err(error) = write_os_corridor_cache(cache_dir, &cache_path, &corridor) {
            bevy::log::warn!("could not cache OS corridor data: {error}");
        }
        Ok((corridor, false))
    }
}

fn geometry_overlaps_bbox(lines: &[Vec<LatLon>], bbox: Bbox) -> bool {
    let mut south = f64::INFINITY;
    let mut north = f64::NEG_INFINITY;
    let mut west = f64::INFINITY;
    let mut east = f64::NEG_INFINITY;
    for point in lines.iter().flatten() {
        south = south.min(point.lat);
        north = north.max(point.lat);
        west = west.min(point.lon);
        east = east.max(point.lon);
    }
    south <= bbox.north && north >= bbox.south && west <= bbox.east && east >= bbox.west
}

fn cache_hash(text: &str) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn write_os_corridor_cache(dir: &Path, path: &Path, corridor: &OsCorridor) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.tmp{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("os-corridor"),
        std::process::id()
    ));
    let file = File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let mut encoder = flate2::write::ZlibEncoder::new(file, flate2::Compression::fast());
    if let Err(error) = serde_json::to_writer(&mut encoder, corridor) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write {}: {error}", tmp.display()));
    }
    if let Err(error) = encoder.finish() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("finish {}: {error}", tmp.display()));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} to {}: {e}", tmp.display(), path.display())
    })
}

struct OsFeature {
    lines: Vec<Vec<LatLon>>,
    name: String,
    class: String,
    height: Option<f32>,
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn value_to_string(value: rusqlite::types::ValueRef<'_>) -> String {
    match value {
        rusqlite::types::ValueRef::Null => String::new(),
        rusqlite::types::ValueRef::Integer(v) => v.to_string(),
        rusqlite::types::ValueRef::Real(v) => v.to_string(),
        rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).trim().to_string(),
        rusqlite::types::ValueRef::Blob(_) => String::new(),
    }
}

fn value_to_f32(value: rusqlite::types::ValueRef<'_>) -> Option<f32> {
    match value {
        rusqlite::types::ValueRef::Integer(v) => Some(v as f32),
        rusqlite::types::ValueRef::Real(v) => Some(v as f32),
        rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).trim().parse::<f32>().ok(),
        _ => None,
    }
}

// --- GeoPackage geometry (WKB) ---------------------------------------------

struct WkbReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> WkbReader<'a> {
    fn u8(&mut self) -> Result<u8, String> {
        let v = *self.data.get(self.pos).ok_or("short geometry")?;
        self.pos += 1;
        Ok(v)
    }
    fn u32(&mut self, little: bool) -> Result<u32, String> {
        if self.pos + 4 > self.data.len() {
            return Err("short geometry".to_string());
        }
        let b = [
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ];
        self.pos += 4;
        Ok(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }
    fn f64(&mut self, little: bool) -> Result<f64, String> {
        if self.pos + 8 > self.data.len() {
            return Err("short geometry".to_string());
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.data[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(if little {
            f64::from_le_bytes(b)
        } else {
            f64::from_be_bytes(b)
        })
    }
}

fn parse_gpkg_geometry(blob: &[u8], header_srs: i64) -> Result<Vec<Vec<LatLon>>, String> {
    if blob.len() < 8 || &blob[0..2] != b"GP" {
        return Err("not a GeoPackage geometry".to_string());
    }
    let flags = blob[3];
    let envelope = match (flags >> 1) & 0x07 {
        0 => 0,
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        _ => 0,
    };
    let empty = flags & 0x10 != 0;
    let le = flags & 0x01 != 0;
    let srs = if le {
        i32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]) as i64
    } else {
        i32::from_be_bytes([blob[4], blob[5], blob[6], blob[7]]) as i64
    };
    let srs = if srs == 0 || srs == -1 {
        header_srs
    } else {
        srs
    };
    if empty {
        return Ok(Vec::new());
    }
    let start = 8 + envelope;
    if start >= blob.len() {
        return Err("short geometry".to_string());
    }
    let mut reader = WkbReader {
        data: blob,
        pos: start,
    };
    let mut out = Vec::new();
    wkb_geometry(&mut reader, srs, &mut out)?;
    Ok(out)
}

fn wkb_geometry(r: &mut WkbReader, srs: i64, out: &mut Vec<Vec<LatLon>>) -> Result<(), String> {
    let little = r.u8()? == 1;
    let mut typ = r.u32(little)?;
    let ewkb_z = typ & 0x8000_0000 != 0;
    let ewkb_m = typ & 0x4000_0000 != 0;
    let ewkb_srid = typ & 0x2000_0000 != 0;
    if ewkb_srid {
        let _ = r.u32(little)?;
    }
    typ &= 0x0FFF_FFFF;
    let iso_dim = typ / 1000;
    let base = if (1..=7).contains(&typ) {
        typ
    } else if (1..=3).contains(&iso_dim) {
        typ % 1000
    } else if typ >= 3000 && (1..=7).contains(&(typ % 1000)) {
        typ % 1000
    } else {
        typ
    };
    let has_z = ewkb_z || iso_dim == 1 || iso_dim == 3;
    let has_m = ewkb_m || iso_dim == 2 || iso_dim == 3;
    let extra = usize::from(has_z) + usize::from(has_m);
    let read_point = |r: &mut WkbReader| -> Result<LatLon, String> {
        let x = r.f64(little)?;
        let y = r.f64(little)?;
        for _ in 0..extra {
            let _ = r.f64(little)?;
        }
        transform_point(srs, x, y)
    };
    match base {
        1 => {
            let p = read_point(r)?;
            out.push(vec![p]);
        }
        2 => {
            let count = r.u32(little)? as usize;
            let mut pts = Vec::with_capacity(count.min(100_000));
            for _ in 0..count {
                pts.push(read_point(r)?);
            }
            if !pts.is_empty() {
                out.push(pts);
            }
        }
        3 => {
            let rings = r.u32(little)? as usize;
            let mut outer: Option<Vec<LatLon>> = None;
            for ring in 0..rings {
                let count = r.u32(little)? as usize;
                let mut pts = Vec::with_capacity(count.min(100_000));
                for _ in 0..count {
                    pts.push(read_point(r)?);
                }
                if ring == 0 && !pts.is_empty() {
                    outer = Some(pts);
                }
            }
            // A ring with holes cannot be filled without also filling the
            // holes (islands, courtyards). Skip that whole polygon instead of
            // turning an inner ring into a separate filled water/building/
            // woodland sheet over the land it surrounds.
            if rings == 1 {
                if let Some(pts) = outer {
                    out.push(pts);
                }
            }
        }
        4 | 5 | 6 => {
            let count = r.u32(little)? as usize;
            for _ in 0..count {
                wkb_geometry(r, srs, out)?;
            }
        }
        _ => return Err("unsupported WKB geometry".to_string()),
    }
    Ok(())
}

// --- Use in the world builder ----------------------------------------------

/// Project a point onto an OS line. Returns (segment index, point, along
/// distance in metres, distance in metres).
fn project_on_line(p: LatLon, line: &[LatLon]) -> Option<(usize, LatLon, f64, f64)> {
    if line.len() < 2 {
        return None;
    }
    let (mx, mz) = (111_320.0 * p.lat.to_radians().cos(), 110_574.0);
    let local = |q: LatLon| ((q.lon - p.lon) * mx, (q.lat - p.lat) * mz);
    let mut best: Option<(usize, LatLon, f64, f64)> = None;
    let mut along = 0.0f64;
    for (i, pair) in line.windows(2).enumerate() {
        let (ax, ay) = local(pair[0]);
        let (bx, by) = local(pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let seg_len = (dx * dx + dy * dy).sqrt();
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-9 {
            ((-ax * dx - ay * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (qx, qy) = (ax + dx * t, ay + dy * t);
        let dist = (qx * qx + qy * qy).sqrt();
        let point = LatLon::new(p.lat + (ay + dy * t) / mz, p.lon + (ax + dx * t) / mx);
        let here = along + seg_len * t;
        if best.as_ref().map(|b| dist < b.3).unwrap_or(true) {
            best = Some((i, point, here, dist));
        }
        along += seg_len;
    }
    best
}

fn line_cumulative(line: &[LatLon]) -> Vec<f64> {
    let mut cum = vec![0.0];
    for pair in line.windows(2) {
        cum.push(cum.last().unwrap() + super::map_data::haversine_m(pair[0], pair[1]));
    }
    cum
}

fn point_on_line_at(line: &[LatLon], cum: &[f64], s: f64) -> LatLon {
    let s = s.clamp(0.0, *cum.last().unwrap_or(&0.0));
    let mut i = 0;
    while i + 2 < line.len() && cum[i + 1] < s {
        i += 1;
    }
    if i + 1 >= line.len() {
        return *line.last().unwrap();
    }
    let span = (cum[i + 1] - cum[i]).max(1e-9);
    let t = ((s - cum[i]) / span).clamp(0.0, 1.0);
    LatLon::new(
        line[i].lat + (line[i + 1].lat - line[i].lat) * t,
        line[i].lon + (line[i + 1].lon - line[i].lon) * t,
    )
}

fn extract_line_between(line: &[LatLon], a: f64, b: f64) -> Vec<LatLon> {
    let cum = line_cumulative(line);
    let total = *cum.last().unwrap_or(&0.0);
    let (a, b) = (a.clamp(0.0, total), b.clamp(0.0, total));
    let (lo, hi, forward) = if a <= b { (a, b, true) } else { (b, a, false) };
    let mut pts = vec![point_on_line_at(line, &cum, lo)];
    for (i, &s) in cum.iter().enumerate().skip(1) {
        if s > lo + 0.5 && s < hi - 0.5 {
            pts.push(line[i]);
        }
    }
    pts.push(point_on_line_at(line, &cum, hi));
    if !forward {
        pts.reverse();
    }
    pts
}

/// Snap a planned route onto the real OS rail lines. Uses the OS line under
/// the route start and end when they share a line, otherwise projects each
/// route point onto the nearest OS rail line. Returns None if there are no
/// usable OS lines or the match is very far away.
pub fn snap_route_to_rail(plan: &[LatLon], lines: &[OsLine]) -> Option<Vec<LatLon>> {
    if plan.len() < 2 || lines.is_empty() {
        return None;
    }
    // Pick the line nearest each route point.
    let mut matches: Vec<Option<(usize, usize, LatLon, f64, f64)>> = Vec::with_capacity(plan.len());
    for p in plan {
        let mut best: Option<(usize, usize, LatLon, f64, f64)> = None;
        for (li, line) in lines.iter().enumerate() {
            if let Some((seg, point, along, dist)) = project_on_line(*p, &line.points) {
                if best.as_ref().map(|b| dist < b.4).unwrap_or(true) {
                    best = Some((li, seg, point, along, dist));
                }
            }
        }
        matches.push(best);
    }
    let first = matches.first().cloned().flatten()?;
    let last = matches.last().cloned().flatten()?;
    if first.4 > 500.0 || last.4 > 500.0 {
        return None;
    }
    if first.0 == last.0 && (first.3 - last.3).abs() > 10.0 {
        let pts = extract_line_between(&lines[first.0].points, first.3, last.3);
        if pts.len() >= 2 {
            return Some(pts);
        }
    }
    // Different OS lines (a junction or a short link): follow the projected
    // points, inserting the OS vertices between matches on the same line.
    let mut out: Vec<LatLon> = Vec::new();
    let mut prev: Option<(usize, f64)> = None;
    for m in matches.into_iter().flatten() {
        let (li, _seg, point, along, _dist) = m;
        if let Some((pli, palong)) = prev {
            if pli == li && (along - palong).abs() > 1.0 {
                let cum = line_cumulative(&lines[li].points);
                let (lo, hi) = if along >= palong {
                    (palong, along)
                } else {
                    (along, palong)
                };
                let mut piece: Vec<LatLon> = cum
                    .iter()
                    .enumerate()
                    .skip(1)
                    .filter(|(_, s)| **s > lo + 0.5 && **s < hi - 0.5)
                    .map(|(i, _)| lines[li].points[i])
                    .collect();
                if along < palong {
                    piece.reverse();
                }
                out.extend(piece);
            }
        }
        out.push(point);
        prev = Some((li, along));
    }
    // Drop near duplicate points.
    let mut clean: Vec<LatLon> = Vec::new();
    for p in out {
        if clean
            .last()
            .map(|q| super::map_data::haversine_m(*q, p) > 1.0)
            .unwrap_or(true)
        {
            clean.push(p);
        }
    }
    if clean.len() >= 2 { Some(clean) } else { None }
}

/// Apply OS data to a fetched corridor: real OS rail and stations, OS roads
/// near the track, and OS water/woodland/buildings counted in the report.
/// General rules only; nothing depends on a place or route id.
/// Point in a latitude/longitude polygon (even-odd ray cast).
fn point_in_polygon(p: LatLon, poly: &[LatLon]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[j];
        if (a.lat > p.lat) != (b.lat > p.lat) {
            let x = (b.lon - a.lon) * (p.lat - a.lat) / (b.lat - a.lat) + a.lon;
            if p.lon < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Kind of an OS Surface Water polygon. OS only gives a scale class and an
/// optional name; a named lake/pond/loch is still water, while every other
/// surface water polygon is treated as flowing water so each vertex follows
/// the real DEM bed instead of one flat level across a slope or town.
pub fn water_kind_from_os(class: &str, name: &str) -> WaterKind {
    let text = format!("{class} {name}").to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["reservoir"]) {
        WaterKind::Reservoir
    } else if has(&["pond"]) {
        WaterKind::Pond
    } else if has(&["lake", "loch", "tarn", "mere"]) {
        WaterKind::Lake
    } else if has(&["canal"]) {
        WaterKind::Canal
    } else if has(&["drain", "ditch"]) {
        WaterKind::Drain
    } else if has(&["stream", "burn", "beck"]) {
        WaterKind::Stream
    } else {
        WaterKind::River
    }
}

pub fn apply_os_to_corridor(corridor: &mut CorridorData, os: &OsCorridor) -> String {
    if !os.rail.is_empty() {
        let mut ways = os.rail_ways();
        if !ways.is_empty() {
            // Keep OSM-only rails (sidings, loops, branches) and drop the OSM
            // ways that duplicate the OS geometry by the shared geometric
            // duplicate filter. OS lines win over OSM ways.
            ways.extend(corridor.rail.ways.drain(..));
            super::world::dedupe_rail_ways(&mut ways);
            corridor.rail.ways = ways;
        }
    }
    if !os.stations.is_empty() {
        // OS stations come ahead of OSM stations; keep any OSM station that
        // the OS layer does not cover, as a gap fill.
        let mut merged = os.station_list();
        for st in corridor.rail.stations.drain(..) {
            if !merged
                .iter()
                .any(|s| s.name == st.name && super::map_data::haversine_m(s.pos, st.pos) < 180.0)
            {
                merged.push(st);
            }
        }
        corridor.rail.stations = merged;
    }
    if !os.buildings.is_empty() {
        // OS building polygons carry no height tags; use a general low-rise
        // default and drop OSM buildings that sit inside an OS footprint so
        // the same building is not drawn twice.
        let os_polys: Vec<&OsLine> = os
            .buildings
            .iter()
            .filter(|b| b.points.len() >= 3)
            .collect();
        let inside_os =
            |p: LatLon| -> bool { os_polys.iter().any(|b| point_in_polygon(p, &b.points)) };
        corridor
            .buildings
            .retain(|b| b.outline.first().is_none_or(|p| !inside_os(*p)));
        for (i, b) in os_polys.iter().enumerate() {
            let mut outline = b.points.clone();
            if outline.len() > 3 && outline.first() == outline.last() {
                outline.pop();
            }
            if outline.len() < 3 {
                continue;
            }
            corridor.buildings.push(super::corridor::Building {
                id: -(i as i64 + 1),
                outline,
                inners: Vec::new(),
                kind: "yes".to_string(),
                name: b.name.clone(),
                height_m: None,
                levels: None,
                roof_levels: None,
                roof_shape: "gabled".to_string(),
                roof_height_m: Some(2.0),
                min_height_m: None,
                wall_colour: None,
                roof_colour: None,
                shop: false,
            });
        }
    }
    if !os.woodland.is_empty() {
        for (i, w) in os.woodland.iter().enumerate() {
            if w.points.len() < 3 {
                continue;
            }
            let leaf_type = if w.class.to_ascii_lowercase().contains("conifer") {
                "needleleaved"
            } else {
                "mixed"
            };
            corridor.areas.push(super::corridor::LandArea {
                id: -(i as i64 + 1),
                kind: super::corridor::AreaKind::Wood,
                outline: w.points.clone(),
                name: w.name.clone(),
                leaf_type: leaf_type.to_string(),
            });
        }
    }
    if !os.roads.is_empty() {
        let os_roads = os.road_list();
        // Keep OSM paths that the OS Road layer does not carry; use OS
        // geometry for the roads that really meet the track.
        let mut kept: Vec<Road> = corridor
            .roads
            .drain(..)
            .filter(|r| r.kind.is_path())
            .collect();
        let mut roads = os_roads;
        roads.append(&mut kept);
        corridor.roads = roads;
    }
    // Use OS Surface Water areas where OSM has no water at all in the box.
    if corridor.water.is_empty() {
        for (i, w) in os.surface_water.iter().enumerate() {
            if w.points.len() >= 3 {
                corridor.water.push(Water {
                    id: -(i as i64 + 1),
                    kind: water_kind_from_os(&w.class, &w.name),
                    points: w.points.clone(),
                    area: true,
                    name: w.name.clone(),
                });
            }
        }
    }
    let summary = format!("{}  {OS_CREDIT}", os.summary());
    crate::content::info("OS maps", &summary);
    summary
}

#[cfg(test)]
#[path = "os_tests.rs"]
mod tests;
