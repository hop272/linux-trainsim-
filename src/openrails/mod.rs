//! OpenRails / MSTS content loading (runtime, no conversion step).
//!
//! The loader reads the text block format used by MSTS and OpenRails:
//! - route file `.trk` (name, description, TrackDB)
//! - track database `.tdb` (TrackNode order)
//! - track section data `*.tsection.dat` (length, curvature, grade)
//! - world files `.w` (TrackObj, RoadObj, Static scenery) for a scenery summary
//! - shape files `.s` / `.sd` (scanned for names)
//! - train files `.eng` and `.wag` (mass, power, tractive effort, speed, brake)
//!
//! Files may be UTF-16LE (as shipped by MSTS/OpenRails) or plain text.
//! The sample in `assets/openrails/` is self-made and CC0; no copyrighted
//! MSTS or OpenRails content is included.

use bevy::prelude::Resource;
use serde::Deserialize;

use crate::{
    content,
    route::{RouteCatalog, RouteInfo, RouteSource, TrackPath},
    trains::{
        CabSpec, Livery, TrainCatalog, TrainInfo, TrainKind, TrainSpec, VehicleKind, VehicleSpec,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
};

// --- Block parser -----------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub name: String,
    pub args: Vec<String>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn find(&self, name: &str) -> Option<&Node> {
        if self.name.eq_ignore_ascii_case(name) {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find(name) {
                return Some(found);
            }
        }
        None
    }

    pub fn collect<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        // MSTS and OpenRails files wrap disabled content in `_Skip ( ... )`.
        // Never look inside those blocks.
        if self.name.eq_ignore_ascii_case("_Skip") {
            return;
        }
        if self.name.eq_ignore_ascii_case(name) {
            out.push(self);
        }
        for child in &self.children {
            child.collect(name, out);
        }
    }

    pub fn first_arg(&self) -> Option<&str> {
        self.args.first().map(String::as_str)
    }

    pub fn numbers(&self) -> Vec<f32> {
        self.args
            .iter()
            .filter_map(|a| a.parse::<f32>().ok())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Open,
    Close,
    Word(String),
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '(' {
            chars.next();
            tokens.push(Token::Open);
        } else if c == ')' {
            chars.next();
            tokens.push(Token::Close);
        } else if c == '"' {
            chars.next();
            let mut word = String::new();
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    // "" inside a quoted string is an escaped quote.
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        word.push('"');
                    } else {
                        break;
                    }
                } else {
                    word.push(ch);
                }
            }
            tokens.push(Token::Word(word));
        } else {
            let mut word = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() || ch == '(' || ch == ')' || ch == '"' {
                    break;
                }
                word.push(ch);
                chars.next();
            }
            tokens.push(Token::Word(word));
        }
    }
    tokens
}

/// Parse the whole file into top-level nodes.
pub fn parse_text(text: &str) -> Vec<Node> {
    let tokens = tokenize(text);
    let mut index = 0;
    let mut out = Vec::new();
    parse_sequence(&tokens, &mut index, false, &mut out);
    out
}

fn parse_sequence(tokens: &[Token], index: &mut usize, inside_group: bool, out: &mut Vec<Node>) {
    while *index < tokens.len() {
        match &tokens[*index] {
            Token::Close => {
                *index += 1;
                if inside_group {
                    return;
                }
            }
            Token::Open => {
                *index += 1;
                // A bare group without a name: keep it as an anonymous node
                // so nested lists (tractive force curves, coupler tables)
                // stay readable.
                let mut anon = Node::default();
                parse_group(tokens, index, &mut anon);
                out.push(anon);
            }
            Token::Word(word) => {
                let name = word.clone();
                *index += 1;
                if matches!(tokens.get(*index), Some(Token::Open)) {
                    *index += 1;
                    let mut node = Node {
                        name,
                        args: Vec::new(),
                        children: Vec::new(),
                    };
                    parse_group(tokens, index, &mut node);
                    out.push(node);
                }
            }
        }
    }
}

fn parse_group(tokens: &[Token], index: &mut usize, node: &mut Node) {
    while *index < tokens.len() {
        match &tokens[*index] {
            Token::Close => {
                *index += 1;
                return;
            }
            Token::Open => {
                *index += 1;
                let mut anon = Node::default();
                parse_group(tokens, index, &mut anon);
                node.children.push(anon);
            }
            Token::Word(word) => {
                let word = word.clone();
                *index += 1;
                if matches!(tokens.get(*index), Some(Token::Open)) {
                    *index += 1;
                    let mut child = Node {
                        name: word,
                        args: Vec::new(),
                        children: Vec::new(),
                    };
                    parse_group(tokens, index, &mut child);
                    node.children.push(child);
                } else {
                    node.args.push(word);
                }
            }
        }
    }
}

/// Read a text file, handling compressed `SIMISA@F` wrappers, the SIMISA
/// header, UTF-16LE/BE (MSTS/OpenRails) and UTF-8.
pub fn read_text(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut bytes = crate::openrails::simisa::decompress_simisa(&raw)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    // A decompressed stream starts with the sub-header token, for example
    // `JINX0T1t______`. Drop that one token (and only that token) so the
    // text parser sees the file contents.
    if bytes.starts_with(b"JINX") {
        if let Some(end) = bytes.iter().position(|b| b.is_ascii_whitespace()) {
            if end <= 40 {
                bytes.drain(..end);
            }
        }
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    } else if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    } else if bytes.len() >= 8 && bytes[1] == 0 && bytes[3] == 0 && bytes[5] == 0 && bytes[7] == 0 {
        // UTF-16LE text without a byte-order mark.
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    } else {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Ok(text.trim_start_matches('\u{feff}').to_string())
    }
}

fn parse_file(path: &Path) -> Result<Vec<Node>, String> {
    let text = read_text(path)?;
    Ok(parse_text(&text))
}

fn files_with_extension(folder: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(folder) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn files_recursive(folder: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    out.extend(files_with_extension(folder, ext));
    if depth >= 8 {
        return;
    }
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files_recursive(&path, ext, out, depth + 1);
            }
        }
    }
}

// --- Units ------------------------------------------------------------------

/// Parse a number with an optional unit and convert to the requested base unit.
fn quantity_kw(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let value: f32 = t
        .trim_end_matches(|c: char| {
            c.is_ascii_alphabetic() || c == '/' || c == '_' || c.is_whitespace()
        })
        .parse()
        .ok()?;
    if t.contains("mw") {
        Some(value * 1000.0)
    } else if t.contains("hp") {
        Some(value * 0.7457)
    } else {
        Some(value)
    }
}

fn quantity_kn(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let value: f32 = t
        .trim_end_matches(|c: char| {
            c.is_ascii_alphabetic() || c == '/' || c == '_' || c.is_whitespace()
        })
        .parse()
        .ok()?;
    if t.ends_with('n') && !t.ends_with("kn") {
        Some(value / 1000.0)
    } else if t.contains("lbf") {
        Some(value * 0.004_448)
    } else {
        Some(value)
    }
}

fn quantity_tonnes(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let value: f32 = t
        .trim_end_matches(|c: char| {
            c.is_ascii_alphabetic() || c == '/' || c == '_' || c == ' ' || c.is_whitespace()
        })
        .parse()
        .ok()?;
    if t.ends_with("kg") {
        Some(value / 1000.0)
    } else if t.contains("lb") {
        Some(value / 2204.62)
    } else {
        Some(value)
    }
}

fn quantity_kmh(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let value: f32 = t
        .trim_end_matches(|c: char| {
            c.is_ascii_alphabetic() || c == '/' || c == '_' || c.is_whitespace()
        })
        .parse()
        .ok()?;
    if t.contains("mph") {
        Some(value * 1.609_344)
    } else if t.contains("m/s") || t.contains("mps") {
        Some(value * 3.6)
    } else {
        Some(value)
    }
}

fn node_quantity(root: &Node, name: &str, convert: fn(&str) -> Option<f32>) -> Option<f32> {
    root.find(name)
        .and_then(|n| n.first_arg())
        .and_then(convert)
}

// --- Route loading ----------------------------------------------------------

/// Add every OpenRails route found under `folder` (a route folder, a
/// `ROUTES` folder, or a game folder that holds `ROUTES`) to the catalog.
/// Returns how many routes were added.
pub fn add_openrails(catalog: &mut RouteCatalog, folder: &Path) -> usize {
    let mut added = 0;
    for path in scan_routes(folder) {
        if catalog.routes.iter().any(
            |route| matches!(&route.source, RouteSource::OpenRails(existing) if *existing == path),
        ) {
            continue;
        }
        match route_info(&path) {
            Ok(info) => {
                catalog.routes.push(RouteInfo {
                    name: info.name,
                    description: info.description,
                    source: RouteSource::OpenRails(path),
                    activities: info.activities,
                });
                added += 1;
            }
            Err(error) => {
                content::problem("Routes", format!("{} skipped: {error}", path.display()));
            }
        }
    }
    added
}

/// What a folder scan found. `message` is a short line for the settings
/// screen; the full detail is in the content report.
#[derive(Debug, Clone, Default)]
pub struct FolderFindings {
    pub found_routes: usize,
    pub found_trains: usize,
    pub added_routes: usize,
    pub added_trains: usize,
    pub message: String,
}

/// Scan a folder picked by the player for routes and trains, add new ones to
/// the catalogs, and write the result to the content report.
pub fn load_folder(
    folder: &Path,
    routes: &mut RouteCatalog,
    trains: &mut TrainCatalog,
) -> FolderFindings {
    content::clear("Folder");
    content::clear("Routes");
    content::clear("Trains");
    let mut findings = FolderFindings::default();
    let display = folder.display();
    if !folder.exists() {
        let message = format!("Folder not found: {display}");
        content::problem("Folder", &message);
        findings.message = message;
        return findings;
    }
    if !folder.is_dir() {
        let message =
            format!("Not a folder: {display}. Pick the folder that holds ROUTES and TRAINS.");
        content::problem("Folder", &message);
        findings.message = message;
        return findings;
    }

    // Routes: every `.trk` at any depth; the folder that holds it is the route.
    let route_folders = scan_routes(folder);
    findings.found_routes = route_folders.len();
    for path in &route_folders {
        if routes.routes.iter().any(
            |route| matches!(&route.source, RouteSource::OpenRails(existing) if *existing == *path),
        ) {
            continue;
        }
        match route_info(path) {
            Ok(info) => {
                content::info("Routes", format!("{} [{}]", info.name, path.display()));
                routes.routes.push(RouteInfo {
                    name: info.name,
                    description: info.description,
                    source: RouteSource::OpenRails(path.clone()),
                    activities: info.activities,
                });
                findings.added_routes += 1;
            }
            Err(error) => {
                content::problem("Routes", format!("{} skipped: {error}", path.display()));
            }
        }
    }

    // Trains: replace the OpenRails trains from a previous scan so a re-scan
    // does not make duplicates.
    trains
        .trains
        .retain(|train| !train.name.ends_with(" (OpenRails)"));
    let found = load_trains(folder);
    findings.found_trains = found.len();
    for train in &found {
        let shapes: Vec<String> = train
            .spec
            .vehicles
            .iter()
            .map(|v| {
                v.shape
                    .clone()
                    .unwrap_or_else(|| "(no shape: box fallback)".to_string())
            })
            .collect();
        content::info(
            "Trains",
            format!(
                "{}: {} vehicle(s); shapes: {}",
                train.name,
                shapes.len(),
                shapes.join(", ")
            ),
        );
    }
    findings.added_trains = found.len();
    trains.trains.extend(found);

    findings.message = if findings.found_routes == 0 && findings.found_trains == 0 {
        let message = format!(
            "Nothing found in {display}: no .trk route file and no .eng train file (also looked in subfolders). Pick the folder that holds ROUTES and TRAINS."
        );
        content::problem("Folder", &message);
        message
    } else if findings.found_routes == 0 {
        let message = format!(
            "Found {} train(s), but no .trk route file under {display}. Pick the folder that holds ROUTES.",
            findings.found_trains
        );
        content::problem("Folder", &message);
        message
    } else {
        let message = format!(
            "Found {} route(s) and {} train(s) in {display}.",
            findings.found_routes, findings.found_trains
        );
        content::info("Folder", &message);
        message
    };
    findings
}

/// Route summary found in a folder or a `.trk` file.
#[derive(Debug, Clone)]
pub struct OpenRailsRoute {
    pub name: String,
    pub description: String,
    pub folder: PathBuf,
    pub activities: Vec<crate::route::ActivityInfo>,
}

/// Read the route `.trk` `Environment` table: the OpenRails key (such as
/// `SummerClear`) and its `.env` file name. OpenRails `TRKEnvironment` reads
/// exactly these 12 season/weather pairs and looks up
/// `<Season><Weather>` in this table.
pub fn route_environment_files(folder: &Path) -> Option<Vec<(String, String)>> {
    let trk = find_trk(folder)?;
    let nodes = parse_file(&trk).ok()?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let env = root.find("environment")?;
    let mut out = Vec::new();
    for child in &env.children {
        if child.name.is_empty() {
            continue;
        }
        if let Some(file) = child.first_arg() {
            let file = file.trim().trim_matches('"');
            if !file.is_empty() {
                out.push((child.name.clone(), file.to_string()));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Find a child folder with a case-insensitive name (ROUTES vs Routes,
/// ACTIVITIES vs Activities).
fn child_dir(parent: &Path, name: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            return Some(path);
        }
    }
    None
}

/// Read the activity list of a route folder (its ACTIVITIES/*.act files).
/// Activities that cannot be read are skipped. Bad files never stop a route
/// from loading.
pub fn load_activities(route_folder: &Path) -> Vec<crate::route::ActivityInfo> {
    let Some(dir) = child_dir(route_folder, "activities") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for path in files_with_extension(&dir, "act") {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        let root = Node {
            name: String::new(),
            args: Vec::new(),
            children: nodes,
        };
        let pick = |names: &[&str]| -> Option<String> {
            names.iter().find_map(|name| {
                root.find(name)
                    .and_then(|n| n.first_arg())
                    .map(unescape_description)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
        };
        let name = pick(&["Name"]).unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Activity")
                .to_string()
        });
        let description = pick(&["Description"]).unwrap_or_default();
        let start = root
            .find("StartTime")
            .map(Node::numbers)
            .unwrap_or_default();
        let start_hours = (start.first().copied().unwrap_or(0.0)
            + start.get(1).copied().unwrap_or(0.0) / 60.0
            + start.get(2).copied().unwrap_or(0.0) / 3600.0)
            .rem_euclid(24.0);
        let weather_index = root
            .find("Weather")
            .map(Node::numbers)
            .and_then(|n| n.first().copied())
            .unwrap_or(0.0)
            .clamp(0.0, 255.0) as u8;
        let service_token = root
            .find("Player_Service_Definition")
            .and_then(|n| n.first_arg())
            .map(|s| s.trim_matches('"').to_string())
            .filter(|s| !s.is_empty());
        let consist_name = service_token
            .as_deref()
            .and_then(|token| activity_consist(route_folder, token));
        out.push(crate::route::ActivityInfo {
            name,
            description,
            start_hours,
            weather_index,
            consist_name,
        });
    }
    out
}

/// Find the consist name that an activity's player service uses. Services
/// live in SERVICES/<service>.srv and have a Train_Config node.
fn activity_consist(route_folder: &Path, service_token: &str) -> Option<String> {
    let services = child_dir(route_folder, "services")?;
    let files = files_with_extension(&services, "srv");
    let direct = files.iter().find(|p| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(service_token))
    });
    let service_path = match direct {
        Some(path) => path.clone(),
        None => files.into_iter().find(|p| {
            let Ok(nodes) = parse_file(p) else {
                return false;
            };
            let root = Node {
                name: String::new(),
                args: Vec::new(),
                children: nodes,
            };
            root.find("Name")
                .and_then(|n| n.first_arg())
                .is_some_and(|name| name.eq_ignore_ascii_case(service_token))
        })?,
    };
    let nodes = parse_file(&service_path).ok()?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    root.find("Train_Config")
        .and_then(|n| n.first_arg())
        .map(unescape_description)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn find_trk(folder: &Path) -> Option<PathBuf> {
    if let Some(trk) = files_with_extension(folder, "trk").into_iter().next() {
        return Some(trk);
    }
    let mut files = Vec::new();
    collect_trk_files(folder, &mut files, 0);
    files.sort();
    files.into_iter().next()
}

/// All `.trk` files under `folder`, at any depth up to 8. Hidden folders and
/// symlinked folders are skipped.
fn collect_trk_files(folder: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let hidden = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'));
        if hidden {
            continue;
        }
        if path.is_dir() {
            if !path.is_symlink() {
                collect_trk_files(&path, out, depth + 1);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("trk"))
        {
            out.push(path);
        }
    }
}

/// Turn literal escape sequences such as `\n` inside a quoted `.trk`
/// description into real text.
fn unescape_description(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') | Some('r') | Some('t') => out.push(' '),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

pub fn route_info(folder: &Path) -> Result<OpenRailsRoute, String> {
    let trk =
        find_trk(folder).ok_or_else(|| format!("no .trk route file in {}", folder.display()))?;
    let nodes = parse_file(&trk)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let pick = |names: &[&str]| -> Option<String> {
        names.iter().find_map(|name| {
            root.find(name)
                .and_then(|n| n.first_arg())
                .map(unescape_description)
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_string())
        })
    };
    let folder_name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("OpenRails route")
        .to_string();
    let name = pick(&["Name", "RouteName", "RouteID"]).unwrap_or(folder_name);
    let description = pick(&["Description", "RouteDescription"])
        .unwrap_or_else(|| "Loaded from an OpenRails route folder".to_string());
    let activities = load_activities(folder);
    Ok(OpenRailsRoute {
        name,
        description,
        folder: folder.to_path_buf(),
        activities,
    })
}

/// Find route folders under `folder`: the folder that holds each `.trk`
/// file at any depth (the folder itself, `<ROUTES>/<RouteName>/`, or a
/// deeper subfolder). Real content uses `ROUTES/<RouteName>/<file>.trk`.
pub fn scan_routes(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_trk_files(folder, &mut files, 0);
    files.sort();
    let mut folders: Vec<PathBuf> = Vec::new();
    for file in files {
        if let Some(parent) = file.parent() {
            let parent = parent.to_path_buf();
            if !folders.contains(&parent) {
                folders.push(parent);
            }
        }
    }
    // Shallowest first, then by path.
    folders.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    folders
}

// Implementation is split over these files so no single file is very large.
// They are child modules of `openrails`, so `crate::openrails::...` paths and
// the public API stay exactly the same.

// OpenRails-only modules: file formats (.s, .ace, SIMISA), .tdb track
// topology, .sms/.cvf sound, route sky and OpenRails frame rules.
pub mod cvf;
pub mod frame;
pub mod route_sky;
pub mod shapes;
pub mod simisa;
pub mod sms;
pub mod topology;

#[path = "track.rs"]
mod track;
#[path = "trains.rs"]
mod trains;
#[path = "world_data.rs"]
mod world;

pub use crate::world::track_piece_rotation;
#[allow(unused_imports)]
pub use track::{load_route_track, load_route_track_with};
#[allow(unused_imports)]
pub use trains::load_trains;
#[allow(unused_imports)]
pub use world::{
    DynTrackItem, DynTrackSection, RoadItem, SceneryItem, SceneryItems, SceneryKind, SigConfig,
    SigHeadCfg, SigShapeCfg, SigTypeCfg, SignalItem, TerrainGrid, TerrainPatch, TerrainShader,
    TerrainTile, TerrainTiles, TrackItem, WorldTileData, align_local_point, align_real_point,
    align_scenery, classify_shape, decode_terrain_tile_name, load_road_shapes, load_sigcfg,
    load_terrain_tiles, load_track_shapes, load_world_tile, rail_height_at_s, real_point_at_s,
    shape_definitions, world_scenery, world_summary, world_terrain, world_tile_files,
};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "smooth_tests.rs"]
mod smooth_tests;
