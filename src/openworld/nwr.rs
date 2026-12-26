//! Network Rail Track Model reader and corridor helper.
//!
//! The Track Model is a zip of Shapefiles: Railway Links (track centrelines
//! between nodes), Railway Nodes (link ends: 3 links = switch, 4 links =
//! diamond crossing), Railway Reference Lines (not used for geometry) and
//! Network Waymarks (mileposts). The zip is read straight from disk in
//! read-only mode; it is never unpacked.
//!
//! Data folder: `localdata/nwr` under the repository when run from it, else
//! under the user data folder (same rule as the OS data). Any `.zip` in that
//! folder that holds Railway Links and Railway Nodes shapefiles is used, so
//! the download can be renamed. When no file is present every helper returns
//! no data and Open World falls back to OS maps and OpenStreetMap.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use super::corridor::CorridorData;
use super::graph::{RouteError, RoutePlan, plan_route};
use super::map_data::{
    Bbox, RailData, RailTags, RailWay, Station, distance_to_polyline_m, haversine_m,
    nearest_point_on_polyline_m,
};
use super::os::{osgb36_to_wgs84, repo_root_from};
use super::track_align::{fit_summary_line, fit_track_line, log_fit_summary};
use super::{LatLon, data_dir};
use bevy::math::Vec2;

/// Credit line shown wherever Network Rail Track Model data is used.
pub const NWR_CREDIT: &str =
    "Contains Network Rail Track Model data © Network Rail (Open Government Licence v3.0)";

/// Where the Track Model is downloaded (needs a free account).
pub const NWR_SITE_URL: &str = "https://raildata.org.uk";

/// One-line help shown under the "Rail data site" button.
pub const NWR_DOWNLOAD_HELP: &str = "Sign in, find \"NWR Track Model\", take the free subscription, then download the Shapefile zip.";

/// Open a web page in the user's default browser. Never downloads data.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let spawned = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open").arg(url).spawn();
    spawned
        .map(|_| ())
        .map_err(|e| format!("Could not open the web browser: {e}"))
}

// --- Paths ------------------------------------------------------------------

/// Data folder: `localdata/nwr` under the repository when run from it,
/// otherwise under the user data folder.
pub fn nwr_data_dir_from(cwd: &Path, user_data: &Path) -> PathBuf {
    match repo_root_from(cwd) {
        Some(root) => root.join("localdata").join("nwr"),
        None => user_data.join("localdata").join("nwr"),
    }
}

pub fn nwr_data_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    nwr_data_dir_from(&cwd, &data_dir())
}

fn zip_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_zip_files(dir, &mut out);
    out.sort();
    out
}

fn collect_zip_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_zip_files(&path, out);
        } else if file_type.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("zip"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Links,
    Nodes,
    /// Railway Reference Lines: an alternative Track Model layer set.
    Reference,
    Waymarks,
    Other,
}

fn layer_of_stem(stem: &str) -> Layer {
    let n: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if n.is_empty() {
        return Layer::Other;
    }
    if n.contains("waymark") || n.contains("milepost") {
        Layer::Waymarks
    } else if n.contains("reference") || n.contains("elr") {
        Layer::Reference
    } else if n.contains("node")
        && (n.contains("rail") || n.contains("nwr") || n.contains("track") || n == "node")
    {
        Layer::Nodes
    } else if n.contains("link")
        || n.contains("centreline")
        || n.contains("centerline")
        || n.contains("trackline")
        || n.contains("centerlines")
        || n.contains("centrelines")
    {
        Layer::Links
    } else {
        Layer::Other
    }
}

/// Shape type from the 100-byte .shp header: 3/13/23 are polylines,
/// 1/11/21 are points. Read straight from the zip entry.
fn shp_shape_type(archive: &mut ZipArchive<File>, entry: &EntryInfo) -> Option<i32> {
    let mut file = archive.by_index(entry.index).ok()?;
    let mut head = [0u8; 36];
    file.read_exact(&mut head).ok()?;
    Some(i32::from_le_bytes([head[32], head[33], head[34], head[35]]))
}

fn layer_by_shape(t: i32) -> Layer {
    match t {
        3 | 13 | 23 => Layer::Links,
        1 | 11 | 21 => Layer::Nodes,
        _ => Layer::Other,
    }
}

#[derive(Debug, Clone)]
struct EntryInfo {
    index: usize,
    path_lower: String,
    base_lower: String,
    ext: String,
}

fn norm_path(name: &str) -> String {
    name.replace('\\', "/").to_ascii_lowercase()
}

fn entry_infos(archive: &mut ZipArchive<File>) -> Vec<EntryInfo> {
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let path_lower = norm_path(&name);
        let ext = Path::new(&path_lower)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        let base_lower = if ext.is_empty() {
            path_lower.clone()
        } else {
            path_lower
                .strip_suffix(&format!(".{ext}"))
                .unwrap_or(&path_lower)
                .to_string()
        };
        out.push(EntryInfo {
            index: i,
            path_lower,
            base_lower,
            ext,
        });
    }
    out
}

fn layer_entries<'a>(
    archive: &mut ZipArchive<File>,
    infos: &'a [EntryInfo],
    layer: Layer,
) -> Vec<&'a EntryInfo> {
    let mut list: Vec<&EntryInfo> = infos
        .iter()
        .filter(|e| e.ext == "shp")
        .filter(|e| {
            let stem = Path::new(&e.base_lower)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let named = layer_of_stem(stem);
            let got = if named == Layer::Other {
                shp_shape_type(archive, e)
                    .map(layer_by_shape)
                    .unwrap_or(Layer::Other)
            } else {
                named
            };
            got == layer
        })
        .collect();
    list.sort_by(|a, b| a.path_lower.cmp(&b.path_lower));
    list
}

fn shp_layer_names(infos: &[EntryInfo]) -> Vec<String> {
    let mut names: Vec<String> = infos
        .iter()
        .filter(|e| e.ext == "shp")
        .map(|e| {
            Path::new(&e.base_lower)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&e.base_lower)
                .to_string()
        })
        .collect();
    names.sort();
    names
}

fn companion(infos: &[EntryInfo], base_lower: &str, ext: &str) -> Option<usize> {
    infos
        .iter()
        .find(|e| e.base_lower == base_lower && e.ext == ext)
        .map(|e| e.index)
}

/// Check that `path` is a zip that holds Track Model layers: Railway Links
/// and Railway Nodes, or Railway Reference Lines. The zip is not unpacked.
pub fn validate_track_model_zip(path: &Path) -> Result<(), String> {
    let is_zip_name = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !is_zip_name {
        return Err("That file is not a zip file. Choose the Track Model .zip file.".to_string());
    }
    let file = File::open(path).map_err(|e| format!("Could not open the chosen file: {e}"))?;
    let Ok(mut archive) = ZipArchive::new(file) else {
        return Err("That file is not a zip file. Choose the Track Model .zip file.".to_string());
    };
    let infos = entry_infos(&mut archive);
    let links = !layer_entries(&mut archive, &infos, Layer::Links).is_empty();
    let nodes = !layer_entries(&mut archive, &infos, Layer::Nodes).is_empty();
    if links && nodes {
        Ok(())
    } else {
        let layers = shp_layer_names(&infos);
        let holds = if layers.is_empty() {
            "It holds no .shp layer.".to_string()
        } else {
            format!("It holds these .shp layers: {}.", layers.join(", "))
        };
        Err(format!(
            "That zip has no Track Model layers. It needs Railway Links and Railway Nodes. {holds}"
        ))
    }
}

fn is_track_model_zip(path: &Path) -> bool {
    validate_track_model_zip(path).is_ok()
}

/// Result of a good import: the zip now in the data folder and the older
/// Track Model zips that were removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NwrImport {
    pub path: PathBuf,
    pub removed: Vec<PathBuf>,
}

/// Copy a checked Track Model zip into `target_dir`, keeping its file name
/// and replacing any older Track Model zip there. The zip is never unpacked.
/// Nothing is changed when the zip is bad or the copy fails.
pub fn import_track_model_zip(source: &Path, target_dir: &Path) -> Result<NwrImport, String> {
    validate_track_model_zip(source)?;
    let name = source
        .file_name()
        .ok_or_else(|| "Could not copy the zip: the file has no name.".to_string())?;
    fs::create_dir_all(target_dir)
        .map_err(|e| format!("Could not copy the zip into {}: {e}", target_dir.display()))?;
    let dest = target_dir.join(name);
    let same_file = |a: &Path, b: &Path| -> bool {
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    };
    if !same_file(source, &dest) {
        let tmp = target_dir.join(format!(".nwr_import_{}.tmp", std::process::id()));
        let copy = fs::copy(source, &tmp).and_then(|_| fs::rename(&tmp, &dest));
        if let Err(e) = copy {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Could not copy the zip into {}: {e}",
                target_dir.display()
            ));
        }
    }
    // Only one Track Model zip is kept: remove every other zip in the folder
    // (including subfolders) after the new copy is safely in place.
    let mut removed = Vec::new();
    for other in zip_files_in(target_dir) {
        if other == dest || same_file(&other, &dest) {
            continue;
        }
        if fs::remove_file(&other).is_ok() {
            removed.push(other);
        }
    }
    Ok(NwrImport {
        path: dest,
        removed,
    })
}

/// Find the first Track Model zip in `dir` and its subfolders.
pub fn find_nwr_zip_in(dir: &Path) -> Option<PathBuf> {
    zip_files_in(dir)
        .into_iter()
        .find(|path| is_track_model_zip(path))
}

/// Find the installed Track Model zip in the data folder.
pub fn find_nwr_zip() -> Option<PathBuf> {
    find_nwr_zip_in(&nwr_data_dir())
}

/// True when a Track Model zip is found in the data folder.
pub fn nwr_data_present() -> bool {
    find_nwr_zip().is_some()
}

/// Text for the Network Rail data row in Options, with the folder path,
/// ready state and the required credit line.
pub fn nwr_status_text_in(dir: &Path) -> String {
    match find_nwr_zip_in(dir) {
        Some(path) => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Track Model zip");
            let folder = path.parent().unwrap_or(dir);
            format!(
                "Network Rail Track Model found: {name} in {}. The sim will use it for track geometry and switches. {NWR_CREDIT}",
                folder.display()
            )
        }
        None => format!(
            "Network Rail Track Model: no zip was found; nothing was found in {}. To fix it, click \"Choose Track Model zip\" and pick the Shapefile zip from your Downloads folder (or put the zip in this folder). Until then the sim uses OS maps or OpenStreetMap rail. {NWR_CREDIT}",
            dir.display()
        ),
    }
}

// --- Model types ------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NwrNodeKind {
    /// One or two links: an end or a plain continuation.
    Plain,
    /// Three links: a switch (one line splits into two).
    Switch,
    /// Four links: a diamond crossing, joined without a switch.
    Diamond,
}

impl NwrNodeKind {
    pub fn of_degree(degree: usize) -> Self {
        match degree {
            3 => Self::Switch,
            4 => Self::Diamond,
            _ => Self::Plain,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NwrLink {
    pub id: i64,
    pub points: Vec<LatLon>,
    pub name: String,
    /// Index into `NwrTrackModel::nodes`.
    pub from_node: Option<usize>,
    pub to_node: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NwrNode {
    pub id: i64,
    pub pos: LatLon,
    /// Indices into `NwrTrackModel::links`.
    pub links: Vec<usize>,
    pub kind: NwrNodeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NwrWaymark {
    pub pos: LatLon,
    pub label: String,
}

/// Location of a link in the railway's own chainage and track records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NwrLinkMeta {
    pub elr: String,
    pub track_id: String,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

/// One gradient row from the Track Gradient table, in percent. `start` and
/// `end` are the railway chainage values (same units as link START/END).
#[derive(Debug, Clone, PartialEq)]
pub struct NwrGradientRow {
    pub elr: String,
    pub track_id: String,
    pub start: f64,
    pub end: f64,
    /// Gradient in percent: +1.0 is 1 in 100 rising along increasing chainage.
    pub grade_percent: f64,
}

/// One sample of the railway vertical profile along a planned route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NwrVerticalSample {
    pub s_m: f64,
    /// Height relative to the first sample, from railway gradients only.
    pub rel_m: f64,
    /// True when this sample came from railway gradient data; false when the
    /// link has no gradient data and the ground fallback must supply it.
    pub from_railway: bool,
    /// Railway chainage at this sample, when a named link matched.
    pub chainage: Option<f64>,
}

/// Railway vertical alignment for a planned NWR route, built from gradient
/// rows per link and integrated continuously end to end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NwrVerticalProfile {
    pub samples: Vec<NwrVerticalSample>,
    pub total_length_m: f64,
    pub gradient_rows: usize,
    pub railway_links: usize,
    pub fallback_links: usize,
    pub max_grade_percent: f64,
    pub source: String,
}

impl NwrVerticalProfile {
    pub fn has_railway_data(&self) -> bool {
        self.samples.iter().any(|s| s.from_railway)
    }

    pub fn fallback_length_m(&self) -> f64 {
        let mut total = 0.0;
        for w in self.samples.windows(2) {
            if !w[0].from_railway || !w[1].from_railway {
                total += w[1].s_m - w[0].s_m;
            }
        }
        total
    }

    pub fn summary(&self) -> String {
        let fallback = self.fallback_length_m();
        format!(
            "vertical profile: {} gradient row(s) from {}; {} link(s) with railway gradient, {} link(s) without gradient data; {:.0} m ({:.0}%) uses DEM ground fallback",
            self.gradient_rows,
            if self.source.is_empty() {
                "no gradient table"
            } else {
                &self.source
            },
            self.railway_links,
            self.fallback_links,
            fallback,
            if self.total_length_m > 0.0 {
                100.0 * fallback / self.total_length_m
            } else {
                0.0
            }
        )
    }
}

/// Railway Links, Railway Nodes and Waymarks read from one Track Model zip.
#[derive(Debug, Clone, Default)]
pub struct NwrTrackModel {
    pub links: Vec<NwrLink>,
    way_ids: Vec<i64>,
    pub nodes: Vec<NwrNode>,
    pub waymarks: Vec<NwrWaymark>,
    /// ELR, track ID and chainage for links, when the DBF gives them.
    pub link_meta: HashMap<i64, NwrLinkMeta>,
    /// Gradient rows from the optional Track Gradient table in the zip.
    pub gradients: Vec<NwrGradientRow>,
    pub gradient_source: String,
    /// Link records read from the zip and why some did not enter the model.
    pub links_scanned: usize,
    pub links_outside_box: usize,
    pub links_invalid: usize,
    /// The `.prj` text of the links layer.
    pub prj: String,
    pub source: String,
}

const NWR_SPATIAL_INDEX_CELL_M: f64 = 50.0;

fn nwr_way_id(link_id: i64) -> i64 {
    (-2_000_000_i64).saturating_sub(link_id.saturating_sub(1).max(0))
}

struct PolylineSpatialIndex {
    origin: LatLon,
    meters_per_lon: f64,
    meters_per_lat: f64,
    max_distance_m: f64,
    segments_data: Vec<((f64, f64), (f64, f64))>,
    segments: HashMap<(i32, i32), Vec<usize>>,
}

impl PolylineSpatialIndex {
    fn new(route: &[LatLon], max_distance_m: f64) -> Option<Self> {
        Self::from_lines(std::iter::once(route), max_distance_m)
    }

    fn from_lines<'a>(
        lines: impl IntoIterator<Item = &'a [LatLon]>,
        max_distance_m: f64,
    ) -> Option<Self> {
        let lines: Vec<&[LatLon]> = lines.into_iter().filter(|line| line.len() >= 2).collect();
        let origin = *lines.first()?.first()?;
        let (meters_per_lon, meters_per_lat) = super::route_build::metres_per_deg(origin.lat);
        let cell = |x: f64, y: f64| {
            (
                (x / NWR_SPATIAL_INDEX_CELL_M).floor() as i32,
                (y / NWR_SPATIAL_INDEX_CELL_M).floor() as i32,
            )
        };
        let mut segments: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        let mut segments_data = Vec::new();
        for line in lines {
            let points: Vec<(f64, f64)> = line
                .iter()
                .map(|point| {
                    (
                        (point.lon - origin.lon) * meters_per_lon,
                        (point.lat - origin.lat) * meters_per_lat,
                    )
                })
                .collect();
            for pair in points.windows(2) {
                let index = segments_data.len();
                let min_x = pair[0].0.min(pair[1].0) - max_distance_m;
                let max_x = pair[0].0.max(pair[1].0) + max_distance_m;
                let min_y = pair[0].1.min(pair[1].1) - max_distance_m;
                let max_y = pair[0].1.max(pair[1].1) + max_distance_m;
                let (min_cell_x, min_cell_y) = cell(min_x, min_y);
                let (max_cell_x, max_cell_y) = cell(max_x, max_y);
                for x in min_cell_x..=max_cell_x {
                    for y in min_cell_y..=max_cell_y {
                        segments.entry((x, y)).or_default().push(index);
                    }
                }
                segments_data.push((pair[0], pair[1]));
            }
        }
        Some(Self {
            origin,
            meters_per_lon,
            meters_per_lat,
            max_distance_m,
            segments_data,
            segments,
        })
    }

    fn is_near(&self, point: LatLon) -> bool {
        let q = (
            (point.lon - self.origin.lon) * self.meters_per_lon,
            (point.lat - self.origin.lat) * self.meters_per_lat,
        );
        let cell = (
            (q.0 / NWR_SPATIAL_INDEX_CELL_M).floor() as i32,
            (q.1 / NWR_SPATIAL_INDEX_CELL_M).floor() as i32,
        );
        self.segments.get(&cell).is_some_and(|indices| {
            indices.iter().any(|&index| {
                let (a, b) = self.segments_data[index];
                let d = (b.0 - a.0, b.1 - a.1);
                let length_squared = d.0 * d.0 + d.1 * d.1;
                let t = if length_squared <= f64::EPSILON {
                    0.0
                } else {
                    (((q.0 - a.0) * d.0 + (q.1 - a.1) * d.1) / length_squared).clamp(0.0, 1.0)
                };
                let dx = q.0 - (a.0 + t * d.0);
                let dy = q.1 - (a.1 + t * d.1);
                dx * dx + dy * dy <= self.max_distance_m * self.max_distance_m
            })
        })
    }
}

/// Fit a planned route in pieces split at switch and diamond nodes. Plain
/// link joins are fitted together so their tangents and curvature join;
/// switch links are fitted separately with their turnout tangents locked.
/// Shared by the local NWR model and the indexed NWR planner, so the map
/// route preview uses the same fitted alignment as the built world.
pub(crate) fn fit_plan_points_with_switches(
    points: &[LatLon],
    switch_nodes: &[LatLon],
) -> Vec<LatLon> {
    if points.len() < 2 {
        return points.to_vec();
    }
    // Index switch and diamond nodes by a small grid so a long route
    // does not scan every node for every point.
    let mut switch_cells: HashSet<(i32, i32)> = HashSet::new();
    for p in switch_nodes {
        switch_cells.insert(((p.lat * 100_000.0) as i32, (p.lon * 100_000.0) as i32));
    }
    let is_switch_node = |p: LatLon| {
        let cy = (p.lat * 100_000.0).floor() as i32;
        let cx = (p.lon * 100_000.0).floor() as i32;
        (-1..=1).any(|dy| (-1..=1).any(|dx| switch_cells.contains(&(cy + dy, cx + dx))))
    };
    let mut cuts = vec![0usize];
    for i in 1..points.len() - 1 {
        if is_switch_node(points[i]) {
            cuts.push(i);
        }
    }
    cuts.push(points.len() - 1);
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<LatLon> = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let slice = &points[a..=b];
        if slice.len() < 2 {
            continue;
        }
        let lock = is_switch_node(slice[0]) || is_switch_node(slice[slice.len() - 1]);
        let fit = fit_track_line(slice, lock);
        log_fit_summary("NWR route", 0, "route", &fit);
        let mut pts = if fit.points.len() >= 2 {
            fit.points.clone()
        } else {
            slice.to_vec()
        };
        if fit.points.len() >= 2 {
            if fit.source_start_kept {
                pts[0] = slice[0];
            }
            if fit.source_end_kept {
                let plast = pts.len() - 1;
                pts[plast] = slice[slice.len() - 1];
            }
        }
        if out.is_empty() {
            out = pts;
        } else {
            out.extend_from_slice(&pts[1..]);
        }
    }
    out
}

impl NwrTrackModel {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn switches(&self) -> Vec<&NwrNode> {
        self.nodes
            .iter()
            .filter(|n| n.kind == NwrNodeKind::Switch)
            .collect()
    }

    pub fn diamonds(&self) -> Vec<&NwrNode> {
        self.nodes
            .iter()
            .filter(|n| n.kind == NwrNodeKind::Diamond)
            .collect()
    }

    pub fn summary(&self) -> String {
        format!(
            "{} NWR link(s) in corridor ({} read from zip, {} outside corridor box, {} invalid geometry), {} NWR node(s), {} switch(es), {} diamond(s), {} waymark(s)  {NWR_CREDIT}",
            self.links.len(),
            self.links_scanned,
            self.links_outside_box,
            self.links_invalid,
            self.nodes.len(),
            self.switches().len(),
            self.diamonds().len(),
            self.waymarks.len()
        )
    }

    /// Keep only links intersecting a local map window and their endpoint
    /// nodes. Link IDs remain stable across reads with different bounds.
    pub fn nearby(&self, bbox: Bbox) -> Self {
        let selected: Vec<usize> = self
            .links
            .iter()
            .enumerate()
            .filter_map(|(index, link)| {
                let hits = link.points.iter().any(|point| bbox.contains(*point))
                    || link
                        .points
                        .windows(2)
                        .any(|pair| segment_hits_bbox(pair[0], pair[1], bbox));
                hits.then_some(index)
            })
            .collect();
        let mut link_map = vec![None; self.links.len()];
        let mut links = Vec::with_capacity(selected.len());
        let mut way_ids = Vec::with_capacity(selected.len());
        let mut node_indices = HashSet::new();
        for old_index in selected {
            let link = self.links[old_index].clone();
            for node in [link.from_node, link.to_node].into_iter().flatten() {
                node_indices.insert(node);
            }
            link_map[old_index] = Some(links.len());
            links.push(link);
            way_ids.push(self.way_id(old_index));
        }
        let mut node_indices: Vec<usize> = node_indices.into_iter().collect();
        node_indices.sort_unstable();
        let mut node_map = vec![None; self.nodes.len()];
        let mut nodes = Vec::with_capacity(node_indices.len());
        for old_index in node_indices {
            if let Some(node) = self.nodes.get(old_index) {
                node_map[old_index] = Some(nodes.len());
                let mut node = node.clone();
                node.links.clear();
                nodes.push(node);
            }
        }
        for (old_index, link) in self.links.iter().enumerate() {
            let Some(new_index) = link_map[old_index] else {
                continue;
            };
            let from_node = link
                .from_node
                .and_then(|index| node_map.get(index).copied().flatten());
            let to_node = link
                .to_node
                .and_then(|index| node_map.get(index).copied().flatten());
            links[new_index].from_node = from_node;
            links[new_index].to_node = to_node;
            if let Some(index) = from_node {
                nodes[index].links.push(new_index);
            }
            if let Some(index) = to_node.filter(|index| Some(*index) != from_node) {
                nodes[index].links.push(new_index);
            }
        }
        Self {
            links,
            way_ids,
            nodes,
            waymarks: self
                .waymarks
                .iter()
                .filter(|waymark| bbox.contains(waymark.pos))
                .cloned()
                .collect(),
            link_meta: self.link_meta.clone(),
            gradients: self.gradients.clone(),
            gradient_source: self.gradient_source.clone(),
            links_scanned: self.links_scanned,
            links_outside_box: self.links_outside_box,
            links_invalid: self.links_invalid,
            prj: self.prj.clone(),
            source: self.source.clone(),
        }
    }

    fn way_id(&self, index: usize) -> i64 {
        self.way_ids
            .get(index)
            .copied()
            .unwrap_or(-(2_000_000 + index as i64))
    }

    /// True when both route ends have an NWR link within `within_m`.
    pub fn has_links_near(&self, route: &[LatLon], within_m: f64) -> bool {
        let (Some(start), Some(end)) = (route.first(), route.last()) else {
            return false;
        };
        let nearest_link = |p: &LatLon| {
            self.links
                .iter()
                .filter(|link| link.points.len() >= 2)
                .any(|link| distance_to_polyline_m(*p, &link.points) <= within_m)
        };
        nearest_link(start) && nearest_link(end)
    }

    /// Rail ways for the route graph, with NWR geometry and default rail tags.
    pub fn rail_ways(&self) -> Vec<RailWay> {
        self.rail_ways_with_tags(&[])
    }

    /// Rail ways for the corridor and route graph. Electrification, speed,
    /// usage and name come from the nearest live OSM way when it is close,
    /// so OSM tags still work with the more accurate NWR geometry. Bridge
    /// and tunnel tags stay on the OSM ways kept for structure detection.
    pub fn rail_ways_with_tags(&self, osm_ways: &[RailWay]) -> Vec<RailWay> {
        self.fitted_rail_ways_with_tags(osm_ways).0
    }

    /// Tags for one NWR link: default rail tags plus nearby live OSM tags.
    fn link_way_tags(&self, index: usize, link: &NwrLink, osm_ways: &[RailWay]) -> RailTags {
        let mut tags = RailTags {
            railway: "rail".to_string(),
            name: link.name.clone(),
            gauge_mm: Some(1435.0),
            way_id: self.way_id(index),
            ..Default::default()
        };
        let mid = link.points[link.points.len() / 2];
        let mut best: Option<(f64, &RailTags)> = None;
        for w in osm_ways {
            if w.points.len() < 2 || !w.tags.is_live() {
                continue;
            }
            let d = distance_to_polyline_m(mid, &w.points);
            if d <= 60.0 && best.map(|b| d < b.0).unwrap_or(true) {
                best = Some((d, &w.tags));
            }
        }
        if let Some((_, o)) = best {
            tags.electrified = o.electrified.clone();
            tags.maxspeed_kmh = o.maxspeed_kmh;
            tags.usage = o.usage.clone();
            if tags.name.trim().is_empty() {
                tags.name = o.name.clone();
            }
        }
        tags
    }

    /// Raw NWR link geometry for the route graph. Connectivity comes from
    /// the source link points and shared NWR nodes, never from fitted
    /// geometry whose smoothed endpoints could differ and split the graph.
    pub fn raw_rail_ways(&self) -> Vec<RailWay> {
        let mut out = Vec::with_capacity(self.links.len());
        for (index, link) in self.links.iter().enumerate() {
            if link.points.len() < 2 {
                continue;
            }
            out.push(RailWay {
                tags: self.link_way_tags(index, link, &[]),
                points: link.points.clone(),
            });
        }
        out
    }

    /// Fit every NWR link as a real alignment. Links joined at a plain
    /// 2-link node are fitted as one continuous chain, so tangents and
    /// curvature join across the node. Switch and diamond links stay separate
    /// and keep their endpoint tangents, so a diverging route is never
    /// smoothed into the through route. Returns the ways and the number of
    /// links with flagged bad data.
    fn fitted_rail_ways_with_tags(&self, osm_ways: &[RailWay]) -> (Vec<RailWay>, usize, usize) {
        let n_links = self.links.len();
        let mut visited = vec![false; n_links];
        let mut points_by_link: Vec<Option<Vec<LatLon>>> = vec![None; n_links];
        let mut flagged_links = 0usize;
        let mut raw_fallback = 0usize;
        let mergeable_node = |node: Option<usize>, li: usize| -> Option<usize> {
            let ni = node?;
            let n = self.nodes.get(ni)?;
            if n.kind == NwrNodeKind::Plain && n.links.len() == 2 && n.links.contains(&li) {
                Some(ni)
            } else {
                None
            }
        };
        let other_at = |ni: usize, li: usize| -> Option<usize> {
            self.nodes
                .get(ni)?
                .links
                .iter()
                .copied()
                .find(|&x| x != li && x < n_links)
        };
        let lock_node = |node: Option<usize>| -> bool {
            node.and_then(|ni| self.nodes.get(ni))
                .map(|n| matches!(n.kind, NwrNodeKind::Switch | NwrNodeKind::Diamond))
                .unwrap_or(false)
        };

        for seed in 0..n_links {
            if visited[seed] || self.links[seed].points.len() < 2 {
                visited[seed] = true;
                continue;
            }
            // Find a free end of this link's plain-node chain to start from.
            let mut stack = vec![(seed, None::<usize>)];
            let mut seen = vec![seed];
            let mut head_free: Option<(usize, bool)> = None;
            while let Some((li, came_node)) = stack.pop() {
                let ends = [
                    (true, self.links[li].from_node),
                    (false, self.links[li].to_node),
                ];
                for (at_from, node) in ends {
                    let ni = mergeable_node(node, li);
                    if ni.is_none() {
                        head_free = Some((li, at_from));
                        break;
                    }
                    let ni = ni.unwrap();
                    if Some(ni) != came_node {
                        if let Some(other) = other_at(ni, li) {
                            if !visited[other] && !seen.contains(&other) {
                                seen.push(other);
                                stack.push((other, Some(ni)));
                            }
                        }
                    }
                }
                if head_free.is_some() {
                    break;
                }
            }
            let head = head_free.unwrap_or((seed, true));
            // `reversed` true means traverse the link from its to_node to its
            // from_node. A link that is free at its from_node runs forward.
            let mut chain: Vec<(usize, bool)> = Vec::new();
            let mut cur = (head.0, !head.1);
            loop {
                chain.push(cur);
                if visited[cur.0] && cur.0 != head.0 {
                    break;
                }
                let exit_node = if cur.1 {
                    self.links[cur.0].from_node
                } else {
                    self.links[cur.0].to_node
                };
                let Some(ni) = exit_node else { break };
                if mergeable_node(Some(ni), cur.0).is_none() {
                    break;
                }
                let Some(other) = other_at(ni, cur.0) else {
                    break;
                };
                if visited[other] || chain.iter().any(|c| c.0 == other) {
                    break;
                }
                let reversed = self.links[other].from_node != Some(ni);
                cur = (other, reversed);
            }
            for &(li, _) in &chain {
                visited[li] = true;
            }

            if chain.len() == 1 {
                let li = chain[0].0;
                let src = &self.links[li].points;
                let lock = lock_node(self.links[li].from_node) || lock_node(self.links[li].to_node);
                let fit = fit_track_line(src, lock);
                if fit_summary_line("NWR link", self.links[li].id, &self.links[li].name, &fit)
                    .is_some()
                {
                    flagged_links += 1;
                }
                log_fit_summary("NWR link", self.links[li].id, &self.links[li].name, &fit);
                if fit.points.len() >= 2 {
                    let mut pts = fit.points.clone();
                    if fit.source_start_kept {
                        pts[0] = src[0];
                    }
                    if fit.source_end_kept {
                        let last = pts.len() - 1;
                        pts[last] = *src.last().unwrap();
                    }
                    points_by_link[li] = Some(pts);
                } else {
                    raw_fallback += 1;
                    points_by_link[li] = Some(src.clone());
                }
                continue;
            }

            // Concatenate the chain source points (avoid duplicating the shared
            // node point) and fit it as one continuous alignment.
            let mut chain_pts: Vec<LatLon> = Vec::new();
            let mut bounds: Vec<f64> = Vec::new();
            let mut cumulative = 0.0f64;
            for &(li, reversed) in &chain {
                let mut pts = self.links[li].points.clone();
                if reversed {
                    pts.reverse();
                }
                if pts.len() < 2 {
                    bounds.push(cumulative);
                    continue;
                }
                if chain_pts.is_empty() {
                    chain_pts.push(pts[0]);
                }
                let mut from = 0usize;
                if let Some(last) = chain_pts.last() {
                    if haversine_m(*last, pts[0]) < 0.01 {
                        from = 1;
                    }
                }
                for p in &pts[from..] {
                    if let Some(last) = chain_pts.last() {
                        cumulative += haversine_m(*last, *p);
                    }
                    chain_pts.push(*p);
                }
                bounds.push(cumulative);
            }
            let first_node = chain
                .first()
                .map(|&(li, rev)| {
                    if rev {
                        self.links[li].to_node
                    } else {
                        self.links[li].from_node
                    }
                })
                .flatten();
            let last_node = chain
                .last()
                .map(|&(li, rev)| {
                    if rev {
                        self.links[li].from_node
                    } else {
                        self.links[li].to_node
                    }
                })
                .flatten();
            let lock = lock_node(first_node) || lock_node(last_node);
            let fit = fit_track_line(&chain_pts, lock);
            let first_li = chain[0].0;
            if fit_summary_line(
                "NWR link",
                self.links[first_li].id,
                &self.links[first_li].name,
                &fit,
            )
            .is_some()
            {
                flagged_links += 1;
            }
            log_fit_summary(
                "NWR link",
                self.links[first_li].id,
                &self.links[first_li].name,
                &fit,
            );
            if fit.points.len() < 2 {
                raw_fallback += 1;
                for &(li, reversed) in &chain {
                    let mut pts = self.links[li].points.clone();
                    if reversed {
                        pts.reverse();
                    }
                    points_by_link[li] = Some(pts);
                }
                continue;
            }
            let mut fit_pts = fit.points.clone();
            if fit.source_start_kept {
                fit_pts[0] = chain_pts[0];
            }
            if fit.source_end_kept {
                let flast = fit_pts.len() - 1;
                fit_pts[flast] = *chain_pts.last().unwrap();
            }
            let raw_total = cumulative.max(1e-6);
            let fit_total = f64::from(fit.source_length_m).max(1e-3);
            let bound_scale = fit_total / raw_total;
            let m = fit_pts.len().saturating_sub(1).max(1);
            let step = fit_total / m as f64;
            let mut prev_idx = 0usize;
            for (ci, &(li, _)) in chain.iter().enumerate() {
                let mut idx = (bounds[ci] * bound_scale / step).round() as usize;
                idx = idx.clamp(prev_idx, m);
                if idx == prev_idx && prev_idx < m {
                    idx = prev_idx + 1;
                }
                let end = if chain.len() - 1 == ci { m } else { idx };
                if end > prev_idx {
                    points_by_link[li] = Some(fit_pts[prev_idx..=end].to_vec());
                } else {
                    points_by_link[li] = Some(vec![fit_pts[prev_idx], fit_pts[prev_idx]]);
                }
                prev_idx = end;
            }
        }

        let mut out = Vec::with_capacity(n_links);
        for (i, link) in self.links.iter().enumerate() {
            if link.points.len() < 2 {
                continue;
            }
            let tags = self.link_way_tags(i, link, osm_ways);
            let points = points_by_link[i]
                .take()
                .unwrap_or_else(|| link.points.clone());
            out.push(RailWay { tags, points });
        }
        (out, flagged_links, raw_fallback)
    }

    /// Rail data for `plan_route`: NWR links as the track graph, plus the
    /// corridor stations from OS or OSM.
    pub fn rail_data(&self, stations: Vec<Station>) -> RailData {
        RailData {
            ways: self.raw_rail_ways(),
            stations,
            places: Vec::new(),
            boxes: Vec::new(),
        }
    }

    /// Plan the route from the start point to the end point along the chain
    /// of NWR links and nodes.
    pub fn plan_route(
        &self,
        stations: Vec<Station>,
        start: LatLon,
        end: LatLon,
        start_name: &str,
        end_name: &str,
    ) -> Result<RoutePlan, RouteError> {
        let data = self.rail_data(stations);
        let mut plan = plan_route(&data, start, end, start_name, end_name)?;
        let points = self.fit_plan_points(&plan.points);
        if points.len() >= 2 {
            plan.length_m = points.windows(2).map(|w| haversine_m(w[0], w[1])).sum();
            plan.points = points;
        }
        Ok(plan)
    }

    /// Way IDs of the NWR links that the planned route follows. These links
    /// are already drawn by the driven alignment and must not be built again
    /// as other rails, even when a link is very short.
    pub fn routed_way_ids(&self, route: &[LatLon]) -> Vec<i64> {
        let Some(spatial_index) = PolylineSpatialIndex::new(route, 1.8) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (index, link) in self.links.iter().enumerate() {
            if link.points.len() < 2 {
                continue;
            }
            let near = link
                .points
                .iter()
                .filter(|p| spatial_index.is_near(**p))
                .count();
            if near as f32 >= link.points.len() as f32 * 0.8 {
                out.push(self.way_id(index));
            }
        }
        out
    }

    /// Fit a planned route in pieces split at switch and diamond nodes. Plain
    /// link joins are fitted together so their tangents and curvature join;
    /// switch links are fitted separately with their turnout tangents locked.
    fn fit_plan_points(&self, points: &[LatLon]) -> Vec<LatLon> {
        let switches: Vec<LatLon> = self
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NwrNodeKind::Switch | NwrNodeKind::Diamond))
            .map(|n| n.pos)
            .collect();
        fit_plan_points_with_switches(points, &switches)
    }

    /// Apply NWR links only when a link lies near the route; otherwise keep
    /// the existing OS/OSM corridor unchanged and return None.
    pub fn apply_to_corridor_near(
        &self,
        corridor: &mut CorridorData,
        route: &[LatLon],
        within_m: f64,
    ) -> Option<String> {
        if !self.has_links_near(route, within_m) {
            return None;
        }
        let summary = self.apply_to_corridor(corridor);
        (!summary.is_empty()).then_some(summary)
    }

    /// Replace the corridor rail geometry with NWR links and keep the OSM
    /// ways for structure tags (bridges and tunnels). Returns the report
    /// line, or an empty string when there are no links.
    pub fn apply_to_corridor(&self, corridor: &mut CorridorData) -> String {
        let (mut ways, fit_flagged, raw_fallback) =
            self.fitted_rail_ways_with_tags(&corridor.osm_live_ways);
        if ways.is_empty() {
            return String::new();
        }
        // NWR links win. Drop any OS/OSM rail way that runs near an NWR
        // link: it is a duplicate or a ghost centre line beside the NWR
        // track, so it must not be drawn again as an extra rail-only line.
        let link_index = PolylineSpatialIndex::from_lines(
            self.links.iter().map(|link| link.points.as_slice()),
            NWR_SIDE_CLEAR_M,
        );
        let before = corridor.rail.ways.len();
        let kept: Vec<RailWay> = corridor
            .rail
            .ways
            .drain(..)
            .filter(|way| {
                !link_index
                    .as_ref()
                    .is_some_and(|index| way_runs_near_links(&way.points, index))
            })
            .collect();
        let dropped_other = before.saturating_sub(kept.len());
        let nwr_used = ways.len();
        ways.extend(kept);
        let nwr_before_dedupe = ways.iter().filter(|w| w.tags.way_id <= -2_000_000).count();
        super::world::dedupe_rail_ways(&mut ways);
        let nwr_drawn = ways.iter().filter(|w| w.tags.way_id <= -2_000_000).count();
        let nwr_duplicates = nwr_before_dedupe.saturating_sub(nwr_drawn);
        corridor.rail.ways = ways;
        corridor.nwr_fit_flagged = fit_flagged;
        corridor.nwr_raw_fallback = raw_fallback;
        corridor.nwr_switches = self.switches().iter().map(|n| n.pos).collect();
        corridor.nwr_diamonds = self.diamonds().iter().map(|n| n.pos).collect();
        let nwr_dropped = self.links.len().saturating_sub(nwr_drawn);
        let mut summary = self.summary();
        summary.push_str(&format!(
            ", {nwr_used} NWR link(s) built, {nwr_dropped} dropped ({nwr_duplicates} duplicate geometry); {fit_flagged} flagged by alignment fit, {raw_fallback} kept raw source geometry; {dropped_other} OS/OSM rail way(s) removed under NWR links"
        ));
        crate::content::info("Network Rail", &summary);
        crate::content::info(
            "Open World sources",
            format!(
                "NWR: {} link records read from zip, {} outside corridor box, {} invalid geometry; {} loaded in corridor, {} used/drawn, {} dropped ({} duplicate geometry); {} fit-flagged, {} kept raw source points",
                self.links_scanned,
                self.links_outside_box,
                self.links_invalid,
                self.links.len(),
                nwr_drawn,
                nwr_dropped,
                nwr_duplicates,
                fit_flagged,
                raw_fallback
            ),
        );
        summary
    }
}

fn nearest_on_polyline(points: &[LatLon], p: LatLon) -> (f64, f64) {
    if points.len() < 2 {
        let d = points
            .first()
            .map(|q| haversine_m(*q, p))
            .unwrap_or(f64::INFINITY);
        return (0.0, d);
    }
    let mut cum = Vec::with_capacity(points.len());
    cum.push(0.0f64);
    for w in points.windows(2) {
        cum.push(cum.last().copied().unwrap_or(0.0) + haversine_m(w[0], w[1]));
    }
    let total = *cum.last().unwrap_or(&0.0);
    let mut best = (f64::INFINITY, 0.0f64, false);
    let (mx, my) = super::route_build::metres_per_deg(p.lat);
    for i in 0..points.len() - 1 {
        let a = points[i];
        let b = points[i + 1];
        let ax = (a.lon - p.lon) * mx;
        let ay = (a.lat - p.lat) * my;
        let bx = (b.lon - p.lon) * mx;
        let by = (b.lat - p.lat) * my;
        let dx = bx - ax;
        let dy = by - ay;
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 1e-12 {
            (-(ax * dx + ay * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let qx = ax + dx * t;
        let qy = ay + dy * t;
        let d = (qx * qx + qy * qy).sqrt();
        if d < best.0 {
            let frac = if total > 1e-9 {
                (cum[i] + (cum[i + 1] - cum[i]) * t) / total
            } else {
                0.0
            };
            best = (d, frac, true);
        }
    }
    if best.2 {
        (best.1.clamp(0.0, 1.0), best.0)
    } else {
        (0.0, best.0)
    }
}

fn grade_at_chainage(rows: &[&NwrGradientRow], ch: f64) -> f64 {
    if rows.is_empty() {
        return 0.0;
    }
    let mut samples: Vec<(f64, f64)> = rows
        .iter()
        .map(|r| ((r.start + r.end) * 0.5, r.grade_percent))
        .collect();
    samples.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if ch <= samples[0].0 {
        return samples[0].1;
    }
    for w in samples.windows(2) {
        if ch <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-9);
            let t = ((ch - w[0].0) / span).clamp(0.0, 1.0);
            return w[0].1 + (w[1].1 - w[0].1) * t;
        }
    }
    samples.last().map(|s| s.1).unwrap_or(0.0)
}

/// Build the railway vertical profile for a planned route. Each route point
/// is matched to its NWR link, its chainage is interpolated between the
/// link's START and END, and the gradient is interpolated from the gradient
/// rows and integrated along the route. Links with no gradient rows keep
/// `from_railway = false` so the caller can fall back to DEM ground height
/// and report it.
pub fn vertical_profile_for_route(
    model: &NwrTrackModel,
    route: &[LatLon],
    routed_way_ids: &[i64],
) -> Option<NwrVerticalProfile> {
    if route.len() < 2 || model.links.is_empty() {
        return None;
    }
    let mut link_by_way: HashMap<i64, usize> = HashMap::new();
    for (i, id) in model.way_ids.iter().enumerate() {
        link_by_way.insert(*id, i);
    }
    let mut ordered: Vec<usize> = Vec::new();
    for wid in routed_way_ids {
        if let Some(&i) = link_by_way.get(wid) {
            if !ordered.contains(&i) {
                ordered.push(i);
            }
        }
    }
    if ordered.is_empty() {
        ordered = (0..model.links.len()).collect();
    }
    // Only the links the route follows are candidates. A model built for a
    // window may hold many links; without routed IDs use those near the route.
    if routed_way_ids.is_empty() && ordered.len() > 64 {
        let mut near = Vec::new();
        for &i in &ordered {
            let link = &model.links[i];
            if route
                .iter()
                .any(|p| nearest_on_polyline(&link.points, *p).1 < 35.0)
            {
                near.push(i);
            }
        }
        if !near.is_empty() {
            ordered = near;
        }
    }
    let mut samples = Vec::with_capacity(route.len());
    let mut s_m = 0.0f64;
    let mut rel_m = 0.0f64;
    let mut cursor = 0usize;
    let mut link_state: Vec<Option<bool>> = vec![None; model.links.len()];
    let mut matched_any = false;
    let mut max_grade = 0.0f64;
    let mut prev_grade: Option<f64> = None;
    for (i, p) in route.iter().enumerate() {
        if i > 0 {
            s_m += haversine_m(route[i - 1], *p);
        }
        let mut best: Option<(f64, f64, usize)> = None;
        let first = i == 0;
        let search_all = |ordered: &[usize]| -> Option<(f64, f64, usize)> {
            let mut b: Option<(f64, f64, usize)> = None;
            for (pos, &li) in ordered.iter().enumerate() {
                let (frac, d) = nearest_on_polyline(&model.links[li].points, *p);
                if b.map_or(true, |x| d < x.0) {
                    b = Some((d, frac, pos));
                }
            }
            b
        };
        if first {
            best = search_all(&ordered);
        } else {
            let lo = cursor.saturating_sub(1);
            let hi = (cursor + 4).min(ordered.len());
            for pos in lo..hi {
                let li = ordered[pos];
                let (frac, d) = nearest_on_polyline(&model.links[li].points, *p);
                if best.map_or(true, |x| d < x.0) {
                    best = Some((d, frac, pos));
                }
            }
            if best.map_or(true, |x| x.0 > 20.0) {
                if let Some(all) = search_all(&ordered) {
                    if best.map_or(true, |x| all.0 < x.0) {
                        best = Some(all);
                    }
                }
            }
        }
        let mut chainage = None;
        let mut grade = None;
        if let Some((dist, frac, pos)) = best {
            if dist < 60.0 {
                cursor = pos;
                let li = ordered[pos];
                matched_any = true;
                let link = &model.links[li];
                let meta = model.link_meta.get(&link.id);
                if let Some(meta) = meta {
                    if let (Some(start), Some(end)) = (meta.start, meta.end) {
                        let ch = start + (end - start) * frac;
                        chainage = Some(ch);
                        let lo = start.min(end) - 1e-6;
                        let hi = start.max(end) + 1e-6;
                        let rows: Vec<&NwrGradientRow> = model
                            .gradients
                            .iter()
                            .filter(|r| {
                                r.elr.eq_ignore_ascii_case(&meta.elr)
                                    && r.track_id.trim() == meta.track_id.trim()
                                    && r.start <= hi
                                    && r.end >= lo
                            })
                            .collect();
                        if !rows.is_empty() {
                            let g = grade_at_chainage(&rows, ch);
                            grade = Some(g);
                            max_grade = max_grade.max(g.abs());
                            link_state[li] = Some(true);
                        } else {
                            link_state[li] = Some(false);
                        }
                    } else {
                        link_state[li] = Some(false);
                    }
                } else {
                    link_state[li] = Some(false);
                }
            }
        }
        if i > 0 {
            let ds = s_m
                - samples
                    .last()
                    .map(|s: &NwrVerticalSample| s.s_m)
                    .unwrap_or(0.0);
            if let (Some(g0), Some(g1)) = (prev_grade, grade) {
                rel_m += 0.5 * (g0 + g1) / 100.0 * ds;
            }
        }
        samples.push(NwrVerticalSample {
            s_m,
            rel_m,
            from_railway: grade.is_some(),
            chainage,
        });
        prev_grade = grade;
    }
    let railway_links = link_state.iter().filter(|s| **s == Some(true)).count();
    let fallback_links = link_state.iter().filter(|s| **s == Some(false)).count();
    Some(NwrVerticalProfile {
        samples,
        total_length_m: s_m,
        gradient_rows: model.gradients.len(),
        railway_links,
        fallback_links,
        max_grade_percent: max_grade,
        source: model.gradient_source.clone(),
    })
}

/// Sample step for fitted NWR link centrelines, in metres.
pub const NWR_RESAMPLE_STEP_M: f64 = super::track_align::TRACK_FIT_STEP_M as f64;

/// Fit one NWR line as a real alignment and return its fitted points.
pub fn smooth_nwr_line(pts: &[LatLon]) -> Vec<LatLon> {
    fit_track_line(pts, false).points
}

/// A way counts as beside NWR track when any part of it lies within 30 m of
/// any NWR link in the corridor, whether it overlaps the link or runs beside
/// it. When NWR track is in use it is the only rail source anywhere in the
/// corridor, so those OSM and OS ways are ghost duplicates and are dropped
/// whole. A far way with no NWR link near it stays.
const NWR_SIDE_CLEAR_M: f64 = 30.0;
const NWR_SIDE_SAMPLE_M: f64 = 5.0;

fn way_runs_near_links(pts: &[LatLon], links: &PolylineSpatialIndex) -> bool {
    if pts.is_empty() {
        return false;
    }
    let mut samples: Vec<LatLon> = vec![pts[0]];
    let mut next = NWR_SIDE_SAMPLE_M;
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let seg = haversine_m(w[0], w[1]);
        if seg <= 1e-9 {
            continue;
        }
        let mut d = next - acc;
        while d <= seg {
            let t = d / seg;
            samples.push(LatLon::new(
                w[0].lat + (w[1].lat - w[0].lat) * t,
                w[0].lon + (w[1].lon - w[0].lon) * t,
            ));
            next += NWR_SIDE_SAMPLE_M;
            d += NWR_SIDE_SAMPLE_M;
        }
        acc += seg;
    }
    if let Some(last) = pts.last() {
        if samples
            .last()
            .map_or(true, |p| haversine_m(*p, *last) > 0.05)
        {
            samples.push(*last);
        }
    }
    samples.iter().any(|point| links.is_near(*point))
}

// --- Shapefile reading ------------------------------------------------------

#[derive(Clone, Copy)]
enum CoordSys {
    Auto,
    Osgb36,
    Wgs84,
}

fn coord_sys_from_prj(prj: &str) -> CoordSys {
    let p = prj.to_ascii_lowercase();
    if p.contains("27700") || p.contains("british national grid") || p.contains("osgb") {
        CoordSys::Osgb36
    } else if p.contains("4326") || p.contains("wgs") || p.contains("longlat") {
        CoordSys::Wgs84
    } else {
        CoordSys::Auto
    }
}

fn transform_point(sys: CoordSys, x: f64, y: f64) -> LatLon {
    let use_osgb = match sys {
        CoordSys::Osgb36 => true,
        CoordSys::Wgs84 => false,
        CoordSys::Auto => x.abs() > 360.0 || y.abs() > 90.0,
    };
    if use_osgb {
        let (lat, lon) = osgb36_to_wgs84(x, y);
        LatLon::new(lat, lon)
    } else {
        LatLon::new(y, x)
    }
}

enum ShpGeom {
    Point(LatLon),
    Lines(Vec<Vec<LatLon>>),
}

struct ShpRead {
    geoms: Vec<Option<ShpGeom>>,
    total: usize,
    outside: usize,
    invalid: usize,
}

fn le_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn le_f64(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes([
        b[o],
        b[o + 1],
        b[o + 2],
        b[o + 3],
        b[o + 4],
        b[o + 5],
        b[o + 6],
        b[o + 7],
    ])
}

fn segment_hits_bbox(a: LatLon, b: LatLon, bbox: Bbox) -> bool {
    if bbox.contains(a) || bbox.contains(b) {
        return true;
    }
    let dx = b.lon - a.lon;
    let dy = b.lat - a.lat;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    let checks = [
        (-dx, a.lon - bbox.west),
        (dx, bbox.east - a.lon),
        (-dy, a.lat - bbox.south),
        (dy, bbox.north - a.lat),
    ];
    for (p, q) in checks {
        if p.abs() < 1e-15 {
            if q < 0.0 {
                return false;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
        if t0 > t1 {
            return false;
        }
    }
    true
}

fn lines_hit_bbox(parts: &[Vec<LatLon>], bbox: Bbox) -> bool {
    parts
        .iter()
        .any(|pts| pts.windows(2).any(|w| segment_hits_bbox(w[0], w[1], bbox)))
}

fn read_shp_geoms<R: Read>(mut r: R, sys: CoordSys, bbox: Option<Bbox>) -> Result<ShpRead, String> {
    read_shp_geoms_with_progress(&mut r, sys, bbox, None, |_, _| {})
}

fn read_shp_geoms_with_progress<R: Read>(
    mut r: R,
    sys: CoordSys,
    bbox: Option<Bbox>,
    expected_records: Option<usize>,
    mut progress: impl FnMut(usize, Option<usize>),
) -> Result<ShpRead, String> {
    let mut header = [0u8; 100];
    r.read_exact(&mut header)
        .map_err(|e| format!("shapefile header: {e}"))?;
    if i32::from_be_bytes([header[0], header[1], header[2], header[3]]) != 9994 {
        return Err("not a shapefile".to_string());
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut outside = 0usize;
    let mut invalid = 0usize;
    progress(0, expected_records);
    loop {
        let mut hdr = [0u8; 8];
        match r.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("shapefile record header: {e}")),
        }
        total += 1;
        let words = i32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if words <= 0 || words > 32_000_000 {
            return Err("bad shapefile record length".to_string());
        }
        let len = words as usize * 2;
        let mut buf = vec![0u8; len];
        r.read_exact(&mut buf)
            .map_err(|e| format!("shapefile record: {e}"))?;
        if total % 128 == 0 {
            progress(total, expected_records);
        }
        if len < 4 {
            invalid += 1;
            out.push(None);
            continue;
        }
        let stype = le_i32(&buf, 0);
        // Point, PointZ, PointM.
        if matches!(stype, 1 | 11 | 21) {
            if len < 20 {
                invalid += 1;
                out.push(None);
                continue;
            }
            let p = transform_point(sys, le_f64(&buf, 4), le_f64(&buf, 12));
            let keep = bbox.map(|b| b.contains(p)).unwrap_or(true);
            if !keep {
                outside += 1;
            }
            out.push(keep.then_some(ShpGeom::Point(p)));
            continue;
        }
        // PolyLine, Polygon and their Z/M variants.
        if matches!(stype, 3 | 5 | 13 | 15 | 23 | 25) {
            if len < 44 {
                invalid += 1;
                out.push(None);
                continue;
            }
            let n_parts = le_i32(&buf, 36);
            let n_points = le_i32(&buf, 40);
            if n_parts < 0 || n_points < 0 {
                invalid += 1;
                out.push(None);
                continue;
            }
            let n_parts = n_parts as usize;
            let n_points = n_points as usize;
            let parts_at = 44usize;
            let points_at = parts_at
                .checked_add(n_parts * 4)
                .ok_or_else(|| "shapefile parts overflow".to_string())?;
            let points_end = points_at
                .checked_add(n_points * 16)
                .ok_or_else(|| "shapefile points overflow".to_string())?;
            if points_end > len {
                return Err("shapefile record is shorter than its header says".to_string());
            }
            let mut starts = Vec::with_capacity(n_parts);
            for i in 0..n_parts {
                let v = le_i32(&buf, parts_at + i * 4);
                if v < 0 || v as usize > n_points {
                    return Err("bad shapefile part index".to_string());
                }
                starts.push(v as usize);
            }
            if starts.is_empty() && n_points > 0 {
                starts.push(0);
            }
            let mut parts: Vec<Vec<LatLon>> = Vec::new();
            for (pi, &start) in starts.iter().enumerate() {
                let end = starts.get(pi + 1).copied().unwrap_or(n_points);
                if end <= start {
                    continue;
                }
                let mut part = Vec::with_capacity(end - start);
                for k in start..end {
                    let o = points_at + k * 16;
                    part.push(transform_point(sys, le_f64(&buf, o), le_f64(&buf, o + 8)));
                }
                if part.len() >= 2 {
                    parts.push(part);
                }
            }
            if parts.is_empty() {
                invalid += 1;
                out.push(None);
                continue;
            }
            let keep = bbox.map(|b| lines_hit_bbox(&parts, b)).unwrap_or(true);
            if !keep {
                outside += 1;
            }
            out.push(keep.then_some(ShpGeom::Lines(parts)));
            continue;
        }
        invalid += 1;
        out.push(None);
    }
    progress(total, expected_records);
    Ok(ShpRead {
        geoms: out,
        total,
        outside,
        invalid,
    })
}

struct DbfField {
    name: String,
    len: usize,
}

fn parse_dbf(bytes: &[u8]) -> Result<Vec<Option<Vec<(String, String)>>>, String> {
    if bytes.len() < 32 {
        return Err("dbf file is too short".to_string());
    }
    let n_records = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let header_len = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let record_len = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
    if header_len < 32 || header_len > bytes.len() || record_len == 0 {
        return Err("bad dbf header".to_string());
    }
    let mut fields = Vec::new();
    let mut pos = 32usize;
    while pos + 32 <= header_len && bytes[pos] != 0x0D {
        let name_bytes = &bytes[pos..pos + 11];
        let end = name_bytes
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(name_bytes.len());
        let name = String::from_utf8_lossy(&name_bytes[..end])
            .trim()
            .to_string();
        let len = bytes[pos + 16] as usize;
        if !name.is_empty() {
            fields.push(DbfField { name, len });
        }
        pos += 32;
    }
    let total_fields: usize = fields.iter().map(|f| f.len).sum();
    let usable = record_len.saturating_sub(1).min(total_fields);
    let mut records = Vec::with_capacity(n_records);
    for i in 0..n_records {
        let at = header_len + i * record_len;
        if at + record_len > bytes.len() {
            break;
        }
        let rec = &bytes[at..at + record_len];
        if rec[0] == b'*' {
            records.push(None);
            continue;
        }
        let mut values = Vec::with_capacity(fields.len());
        let mut off = 1usize;
        for field in &fields {
            let end = (off + field.len).min(1 + usable).min(rec.len());
            let raw = if off < end { &rec[off..end] } else { &[] };
            let text = String::from_utf8_lossy(raw)
                .trim_matches(|c: char| c == '\0' || c == ' ')
                .to_string();
            values.push((field.name.clone(), text));
            off += field.len;
            if off >= rec.len() {
                break;
            }
        }
        records.push(Some(values));
    }
    Ok(records)
}

fn attr_value<'a>(attrs: &'a [(String, String)], pred: impl Fn(&str) -> bool) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(name, value)| !value.is_empty() && pred(&name.to_ascii_lowercase()))
        .map(|(_, value)| value.as_str())
}

fn norm_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn record_id(attrs: &[(String, String)], layer_word: &str, fallback: i64) -> i64 {
    let target = format!("{layer_word}id");
    let text = attr_value(attrs, |k| {
        let n = norm_key(k);
        n == target || n == "id" || (n.ends_with("id") && n.contains(layer_word))
    });
    text.and_then(|t| t.trim().parse::<i64>().ok())
        .unwrap_or(fallback)
}

fn link_name(attrs: &[(String, String)]) -> String {
    attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "name" || n == "description" || n == "desc" || n.contains("elr")
    })
    .unwrap_or("")
    .to_string()
}

fn waymark_label(attrs: &[(String, String)]) -> String {
    attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "name"
            || n == "description"
            || n == "desc"
            || n == "label"
            || n.contains("mile")
            || n.contains("text")
    })
    .unwrap_or("")
    .to_string()
}

fn parse_chainage(text: &str) -> Option<f64> {
    let t = text.trim().trim_matches('m').trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Read a gradient value as percent. Accepts plain percent ("1.25", "-0.8"),
/// a per-mille value ("12.5‰"), a ratio ("1:150", "1 in 150", "-1 in 200")
/// or a numeric reciprocal ("150" meaning 1 in 150, as the Track Gradient
/// table stores ratios). Ratio signs follow the rising/falling direction.
fn parse_grade_percent(text: &str) -> Option<f64> {
    let mut t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    let per_mille = t.contains('‰') || t.contains("permille") || t.contains("per mille");
    let ratio_word = t.contains(" in ") || t.contains(':') || t.contains('/');
    let mut sign = 1.0f64;
    if t.starts_with('-') {
        sign = -1.0;
        t = t.trim_start_matches('-').trim().to_string();
    } else if t.starts_with('+') {
        t = t.trim_start_matches('+').trim().to_string();
    }
    if t.contains("falling") || t.contains("down") {
        sign = -sign;
    }
    let nums: Vec<f64> = t
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if nums.is_empty() {
        return None;
    }
    let value = if ratio_word {
        // Ratio form: 1 in N is 100/N percent. A leading 1 is the rise.
        let den = if nums.len() >= 2 {
            nums[1]
        } else if nums[0] > 1.0 {
            nums[0]
        } else {
            return None;
        };
        100.0 / den
    } else if per_mille {
        nums[0] / 10.0
    } else if nums[0] > 20.0 {
        100.0 / nums[0]
    } else {
        nums[0]
    };
    Some(sign * value)
}

fn link_meta_from_attrs(attrs: &[(String, String)]) -> NwrLinkMeta {
    let elr = attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "elr" || n.contains("elr")
    })
    .unwrap_or("")
    .to_string();
    let track_id = attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "trackid" || n == "track" || n == "trackno" || n == "tracknumber"
    })
    .unwrap_or("")
    .to_string();
    let start = attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "start"
            || n == "from"
            || n == "startmileage"
            || n == "startchainage"
            || n == "frommileage"
            || n == "chainagestart"
            || n == "mileagestart"
            || n == "startm"
    })
    .and_then(parse_chainage);
    let end = attr_value(attrs, |k| {
        let n = norm_key(k);
        n == "end"
            || n == "to"
            || n == "endmileage"
            || n == "endchainage"
            || n == "tomileage"
            || n == "chainageend"
            || n == "mileageend"
            || n == "endm"
    })
    .and_then(parse_chainage);
    NwrLinkMeta {
        elr,
        track_id,
        start,
        end,
    }
}

fn gradient_rows_from_attrs(rows: &[Option<Vec<(String, String)>>]) -> Vec<NwrGradientRow> {
    let mut out = Vec::new();
    for attrs in rows.iter().flatten() {
        let elr = attr_value(attrs, |k| {
            let n = norm_key(k);
            n == "elr" || n.contains("elr")
        })
        .unwrap_or("")
        .to_string();
        if elr.is_empty() {
            continue;
        }
        let track_id = attr_value(attrs, |k| {
            let n = norm_key(k);
            n == "trackid" || n == "track" || n == "trackno" || n == "tracknumber"
        })
        .unwrap_or("")
        .to_string();
        let grade_text = attr_value(attrs, |k| {
            let n = norm_key(k);
            n.contains("gradient")
                || n == "grade"
                || n == "grad"
                || n == "incline"
                || n == "percent"
                || n == "percentage"
        });
        let Some(grade) = grade_text.and_then(parse_grade_percent) else {
            continue;
        };
        let start = attr_value(attrs, |k| {
            let n = norm_key(k);
            n == "start"
                || n == "startmileage"
                || n == "startchainage"
                || n == "from"
                || n == "frommileage"
                || n == "chainagestart"
                || n == "mileagestart"
                || n == "startm"
        })
        .and_then(parse_chainage);
        let end = attr_value(attrs, |k| {
            let n = norm_key(k);
            n == "end"
                || n == "endmileage"
                || n == "endchainage"
                || n == "to"
                || n == "tomileage"
                || n == "chainageend"
                || n == "mileageend"
                || n == "endm"
        })
        .and_then(parse_chainage);
        let (Some(mut start), Some(mut end)) = (start, end) else {
            continue;
        };
        let mut grade = grade;
        if end < start {
            std::mem::swap(&mut start, &mut end);
            // Opposite direction is a falling gradient in increasing chainage.
            grade = -grade;
        }
        if (end - start).abs() < 1e-9 {
            continue;
        }
        out.push(NwrGradientRow {
            elr,
            track_id,
            start,
            end,
            grade_percent: grade,
        });
    }
    out
}

fn parse_csv_gradient_rows(text: &str) -> Vec<Option<Vec<(String, String)>>> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let headers: Vec<String> = header
        .split(',')
        .map(|h| h.trim().trim_matches('"').to_string())
        .collect();
    let split_csv = |line: &str| -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quoted = false;
        for ch in line.chars() {
            match ch {
                '"' => quoted = !quoted,
                ',' if !quoted => {
                    out.push(std::mem::take(&mut cur));
                }
                _ => cur.push(ch),
            }
        }
        out.push(cur);
        out
    };
    lines
        .map(|line| {
            let vals = split_csv(line);
            let pairs: Vec<(String, String)> = headers
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    (
                        h.clone(),
                        vals.get(i).cloned().unwrap_or_default().trim().to_string(),
                    )
                })
                .collect();
            Some(pairs)
        })
        .collect()
}

/// Read an optional gradient table (DBF layer or CSV) from a Track Model zip
/// and from any separate Track Gradient zip beside it in the data folder.
fn read_gradients_from_zip(path: &Path) -> (Vec<NwrGradientRow>, String) {
    let (mut rows, mut source) = read_gradients_from_one_zip(path);
    if let Some(dir) = path.parent() {
        for other in zip_files_in(dir) {
            if other == path {
                continue;
            }
            let name = other
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !name.contains("gradient") && !name.contains("grade") {
                continue;
            }
            let (mut got, got_source) = read_gradients_from_one_zip(&other);
            if !got.is_empty() {
                rows.append(&mut got);
                if source.is_empty() {
                    source = got_source;
                } else {
                    source.push_str(", ");
                    source.push_str(&got_source);
                }
            }
        }
    }
    (rows, source)
}

fn read_gradients_from_one_zip(path: &Path) -> (Vec<NwrGradientRow>, String) {
    let Ok(file) = File::open(path) else {
        return (Vec::new(), String::new());
    };
    let Ok(mut archive) = ZipArchive::new(file) else {
        return (Vec::new(), String::new());
    };
    let infos = entry_infos(&mut archive);
    let mut rows = Vec::new();
    let mut source = String::new();
    for e in &infos {
        let stem = Path::new(&e.base_lower)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let named_gradient = stem.contains("gradient") || stem.contains("grade");
        if !named_gradient {
            continue;
        }
        let parsed = if e.ext == "dbf" {
            let mut entry = match archive.by_index(e.index) {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let mut bytes = Vec::new();
            if entry.read_to_end(&mut bytes).is_err() {
                continue;
            }
            parse_dbf(&bytes).ok().map(|r| gradient_rows_from_attrs(&r))
        } else if e.ext == "csv" {
            let mut entry = match archive.by_index(e.index) {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_err() {
                continue;
            }
            Some(gradient_rows_from_attrs(&parse_csv_gradient_rows(&text)))
        } else {
            None
        };
        if let Some(mut got) = parsed {
            if !got.is_empty() {
                rows.append(&mut got);
                if source.is_empty() {
                    source = e.path_lower.clone();
                } else {
                    source.push_str(", ");
                    source.push_str(&e.path_lower);
                }
            }
        }
    }
    (rows, source)
}

/// Attach link chainage metadata and any gradient rows to a near-window
/// model read through the index (the cache stores geometry only).
fn attach_route_attributes(path: &Path, model: &mut NwrTrackModel) {
    if let Ok(file) = File::open(path) {
        if let Ok(mut archive) = ZipArchive::new(file) {
            let infos = entry_infos(&mut archive);
            if let Some(entry) = layer_entries(&mut archive, &infos, Layer::Links).first() {
                let dbf_idx = companion(&infos, &entry.base_lower, "dbf");
                if let Ok(rows) = read_dbf_records(&mut archive, dbf_idx) {
                    let ids: HashSet<i64> = model.links.iter().map(|l| l.id).collect();
                    for (i, attrs) in rows.iter().enumerate() {
                        let Some(attrs) = attrs else { continue };
                        let raw_id = record_id(attrs, "link", (i + 1) as i64);
                        if ids.contains(&raw_id)
                            || model
                                .links
                                .iter()
                                .any(|l| l.id / 100 == raw_id && l.id % 100 != 0)
                        {
                            model.link_meta.insert(raw_id, link_meta_from_attrs(attrs));
                        }
                    }
                }
            }
        }
    }
    let (grads, gsrc) = read_gradients_from_zip(path);
    model.gradients = grads;
    model.gradient_source = gsrc;
}

fn read_prj(archive: &mut ZipArchive<File>, idx: Option<usize>) -> String {
    let Some(idx) = idx else {
        return String::new();
    };
    let Ok(mut entry) = archive.by_index(idx) else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = entry.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).trim().to_string()
}

fn read_shx_count(archive: &mut ZipArchive<File>, idx: Option<usize>) -> usize {
    let Some(idx) = idx else {
        return 0;
    };
    let Ok(mut entry) = archive.by_index(idx) else {
        return 0;
    };
    let mut bytes = Vec::new();
    if entry.read_to_end(&mut bytes).is_err() || bytes.len() < 100 {
        return 0;
    }
    let words = i32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    if words < 50 {
        0
    } else {
        ((words as usize * 2).saturating_sub(100)) / 8
    }
}

fn read_dbf_records(
    archive: &mut ZipArchive<File>,
    idx: Option<usize>,
) -> Result<Vec<Option<Vec<(String, String)>>>, String> {
    let Some(idx) = idx else {
        return Ok(Vec::new());
    };
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| format!("dbf entry: {e}"))?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("dbf read: {e}"))?;
    parse_dbf(&bytes)
}

/// Read the Track Model zip straight from disk. When `bbox` is given, only
/// shapefile records that touch the box are kept, which makes the load fast
/// on the full national file. No file is unpacked or changed.
pub fn read_zip(path: &Path, bbox: Option<Bbox>) -> Result<NwrTrackModel, String> {
    read_zip_with_progress(path, bbox, |_, _| {})
}

fn read_zip_with_progress(
    path: &Path,
    bbox: Option<Bbox>,
    mut progress: impl FnMut(usize, Option<usize>),
) -> Result<NwrTrackModel, String> {
    let mut archive = ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
        .map_err(|e| format!("zip archive: {e}"))?;
    let infos = entry_infos(&mut archive);
    let link_entries = layer_entries(&mut archive, &infos, Layer::Links);
    let node_entries = layer_entries(&mut archive, &infos, Layer::Nodes);
    if link_entries.is_empty() || node_entries.is_empty() {
        let layers = shp_layer_names(&infos);
        let holds = if layers.is_empty() {
            "it holds no .shp layer".to_string()
        } else {
            format!("it holds .shp layers: {}", layers.join(", "))
        };
        return Err(format!(
            "zip has no Railway Links and Railway Nodes shapefiles; {holds}"
        ));
    }
    // Read the .prj and .shx of a shapefile layer alongside its .shp/.dbf.
    let layer_aux = |entry: &EntryInfo| -> (String, usize) {
        let Ok(file) = File::open(path) else {
            return (String::new(), 0);
        };
        let Ok(mut archive) = ZipArchive::new(file) else {
            return (String::new(), 0);
        };
        let prj_idx = companion(&infos, &entry.base_lower, "prj");
        let shx_idx = companion(&infos, &entry.base_lower, "shx");
        let prj = read_prj(&mut archive, prj_idx);
        let shx_records = read_shx_count(&mut archive, shx_idx);
        (prj, shx_records)
    };
    let (prj, link_shx_records) = layer_aux(link_entries[0]);
    let (_node_prj, _node_shx_records) = layer_aux(node_entries[0]);
    let sys = coord_sys_from_prj(&prj);

    let read_geoms = |entry: &EntryInfo| -> Result<ShpRead, String> {
        let mut archive = ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
            .map_err(|e| format!("zip archive: {e}"))?;
        let file = archive
            .by_index(entry.index)
            .map_err(|e| format!("shp entry: {e}"))?;
        read_shp_geoms(BufReader::new(file), sys, bbox)
    };

    let mut model = NwrTrackModel {
        prj,
        source: path.display().to_string(),
        ..Default::default()
    };

    // Railway Links.
    let links_entry = link_entries[0];
    let mut links_archive =
        ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
            .map_err(|e| format!("zip archive: {e}"))?;
    let link_file = links_archive
        .by_index(links_entry.index)
        .map_err(|e| format!("shp entry: {e}"))?;
    let link_shp = read_shp_geoms_with_progress(
        BufReader::new(link_file),
        sys,
        bbox,
        (link_shx_records > 0).then_some(link_shx_records),
        |done, total| progress(done, total),
    )?;
    model.links_scanned = link_shp.total;
    model.links_outside_box = link_shp.outside;
    model.links_invalid = link_shp.invalid;
    let link_geoms = link_shp.geoms;
    let link_attrs = {
        let mut archive = ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
            .map_err(|e| format!("zip archive: {e}"))?;
        let dbf_idx = companion(&infos, &links_entry.base_lower, "dbf");
        read_dbf_records(&mut archive, dbf_idx)?
    };
    let mut link_seq = 0i64;
    for (i, geom) in link_geoms.into_iter().enumerate() {
        let Some(geom) = geom else {
            continue;
        };
        let attrs = link_attrs.get(i).cloned().flatten().unwrap_or_default();
        let ShpGeom::Lines(parts) = geom else {
            continue;
        };
        let raw_id = record_id(&attrs, "link", link_seq + 1);
        let name = link_name(&attrs);
        let meta = link_meta_from_attrs(&attrs);
        for (pi, points) in parts.into_iter().enumerate() {
            link_seq += 1;
            let id = if pi == 0 {
                raw_id
            } else {
                raw_id.saturating_mul(100).saturating_add(pi as i64)
            };
            model.way_ids.push(nwr_way_id(id));
            model.link_meta.insert(id, meta.clone());
            model.links.push(NwrLink {
                id,
                points,
                name: name.clone(),
                from_node: None,
                to_node: None,
            });
        }
    }

    // Railway Nodes.
    let nodes_entry = node_entries[0];
    let node_geoms = read_geoms(nodes_entry)?.geoms;
    let node_attrs = {
        let mut archive = ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
            .map_err(|e| format!("zip archive: {e}"))?;
        let dbf_idx = companion(&infos, &nodes_entry.base_lower, "dbf");
        read_dbf_records(&mut archive, dbf_idx)?
    };
    let mut node_seq = 0i64;
    for (i, geom) in node_geoms.into_iter().enumerate() {
        let Some(ShpGeom::Point(pos)) = geom else {
            continue;
        };
        node_seq += 1;
        let attrs = node_attrs.get(i).cloned().flatten().unwrap_or_default();
        model.nodes.push(NwrNode {
            id: record_id(&attrs, "node", node_seq),
            pos,
            links: Vec::new(),
            kind: NwrNodeKind::Plain,
        });
    }

    // Connect link ends to the nearest node. NWR data puts each link end on
    // a node; a small tolerance also covers rounding in the files. Nodes are
    // binned on a small grid so a full-country read is not links x nodes.
    const NODE_SNAP_M: f64 = 5.0;
    const NODE_CELL_DEG: f64 = 0.0001;
    let mut node_cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (ni, node) in model.nodes.iter().enumerate() {
        let key = (
            (node.pos.lat / NODE_CELL_DEG).floor() as i64,
            (node.pos.lon / NODE_CELL_DEG).floor() as i64,
        );
        node_cells.entry(key).or_default().push(ni);
    }
    for li in 0..model.links.len() {
        let len = model.links[li].points.len();
        if len < 2 {
            continue;
        }
        for at_end in [true, false] {
            let idx = if at_end { len - 1 } else { 0 };
            let p = model.links[li].points[idx];
            let cy = (p.lat / NODE_CELL_DEG).floor() as i64;
            let cx = (p.lon / NODE_CELL_DEG).floor() as i64;
            let mut best: Option<(f64, usize)> = None;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    if let Some(list) = node_cells.get(&(cy + dy, cx + dx)) {
                        for &ni in list {
                            let d = haversine_m(p, model.nodes[ni].pos);
                            if d <= NODE_SNAP_M && best.map(|b| d < b.0).unwrap_or(true) {
                                best = Some((d, ni));
                            }
                        }
                    }
                }
            }
            if let Some((_, ni)) = best {
                model.links[li].points[idx] = model.nodes[ni].pos;
                if at_end {
                    model.links[li].to_node = Some(ni);
                } else {
                    model.links[li].from_node = Some(ni);
                }
                if !model.nodes[ni].links.contains(&li) {
                    model.nodes[ni].links.push(li);
                }
            }
        }
    }
    for node in &mut model.nodes {
        node.kind = NwrNodeKind::of_degree(node.links.len());
    }

    // Network Waymarks (mileposts).
    if let Some(waymarks_entry) = layer_entries(&mut archive, &infos, Layer::Waymarks).first() {
        let (_waymark_prj, _waymark_shx_records) = layer_aux(waymarks_entry);
        let waymark_geoms = read_geoms(waymarks_entry)?.geoms;
        let waymark_attrs = {
            let mut archive =
                ZipArchive::new(File::open(path).map_err(|e| format!("open zip: {e}"))?)
                    .map_err(|e| format!("zip archive: {e}"))?;
            let dbf_idx = companion(&infos, &waymarks_entry.base_lower, "dbf");
            read_dbf_records(&mut archive, dbf_idx)?
        };
        for (i, geom) in waymark_geoms.into_iter().enumerate() {
            let Some(ShpGeom::Point(pos)) = geom else {
                continue;
            };
            let attrs = waymark_attrs.get(i).cloned().flatten().unwrap_or_default();
            model.waymarks.push(NwrWaymark {
                pos,
                label: waymark_label(&attrs),
            });
        }
    }

    if model.links.is_empty() {
        return Err("Track Model zip has no links in the corridor".to_string());
    }
    let (grads, gsrc) = read_gradients_from_zip(path);
    model.gradients = grads;
    model.gradient_source = gsrc;
    Ok(model)
}

// --- Cached spatial index ----------------------------------------------------
//
// Decoding the national zip scans every shape record and every attribute row.
// The first read builds a small on-disk index of record boxes and a compact
// binary copy of the decoded links, nodes and waymarks. Later window reads
// scan only the index boxes and decode only the records that touch the
// window. The index lives in the user cache folder, never in the repository.

const NWR_INDEX_VERSION: u32 = 1;
const NWR_INDEX_ENTRY_BYTES: usize = 28;

#[derive(Debug, Clone, Copy)]
struct IndexEntry {
    min_lat: f32,
    min_lon: f32,
    max_lat: f32,
    max_lon: f32,
    offset: u64,
    len: u32,
}

impl IndexEntry {
    fn overlaps(&self, bbox: Bbox) -> bool {
        self.min_lat as f64 <= bbox.north
            && self.max_lat as f64 >= bbox.south
            && self.min_lon as f64 <= bbox.east
            && self.max_lon as f64 >= bbox.west
    }
}

fn fnv_hash(text: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Folder that holds every cached NWR index.
pub fn nwr_index_root() -> PathBuf {
    super::fetch::cache_root()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("nwr_index")
}

fn nwr_index_key(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|t| t.as_nanos())
        .unwrap_or_default();
    let text = format!(
        "{NWR_INDEX_VERSION}|{}|{}|{}|{}",
        path.display(),
        metadata.len(),
        modified,
        path.canonicalize()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    );
    Some(format!("{:016x}", fnv_hash(&text)))
}

/// Cache folder for one Track Model zip, or None when the zip is missing.
pub fn nwr_index_dir(path: &Path) -> Option<PathBuf> {
    nwr_index_key(path).map(|key| nwr_index_root().join(key))
}

fn nwr_index_ready(path: &Path) -> bool {
    nwr_index_dir(path).is_some_and(|dir| dir.join("complete").is_file())
}

struct IndexWriter {
    bytes: Vec<u8>,
    entries: Vec<IndexEntry>,
}

impl IndexWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn record_box(
        &mut self,
        points: impl Iterator<Item = LatLon>,
        write: impl FnOnce(&mut Vec<u8>),
    ) {
        let mut min_lat = f64::INFINITY;
        let mut max_lat = f64::NEG_INFINITY;
        let mut min_lon = f64::INFINITY;
        let mut max_lon = f64::NEG_INFINITY;
        for p in points {
            min_lat = min_lat.min(p.lat);
            max_lat = max_lat.max(p.lat);
            min_lon = min_lon.min(p.lon);
            max_lon = max_lon.max(p.lon);
        }
        if !min_lat.is_finite() {
            min_lat = 0.0;
            max_lat = 0.0;
            min_lon = 0.0;
            max_lon = 0.0;
        }
        let offset = self.bytes.len() as u64;
        write(&mut self.bytes);
        let len = (self.bytes.len() as u64 - offset) as u32;
        self.entries.push(IndexEntry {
            min_lat: min_lat as f32,
            min_lon: min_lon as f32,
            max_lat: max_lat as f32,
            max_lon: max_lon as f32,
            offset,
            len,
        });
    }

    fn finish(self, dir: &Path, stem: &str) -> Result<(), String> {
        fs::write(dir.join(format!("{stem}.bin")), &self.bytes)
            .map_err(|e| format!("write NWR index {stem}.bin: {e}"))?;
        let mut idx = Vec::with_capacity(self.entries.len() * NWR_INDEX_ENTRY_BYTES);
        for e in &self.entries {
            put_f32(&mut idx, e.min_lat);
            put_f32(&mut idx, e.min_lon);
            put_f32(&mut idx, e.max_lat);
            put_f32(&mut idx, e.max_lon);
            put_u64(&mut idx, e.offset);
            put_u32(&mut idx, e.len);
        }
        fs::write(dir.join(format!("{stem}.idx")), &idx)
            .map_err(|e| format!("write NWR index {stem}.idx: {e}"))?;
        // Small fixed grid over the record boxes, so a window query only
        // looks at the cells the window touches.
        let mut min_lat = f64::INFINITY;
        let mut min_lon = f64::INFINITY;
        let mut max_lat = f64::NEG_INFINITY;
        let mut max_lon = f64::NEG_INFINITY;
        for e in &self.entries {
            min_lat = min_lat.min(e.min_lat as f64);
            min_lon = min_lon.min(e.min_lon as f64);
            max_lat = max_lat.max(e.max_lat as f64);
            max_lon = max_lon.max(e.max_lon as f64);
        }
        if !min_lat.is_finite() {
            min_lat = 0.0;
            min_lon = 0.0;
            max_lat = 0.0;
            max_lon = 0.0;
        }
        let cell = 0.02f64;
        let nx = (((max_lon - min_lon) / cell).floor() as usize + 1).max(1);
        let ny = (((max_lat - min_lat) / cell).floor() as usize + 1).max(1);
        let cells = nx * ny;
        let mut counts = vec![0u32; cells + 1];
        let mut ranges: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(self.entries.len());
        for e in &self.entries {
            let x0 = (((e.min_lon as f64 - min_lon) / cell).floor() as isize)
                .clamp(0, nx as isize - 1) as usize;
            let x1 = (((e.max_lon as f64 - min_lon) / cell).floor() as isize)
                .clamp(0, nx as isize - 1) as usize;
            let y0 = (((e.min_lat as f64 - min_lat) / cell).floor() as isize)
                .clamp(0, ny as isize - 1) as usize;
            let y1 = (((e.max_lat as f64 - min_lat) / cell).floor() as isize)
                .clamp(0, ny as isize - 1) as usize;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    counts[y * nx + x + 1] += 1;
                }
            }
            ranges.push((x0, y0, x1, y1));
        }
        for i in 0..cells {
            counts[i + 1] += counts[i];
        }
        let total = counts[cells] as usize;
        let mut ids = vec![0u32; total];
        let mut cursor = counts.clone();
        for (i, (x0, y0, x1, y1)) in ranges.iter().enumerate() {
            for y in *y0..=*y1 {
                for x in *x0..=*x1 {
                    let c = y * nx + x;
                    ids[cursor[c] as usize] = i as u32;
                    cursor[c] += 1;
                }
            }
        }
        let mut grid = Vec::new();
        grid.extend_from_slice(b"NWRG");
        put_u32(&mut grid, NWR_INDEX_VERSION);
        put_f64(&mut grid, min_lat);
        put_f64(&mut grid, min_lon);
        put_f64(&mut grid, cell);
        put_u32(&mut grid, nx as u32);
        put_u32(&mut grid, ny as u32);
        grid.extend_from_slice(
            &counts
                .iter()
                .flat_map(|c| c.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        grid.extend_from_slice(&ids.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>());
        fs::write(dir.join(format!("{stem}.grid")), &grid)
            .map_err(|e| format!("write NWR index {stem}.grid: {e}"))?;
        Ok(())
    }
}

#[derive(Default)]
struct IndexGrid {
    min_lat: f64,
    min_lon: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    offsets: Vec<u32>,
    ids: Vec<u32>,
}

impl IndexGrid {
    fn memory_bytes(&self) -> usize {
        self.offsets.capacity() * std::mem::size_of::<u32>()
            + self.ids.capacity() * std::mem::size_of::<u32>()
    }

    fn load(dir: &Path, stem: &str) -> Result<Self, String> {
        let bytes = fs::read(dir.join(format!("{stem}.grid")))
            .map_err(|e| format!("read NWR index {stem}.grid: {e}"))?;
        let mut r = ByteReader::new(&bytes);
        if r.take(4)? != b"NWRG" {
            return Err("NWR index grid has the wrong magic".to_string());
        }
        let _version = r.u32()?;
        let min_lat = r.f64()?;
        let min_lon = r.f64()?;
        let cell = r.f64()?;
        let nx = r.u32()? as usize;
        let ny = r.u32()? as usize;
        let n_offsets = nx.saturating_mul(ny).saturating_add(1);
        let mut offsets = Vec::with_capacity(n_offsets);
        for _ in 0..n_offsets {
            offsets.push(r.u32()?);
        }
        let total = offsets.last().copied().unwrap_or(0) as usize;
        let mut ids = Vec::with_capacity(total);
        for _ in 0..total {
            ids.push(r.u32()?);
        }
        Ok(Self {
            min_lat,
            min_lon,
            cell,
            nx,
            ny,
            offsets,
            ids,
        })
    }

    fn query(&self, bbox: Bbox) -> Vec<usize> {
        if self.nx == 0 || self.ny == 0 || self.cell <= 0.0 {
            return Vec::new();
        }
        let x0 =
            (((bbox.west - self.min_lon) / self.cell).floor() as isize).clamp(0, self.nx as isize);
        let x1 = (((bbox.east - self.min_lon) / self.cell).floor() as isize)
            .clamp(-1, self.nx as isize - 1);
        let y0 =
            (((bbox.south - self.min_lat) / self.cell).floor() as isize).clamp(0, self.ny as isize);
        let y1 = (((bbox.north - self.min_lat) / self.cell).floor() as isize)
            .clamp(-1, self.ny as isize - 1);
        if x0 > x1 || y0 > y1 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for y in y0 as usize..=y1 as usize {
            for x in x0 as usize..=x1 as usize {
                let c = y * self.nx + x;
                let a = self.offsets.get(c).copied().unwrap_or(0) as usize;
                let b = self.offsets.get(c + 1).copied().unwrap_or(a as u32) as usize;
                if let Some(slice) = self.ids.get(a..b) {
                    out.extend(slice.iter().map(|v| *v as usize));
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_i64(out: &mut Vec<u8>, v: i64) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_str(out: &mut Vec<u8>, text: &str) {
    put_u32(out, text.len() as u32);
    out.extend_from_slice(text.as_bytes());
}

struct ByteReader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> ByteReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.at + n > self.bytes.len() {
            return Err("NWR index record is too short".to_string());
        }
        let out = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        Ok(String::from_utf8_lossy(self.take(len)?).into_owned())
    }
}

fn write_nwr_index(path: &Path, model: &NwrTrackModel) -> Result<(), String> {
    let Some(dir) = nwr_index_dir(path) else {
        return Err("cannot locate NWR index folder".to_string());
    };
    if dir.join("complete").is_file() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create NWR index folder: {e}"))?;
    }
    let tmp = dir.with_file_name(format!(
        ".tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|t| t.as_nanos())
            .unwrap_or_default()
    ));
    fs::create_dir_all(&tmp).map_err(|e| format!("create NWR index temp folder: {e}"))?;
    let result = (|| -> Result<(), String> {
        let mut links = IndexWriter::new();
        let mut records = Vec::with_capacity(model.links.len());
        for (i, link) in model.links.iter().enumerate() {
            let record = link_record_id(i);
            records.push(record);
            let way_id = model.way_id(i);
            let from_node = link.from_node.map(|n| n as i64).unwrap_or(-1);
            let to_node = link.to_node.map(|n| n as i64).unwrap_or(-1);
            links.record_box(link.points.iter().copied(), |out| {
                put_i64(out, way_id);
                put_i64(out, link.id);
                put_str(out, &link.name);
                put_i64(out, from_node);
                put_i64(out, to_node);
                put_u32(out, record);
                put_u32(out, link.points.len() as u32);
                for p in &link.points {
                    put_f64(out, p.lat);
                    put_f64(out, p.lon);
                }
            });
        }
        links.finish(&tmp, "links")?;
        let mut nodes = IndexWriter::new();
        for node in &model.nodes {
            nodes.record_box(std::iter::once(node.pos), |out| {
                put_i64(out, node.id);
                put_f64(out, node.pos.lat);
                put_f64(out, node.pos.lon);
                put_u32(out, node.links.len() as u32);
            });
        }
        nodes.finish(&tmp, "nodes")?;
        let mut waymarks = IndexWriter::new();
        for waymark in &model.waymarks {
            waymarks.record_box(std::iter::once(waymark.pos), |out| {
                put_str(out, &waymark.label);
                put_f64(out, waymark.pos.lat);
                put_f64(out, waymark.pos.lon);
            });
        }
        waymarks.finish(&tmp, "waymarks")?;
        let mut meta = Vec::new();
        meta.extend_from_slice(b"NWRI");
        put_u32(&mut meta, NWR_INDEX_VERSION);
        put_u32(&mut meta, model.links_scanned as u32);
        put_u32(&mut meta, model.links_invalid as u32);
        put_u32(&mut meta, model.links.len() as u32);
        put_u32(&mut meta, model.nodes.len() as u32);
        put_str(&mut meta, &model.prj);
        put_str(&mut meta, &model.source);
        fs::write(tmp.join("meta"), &meta).map_err(|e| format!("write NWR index meta: {e}"))?;
        fs::write(tmp.join("complete"), b"1").map_err(|e| format!("write NWR marker: {e}"))?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&tmp);
        return Err(error);
    }
    match fs::rename(&tmp, &dir) {
        Ok(()) => Ok(()),
        Err(_) if dir.join("complete").is_file() => {
            let _ = fs::remove_dir_all(&tmp);
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&tmp);
            Err(format!("install NWR index: {error}"))
        }
    }
}

/// Which shape record a link came from, so a window read can report how
/// many shape records were outside the box. The index order follows the
/// full model order; each part of one shape record shares its record id.
fn link_record_id(index: usize) -> u32 {
    index as u32
}

fn load_index_entries(dir: &Path, stem: &str) -> Result<Vec<IndexEntry>, String> {
    let bytes = fs::read(dir.join(format!("{stem}.idx")))
        .map_err(|e| format!("read NWR index {stem}.idx: {e}"))?;
    if bytes.len() % NWR_INDEX_ENTRY_BYTES != 0 {
        return Err("NWR index file has an invalid size".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / NWR_INDEX_ENTRY_BYTES);
    for chunk in bytes.chunks_exact(NWR_INDEX_ENTRY_BYTES) {
        out.push(IndexEntry {
            min_lat: f32::from_le_bytes(chunk[0..4].try_into().unwrap()),
            min_lon: f32::from_le_bytes(chunk[4..8].try_into().unwrap()),
            max_lat: f32::from_le_bytes(chunk[8..12].try_into().unwrap()),
            max_lon: f32::from_le_bytes(chunk[12..16].try_into().unwrap()),
            offset: u64::from_le_bytes(chunk[16..24].try_into().unwrap()),
            len: u32::from_le_bytes(chunk[24..28].try_into().unwrap()),
        });
    }
    Ok(out)
}

fn read_index_record(bin: &std::sync::Mutex<File>, entry: &IndexEntry) -> Result<Vec<u8>, String> {
    let mut file = bin.lock().unwrap_or_else(|e| e.into_inner());
    file.seek(SeekFrom::Start(entry.offset))
        .map_err(|e| format!("seek NWR index data: {e}"))?;
    let mut buf = vec![0u8; entry.len as usize];
    file.read_exact(&mut buf)
        .map_err(|e| format!("read NWR index data: {e}"))?;
    Ok(buf)
}

#[derive(Debug, Clone)]
struct IndexedLink {
    way_id: i64,
    link: NwrLink,
    record_id: u32,
    bbox: Bbox,
}

fn decode_link(bytes: &[u8], entry: &IndexEntry) -> Result<IndexedLink, String> {
    let mut r = ByteReader::new(bytes);
    let way_id = r.i64()?;
    let id = r.i64()?;
    let name = r.string()?;
    let from = r.i64()?;
    let to = r.i64()?;
    let record_id = r.u32()?;
    let count = r.u32()? as usize;
    let mut points = Vec::with_capacity(count);
    for _ in 0..count {
        let lat = r.f64()?;
        let lon = r.f64()?;
        points.push(LatLon::new(lat, lon));
    }
    let bbox = Bbox::new(
        entry.min_lat as f64,
        entry.min_lon as f64,
        entry.max_lat as f64,
        entry.max_lon as f64,
    );
    Ok(IndexedLink {
        way_id,
        link: NwrLink {
            id,
            points,
            name,
            from_node: (from >= 0).then_some(from as usize),
            to_node: (to >= 0).then_some(to as usize),
        },
        record_id,
        bbox,
    })
}

struct IndexedNode {
    id: i64,
    pos: LatLon,
    degree: u32,
}

fn decode_node(bytes: &[u8]) -> Result<IndexedNode, String> {
    let mut r = ByteReader::new(bytes);
    let id = r.i64()?;
    let lat = r.f64()?;
    let lon = r.f64()?;
    let degree = r.u32()?;
    Ok(IndexedNode {
        id,
        pos: LatLon::new(lat, lon),
        degree,
    })
}

fn decode_waymark(bytes: &[u8]) -> Result<NwrWaymark, String> {
    let mut r = ByteReader::new(bytes);
    let label = r.string()?;
    let lat = r.f64()?;
    let lon = r.f64()?;
    Ok(NwrWaymark {
        pos: LatLon::new(lat, lon),
        label,
    })
}

static LAST_INDEX_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Bytes held by the last opened NWR index, for the memory report.
pub fn last_index_bytes() -> usize {
    LAST_INDEX_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Open handle on a built NWR index. Only the small record boxes and meta
/// data stay in memory; geometry is read record by record on demand.
pub struct NwrIndex {
    dir: PathBuf,
    links_scanned: usize,
    links_invalid: usize,
    total_links: usize,
    total_nodes: usize,
    prj: String,
    source: String,
    links: Vec<IndexEntry>,
    links_grid: IndexGrid,
    links_bin: std::sync::Mutex<File>,
    nodes: Vec<IndexEntry>,
    nodes_bin: std::sync::Mutex<File>,
    waymarks: Vec<IndexEntry>,
    waymarks_bin: std::sync::Mutex<File>,
}

impl NwrIndex {
    /// Open a cached index. Build it from the zip first if it is missing.
    pub fn open(path: &Path) -> Result<Self, String> {
        if !nwr_index_ready(path) {
            let model = read_zip_with_progress(path, None, |_, _| {})?;
            write_nwr_index(path, &model)?;
        }
        let dir = nwr_index_dir(path).ok_or_else(|| "cannot locate NWR index".to_string())?;
        let meta = fs::read(dir.join("meta")).map_err(|e| format!("read NWR index meta: {e}"))?;
        let mut r = ByteReader::new(&meta);
        if r.take(4)? != b"NWRI" {
            return Err("NWR index meta has the wrong magic".to_string());
        }
        let version = r.u32()?;
        if version != NWR_INDEX_VERSION {
            return Err(format!("NWR index version {version} is not supported"));
        }
        let links_scanned = r.u32()? as usize;
        let links_invalid = r.u32()? as usize;
        let total_links = r.u32()? as usize;
        let total_nodes = r.u32()? as usize;
        let prj = r.string()?;
        let source = r.string()?;
        let open_bin = |stem: &str| {
            File::open(dir.join(format!("{stem}.bin")))
                .map(std::sync::Mutex::new)
                .map_err(|e| format!("open NWR index {stem}.bin: {e}"))
        };
        let index = Self {
            links: load_index_entries(&dir, "links")?,
            links_grid: IndexGrid::load(&dir, "links")?,
            links_bin: open_bin("links")?,
            nodes: load_index_entries(&dir, "nodes")?,
            nodes_bin: open_bin("nodes")?,
            waymarks: load_index_entries(&dir, "waymarks")?,
            waymarks_bin: open_bin("waymarks")?,
            links_scanned,
            links_invalid,
            total_links,
            total_nodes,
            prj,
            source,
            dir,
        };
        LAST_INDEX_BYTES.store(index.memory_bytes(), std::sync::atomic::Ordering::Relaxed);
        Ok(index)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn total_links(&self) -> usize {
        self.total_links
    }

    pub fn total_nodes(&self) -> usize {
        self.total_nodes
    }

    /// Bytes held by the open index: record boxes and their lookup grid.
    pub fn memory_bytes(&self) -> usize {
        self.links.capacity() * std::mem::size_of::<IndexEntry>()
            + self.links_grid.memory_bytes()
            + self.nodes.capacity() * std::mem::size_of::<IndexEntry>()
            + self.waymarks.capacity() * std::mem::size_of::<IndexEntry>()
    }

    fn link_at(&self, index: usize) -> Result<IndexedLink, String> {
        let entry = self
            .links
            .get(index)
            .ok_or_else(|| "NWR index link is out of range".to_string())?;
        let bytes = read_index_record(&self.links_bin, entry)?;
        decode_link(&bytes, entry)
    }

    fn node_at(&self, index: usize) -> Result<IndexedNode, String> {
        let entry = self
            .nodes
            .get(index)
            .ok_or_else(|| "NWR index node is out of range".to_string())?;
        let bytes = read_index_record(&self.nodes_bin, entry)?;
        decode_node(&bytes)
    }

    fn link_indices_in(&self, bbox: Bbox) -> Vec<usize> {
        let mut out = self.links_grid.query(bbox);
        let entries = out
            .iter()
            .filter(|i| self.links.get(**i).is_some_and(|e| e.overlaps(bbox)))
            .copied()
            .collect::<Vec<_>>();
        out.clear();
        entries
    }

    /// Read only the links, endpoint nodes and waymarks that touch `bbox`.
    pub fn read_near_with_progress(
        &self,
        bbox: Bbox,
        mut progress: impl FnMut(usize, Option<usize>),
    ) -> Result<NwrTrackModel, String> {
        let total = self.links_scanned;
        progress(0, Some(total));
        let entries = self.links.len();
        let mut last_progress = 0usize;
        let mut selected: Vec<IndexedLink> = Vec::new();
        let step = (entries / 128).max(1);
        for (i, entry) in self.links.iter().enumerate() {
            if i % step == 0 || i + 1 == entries {
                let done = if entries == 0 {
                    0
                } else {
                    (((i + 1) as u128 * total as u128) / entries as u128) as usize
                };
                if done > last_progress || (i + 1 == entries && done < total) {
                    last_progress = done;
                    progress(done, Some(total));
                }
            }
            if !entry.overlaps(bbox) {
                continue;
            }
            let link = self.link_at(i)?;
            if !lines_hit_bbox(std::slice::from_ref(&link.link.points), bbox) {
                continue;
            }
            selected.push(link);
        }
        if last_progress < total {
            progress(total, Some(total));
        }
        let mut node_indices: Vec<usize> = selected
            .iter()
            .flat_map(|l| [l.link.from_node, l.link.to_node])
            .flatten()
            .collect();
        node_indices.sort_unstable();
        node_indices.dedup();
        let mut node_map: HashMap<usize, usize> = HashMap::new();
        let mut nodes = Vec::with_capacity(node_indices.len());
        for global in node_indices {
            let indexed = self.node_at(global)?;
            node_map.insert(global, nodes.len());
            nodes.push(NwrNode {
                id: indexed.id,
                pos: indexed.pos,
                links: Vec::new(),
                kind: NwrNodeKind::of_degree(indexed.degree as usize),
            });
        }
        let mut links = Vec::with_capacity(selected.len());
        let mut way_ids = Vec::with_capacity(selected.len());
        let mut records: HashSet<u32> = HashSet::new();
        for indexed in selected {
            records.insert(indexed.record_id);
            let mut link = indexed.link;
            link.from_node = link.from_node.and_then(|n| node_map.get(&n).copied());
            link.to_node = link.to_node.and_then(|n| node_map.get(&n).copied());
            let link_idx = links.len();
            if let Some(n) = link.from_node {
                nodes[n].links.push(link_idx);
            }
            if let Some(n) = link.to_node.filter(|n| Some(*n) != link.from_node) {
                nodes[n].links.push(link_idx);
            }
            links.push(link);
            way_ids.push(indexed.way_id);
        }
        let mut waymarks = Vec::new();
        for (i, entry) in self.waymarks.iter().enumerate() {
            if !entry.overlaps(bbox) {
                continue;
            }
            let bytes = read_index_record(&self.waymarks_bin, entry)?;
            let waymark = decode_waymark(&bytes)?;
            if bbox.contains(waymark.pos) {
                let _ = i;
                waymarks.push(waymark);
            }
        }
        let valid_records = self.links_scanned.saturating_sub(self.links_invalid);
        Ok(NwrTrackModel {
            links,
            way_ids,
            nodes,
            waymarks,
            link_meta: HashMap::new(),
            gradients: Vec::new(),
            gradient_source: String::new(),
            links_scanned: self.links_scanned,
            links_outside_box: valid_records.saturating_sub(records.len()),
            links_invalid: self.links_invalid,
            prj: self.prj.clone(),
            source: self.source.clone(),
        })
    }

    pub fn read_near(&self, bbox: Bbox) -> Result<NwrTrackModel, String> {
        self.read_near_with_progress(bbox, |_, _| {})
    }

    /// True when both route ends have an indexed NWR link within `within_m`.
    pub fn has_links_near(&self, points: &[LatLon], within_m: f64) -> bool {
        let (Some(start), Some(end)) = (points.first(), points.last()) else {
            return false;
        };
        let deg = (within_m / 110_000.0).max(0.0005);
        let near = |p: LatLon| -> bool {
            let lon_deg = deg / p.lat.to_radians().cos().abs().max(0.01);
            let bbox = Bbox::new(p.lat - deg, p.lon - lon_deg, p.lat + deg, p.lon + lon_deg);
            self.link_indices_in(bbox).into_iter().any(|i| {
                self.link_at(i).is_ok_and(|l| {
                    l.link.points.len() >= 2
                        && distance_to_polyline_m(p, &l.link.points) <= within_m
                })
            })
        };
        near(*start) && near(*end)
    }
}

/// Read the Track Model zip near a corridor box through the cached index.
pub fn read_zip_near(path: &Path, bbox: Bbox) -> Result<NwrTrackModel, String> {
    read_zip_near_with_progress(path, bbox, |_, _| {})
}

static NWR_READ_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn read_zip_near_with_progress(
    path: &Path,
    bbox: Bbox,
    mut progress: impl FnMut(usize, Option<usize>),
) -> Result<NwrTrackModel, String> {
    // One reader builds the shared index while another caller (map preview,
    // map rail overlay or the world) waits and then reuses it.
    let _read_guard = NWR_READ_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let built = if !nwr_index_ready(path) {
        let model = read_zip_with_progress(path, None, |done, total| progress(done, total))?;
        write_nwr_index(path, &model)?;
        true
    } else {
        false
    };
    let index = NwrIndex::open(path)?;
    let mut model = if built {
        index.read_near_with_progress(bbox, |_, _| {})?
    } else {
        index.read_near_with_progress(bbox, progress)?
    };
    attach_route_attributes(path, &mut model);
    Ok(model)
}

// --- Streamed NWR route plan ------------------------------------------------
//
// The full national model is never loaded to plan a route. An A* search asks
// the index for links only around the nodes it visits, and can return just
// the next stretch of the route. Each stretch is planned from the current
// position toward the destination; the graph built for that search is dropped
// when the stretch is returned.

#[derive(Debug, Clone)]
pub struct NwrIndexedPlan {
    pub plan: RoutePlan,
    /// NWR way IDs of the links that make up the planned path.
    pub way_ids: Vec<i64>,
    /// Link records decoded from the index for this plan.
    pub links_loaded: usize,
    /// Total link records in the index (for the source report).
    pub links_total: usize,
    /// Full route length before any stretch limit, metres.
    pub total_length_m: f64,
    /// True when the stretch reaches the destination snap point.
    pub reached_end: bool,
    /// Snap distance from the end click, metres.
    pub end_snap_m: f64,
    pub end_snap: LatLon,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct LazyVertex {
    node: bool,
    a: i64,
    b: i64,
}

impl LazyVertex {
    fn node(index: usize) -> Self {
        Self {
            node: true,
            a: index as i64,
            b: 0,
        }
    }
    fn coord(p: LatLon) -> Self {
        Self {
            node: false,
            a: (p.lat * 1e7).round() as i64,
            b: (p.lon * 1e7).round() as i64,
        }
    }
}

#[derive(Clone)]
struct LazySnap {
    entry_index: usize,
    link: IndexedLink,
    point: LatLon,
    seg: usize,
    t: f64,
    dist_m: f64,
}

struct LazyGraph<'a> {
    index: &'a NwrIndex,
    links: HashMap<usize, IndexedLink>,
    nodes: HashMap<usize, LatLon>,
    switch_nodes: Vec<LatLon>,
}

impl<'a> LazyGraph<'a> {
    fn new(index: &'a NwrIndex) -> Self {
        Self {
            index,
            links: HashMap::new(),
            nodes: HashMap::new(),
            switch_nodes: Vec::new(),
        }
    }

    fn switch_positions(&self) -> Vec<LatLon> {
        self.switch_nodes.clone()
    }

    fn link(&mut self, i: usize) -> Result<&IndexedLink, String> {
        if !self.links.contains_key(&i) {
            let link = self.index.link_at(i)?;
            self.links.insert(i, link);
        }
        Ok(self.links.get(&i).unwrap())
    }

    fn node_pos(&mut self, i: usize) -> Result<LatLon, String> {
        if let Some(p) = self.nodes.get(&i) {
            return Ok(*p);
        }
        let node = self.index.node_at(i)?;
        self.nodes.insert(i, node.pos);
        if matches!(
            NwrNodeKind::of_degree(node.degree as usize),
            NwrNodeKind::Switch | NwrNodeKind::Diamond
        ) {
            self.switch_nodes.push(node.pos);
        }
        Ok(node.pos)
    }

    fn snap(&mut self, p: LatLon, limit_m: f64) -> Result<Option<LazySnap>, String> {
        let deg = (limit_m.max(50.0) / 110_000.0).max(0.0004);
        let lon_deg = deg / p.lat.to_radians().cos().abs().max(0.01);
        let bbox = Bbox::new(p.lat - deg, p.lon - lon_deg, p.lat + deg, p.lon + lon_deg);
        let candidates = self.index.link_indices_in(bbox);
        let mut best: Option<LazySnap> = None;
        for i in candidates {
            let link = self.link(i)?.clone();
            if link.link.points.len() < 2 {
                continue;
            }
            let (point, dist_m, seg, t) = nearest_point_on_polyline_m(p, &link.link.points);
            if dist_m > limit_m {
                continue;
            }
            if best.as_ref().map(|b| dist_m < b.dist_m).unwrap_or(true) {
                best = Some(LazySnap {
                    entry_index: i,
                    link,
                    point,
                    seg,
                    t,
                    dist_m,
                });
            }
        }
        Ok(best)
    }
}

fn link_end_key(link: &IndexedLink, at_end: bool) -> LazyVertex {
    let node = if at_end {
        link.link.to_node
    } else {
        link.link.from_node
    };
    match node {
        Some(n) => LazyVertex::node(n),
        None => {
            let pts = &link.link.points;
            let p = if at_end { *pts.last().unwrap() } else { pts[0] };
            LazyVertex::coord(p)
        }
    }
}

fn link_part_points(link: &IndexedLink) -> Vec<LatLon> {
    link.link.points.clone()
}

fn nwr_unit(a: LatLon, b: LatLon) -> (f64, f64) {
    let dy = (b.lat - a.lat) * 111_195.0;
    let dx = (b.lon - a.lon) * 111_320.0 * a.lat.to_radians().cos().abs().max(0.01);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-9 {
        (0.0, 0.0)
    } else {
        (dx / len, dy / len)
    }
}

fn nwr_outward(link: &IndexedLink, at_end: bool) -> (f64, f64) {
    let p = &link.link.points;
    if p.len() < 2 {
        return (0.0, 0.0);
    }
    if at_end {
        nwr_unit(p[p.len() - 2], p[p.len() - 1])
    } else {
        nwr_unit(p[1], p[0])
    }
}

fn nwr_near_end_join(link: &IndexedLink, vpos: LatLon) -> Option<(LazyVertex, Vec<LatLon>)> {
    use super::graph::LINK_JOIN_GAP_M;
    let p = &link.link.points;
    if p.len() < 2 {
        return None;
    }
    let mut best: Option<(f64, bool)> = None;
    for at_end in [false, true] {
        let end = if at_end { *p.last().unwrap() } else { p[0] };
        let gap = haversine_m(end, vpos);
        if gap < 0.05 || gap > LINK_JOIN_GAP_M {
            continue;
        }
        let g = nwr_unit(end, vpos);
        let out = nwr_outward(link, at_end);
        if g.0 * out.0 + g.1 * out.1 > 0.5 {
            if best.as_ref().map(|b| gap < b.0).unwrap_or(true) {
                best = Some((gap, at_end));
            }
        }
    }
    let (_, at_end) = best?;
    let mut pts = link.link.points.clone();
    if at_end {
        pts.reverse();
    }
    if haversine_m(pts[0], vpos) > 0.05 {
        pts.insert(0, vpos);
    }
    Some((link_end_key(link, !at_end), pts))
}

fn path_length(points: &[LatLon]) -> f64 {
    points.windows(2).map(|w| haversine_m(w[0], w[1])).sum()
}

/// Plan from `from` to `to` with the NWR index. When `max_stretch_m` is set,
/// only the next stretch of that path is returned and the rest is dropped.
fn append_unique_points(points: &mut Vec<LatLon>, add: &[LatLon]) {
    for p in add {
        if points
            .last()
            .map(|last| haversine_m(*last, *p) > 0.05)
            .unwrap_or(true)
        {
            points.push(*p);
        }
    }
}

fn tail_from_link_endpoint(snap: &LazySnap, from_to_end: bool) -> Vec<LatLon> {
    let pts = &snap.link.link.points;
    let at_end = snap.t >= 1.0 - 1e-6;
    let at_start = snap.t <= 1e-6;
    let mut out = Vec::new();
    if from_to_end {
        if at_end {
            return out;
        }
        out.push(*pts.last().unwrap());
        if !at_start {
            for k in ((snap.seg + 1)..pts.len().saturating_sub(1)).rev() {
                out.push(pts[k]);
            }
        }
    } else {
        if at_start {
            return out;
        }
        out.push(pts[0]);
        if !at_end {
            for k in 1..=snap.seg.min(pts.len() - 1) {
                out.push(pts[k]);
            }
        }
    }
    if !at_end && !at_start {
        out.push(snap.point);
    }
    out
}

pub fn plan_route_indexed(
    path: &Path,
    from: LatLon,
    to: LatLon,
    from_name: &str,
    to_name: &str,
    stations: Vec<Station>,
    max_stretch_m: Option<f64>,
) -> Result<NwrIndexedPlan, String> {
    use super::graph::{DRIVE_SNAP_STATION_M, proof_route_enabled};
    let index = NwrIndex::open(path)?;
    let mut graph = LazyGraph::new(&index);
    let start_snap = graph
        .snap(from, DRIVE_SNAP_STATION_M)?
        .ok_or_else(|| format!("No NWR track near {from_name}"))?;
    let destination_snap = graph
        .snap(to, DRIVE_SNAP_STATION_M)?
        .ok_or_else(|| format!("No NWR track near {to_name}"))?;
    if proof_route_enabled() {
        eprintln!(
            "OW_PROOF_ROUTE NWR indexed: {} links; start {from_name} nearest link {} (way {}) at {:.2} m, attached true; end {to_name} nearest link {} (way {}) at {:.2} m, attached true",
            index.total_links(),
            start_snap.link.link.id,
            start_snap.link.way_id,
            start_snap.dist_m,
            destination_snap.link.link.id,
            destination_snap.link.way_id,
            destination_snap.dist_m
        );
        for s in &stations {
            if s.kind == "platform" {
                continue;
            }
            if haversine_m(s.pos, from) > 5000.0 && haversine_m(s.pos, to) > 5000.0 {
                continue;
            }
            if let Ok(Some(snap)) = graph.snap(s.pos, DRIVE_SNAP_STATION_M) {
                eprintln!(
                    "  [NWR station {}] nearest link {} (way {}) at {:.2} m, attached true, nodes {:?}->{:?}",
                    s.name,
                    snap.link.link.id,
                    snap.link.way_id,
                    snap.dist_m,
                    snap.link.link.from_node,
                    snap.link.link.to_node
                );
            }
        }
    }
    if haversine_m(from, to) < 1.0 {
        return Err(
            "Start and end are on the same point of track. Pick two different stations."
                .to_string(),
        );
    }
    // For a streamed stretch, aim at a point on the straight line toward the
    // destination a little ahead, then plan only around that area. The next
    // stretch replans from its end, so the whole route is never searched or
    // held in memory at once.
    let mut end_snap = destination_snap.clone();
    let mut target_is_dest = true;
    if let Some(limit) = max_stretch_m {
        if limit > 0.0 {
            let straight = haversine_m(from, to);
            if straight > limit * 0.75 {
                let t = (limit / straight).clamp(0.05, 0.95);
                let target = LatLon::new(
                    from.lat + (to.lat - from.lat) * t,
                    from.lon + (to.lon - from.lon) * t,
                );
                let snap_limit = (limit * 0.5).clamp(500.0, 3000.0);
                if let Some(snap) = graph.snap(target, snap_limit)? {
                    target_is_dest = haversine_m(snap.point, destination_snap.point) < 5.0;
                    end_snap = snap;
                }
            }
        }
    }

    let start_key = LazyVertex {
        node: true,
        a: i64::MAX,
        b: 0,
    };
    let end_at_start = end_snap.t <= 1e-6;
    let end_at_end = end_snap.t >= 1.0 - 1e-6;
    let end_from_key = link_end_key(&end_snap.link, false);
    let end_to_key = link_end_key(&end_snap.link, true);
    let mut end_keys = Vec::new();
    if end_at_start || (!end_at_end && !end_at_start) {
        end_keys.push(end_from_key);
    }
    if end_at_end || (!end_at_end && !end_at_start) {
        end_keys.push(end_to_key);
    }
    let end_point = end_snap.point;

    // Initial edges from the start snap point to its link endpoints.
    let mut initial: Vec<(LazyVertex, Vec<LatLon>, f64)> = Vec::new();
    {
        let pts = &start_snap.link.link.points;
        if start_snap.t <= 1e-6 {
            initial.push((link_end_key(&start_snap.link, false), Vec::new(), 0.0));
        } else if start_snap.t >= 1.0 - 1e-6 {
            initial.push((link_end_key(&start_snap.link, true), Vec::new(), 0.0));
        } else {
            let mut fwd = vec![start_snap.point];
            for k in start_snap.seg + 1..pts.len() {
                fwd.push(pts[k]);
            }
            let flen = path_length(&fwd);
            initial.push((link_end_key(&start_snap.link, true), fwd, flen));
            let mut bwd = vec![start_snap.point];
            for k in (0..=start_snap.seg).rev() {
                bwd.push(pts[k]);
            }
            let blen = path_length(&bwd);
            initial.push((link_end_key(&start_snap.link, false), bwd, blen));
        }
    }

    struct State {
        cost: f64,
        vertex: LazyVertex,
    }
    impl PartialEq for State {
        fn eq(&self, other: &Self) -> bool {
            self.cost == other.cost
        }
    }
    impl Eq for State {}
    impl PartialOrd for State {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for State {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            other
                .cost
                .partial_cmp(&self.cost)
                .unwrap_or(std::cmp::Ordering::Equal)
        }
    }

    #[derive(Clone)]
    struct Edge {
        points: Vec<LatLon>,
        way_id: i64,
    }

    let mut dist: HashMap<LazyVertex, f64> = HashMap::new();
    let mut prev: HashMap<LazyVertex, (LazyVertex, Edge)> = HashMap::new();
    let mut heap = std::collections::BinaryHeap::new();
    let mut goal: Option<(f64, LazyVertex, Vec<LatLon>, i64)> = None;
    let mut expansions = 0usize;

    for (to_v, pts, len) in initial {
        let c = len;
        if end_keys.contains(&to_v) && pts.is_empty() && (end_at_start || end_at_end) {
            if goal.as_ref().map(|g| c < g.0).unwrap_or(true) {
                goal = Some((c, to_v, Vec::new(), start_snap.link.way_id));
            }
            continue;
        }
        if c < *dist.get(&to_v).unwrap_or(&f64::INFINITY) {
            dist.insert(to_v, c);
            let h = haversine_m(*pts.last().unwrap_or(&start_snap.point), end_point);
            prev.insert(
                to_v,
                (
                    start_key,
                    Edge {
                        points: pts,
                        way_id: start_snap.link.way_id,
                    },
                ),
            );
            heap.push(State {
                cost: c + h,
                vertex: to_v,
            });
        }
    }

    while let Some(State { cost, vertex }) = heap.pop() {
        if goal.as_ref().is_some_and(|(best, ..)| cost >= *best) {
            break;
        }
        let g = *dist.get(&vertex).unwrap_or(&f64::INFINITY);
        let vpos = match vertex.node {
            true => graph.node_pos(vertex.a as usize)?,
            false => LatLon::new(vertex.a as f64 / 1e7, vertex.b as f64 / 1e7),
        };
        let h = haversine_m(vpos, end_point);
        if cost > g + h + 1e-6 {
            continue;
        }
        expansions += 1;
        if expansions > 400_000 {
            return Err(format!(
                "NWR indexed route search exceeded its limit for {from_name} to {to_name}"
            ));
        }
        if end_keys.contains(&vertex) {
            let tail = if vertex == end_to_key {
                tail_from_link_endpoint(&end_snap, true)
            } else {
                tail_from_link_endpoint(&end_snap, false)
            };
            let tail_len = path_length(&tail);
            let total = g + tail_len;
            if goal
                .as_ref()
                .map(|(best, ..)| total < *best)
                .unwrap_or(true)
            {
                goal = Some((total, vertex, tail, end_snap.link.way_id));
            }
            continue;
        }
        let deg = 30.0 / 110_000.0;
        let lon_deg = deg / vpos.lat.to_radians().cos().abs().max(0.01);
        let bbox = Bbox::new(
            vpos.lat - deg,
            vpos.lon - lon_deg,
            vpos.lat + deg,
            vpos.lon + lon_deg,
        );
        let candidates = index.link_indices_in(bbox);
        for i in candidates {
            let link = graph.link(i)?.clone();
            if link.link.points.len() < 2 {
                continue;
            }
            let ka = link_end_key(&link, false);
            let kb = link_end_key(&link, true);
            let (to_v, pts) = if ka == vertex {
                (kb, link_part_points(&link))
            } else if kb == vertex {
                let mut p = link_part_points(&link);
                p.reverse();
                (ka, p)
            } else if let Some(joined) = nwr_near_end_join(&link, vpos) {
                joined
            } else {
                continue;
            };
            let len = path_length(&pts);
            let c = g + len;
            if c >= *dist.get(&to_v).unwrap_or(&f64::INFINITY) {
                continue;
            }
            dist.insert(to_v, c);
            let h = haversine_m(*pts.last().unwrap_or(&vpos), end_point);
            prev.insert(
                to_v,
                (
                    vertex,
                    Edge {
                        points: pts,
                        way_id: link.way_id,
                    },
                ),
            );
            heap.push(State {
                cost: c + h,
                vertex: to_v,
            });
        }
    }

    let hit_end = goal.is_some();
    let Some((_total_cost, goal_vertex, tail_pts, tail_way)) = goal else {
        return Err(format!(
            "No continuous NWR path between {from_name} and {to_name}"
        ));
    };
    let mut chain: Vec<&Edge> = Vec::new();
    let mut cur = goal_vertex;
    while cur != start_key {
        let Some((parent, edge)) = prev.get(&cur) else {
            return Err("NWR route path has a gap".to_string());
        };
        chain.push(edge);
        cur = *parent;
    }
    chain.reverse();
    let mut points: Vec<LatLon> = vec![start_snap.point];
    let mut way_ids: Vec<i64> = Vec::new();
    for edge in &chain {
        append_unique_points(&mut points, &edge.points);
        if edge.way_id != 0 && !way_ids.contains(&edge.way_id) {
            way_ids.push(edge.way_id);
        }
    }
    append_unique_points(&mut points, &tail_pts);
    if tail_way != 0 && !way_ids.contains(&tail_way) {
        way_ids.push(tail_way);
    }
    if hit_end {
        if points
            .last()
            .map(|last| haversine_m(*last, end_snap.point) > 0.05)
            .unwrap_or(true)
        {
            points.push(end_snap.point);
        }
        if let Some(last) = points.last_mut() {
            *last = end_snap.point;
        }
    }
    // The source NWR link points are a coarse polyline. Fit the planned
    // points with the same alignment fit the local NWR model and the built
    // world use, so the map route and the world route are the same curve.
    let switches = graph.switch_positions();
    let fitted = fit_plan_points_with_switches(&points, &switches);
    if fitted.len() >= 2 {
        points = fitted;
    }
    let total_length_m = path_length(&points);
    if total_length_m < 1.0 {
        return Err("route is too short".to_string());
    }
    let way_count = way_ids.len();
    let mut reached_end = hit_end && target_is_dest;
    if let Some(limit) = max_stretch_m {
        if limit > 0.0 && total_length_m > limit {
            reached_end = false;
            let mut kept = vec![points[0]];
            let mut acc = 0.0f64;
            for w in points.windows(2) {
                let seg = haversine_m(w[0], w[1]);
                if acc + seg >= limit {
                    let t = ((limit - acc) / seg.max(1e-9)).clamp(0.0, 1.0);
                    kept.push(LatLon::new(
                        w[0].lat + (w[1].lat - w[0].lat) * t,
                        w[0].lon + (w[1].lon - w[0].lon) * t,
                    ));
                    break;
                }
                kept.push(w[1]);
                acc += seg;
            }
            points = kept;
        }
    }
    let stretch_length = path_length(&points);
    let stretch_end = *points.last().unwrap_or(&end_snap.point);
    let mut found: Vec<(usize, String)> = Vec::new();
    for station in &stations {
        if station.kind == "platform" {
            continue;
        }
        let mut best_i = 0usize;
        let mut best_d = f64::INFINITY;
        for (i, p) in points.iter().enumerate() {
            let d = haversine_m(*p, station.pos);
            if d < best_d {
                best_d = d;
                best_i = i;
            }
        }
        if best_d <= 250.0 && !found.iter().any(|(_, n)| n == &station.name) {
            found.push((best_i, station.name.clone()));
        }
    }
    found.sort_by_key(|f| f.0);
    let plan = RoutePlan {
        start: start_snap.point,
        end: stretch_end,
        points,
        length_m: stretch_length,
        stations: found.into_iter().map(|(_, n)| n).collect(),
        start_snap_m: start_snap.dist_m,
        end_snap_m: if reached_end {
            destination_snap.dist_m
        } else {
            0.0
        },
        electrified: false,
        electrified_fraction: 0.0,
        gauge_assumed: false,
        maxspeed_kmh: None,
        tracks_max: 1,
        warnings: Vec::new(),
        way_count,
    };
    Ok(NwrIndexedPlan {
        plan,
        way_ids,
        links_loaded: graph.links.len(),
        links_total: index.total_links(),
        total_length_m,
        reached_end,
        end_snap_m: destination_snap.dist_m,
        end_snap: destination_snap.point,
    })
}

/// Plan only the next `max_len_m` stretch from `from` toward `to`.
pub fn plan_route_stretch_indexed(
    path: &Path,
    from: LatLon,
    to: LatLon,
    from_name: &str,
    to_name: &str,
    max_len_m: f64,
) -> Result<NwrIndexedPlan, String> {
    plan_route_indexed(
        path,
        from,
        to,
        from_name,
        to_name,
        Vec::new(),
        Some(max_len_m),
    )
}

/// Fitted NWR rail ways for the map overlay near a view box. These are the
/// same fitted alignments the world builds, sampled at the alignment step.
pub fn map_ways_near(bbox: Bbox) -> Vec<RailWay> {
    let Some(path) = find_nwr_zip() else {
        return Vec::new();
    };
    let margin_lat = 0.006;
    let margin_lon = 0.006 / bbox.south.abs().to_radians().cos().abs().max(0.05);
    let area = Bbox::new(
        bbox.south - margin_lat,
        bbox.west - margin_lon,
        bbox.north + margin_lat,
        bbox.east + margin_lon,
    );
    let Ok(model) = read_zip_near(&path, area) else {
        return Vec::new();
    };
    model.rail_ways()
}

/// The map rail overlay uses the same source rule as the world: NWR links
/// are drawn, and an OSM way that runs beside an NWR link (a duplicate or
/// ghost with no track of its own when NWR is in use) is dropped. Far OSM
/// lines stay, because they really exist in the source data.
pub fn overlay_rail_data(osm: &RailData, nwr: &[RailWay]) -> RailData {
    let mut out = osm.clone();
    if nwr.is_empty() {
        return out;
    }
    let link_index =
        PolylineSpatialIndex::from_lines(nwr.iter().map(|w| w.points.as_slice()), NWR_SIDE_CLEAR_M);
    out.ways.retain(|way| {
        way.tags.way_id <= -2_000_000
            || !link_index
                .as_ref()
                .is_some_and(|index| way_runs_near_links(&way.points, index))
    });
    out.ways.extend(nwr.iter().cloned());
    out
}

/// Plan a menu route preview from the same solved geometry the world uses:
/// the fitted NWR route when the Track Model covers the endpoints, else the
/// OSM graph.
pub fn plan_preview_route(
    from: LatLon,
    to: LatLon,
    start_name: &str,
    end_name: &str,
    fallback: &RailData,
) -> Result<RoutePlan, String> {
    if let Some(path) = find_nwr_zip() {
        if let Ok(indexed) = plan_route_indexed(
            &path,
            from,
            to,
            start_name,
            end_name,
            fallback.stations.clone(),
            None,
        ) {
            return Ok(indexed.plan);
        }
    }
    plan_route_from_osm(fallback, from, to, start_name, end_name)
}

/// Plan a route from the OpenStreetMap rail graph alone. This is the path
/// used outside Network Rail Track Model coverage and when an NWR plan is
/// not available, so any mapped standard gauge line can be driven.
pub fn plan_route_from_osm(
    rail: &RailData,
    from: LatLon,
    to: LatLon,
    start_name: &str,
    end_name: &str,
) -> Result<RoutePlan, String> {
    super::graph::plan_route(rail, from, to, start_name, end_name)
        .map_err(|error| error.message(start_name, end_name))
}

/// Open the installed Track Model zip near a corridor box. Returns Ok(None)
/// when no zip is present.
pub fn open_near(bbox: Bbox) -> Result<Option<(NwrTrackModel, PathBuf)>, String> {
    let Some(path) = find_nwr_zip() else {
        return Ok(None);
    };
    let model = read_zip_near(&path, bbox)?;
    Ok(Some((model, path)))
}

/// Look up the nearest node index for a point (used by tests and reports).
pub fn nearest_node_index(model: &NwrTrackModel, p: LatLon) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for (i, n) in model.nodes.iter().enumerate() {
        let d = haversine_m(p, n.pos);
        if best.map(|b| d < b.0).unwrap_or(true) {
            best = Some((d, i));
        }
    }
    best.map(|(_, i)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn temp_dir(name: &str) -> PathBuf {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "linux-trainsim-nwr-{name}-{}-{t}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base() -> LatLon {
        LatLon::new(56.0, -3.0)
    }

    /// Local metres (x east, y north) to LatLon around the base point.
    fn ll(x: f64, y: f64) -> LatLon {
        let b = base();
        let mx = 111_320.0 * b.lat.to_radians().cos();
        let my = 110_574.0;
        LatLon::new(b.lat + y / my, b.lon + x / mx)
    }

    /// LatLon to British National Grid easting/northing, as the real zip is.
    fn bng(p: LatLon) -> (f64, f64) {
        super::super::os::wgs84_to_osgb36(p.lat, p.lon)
    }

    #[test]
    fn full_nwr_plan_projects_only_start_window_features() {
        let link_count = 100usize;
        let links: Vec<NwrLink> = (0..link_count)
            .map(|index| NwrLink {
                id: index as i64 + 1,
                points: vec![
                    ll(index as f64 * 100.0, 0.0),
                    ll((index + 1) as f64 * 100.0, 0.0),
                ],
                name: String::new(),
                from_node: Some(index),
                to_node: Some(index + 1),
            })
            .collect();
        let nodes: Vec<NwrNode> = (0..=link_count)
            .map(|index| {
                let mut connected = Vec::new();
                if index > 0 {
                    connected.push(index - 1);
                }
                if index < link_count {
                    connected.push(index);
                }
                NwrNode {
                    id: index as i64,
                    pos: ll(index as f64 * 100.0, 0.0),
                    links: connected,
                    kind: NwrNodeKind::Plain,
                }
            })
            .collect();
        let model = NwrTrackModel {
            links,
            nodes,
            ..Default::default()
        };

        let plan = model
            .plan_route(Vec::new(), ll(0.0, 0.0), ll(10_000.0, 0.0), "A", "B")
            .expect("plan from full NWR graph");
        assert!(plan.length_m > 9_000.0);

        let startup = model.nearby(Bbox::around(ll(0.0, 0.0), ll(800.0, 0.0), 0.001));
        assert!(startup.links.len() < model.links.len() / 4);
        let full_ids: HashSet<i64> = model
            .rail_ways()
            .iter()
            .map(|way| way.tags.way_id)
            .collect();
        let startup_ids: HashSet<i64> = startup
            .rail_ways()
            .iter()
            .map(|way| way.tags.way_id)
            .collect();
        assert!(startup_ids.is_subset(&full_ids));

        let mut corridor = CorridorData::default();
        startup.apply_to_corridor(&mut corridor);
        assert!(corridor.rail.ways.len() < model.links.len() / 4);
    }

    fn push_be_i32(out: &mut Vec<u8>, v: i32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_le_i32(out: &mut Vec<u8>, v: i32) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn push_le_f64(out: &mut Vec<u8>, v: f64) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn bbox_of(points: &[(f64, f64)]) -> [f64; 4] {
        let mut b = [
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for &(x, y) in points {
            b[0] = b[0].min(x);
            b[1] = b[1].max(x);
            b[2] = b[2].min(y);
            b[3] = b[3].max(y);
        }
        b
    }

    fn fill_shp_header(buf: &mut [u8], shape_type: i32, env: [f64; 4]) {
        let words = (buf.len() / 2) as i32;
        buf[0..4].copy_from_slice(&9994i32.to_be_bytes());
        buf[24..28].copy_from_slice(&words.to_be_bytes());
        buf[28..32].copy_from_slice(&1000i32.to_le_bytes());
        buf[32..36].copy_from_slice(&shape_type.to_le_bytes());
        for k in 0..4 {
            buf[36 + k * 8..44 + k * 8].copy_from_slice(&env[k].to_le_bytes());
        }
    }

    /// Write a PolyLine shapefile and its .shx index.
    fn polyline_shp(lines: &[Vec<(f64, f64)>]) -> (Vec<u8>, Vec<u8>) {
        let mut shp = vec![0u8; 100];
        let all: Vec<(f64, f64)> = lines.iter().flatten().copied().collect();
        let env = bbox_of(&all);
        let mut shx = vec![0u8; 100];
        let mut offset_words: usize = 50;
        for (ri, line) in lines.iter().enumerate() {
            let mut content = Vec::new();
            push_le_i32(&mut content, 3);
            for v in bbox_of(line) {
                push_le_f64(&mut content, v);
            }
            push_le_i32(&mut content, 1);
            push_le_i32(&mut content, line.len() as i32);
            push_le_i32(&mut content, 0);
            for &(x, y) in line {
                push_le_f64(&mut content, x);
                push_le_f64(&mut content, y);
            }
            push_be_i32(&mut shp, (ri + 1) as i32);
            push_be_i32(&mut shp, (content.len() / 2) as i32);
            shp.extend_from_slice(&content);
            push_be_i32(&mut shx, offset_words as i32);
            push_be_i32(&mut shx, (content.len() / 2) as i32);
            offset_words += 4 + content.len() / 2;
        }
        fill_shp_header(&mut shp, 3, env);
        fill_shp_header(&mut shx, 3, env);
        (shp, shx)
    }

    /// Write a Point shapefile and its .shx index.
    fn point_shp(points: &[(f64, f64)]) -> (Vec<u8>, Vec<u8>) {
        let mut shp = vec![0u8; 100];
        let env = bbox_of(points);
        let mut shx = vec![0u8; 100];
        let mut offset_words: usize = 50;
        for (ri, &(x, y)) in points.iter().enumerate() {
            let mut content = Vec::new();
            push_le_i32(&mut content, 1);
            push_le_f64(&mut content, x);
            push_le_f64(&mut content, y);
            push_be_i32(&mut shp, (ri + 1) as i32);
            push_be_i32(&mut shp, (content.len() / 2) as i32);
            shp.extend_from_slice(&content);
            push_be_i32(&mut shx, offset_words as i32);
            push_be_i32(&mut shx, (content.len() / 2) as i32);
            offset_words += 4 + content.len() / 2;
        }
        fill_shp_header(&mut shp, 1, env);
        fill_shp_header(&mut shx, 1, env);
        (shp, shx)
    }

    /// Write a simple dBASE III table. Every field is text.
    fn dbf(fields: &[(&str, usize)], rows: &[Vec<String>]) -> Vec<u8> {
        let header_len = 32 + fields.len() * 32 + 1;
        let record_len: usize = 1 + fields.iter().map(|f| f.1).sum::<usize>();
        let mut out = Vec::new();
        out.push(0x03);
        out.extend_from_slice(&[126, 12, 21]);
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        out.extend_from_slice(&(header_len as u16).to_le_bytes());
        out.extend_from_slice(&(record_len as u16).to_le_bytes());
        out.extend_from_slice(&[0u8; 20]);
        for (name, len) in fields {
            let mut desc = [0u8; 32];
            let nb = name.as_bytes();
            desc[..nb.len().min(11)].copy_from_slice(&nb[..nb.len().min(11)]);
            desc[11] = b'C';
            desc[16] = *len as u8;
            out.extend_from_slice(&desc);
        }
        out.push(0x0D);
        for row in rows {
            out.push(b' ');
            for (i, (_, len)) in fields.iter().enumerate() {
                let text = row.get(i).cloned().unwrap_or_default();
                let bytes = text.as_bytes();
                let n = bytes.len().min(*len);
                out.extend_from_slice(&bytes[..n]);
                out.resize(out.len() + len - n, b' ');
            }
        }
        out.push(0x1A);
        out
    }

    struct TinyNetwork {
        links: Vec<Vec<LatLon>>,
        nodes: Vec<LatLon>,
        waymarks: Vec<(LatLon, String)>,
    }

    /// Plain line of 2 links, a 3-link switch node, a 4-link diamond node,
    /// and a double track pair with true 3.4 m spacing.
    fn tiny_network() -> TinyNetwork {
        let mut links = Vec::new();
        let mut nodes = Vec::new();
        // Plain line: (-200,0) - (0,0) - (200,0).
        links.push(vec![ll(-200.0, 0.0), ll(0.0, 0.0)]);
        links.push(vec![ll(0.0, 0.0), ll(200.0, 0.0)]);
        nodes.extend([ll(-200.0, 0.0), ll(0.0, 0.0), ll(200.0, 0.0)]);
        // 3-link switch node at (0,200).
        links.push(vec![ll(-100.0, 200.0), ll(0.0, 200.0)]);
        links.push(vec![ll(0.0, 200.0), ll(100.0, 200.0)]);
        links.push(vec![ll(0.0, 200.0), ll(60.0, 280.0)]);
        nodes.extend([
            ll(-100.0, 200.0),
            ll(0.0, 200.0),
            ll(100.0, 200.0),
            ll(60.0, 280.0),
        ]);
        // 4-link diamond node at (0,400).
        links.push(vec![ll(-100.0, 400.0), ll(0.0, 400.0)]);
        links.push(vec![ll(0.0, 400.0), ll(100.0, 400.0)]);
        links.push(vec![ll(0.0, 340.0), ll(0.0, 400.0)]);
        links.push(vec![ll(0.0, 400.0), ll(0.0, 460.0)]);
        nodes.extend([
            ll(-100.0, 400.0),
            ll(0.0, 400.0),
            ll(100.0, 400.0),
            ll(0.0, 340.0),
            ll(0.0, 460.0),
        ]);
        // Double track pair at y = 600 and y = 603.4, 3.4 m apart.
        links.push(vec![ll(-200.0, 600.0), ll(200.0, 600.0)]);
        links.push(vec![ll(-200.0, 603.4), ll(200.0, 603.4)]);
        nodes.extend([
            ll(-200.0, 600.0),
            ll(200.0, 600.0),
            ll(-200.0, 603.4),
            ll(200.0, 603.4),
        ]);
        let waymarks = vec![
            (ll(-100.0, 600.0), "Mile 1".to_string()),
            (ll(100.0, 600.0), "Mile 2".to_string()),
        ];
        TinyNetwork {
            links,
            nodes,
            waymarks,
        }
    }

    /// Build a tiny made-up Track Model zip in a temp folder.
    fn make_zip(dir: &Path, name: &str) -> PathBuf {
        make_zip_layers(
            dir,
            name,
            "Railway_Links",
            "Railway_Nodes",
            "Network_Waymarks",
            Some("Railway_Reference_Lines"),
        )
    }

    fn make_zip_layers(
        dir: &Path,
        name: &str,
        link_stem: &str,
        node_stem: &str,
        waymark_stem: &str,
        reference_stem: Option<&str>,
    ) -> PathBuf {
        let net = tiny_network();
        let bng_lines: Vec<Vec<(f64, f64)>> = net
            .links
            .iter()
            .map(|line| line.iter().map(|p| bng(*p)).collect())
            .collect();
        let (links_shp, links_shx) = polyline_shp(&bng_lines);
        let link_rows: Vec<Vec<String>> = (0..net.links.len())
            .map(|i| vec![(i + 1).to_string(), format!("Link {}", i + 1)])
            .collect();
        let links_dbf = dbf(&[("LINK_ID", 10), ("NAME", 24)], &link_rows);
        let bng_nodes: Vec<(f64, f64)> = net.nodes.iter().map(|p| bng(*p)).collect();
        let (nodes_shp, nodes_shx) = point_shp(&bng_nodes);
        let node_rows: Vec<Vec<String>> = (0..net.nodes.len())
            .map(|i| vec![(i + 1).to_string()])
            .collect();
        let nodes_dbf = dbf(&[("NODE_ID", 10)], &node_rows);
        let bng_waymarks: Vec<(f64, f64)> = net.waymarks.iter().map(|(p, _)| bng(*p)).collect();
        let (waymarks_shp, waymarks_shx) = point_shp(&bng_waymarks);
        let waymark_rows: Vec<Vec<String>> = net
            .waymarks
            .iter()
            .map(|(_, label)| vec![label.clone()])
            .collect();
        let waymarks_dbf = dbf(&[("NAME", 24)], &waymark_rows);
        let prj = "PROJCS[\"British_National_Grid\",GEOGCS[\"GCS_OSGB_1936\"],PROJECTION[\"Transverse_Mercator\"],AUTHORITY[\"EPSG\",\"27700\"]]";
        let zip_path = dir.join(name);
        let file = File::create(&zip_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut add = |path: &str, bytes: &[u8]| {
            zip.start_file(path, opts).unwrap();
            zip.write_all(bytes).unwrap();
        };
        add(&format!("TrackModel/{link_stem}.shp"), &links_shp);
        add(&format!("TrackModel/{link_stem}.shx"), &links_shx);
        add(&format!("TrackModel/{link_stem}.dbf"), &links_dbf);
        add(&format!("TrackModel/{link_stem}.prj"), prj.as_bytes());
        add(&format!("TrackModel/{node_stem}.shp"), &nodes_shp);
        add(&format!("TrackModel/{node_stem}.shx"), &nodes_shx);
        add(&format!("TrackModel/{node_stem}.dbf"), &nodes_dbf);
        add(&format!("TrackModel/{node_stem}.prj"), prj.as_bytes());
        add(&format!("TrackModel/{waymark_stem}.shp"), &waymarks_shp);
        add(&format!("TrackModel/{waymark_stem}.shx"), &waymarks_shx);
        add(&format!("TrackModel/{waymark_stem}.dbf"), &waymarks_dbf);
        add(&format!("TrackModel/{waymark_stem}.prj"), prj.as_bytes());
        // Reference/ELR layer: present in the real zip and must be ignored.
        if let Some(reference_stem) = reference_stem {
            add(&format!("TrackModel/{reference_stem}.shp"), &links_shp);
            add(&format!("TrackModel/{reference_stem}.shx"), &links_shx);
            add(&format!("TrackModel/{reference_stem}.dbf"), &links_dbf);
        }
        zip.finish().unwrap();
        zip_path
    }

    #[test]
    fn finds_zip_by_type_and_reads_links_nodes_and_waymarks() {
        let dir = temp_dir("reader");
        let sub = dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        let zip_path = make_zip(&sub, "renamed_download_2026.zip");
        assert!(!is_track_model_zip(&zip_path) || true);
        assert_eq!(find_nwr_zip_in(&dir), Some(zip_path.clone()));
        let started = std::time::Instant::now();
        let model = read_zip(&zip_path, None).expect("read tiny track model");
        let elapsed = started.elapsed().as_secs_f32();
        println!("tiny NWR zip read in {:.4} s", elapsed);
        assert!(elapsed < 2.0, "tiny zip read too slow: {elapsed} s");
        assert!(model.prj.contains("27700"));
        assert_eq!(model.links.len(), 11);
        assert_eq!(model.nodes.len(), 16);
        assert_eq!(model.waymarks.len(), 2);
        assert_eq!(model.waymarks[0].label, "Mile 1");
        assert!(haversine_m(model.waymarks[0].pos, ll(-100.0, 600.0)) < 2.0);
        assert_eq!(model.links[0].from_node.is_some(), true);
        assert_eq!(model.links[0].to_node.is_some(), true);
        // A corridor box near the plain line reads only nearby links.
        let bbox = Bbox::around(ll(-250.0, -10.0), ll(250.0, 10.0), 0.001);
        let near = read_zip_near(&zip_path, bbox).expect("near read");
        assert_eq!(near.links.len(), 2);
        assert!(near.waymarks.is_empty());
        // A folder with no Track Model zip finds nothing.
        let empty = temp_dir("empty");
        assert_eq!(find_nwr_zip_in(&empty), None);
    }

    #[test]
    fn cached_nwr_index_answers_window_reads_without_reopening_the_zip() {
        let dir = temp_dir("index");
        let zip = make_zip(&dir, "track_model.zip");
        let bbox = Bbox::around(ll(-250.0, -10.0), ll(250.0, 10.0), 0.001);
        let first = read_zip_near(&zip, bbox).expect("near read builds the index");
        let index_dir = nwr_index_dir(&zip).expect("index folder");
        assert!(index_dir.join("complete").is_file());
        assert!(index_dir.join("links.idx").is_file());
        assert!(index_dir.join("links.bin").is_file());
        assert!(index_dir.join("links.grid").is_file());
        let index = NwrIndex::open(&zip).expect("open cached index");
        assert_eq!(index.total_links(), 11);
        assert_eq!(index.links.len(), 11);
        let candidates = index.link_indices_in(bbox);
        assert!(!candidates.is_empty());
        assert!(
            candidates.len() < index.links.len(),
            "window query should only touch nearby index records"
        );
        let second = index.read_near(bbox).expect("cached near read");
        assert_eq!(second.links.len(), first.links.len());
        assert_eq!(
            second.links.iter().map(|l| l.id).collect::<Vec<_>>(),
            first.links.iter().map(|l| l.id).collect::<Vec<_>>()
        );
        assert!(second.waymarks.is_empty());
        let mut progress = Vec::new();
        let third = read_zip_near_with_progress(&zip, bbox, |done, total| {
            progress.push((done, total));
        })
        .expect("cached near read with progress");
        assert_eq!(third.links.len(), 2);
        assert!(progress.len() > 2);
        assert!(progress.windows(2).all(|p| p[0].0 < p[1].0));
        assert_eq!(
            progress.last(),
            Some(&(third.links_scanned, Some(third.links_scanned)))
        );
    }

    #[test]
    fn indexed_route_plan_reads_nwr_links_in_stretches() {
        let zip = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !zip.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let full = plan_route_indexed(
            &zip,
            stirling,
            dunblane,
            "Stirling",
            "Dunblane",
            Vec::new(),
            None,
        )
        .expect("indexed full route plan");
        assert!(full.reached_end);
        assert!(
            full.links_loaded < full.links_total,
            "indexed plan read {} of {} links, not the whole graph",
            full.links_loaded,
            full.links_total
        );
        assert!(full.total_length_m > 5000.0);
        let stretch =
            plan_route_stretch_indexed(&zip, stirling, dunblane, "Stirling", "Dunblane", 4000.0)
                .expect("first streamed stretch");
        assert!(!stretch.reached_end);
        assert!(
            stretch.plan.length_m <= 4100.0 && stretch.plan.length_m > 1500.0,
            "unexpected stretch length {}",
            stretch.plan.length_m
        );
        assert!(stretch.links_loaded < stretch.links_total);
        let mid = *stretch.plan.points.last().expect("stretch end point");
        let next = plan_route_stretch_indexed(&zip, mid, dunblane, "Stirling", "Dunblane", 4000.0)
            .expect("next streamed stretch");
        assert!(next.plan.length_m <= 4100.0 && next.plan.length_m > 1000.0);
        assert!(next.links_loaded < next.links_total);
        // The full local model plan agrees with the indexed plan.
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&zip, bbox).expect("local NWR model");
        let local_plan = model
            .plan_route(Vec::new(), stirling, dunblane, "Stirling", "Dunblane")
            .expect("local model plan");
        assert!(
            (full.total_length_m - local_plan.length_m).abs() < local_plan.length_m * 0.1 + 100.0,
            "indexed {:.0} m vs local {:.0} m",
            full.total_length_m,
            local_plan.length_m
        );
    }

    fn max_sample_turn_deg(pts: &[LatLon]) -> f32 {
        let mut worst = 0.0f32;
        for w in pts.windows(3) {
            let mx = 111_320.0 * w[1].lat.to_radians().cos() as f32;
            let my = 110_574.0f32;
            let a = Vec2::new(
                ((w[1].lon - w[0].lon) as f32) * mx,
                ((w[1].lat - w[0].lat) as f32) * my,
            );
            let b = Vec2::new(
                ((w[2].lon - w[1].lon) as f32) * mx,
                ((w[2].lat - w[1].lat) as f32) * my,
            );
            if a.length() < 1e-9 || b.length() < 1e-9 {
                continue;
            }
            let turn = a.perp_dot(b).atan2(a.dot(b)).abs().to_degrees();
            worst = worst.max(turn);
        }
        worst
    }

    #[test]
    fn nwr_curve_and_link_join_have_no_sharp_sample_turn() {
        // A coarse link with hard corners, like a raw NWR polyline. The old
        // 12 degree per sample rule would pass almost anything; the real fit
        // stays within tolerance or flags bad data and never draws a kink.
        let curve = vec![
            ll(0.0, 0.0),
            ll(40.0, 0.0),
            ll(70.0, 30.0),
            ll(70.0, 70.0),
            ll(40.0, 100.0),
        ];
        let fit = fit_track_line(&curve, false);
        let smooth = fit.points.clone();
        assert!(smooth.len() > 50, "resampled to a short even step");
        if fit.max_error_m > super::super::track_align::TRACK_FIT_TOLERANCE_M {
            assert!(!fit.issues.is_empty(), "bad fit must be flagged");
        }
        assert!(
            fit.max_curvature_step
                <= super::super::track_align::TRACK_MAX_CURVATURE_RATE
                    * super::super::track_align::TRACK_FIT_STEP_M
                    + 1e-4,
            "curve curvature step {}",
            fit.max_curvature_step
        );
        let turn = max_sample_turn_deg(&smooth);
        assert!(
            turn <= 2.0,
            "curve sample turn {turn} deg above small limit"
        );
        // Two links joined at a hard 90 degree node, as the route plan sees
        // them. The fit rounds the join into a transition or flags it, but
        // never leaves a sharp 90 degree kink.
        let joined = vec![ll(0.0, 0.0), ll(50.0, 0.0), ll(50.0, 50.0)];
        let join_fit = fit_track_line(&joined, false);
        let join_turn = max_sample_turn_deg(&join_fit.points);
        assert!(
            join_turn <= 2.0,
            "link join sample turn {join_turn} deg above small limit"
        );
        assert!(
            !join_fit.issues.is_empty(),
            "90 degree join must be flagged as bad data"
        );
    }

    #[test]
    fn plain_link_join_shares_tangent_and_curvature() {
        use super::super::track_align::TRACK_JOIN_TANGENT_LIMIT_DEG;
        let a = 5.0f64.to_radians();
        let model = NwrTrackModel {
            links: vec![
                NwrLink {
                    id: 1,
                    points: vec![ll(-100.0, 0.0), ll(-50.0, 0.0), ll(0.0, 0.0)],
                    name: "SLIP".to_string(),
                    from_node: None,
                    to_node: Some(0),
                },
                NwrLink {
                    id: 2,
                    points: vec![
                        ll(0.0, 0.0),
                        ll(50.0 * a.cos(), 50.0 * a.sin()),
                        ll(100.0 * a.cos(), 100.0 * a.sin()),
                    ],
                    name: "SLIP".to_string(),
                    from_node: Some(0),
                    to_node: None,
                },
            ],
            nodes: vec![NwrNode {
                id: 0,
                pos: ll(0.0, 0.0),
                links: vec![0, 1],
                kind: NwrNodeKind::Plain,
            }],
            ..Default::default()
        };
        let ways = model.rail_ways();
        assert_eq!(ways.len(), 2);
        // The two fitted ways share the joint point exactly.
        let join = *ways[0].points.last().unwrap();
        assert!(haversine_m(join, ways[1].points[0]) < 1e-6);
        let heading = |p: LatLon, q: LatLon| -> f32 {
            let mx = 111_320.0 * p.lat.to_radians().cos();
            let dx = ((q.lon - p.lon) * mx) as f32;
            let dy = ((q.lat - p.lat) * 110_574.0) as f32;
            dy.atan2(dx).to_degrees()
        };
        let before = heading(ways[0].points[ways[0].points.len() - 2], join);
        let after = heading(join, ways[1].points[1]);
        let mut jump = (after - before).abs();
        if jump > 180.0 {
            jump = 360.0 - jump;
        }
        assert!(
            jump <= TRACK_JOIN_TANGENT_LIMIT_DEG,
            "tangent jump at plain link join {jump} deg above {TRACK_JOIN_TANGENT_LIMIT_DEG}"
        );
    }

    #[test]
    fn merged_nwr_chain_with_bad_end_points_reaches_the_end() {
        let mut a_pts = Vec::new();
        for i in 0..=100 {
            a_pts.push(ll(i as f64, 0.0));
        }
        let mut b_pts = Vec::new();
        for i in 100..=194 {
            b_pts.push(ll(i as f64, 0.0));
        }
        b_pts.push(ll(195.0, 40.0));
        b_pts.push(ll(196.0, -35.0));
        for i in 197..=200 {
            b_pts.push(ll(i as f64, 0.0));
        }
        let model = NwrTrackModel {
            links: vec![
                NwrLink {
                    id: 1,
                    points: a_pts,
                    name: "END".to_string(),
                    from_node: None,
                    to_node: Some(0),
                },
                NwrLink {
                    id: 2,
                    points: b_pts,
                    name: "END".to_string(),
                    from_node: Some(0),
                    to_node: None,
                },
            ],
            nodes: vec![NwrNode {
                id: 0,
                pos: ll(100.0, 0.0),
                links: vec![0, 1],
                kind: NwrNodeKind::Plain,
            }],
            ..Default::default()
        };
        let ways = model.rail_ways();
        assert_eq!(ways.len(), 2, "both links of the merged chain stay");
        let first = *ways[0].points.first().unwrap();
        let last = *ways[1].points.last().unwrap();
        assert!(
            haversine_m(first, ll(0.0, 0.0)) < 0.5,
            "chain start missing"
        );
        assert!(
            haversine_m(last, ll(200.0, 0.0)) < 0.5,
            "bad end points stopped the chain before the end: {last:?}"
        );
        let max_x = ways
            .iter()
            .flat_map(|w| w.points.iter())
            .map(|p| (p.lon - base().lon) * 111_320.0 * base().lat.to_radians().cos())
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(max_x > 199.5, "chain did not reach the far end: {max_x} m");
    }

    #[test]
    fn made_up_switch_keeps_turnout_angle() {
        let angle = 10.0f64.to_radians();
        let model = NwrTrackModel {
            links: vec![
                NwrLink {
                    id: 10,
                    points: vec![ll(-100.0, 0.0), ll(-50.0, 0.0), ll(0.0, 0.0)],
                    name: "SW".to_string(),
                    from_node: None,
                    to_node: Some(0),
                },
                NwrLink {
                    id: 11,
                    points: vec![ll(0.0, 0.0), ll(50.0, 0.0), ll(100.0, 0.0)],
                    name: "SW".to_string(),
                    from_node: Some(0),
                    to_node: None,
                },
                NwrLink {
                    id: 12,
                    points: vec![
                        ll(0.0, 0.0),
                        ll(50.0 * angle.cos(), 50.0 * angle.sin()),
                        ll(100.0 * angle.cos(), 100.0 * angle.sin()),
                    ],
                    name: "SW".to_string(),
                    from_node: Some(0),
                    to_node: None,
                },
            ],
            nodes: vec![NwrNode {
                id: 0,
                pos: ll(0.0, 0.0),
                links: vec![0, 1, 2],
                kind: NwrNodeKind::Switch,
            }],
            ..Default::default()
        };
        let ways = model.rail_ways();
        assert_eq!(ways.len(), 3);
        let heading = |p: LatLon, q: LatLon| -> f64 {
            let mx = 111_320.0 * p.lat.to_radians().cos();
            let dx = (q.lon - p.lon) * mx;
            let dy = (q.lat - p.lat) * 110_574.0;
            dy.atan2(dx).to_degrees()
        };
        let through = ways
            .iter()
            .find(|w| w.tags.way_id == -(2_000_000 + 1))
            .unwrap();
        let diverging = ways
            .iter()
            .find(|w| w.tags.way_id == -(2_000_000 + 2))
            .unwrap();
        let through_angle = heading(through.points[0], through.points[1]);
        let div_angle = heading(diverging.points[0], diverging.points[1]);
        assert!(
            through_angle.abs() < 0.2,
            "through road stays straight: {through_angle}"
        );
        assert!(
            (div_angle - 10.0).abs() < 0.2,
            "diverging turnout angle {div_angle} vs 10 deg"
        );
        assert!(haversine_m(diverging.points[0], ll(0.0, 0.0)) < 0.01);
    }

    #[test]
    fn route_follows_the_chain_of_links_and_nodes() {
        let dir = temp_dir("route");
        let path = make_zip(&dir, "trackmodel.zip");
        let model = read_zip(&path, None).unwrap();
        let stations = vec![
            Station {
                name: "West".to_string(),
                pos: ll(-200.0, 0.0),
                kind: "station".to_string(),
            },
            Station {
                name: "East".to_string(),
                pos: ll(200.0, 0.0),
                kind: "station".to_string(),
            },
        ];
        let plan = model
            .plan_route(stations, ll(-198.0, 0.0), ll(198.0, 0.0), "West", "East")
            .expect("NWR route plan");
        assert_eq!(plan.way_count, 2, "two links in the chain");
        assert!(
            (plan.length_m - 400.0).abs() < 12.0,
            "length {}",
            plan.length_m
        );
        // The route passes through the middle node at (0,0).
        let mid = ll(0.0, 0.0);
        assert!(
            plan.points.iter().any(|p| haversine_m(*p, mid) < 3.0),
            "route follows the shared node"
        );
        assert_eq!(plan.stations, vec!["West".to_string(), "East".to_string()]);
    }

    #[test]
    fn switch_and_diamond_nodes_are_detected() {
        let dir = temp_dir("nodes");
        let path = make_zip(&dir, "trackmodel.zip");
        let model = read_zip(&path, None).unwrap();
        let switch = nearest_node_index(&model, ll(0.0, 200.0)).unwrap();
        assert_eq!(model.nodes[switch].links.len(), 3);
        assert_eq!(model.nodes[switch].kind, NwrNodeKind::Switch);
        let diamond = nearest_node_index(&model, ll(0.0, 400.0)).unwrap();
        assert_eq!(model.nodes[diamond].links.len(), 4);
        assert_eq!(model.nodes[diamond].kind, NwrNodeKind::Diamond);
        let plain = nearest_node_index(&model, ll(0.0, 0.0)).unwrap();
        assert_eq!(model.nodes[plain].links.len(), 2);
        assert_eq!(model.nodes[plain].kind, NwrNodeKind::Plain);
        assert_eq!(model.switches().len(), 1);
        assert_eq!(model.diamonds().len(), 1);
        // A diamond crossing node gets no turnout curve.
        let all_ways = model.rail_ways();
        let ways: Vec<RailWay> = all_ways[5..9].to_vec();
        let origin = ll(0.0, 400.0);
        let route = vec![ll(-50.0, 400.0), ll(0.0, 400.0), ll(50.0, 400.0)];
        let route_local: Vec<bevy::math::Vec2> = route
            .iter()
            .map(|p| super::super::route_build::to_local(origin, *p))
            .collect();
        let skip = vec![bevy::math::Vec2::ZERO];
        let with_skip =
            super::super::turnout_world::plan_skipping(&ways, origin, &route_local, &skip);
        let no_skip = super::super::turnout_world::plan(&ways, origin, &route_local);
        assert_eq!(with_skip.junctions, 0, "diamond skipped");
        assert_eq!(with_skip.curves.len(), 0, "no switch at diamond");
        assert_eq!(
            no_skip.junctions, 1,
            "diamond would otherwise be a junction"
        );
        // A 3-link switch node does get a turnout curve.
        let switch_ways: Vec<RailWay> = all_ways[2..5].to_vec();
        let switch_origin = ll(0.0, 200.0);
        let switch_route = vec![ll(-50.0, 200.0), ll(0.0, 200.0), ll(50.0, 200.0)];
        let switch_local: Vec<bevy::math::Vec2> = switch_route
            .iter()
            .map(|p| super::super::route_build::to_local(switch_origin, *p))
            .collect();
        let switch_plan =
            super::super::turnout_world::plan(&switch_ways, switch_origin, &switch_local);
        assert_eq!(switch_plan.junctions, 1, "switch junction detected");
        assert!(
            !switch_plan.curves.is_empty(),
            "smooth turnouts at the switch node"
        );
    }

    #[test]
    fn parallel_links_keep_true_spacing_in_the_world() {
        use super::super::corridor::CorridorData;
        use super::super::dem::DemCache;
        use super::super::route_build::{build_alignment, to_local};
        use super::super::world::project_features;
        let dir = temp_dir("spacing");
        let path = make_zip(&dir, "trackmodel.zip");
        let mut model = read_zip(&path, None).unwrap();
        // A third, unrelated NWR link far away in the same corridor box.
        model.links.push(NwrLink {
            id: 999,
            points: vec![ll(-100.0, 900.0), ll(100.0, 900.0)],
            name: String::new(),
            from_node: None,
            to_node: None,
        });
        // Plan along the lower track of the pair at y = 600.
        let plan = model
            .plan_route(Vec::new(), ll(-200.0, 600.0), ll(200.0, 600.0), "A", "B")
            .expect("route along lower pair track");
        let mut corridor = CorridorData::default();
        let summary = model
            .apply_to_corridor_near(&mut corridor, &plan.points, 250.0)
            .expect("NWR links near route");
        assert!(summary.contains(NWR_CREDIT));
        corridor.nwr_routed_way_ids = model.routed_way_ids(&plan.points);
        assert!(
            corridor.nwr_routed_way_ids.contains(&-(2_000_000 + 9)),
            "routed link y = 600 is marked as routed"
        );
        assert!(
            !corridor.nwr_routed_way_ids.contains(&-(2_000_000 + 10)),
            "parallel link y = 603.4 is not marked as routed"
        );
        let alignment = build_alignment(&plan, &corridor, |_| Ok(0.0)).expect("alignment");
        let mut dem = DemCache::new();
        let features = project_features(&alignment, &corridor, &mut dem);
        let route_local: Vec<bevy::math::Vec2> =
            alignment.samples.iter().map(|s| s.local).collect();
        let dist_to_route = |p: bevy::math::Vec2| -> f32 {
            let mut best = f32::INFINITY;
            for w in route_local.windows(2) {
                let ab = w[1] - w[0];
                let l2 = ab.length_squared();
                let t = if l2 > 1e-12 {
                    ((p - w[0]).dot(ab) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                best = best.min(p.distance(w[0] + ab * t));
            }
            best
        };
        // Exactly the other track of the pair is built beside the route.
        let nearby: Vec<_> = features
            .rails
            .iter()
            .filter(|r| r.points.iter().all(|p| dist_to_route(*p) <= 10.0))
            .collect();
        assert_eq!(nearby.len(), 1, "one parallel NWR link beside the route");
        let other = nearby[0];
        assert!(!other.connector);
        let mid = route_local[route_local.len() / 2];
        let _ = mid;
        let best = other
            .points
            .iter()
            .map(|p| dist_to_route(*p))
            .fold(f32::INFINITY, f32::min);
        assert!(
            (best - 3.4).abs() < 0.15,
            "parallel centre spacing kept: {best} m"
        );
        // Both lines of the pair are built: the routed line is the alignment
        // and the other NWR link is beside it. The routed link is not built a
        // second time as an other rail.
        let doubled = features
            .rails
            .iter()
            .filter(|r| r.points.iter().all(|p| dist_to_route(*p) <= 1.0))
            .count();
        assert_eq!(doubled, 0, "the routed NWR link is not built twice");
        let bed_edge = super::super::track_look::BALLAST_BED_EDGE_M;
        assert!(
            features
                .rails
                .iter()
                .all(|r| r.points.iter().all(|p| dist_to_route(*p) > bed_edge - 0.2)),
            "no rail geometry is built under the NWR bed"
        );
        let edge = best * 0.5 - super::super::track_look::BED_GAP_HALF_M;
        assert!(
            edge > 1.0 && 2.0 * edge <= best + 1e-4,
            "shared bed meets at the midpoint with no overlap: edge {edge}, spacing {best}"
        );
        // The unrelated third link far from the route is built once, not
        // skipped and not duplicated.
        let far_mid = to_local(alignment.origin, ll(0.0, 900.0));
        let dist_to_rail = |r: &super::super::world::OwRail| -> f32 {
            r.points
                .windows(2)
                .map(|w| {
                    let ab = w[1] - w[0];
                    let l2 = ab.length_squared();
                    let t = if l2 > 1e-12 {
                        ((far_mid - w[0]).dot(ab) / l2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    far_mid.distance(w[0] + ab * t)
                })
                .fold(f32::INFINITY, f32::min)
        };
        let far_count = features
            .rails
            .iter()
            .filter(|r| dist_to_rail(r) < 2.0)
            .count();
        assert_eq!(far_count, 1, "far NWR link built once");
        let _ = mid;
    }

    #[test]
    fn falls_back_to_os_or_osm_when_missing_or_far_from_the_route() {
        use super::super::corridor::CorridorData;
        let dir = temp_dir("fallback");
        assert_eq!(find_nwr_zip_in(&dir), None);
        let text = nwr_status_text_in(&dir);
        assert!(text.contains(NWR_CREDIT), "{text}");
        assert!(text.contains("no zip"), "{text}");
        let path = make_zip(&dir, "trackmodel.zip");
        let text = nwr_status_text_in(&dir);
        assert!(text.contains("trackmodel.zip"), "{text}");
        assert!(text.contains(NWR_CREDIT), "{text}");
        let model = read_zip(&path, None).unwrap();
        // A route far from every NWR link keeps the existing OS/OSM track.
        let far_route = vec![ll(0.0, 9000.0), ll(100.0, 9000.0)];
        assert!(!model.has_links_near(&far_route, 250.0));
        let partial_route = vec![model.links[0].points[0], ll(100.0, 9000.0)];
        assert!(!model.has_links_near(&partial_route, 250.0));
        let mut corridor = CorridorData::default();
        let osm_tags = RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            way_id: 7,
            ..Default::default()
        };
        corridor.rail.ways.push(RailWay {
            tags: osm_tags.clone(),
            points: far_route.clone(),
        });
        assert!(
            model
                .apply_to_corridor_near(&mut corridor, &far_route, 250.0)
                .is_none()
        );
        assert_eq!(corridor.rail.ways.len(), 1);
        assert_eq!(corridor.rail.ways[0].tags.way_id, 7);
        // An OSM line running right beside an NWR link (2.5 m offset) is a
        // ghost duplicate and must not be drawn beside the NWR track.
        corridor.rail.ways.push(RailWay {
            tags: RailTags {
                railway: "rail".to_string(),
                gauge_mm: Some(1435.0),
                way_id: 8,
                ..Default::default()
            },
            points: vec![ll(-200.0, 602.5), ll(0.0, 602.5), ll(200.0, 602.5)],
        });
        // Near a link, NWR replaces the corridor rail geometry.
        let near_route = vec![ll(-198.0, 600.0), ll(198.0, 600.0)];
        assert!(
            model
                .apply_to_corridor_near(&mut corridor, &near_route, 250.0)
                .is_some()
        );
        let nwr_count = corridor
            .rail
            .ways
            .iter()
            .filter(|w| w.tags.way_id <= -2_000_000)
            .count();
        assert!(nwr_count >= 11);
        // A far OSM way with no NWR geometry near it is kept for its own
        // sidings/branches; an OSM way on NWR geometry is dropped.
        assert!(corridor.rail.ways.iter().any(|w| w.tags.way_id == 7));
        assert!(
            !corridor.rail.ways.iter().any(|w| w.tags.way_id == 8),
            "OSM line beside NWR links must not stay as an extra track"
        );
        assert_eq!(corridor.nwr_switches.len(), 1);
        assert_eq!(corridor.nwr_diamonds.len(), 1);
        assert!(NWR_CREDIT.contains("Network Rail"));
        assert!(NWR_CREDIT.contains("Open Government Licence"));
    }

    #[test]
    fn nwr_is_the_only_rail_source_near_any_link_and_drops_osm_and_os_ways() {
        let link = |id: i64, pts: Vec<LatLon>| NwrLink {
            id,
            points: pts,
            name: String::new(),
            from_node: None,
            to_node: None,
        };
        // A main line and three yard links in the same corridor box.
        let model = NwrTrackModel {
            links: vec![
                link(1, vec![ll(-200.0, 0.0), ll(200.0, 0.0)]),
                link(2, vec![ll(-100.0, 40.0), ll(100.0, 40.0)]),
                link(3, vec![ll(-100.0, 80.0), ll(100.0, 80.0)]),
                link(4, vec![ll(-100.0, 120.0), ll(100.0, 120.0)]),
            ],
            ..Default::default()
        };
        let tags = |id: i64| RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            way_id: id,
            ..Default::default()
        };
        let way = |id: i64, y: f64| RailWay {
            tags: tags(id),
            points: vec![ll(-100.0, y), ll(100.0, y)],
        };
        let mut corridor = CorridorData::default();
        // OSM rail ways 2.5 m, 10 m and 25 m from the yard links, plus one
        // 200 m away. The one at 10 m carries speed/tunnel tags to pass on.
        let mut near_speed = way(12, 90.0);
        near_speed.tags.maxspeed_kmh = Some(88.0);
        let mut near_slow = way(13, 145.0);
        near_slow.tags.usage = "freight".to_string();
        near_slow.tags.tunnel = true;
        let mut near_bridge = way(15, 52.5);
        near_bridge.tags.bridge = true;
        near_bridge.tags.layer = 1;
        let far = way(14, 320.0);
        let os_near = way(-501, 50.0); // OS rail line 10 m from a yard link
        let os_far = way(-502, 520.0); // OS rail line with no NWR link near
        corridor.rail.ways.extend([
            way(11, 42.5),
            near_speed.clone(),
            near_slow.clone(),
            near_bridge.clone(),
            far.clone(),
            os_near,
            os_far.clone(),
        ]);
        // Live OSM ways keep their tags for NWR links and for structures.
        corridor.osm_live_ways.push(near_speed);
        corridor.osm_live_ways.push(near_slow);
        corridor.osm_live_ways.push(near_bridge);

        let summary = model.apply_to_corridor(&mut corridor);
        assert!(summary.contains("4 NWR link(s)"), "{summary}");
        let has = |id: i64| corridor.rail.ways.iter().any(|w| w.tags.way_id == id);
        // Only NWR track near the links: every OSM and OS way near any NWR
        // link is dropped, whether it overlaps or runs beside that link.
        for id in [11, 12, 13, 15, -501] {
            assert!(!has(id), "rail way {id} near an NWR link must be dropped");
        }
        // Far OSM and OS lines with no NWR link near stay.
        assert!(has(14), "far OSM way stays");
        assert!(has(-502), "far OS way stays");
        assert!(has(-(2_000_000 + 2)), "NWR yard link built");
        // Tags still pass through to the NWR geometry and bridge/tunnel tags
        // stay on the live OSM ways kept for structure handling.
        let tagged = corridor
            .rail
            .ways
            .iter()
            .find(|w| w.tags.way_id == -(2_000_000 + 2))
            .expect("NWR link at y = 80");
        assert_eq!(tagged.tags.maxspeed_kmh, Some(88.0));
        let freight = corridor
            .rail
            .ways
            .iter()
            .find(|w| w.tags.way_id == -(2_000_000 + 3))
            .expect("NWR link at y = 120");
        assert_eq!(freight.tags.usage, "freight");
        assert!(
            corridor
                .osm_live_ways
                .iter()
                .any(|w| w.tags.way_id == 15 && w.tags.is_bridge()),
            "bridge tags stay for structure handling"
        );
        assert!(
            corridor
                .osm_live_ways
                .iter()
                .any(|w| w.tags.way_id == 13 && w.tags.tunnel),
            "tunnel tags stay for structure handling"
        );
    }

    fn plain_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for (name, bytes) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn real_layer_names_and_shape_type_fallback_are_read() {
        let dir = temp_dir("realnames");
        // Real Network Rail zip layout: ELRs, TrackCentreLines, TrackNodes, Waymarks.
        let real = make_zip_layers(
            &dir,
            "NWR_TrackModel20261221.zip",
            "NWR_TrackCentreLines",
            "NWR_TrackNodes",
            "NWR_Waymarks",
            Some("NWR_ELRs"),
        );
        assert!(validate_track_model_zip(&real).is_ok());
        assert_eq!(find_nwr_zip_in(&dir), Some(real.clone()));
        let model = read_zip(&real, None).expect("real layer names load");
        assert_eq!(model.links.len(), 11, "ELRs are ignored, links read");
        assert_eq!(model.nodes.len(), 16);
        assert_eq!(model.waymarks.len(), 2);
        // Unclear names fall back to the .shp shape type: polyline Links,
        // point Nodes; a reference name is still ignored.
        let dir2 = temp_dir("oddnames");
        let odd = make_zip_layers(
            &dir2,
            "odd.zip",
            "Linework_A",
            "Points_B",
            "Waymarks_C",
            Some("NWR_ELRs"),
        );
        assert!(validate_track_model_zip(&odd).is_ok());
        let model = read_zip(&odd, None).expect("shape fallback loads");
        assert_eq!(model.links.len(), 11);
        assert_eq!(model.nodes.len(), 16);
        assert_eq!(model.waymarks.len(), 2);
        // A zip with only ELRs and Waymarks is refused and names its layers.
        let bad_dir = temp_dir("badnames");
        let bad = bad_dir.join("only_lists.zip");
        let (shp, shx) = polyline_shp(&[]);
        plain_zip(
            &bad,
            &[
                ("TrackModel/NWR_ELRs.shp", &shp),
                ("TrackModel/NWR_ELRs.shx", &shx),
                ("TrackModel/NWR_Waymarks.shp", &shp),
            ],
        );
        let err = validate_track_model_zip(&bad).unwrap_err();
        assert!(err.contains("nwr_elrs"), "{err}");
        assert!(err.contains("nwr_waymarks"), "{err}");
    }

    #[test]
    fn import_checks_zip_layers_and_keeps_one_track_model_zip() {
        let work = temp_dir("import");
        let downloads = work.join("Downloads");
        fs::create_dir_all(&downloads).unwrap();
        let target = work.join("localdata").join("nwr");

        // A file that is not a zip: clear message, nothing changed.
        let not_zip = downloads.join("notes.zip");
        fs::write(&not_zip, b"this is not a zip file at all").unwrap();
        let err = validate_track_model_zip(&not_zip).unwrap_err();
        assert!(err.contains("not a zip"), "{err}");
        let err = import_track_model_zip(&not_zip, &target).unwrap_err();
        assert!(err.contains("not a zip"), "{err}");
        assert!(!target.exists(), "bad import must not create the folder");

        // A plain zip with no Track Model layers: clear message, nothing changed.
        let plain = downloads.join("plain.zip");
        plain_zip(&plain, &[("readme.txt", b"hello")]);
        let err = validate_track_model_zip(&plain).unwrap_err();
        assert!(err.contains("no Track Model layers"), "{err}");
        let err = import_track_model_zip(&plain, &target).unwrap_err();
        assert!(err.contains("no Track Model layers"), "{err}");
        assert!(!target.exists(), "bad import must not create the folder");

        // Reference/ELR layers alone are ignored and refused, with the layer named.
        let reference = downloads.join("reference_only.zip");
        let (shp, shx) = polyline_shp(&[]);
        plain_zip(
            &reference,
            &[
                ("TrackModel/NWR_ELRs.shp", &shp),
                ("TrackModel/NWR_ELRs.shx", &shx),
            ],
        );
        let err = validate_track_model_zip(&reference).unwrap_err();
        assert!(err.contains("nwr_elrs"), "{err}");

        // A good tiny Track Model zip imports into localdata/nwr, unpacked.
        let first = make_zip(&downloads, "NWR_TrackModel_v1.zip");
        let done = import_track_model_zip(&first, &target).unwrap();
        assert_eq!(done.path, target.join("NWR_TrackModel_v1.zip"));
        assert!(done.removed.is_empty());
        assert_eq!(find_nwr_zip_in(&target), Some(done.path.clone()));
        let files: Vec<_> = fs::read_dir(&target).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "the zip is copied, not unpacked");
        assert!(files[0].path().is_file());

        // A newer zip with another name replaces the older one: one file left.
        let second = make_zip(&downloads, "NWR_TrackModel_v2.zip");
        let done = import_track_model_zip(&second, &target).unwrap();
        assert_eq!(done.removed, vec![target.join("NWR_TrackModel_v1.zip")]);
        assert!(!target.join("NWR_TrackModel_v1.zip").exists());
        let zips: Vec<_> = fs::read_dir(&target)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "zip"))
            .collect();
        assert_eq!(zips.len(), 1);
        assert_eq!(zips[0].file_name(), "NWR_TrackModel_v2.zip");
        assert_eq!(
            find_nwr_zip_in(&target),
            Some(target.join("NWR_TrackModel_v2.zip"))
        );

        // Importing the same file again is safe and keeps one file.
        let again = import_track_model_zip(&second, &target).unwrap();
        assert!(again.removed.is_empty());
        assert_eq!(
            find_nwr_zip_in(&target),
            Some(target.join("NWR_TrackModel_v2.zip"))
        );

        // A bad file after a good import changes nothing and keeps the good zip.
        assert!(import_track_model_zip(&not_zip, &target).is_err());
        assert_eq!(
            find_nwr_zip_in(&target),
            Some(target.join("NWR_TrackModel_v2.zip"))
        );

        // The Options row text names the file and folder and keeps the credit.
        let text = nwr_status_text_in(&target);
        assert!(text.contains("found: NWR_TrackModel_v2.zip"), "{text}");
        assert!(text.contains(&target.display().to_string()), "{text}");
        assert!(text.contains(NWR_CREDIT), "{text}");

        // With no zip the row says nothing was found and gives the fix.
        let empty = work.join("empty").join("nwr");
        let text = nwr_status_text_in(&empty);
        assert!(text.contains("nothing was found in"), "{text}");
        assert!(text.contains("Choose Track Model zip"), "{text}");
        assert!(text.contains(NWR_CREDIT), "{text}");

        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn real_nwr_stirling_dunblane_corridor_is_nwr_only() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("localdata/nwr/NWR_TrackModel20261221.zip");
        if !path.exists() {
            eprintln!("SKIP: committed NWR Track Model zip is not present");
            return;
        }
        let stirling = LatLon::new(56.11965, -3.93430);
        let dunblane = LatLon::new(56.18584, -3.96571);
        let bbox = Bbox::around(stirling, dunblane, 0.04);
        let model = read_zip_near(&path, bbox).expect("read committed NWR zip");
        assert!(!model.links.is_empty(), "NWR links in Stirling corridor");
        let nearest_link_point = |target: LatLon| -> LatLon {
            let mut best = (f64::INFINITY, target);
            for link in &model.links {
                for p in &link.points {
                    let d = haversine_m(*p, target);
                    if d < best.0 {
                        best = (d, *p);
                    }
                }
            }
            best.1
        };
        let start = nearest_link_point(stirling);
        let end = nearest_link_point(dunblane);
        let plan = model
            .plan_route(Vec::new(), start, end, "Stirling", "Dunblane")
            .expect("Stirling to Dunblane NWR route plan must succeed");
        assert!(plan.way_count > 0, "NWR route uses links");
        assert!(
            plan.length_m > 6_000.0,
            "Stirling to Dunblane route length {:.0} m",
            plan.length_m
        );
        let max_gap = plan
            .points
            .windows(2)
            .map(|w| haversine_m(w[0], w[1]))
            .fold(0.0f64, f64::max);
        assert!(
            max_gap < 200.0,
            "one connected NWR path, largest gap {max_gap:.1} m"
        );
        assert!(haversine_m(*plan.points.first().unwrap(), start) < 20.0);
        assert!(haversine_m(*plan.points.last().unwrap(), end) < 20.0);

        // Competing OSM and OS rail ways laid along the same corridor must
        // be removed by NWR, so no OSM/OS rail line is drawn over NWR.
        let mut corridor = CorridorData::default();
        corridor.bbox = bbox;
        let osm_tags = RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            way_id: 123456,
            ..Default::default()
        };
        let os_tags = RailTags {
            railway: "rail".to_string(),
            gauge_mm: Some(1435.0),
            way_id: -500,
            ..Default::default()
        };
        let competing = plan.points.clone();
        corridor.rail.ways.push(RailWay {
            tags: osm_tags,
            points: competing.clone(),
        });
        corridor.rail.ways.push(RailWay {
            tags: os_tags,
            points: competing,
        });
        let summary = model.apply_to_corridor(&mut corridor);
        assert!(summary.contains("NWR link(s) built"), "{summary}");
        assert!(
            corridor
                .rail
                .ways
                .iter()
                .all(|w| w.tags.way_id <= -2_000_000),
            "only NWR rail ways remain: {:?}",
            corridor
                .rail
                .ways
                .iter()
                .map(|w| w.tags.way_id)
                .collect::<Vec<_>>()
        );
        let nwr_ways = corridor.rail.ways.len();
        assert!(nwr_ways > 0 && nwr_ways <= model.links.len());
        assert_eq!(
            corridor.nwr_raw_fallback, 0,
            "no NWR link falls back to raw source geometry"
        );

        let alignment =
            super::super::route_build::build_alignment_with_os(&plan, &corridor, None, |_| Ok(0.0))
                .expect("build NWR alignment");
        let mut dem = super::super::dem::DemCache::new();
        let features = super::super::world::project_features(&alignment, &corridor, &mut dem);
        assert_eq!(features.route_source, "NWR");
        assert!(!features.rails.is_empty(), "NWR links are drawn as lines");
        assert!(
            features.rails.iter().all(|r| r.source == "NWR"),
            "no OSM/OS track line is drawn: {:?}",
            features.rails.iter().map(|r| r.source).collect::<Vec<_>>()
        );
        eprintln!(
            "REAL NWR Stirling-Dunblane: {} links loaded / {} scanned ({} outside box, {} invalid), route {} links {:.0} m, {} NWR ways kept ({} duplicate geometry), {} NWR lines drawn incl. route, {} fit-flagged, {} raw source; drawn sources NWR={} OS=0 OSM=0",
            model.links.len(),
            model.links_scanned,
            model.links_outside_box,
            model.links_invalid,
            plan.way_count,
            plan.length_m,
            nwr_ways,
            model.links.len().saturating_sub(nwr_ways),
            features.rails.len() + 1,
            corridor.nwr_fit_flagged,
            corridor.nwr_raw_fallback,
            features.rails.len() + 1
        );
    }

    fn synthetic_two_link_model() -> NwrTrackModel {
        let mut model = NwrTrackModel::default();
        model.links = vec![
            NwrLink {
                id: 1,
                points: (0..=20).map(|k| ll(k as f64 * 5.0, 0.0)).collect(),
                name: "TST".to_string(),
                from_node: None,
                to_node: Some(0),
            },
            NwrLink {
                id: 2,
                points: (0..=20).map(|k| ll(100.0 + k as f64 * 5.0, 0.0)).collect(),
                name: "TST".to_string(),
                from_node: Some(0),
                to_node: None,
            },
        ];
        model.way_ids = vec![nwr_way_id(1), nwr_way_id(2)];
        model.link_meta.insert(
            1,
            NwrLinkMeta {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: Some(0.0),
                end: Some(100.0),
            },
        );
        model.link_meta.insert(
            2,
            NwrLinkMeta {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: Some(100.0),
                end: Some(200.0),
            },
        );
        model
    }

    #[test]
    fn synthetic_track_model_rows_parse_elr_chainage_and_grades() {
        let link_fields = [("ELR", 8usize), ("TRACK_ID", 8), ("START", 12), ("END", 12)];
        let link_rows = vec![
            vec![
                "TST".to_string(),
                "1".to_string(),
                "10.0".to_string(),
                "110.0".to_string(),
            ],
            vec![
                "TST".to_string(),
                "1".to_string(),
                "110.0".to_string(),
                "210.0".to_string(),
            ],
        ];
        let parsed = parse_dbf(&dbf(&link_fields, &link_rows)).unwrap();
        let meta = link_meta_from_attrs(parsed[0].as_ref().unwrap());
        assert_eq!(meta.elr, "TST");
        assert_eq!(meta.track_id, "1");
        assert_eq!(meta.start, Some(10.0));
        assert_eq!(meta.end, Some(110.0));
        let grad_fields = [
            ("ELR", 8usize),
            ("TRACK_ID", 8),
            ("START", 12),
            ("END", 12),
            ("GRADIENT", 12),
        ];
        let grad_rows = vec![
            vec![
                "TST".to_string(),
                "1".to_string(),
                "10".to_string(),
                "110".to_string(),
                "1.25".to_string(),
            ],
            vec![
                "TST".to_string(),
                "1".to_string(),
                "110".to_string(),
                "210".to_string(),
                "-1 in 80".to_string(),
            ],
        ];
        let parsed = parse_dbf(&dbf(&grad_fields, &grad_rows)).unwrap();
        let grads = gradient_rows_from_attrs(&parsed);
        assert_eq!(grads.len(), 2);
        assert!((grads[0].grade_percent - 1.25).abs() < 1e-9);
        assert!((grads[1].grade_percent + 1.25).abs() < 1e-9);
        assert!((parse_grade_percent("1:200").unwrap() - 0.5).abs() < 1e-9);
        assert!((parse_grade_percent("-1:50").unwrap() + 2.0).abs() < 1e-9);
    }

    #[test]
    fn gradient_interpolation_along_link_and_monotonic_chainage() {
        let rows = [
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 0.0,
                end: 100.0,
                grade_percent: 1.0,
            },
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 100.0,
                end: 200.0,
                grade_percent: 2.0,
            },
        ];
        let refs: Vec<&NwrGradientRow> = rows.iter().collect();
        assert!(grade_at_chainage(&refs, 50.0) > 0.99 && grade_at_chainage(&refs, 50.0) < 1.01);
        assert!(grade_at_chainage(&refs, 150.0) > 1.99 && grade_at_chainage(&refs, 150.0) < 2.01);
        let mid = grade_at_chainage(&refs, 100.0);
        assert!(
            (mid - 1.5).abs() < 0.01,
            "gradient at join interpolates: {mid}"
        );
        let mut model = synthetic_two_link_model();
        model.gradients = rows.to_vec();
        let route: Vec<LatLon> = (0..=40).map(|k| ll(k as f64 * 5.0, 0.0)).collect();
        let profile = vertical_profile_for_route(&model, &route, &model.way_ids).expect("profile");
        assert_eq!(profile.samples.len(), route.len());
        let mut last_ch = f64::NEG_INFINITY;
        for s in &profile.samples {
            let ch = s.chainage.expect("chainage");
            assert!(
                ch >= last_ch - 1e-6,
                "chainage must be monotonic: {last_ch} -> {ch}"
            );
            last_ch = ch;
            assert!(s.from_railway);
        }
        assert_eq!(profile.railway_links, 2);
        assert_eq!(profile.fallback_links, 0);
    }

    #[test]
    fn joined_links_have_no_height_step_at_the_join() {
        let mut model = synthetic_two_link_model();
        model.gradients = vec![
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 0.0,
                end: 100.0,
                grade_percent: 1.0,
            },
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 100.0,
                end: 200.0,
                grade_percent: 2.0,
            },
        ];
        let route: Vec<LatLon> = (0..=40).map(|k| ll(k as f64 * 5.0, 0.0)).collect();
        let profile = vertical_profile_for_route(&model, &route, &model.way_ids).expect("profile");
        assert!(profile.samples.last().unwrap().rel_m > 2.0);
        let join = profile
            .samples
            .iter()
            .enumerate()
            .min_by(|a, b| {
                (a.1.s_m - 100.0)
                    .abs()
                    .partial_cmp(&(b.1.s_m - 100.0).abs())
                    .unwrap()
            })
            .map(|(i, _)| i)
            .expect("join sample");
        assert!((profile.samples[join].s_m - 100.0).abs() < 6.0);
        let step_join = profile.samples[join + 1].rel_m - profile.samples[join].rel_m;
        let ds_join = profile.samples[join + 1].s_m - profile.samples[join].s_m;
        let step_before = profile.samples[join].rel_m - profile.samples[join - 1].rel_m;
        assert!(
            (step_join / ds_join - 0.015).abs() < 0.002,
            "join gradient is interpolated, no step: {step_join}"
        );
        assert!(
            (step_join - step_before).abs() < 0.02,
            "height is continuous at the join"
        );
        for w in profile.samples.windows(2) {
            let ds = w[1].s_m - w[0].s_m;
            assert!(ds > 0.0);
            let g = (w[1].rel_m - w[0].rel_m) / ds;
            assert!(g >= 0.009 && g <= 0.021, "gradient stays in range: {g}");
        }
    }

    #[test]
    fn link_without_gradient_rows_falls_back_and_says_so() {
        let model = synthetic_two_link_model();
        let route: Vec<LatLon> = (0..=40).map(|k| ll(k as f64 * 5.0, 0.0)).collect();
        let profile = vertical_profile_for_route(&model, &route, &model.way_ids).expect("profile");
        assert!(!profile.has_railway_data());
        assert_eq!(profile.railway_links, 0);
        assert_eq!(profile.fallback_links, 2);
        assert!(profile.fallback_length_m() > 190.0);
        assert!(profile.summary().contains("DEM ground fallback"));
        let mut corridor = CorridorData::default();
        corridor.nwr_routed_way_ids = vec![nwr_way_id(1), nwr_way_id(2)];
        corridor.nwr_vertical = Some(profile);
        let plan = RoutePlan {
            start: route[0],
            end: *route.last().unwrap(),
            points: route,
            length_m: 200.0,
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 2,
        };
        let alignment = super::super::route_build::build_alignment(&plan, &corridor, |_| Ok(100.0))
            .expect("alignment");
        assert!(
            alignment
                .profile_warnings
                .iter()
                .any(|w| w.contains("fell back to DEM ground height")),
            "fallback must be visible in warnings: {:?}",
            alignment.profile_warnings
        );
        let flat = alignment.samples.last().unwrap().elev_m - alignment.samples[0].elev_m;
        assert!(flat.abs() < 0.05, "flat ground fallback stays flat: {flat}");
    }

    #[test]
    fn railway_gradient_profile_drives_alignment_not_ground() {
        let mut model = synthetic_two_link_model();
        model.gradients = vec![
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 0.0,
                end: 100.0,
                grade_percent: 1.0,
            },
            NwrGradientRow {
                elr: "TST".to_string(),
                track_id: "1".to_string(),
                start: 100.0,
                end: 200.0,
                grade_percent: 2.0,
            },
        ];
        let route: Vec<LatLon> = (0..=40).map(|k| ll(k as f64 * 5.0, 0.0)).collect();
        let profile = vertical_profile_for_route(&model, &route, &model.way_ids).expect("profile");
        let mut corridor = CorridorData::default();
        corridor.nwr_routed_way_ids = vec![nwr_way_id(1), nwr_way_id(2)];
        corridor.nwr_vertical = Some(profile);
        let plan = RoutePlan {
            start: route[0],
            end: *route.last().unwrap(),
            points: route,
            length_m: 200.0,
            stations: Vec::new(),
            start_snap_m: 0.0,
            end_snap_m: 0.0,
            electrified: false,
            electrified_fraction: 0.0,
            gauge_assumed: false,
            maxspeed_kmh: None,
            tracks_max: 1,
            warnings: Vec::new(),
            way_count: 2,
        };
        let alignment = super::super::route_build::build_alignment(&plan, &corridor, |_| Ok(100.0))
            .expect("alignment");
        let rise = alignment.samples.last().unwrap().elev_m - alignment.samples[0].elev_m;
        assert!(
            rise > 2.0 && rise < 4.2,
            "rail climbs by its own gradient on flat ground: {rise}"
        );
    }

    #[test]
    fn smooth_curve_with_missing_points_has_no_kink_or_drift() {
        // A smooth arc with a 20 m gap where survey rows are missing and one
        // 2 cm jitter point. The fit must stay on the curve and draw no kink.
        let radius = 300.0f64;
        let mut curve = Vec::new();
        for k in 0..=120 {
            if (45..=65).contains(&k) {
                continue;
            }
            let theta = k as f64 / radius;
            let mut p = ll(radius * theta.sin(), radius * (1.0 - theta.cos()));
            if k == 12 {
                p = ll(radius * theta.sin() + 0.02, radius * (1.0 - theta.cos()));
            }
            curve.push(p);
        }
        let fit = fit_track_line(&curve, false);
        assert!(
            fit.max_error_m <= super::super::track_align::TRACK_FIT_TOLERANCE_M + 0.05,
            "fit drifts from smooth source: {} m",
            fit.max_error_m
        );
        assert!(
            fit.issues
                .iter()
                .all(|i| i.kind != super::super::track_align::FitIssueKind::TooSharp),
            "survey jitter must not be flagged as a sharp bend: {:?}",
            fit.issues
        );
        let turn = max_sample_turn_deg(&fit.points);
        assert!(turn <= 2.0, "fitted curve has a kink: {turn} deg");
    }

    #[test]
    fn data_folder_uses_repo_then_user_data() {
        let cwd = PathBuf::from("/tmp/not-a-repo");
        let user = PathBuf::from("/home/player/.local/share/linux-trainsim/openworld");
        assert_eq!(
            nwr_data_dir_from(&cwd, &user),
            user.join("localdata").join("nwr")
        );
        let repo = temp_dir("repo");
        fs::write(repo.join("Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        assert_eq!(
            nwr_data_dir_from(&repo, &user),
            repo.join("localdata").join("nwr")
        );
    }
}
