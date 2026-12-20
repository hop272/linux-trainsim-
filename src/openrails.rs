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
    route::{RouteCatalog, RouteInfo, RouteSource, TrackPath},
    trains::{Livery, TrainInfo, TrainKind, TrainSpec, VehicleKind, VehicleSpec},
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
                // A bare group without a name: skip it.
                let mut ignored = Vec::new();
                parse_sequence(tokens, index, true, &mut ignored);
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
                let mut ignored = Node::default();
                parse_group(tokens, index, &mut ignored);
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

/// Read a text file, handling UTF-16LE/BE (MSTS/OpenRails) and UTF-8.
pub fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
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
    if depth >= 6 {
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

/// Add every OpenRails route found in `folder` (a route folder or a folder of
/// routes) to the catalog. Returns how many routes were added.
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
                });
                added += 1;
            }
            Err(error) => {
                bevy::log::warn!("Skipping OpenRails folder {}: {error}", path.display());
            }
        }
    }
    added
}

/// Route summary found in a folder or a `.trk` file.
#[derive(Debug, Clone)]
pub struct OpenRailsRoute {
    pub name: String,
    pub description: String,
    pub folder: PathBuf,
}

fn find_trk(folder: &Path) -> Option<PathBuf> {
    files_with_extension(folder, "trk").into_iter().next()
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
    Ok(OpenRailsRoute {
        name,
        description,
        folder: folder.to_path_buf(),
    })
}

/// Find route folders: the folder itself if it has a `.trk`, otherwise its
/// immediate sub-folders (an OpenRails `ROUTES` folder).
pub fn scan_routes(folder: &Path) -> Vec<PathBuf> {
    if find_trk(folder).is_some() {
        return vec![folder.to_path_buf()];
    }
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && find_trk(&path).is_some() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// One track section: `(index, length_m, curvature_rad_per_m, grade_percent)`.
/// + curvature turns left.
///
/// Reads both layouts:
/// - real MSTS/OpenRails layout, where a section has child blocks:
///   `TrackSection ( 33080 SectionSize ( gauge length ) )` for a straight,
///   `TrackSection ( 33081 SectionCurve ( radius angle_deg ) )` for a curve
///   (length = radius * angle in radians, positive angle turns left), or
/// - the flat sample layout: `TrackSection ( index length curvature grade )`.
fn section_from_node(node: &Node) -> Option<(usize, f32, f32, f32)> {
    // The index is the first number in the block head.
    let index = node
        .args
        .iter()
        .find_map(|a| a.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)? as usize;
    if let Some(size) = node.child("SectionSize") {
        let nums = size.numbers();
        // SectionSize ( gauge length ): the length is the last number.
        let length = nums.last().copied().unwrap_or(0.0);
        if length.is_finite() && length > 0.0 {
            return Some((index, length, 0.0, 0.0));
        }
    }
    if let Some(curve) = node.child("SectionCurve") {
        let nums = curve.numbers();
        let (radius, angle) = match nums.as_slice() {
            [radius, angle, ..] => (*radius, *angle),
            [radius] => (*radius, 0.0),
            _ => (0.0, 0.0),
        };
        if radius.is_finite() && angle.is_finite() && radius.abs() > 0.01 && angle.abs() > 1e-6 {
            let length = radius.abs() * angle.abs().to_radians();
            if length > 0.0 {
                let curvature = if angle > 0.0 {
                    1.0 / radius.abs()
                } else {
                    -1.0 / radius.abs()
                };
                return Some((index, length, curvature, 0.0));
            }
        }
    }
    // Flat layout: TrackSection ( index length curvature grade ).
    let values = node.numbers();
    if values.len() >= 4 && values[1] > 0.0 {
        return Some((values[0] as usize, values[1], values[2], values[3]));
    }
    None
}

/// Track section files in the order they should be read: route-specific
/// overlay first (OpenRails/tsection.dat), then the global file next to the
/// routes folder (GLOBAL/tsection.dat), then any tsection*.dat under the
/// route folder. Later files replace sections with the same index.
fn section_files(folder: &Path) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for relative in [
        "OpenRails/tsection.dat",
        "OpenRails/tsection.DAT",
        "tsection.dat",
    ] {
        let path = folder.join(relative);
        if path.is_file() {
            candidates.push(path);
        }
    }
    let mut ancestor = folder.parent();
    for _ in 0..3 {
        if let Some(dir) = ancestor {
            for name in ["GLOBAL/tsection.dat", "global/tsection.dat"] {
                let path = dir.join(name);
                if path.is_file() && !candidates.contains(&path) {
                    candidates.push(path);
                }
            }
            ancestor = dir.parent();
        }
    }
    let mut local = Vec::new();
    files_recursive(folder, "dat", &mut local, 0);
    local.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().contains("tsection"))
            && !candidates.contains(p)
    });
    candidates.extend(local);
    candidates
}

fn read_sections(folder: &Path, tdb: Option<&Path>) -> Result<Vec<(usize, f32, f32, f32)>, String> {
    let mut sections: Vec<(usize, f32, f32, f32)> = Vec::new();
    let mut parsed_any_file = false;
    for path in section_files(folder) {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        parsed_any_file = true;
        let mut found = Vec::new();
        for node in &nodes {
            node.collect("TrackSection", &mut found);
        }
        for node in found {
            if let Some(section) = section_from_node(node) {
                if let Some(existing) = sections.iter_mut().find(|s| s.0 == section.0) {
                    *existing = section;
                } else {
                    sections.push(section);
                }
            }
        }
    }
    if sections.is_empty() {
        // Fall back to TrackSection blocks inside the .tdb.
        if let Some(tdb_path) = tdb {
            if let Ok(nodes) = parse_file(tdb_path) {
                parsed_any_file = true;
                let mut found = Vec::new();
                for node in &nodes {
                    node.collect("TrackSection", &mut found);
                }
                for node in found {
                    if let Some(section) = section_from_node(node) {
                        sections.push(section);
                    }
                }
            }
        }
    }
    if sections.is_empty() {
        return Err(format!(
            "no track sections found in {} ({})",
            folder.display(),
            if parsed_any_file {
                "tsection files were read but had no usable TrackSection blocks"
            } else {
                "no *.tsection.dat file was found"
            }
        ));
    }
    sections.sort_by_key(|s| s.0);
    Ok(sections)
}

/// Order of section indices from the track database, if it has TrackNode blocks.
fn read_tdb_order(tdb: Option<&Path>) -> Vec<usize> {
    let Some(path) = tdb else {
        return Vec::new();
    };
    let Ok(nodes) = parse_file(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut track_nodes = Vec::new();
    for node in &nodes {
        node.collect("TrackNode", &mut track_nodes);
    }
    for track_node in track_nodes {
        if let Some(section) = track_node.child("TrackSection") {
            if let Some(index) = section.numbers().first() {
                out.push(*index as usize);
            }
        }
    }
    // Real .tdb files store section references in TrVectorSection blocks.
    let mut vectors = Vec::new();
    for node in &nodes {
        node.collect("TrVectorSection", &mut vectors);
    }
    for vector in vectors {
        let index = vector
            .child("SectionIdx")
            .and_then(|n| n.numbers().first().copied())
            .or_else(|| vector.numbers().get(1).copied());
        if let Some(index) = index {
            if index >= 0.0 && !out.contains(&(index as usize)) {
                out.push(index as usize);
            }
        }
    }
    out
}

/// Load an OpenRails route folder as a track for driving.
pub fn load_route_track(folder: &Path) -> Result<TrackPath, String> {
    load_route_track_with(folder, &[])
}

/// Like `load_route_track`, with the OpenRails junctions in `branches` set to
/// their branch pin. The track nodes and pins come from the `.tdb` graph.
pub fn load_route_track_with(folder: &Path, branches: &[String]) -> Result<TrackPath, String> {
    let info = route_info(folder)?;
    let trk = find_trk(folder).ok_or_else(|| "no .trk route file".to_string())?;
    let trk_nodes = parse_file(&trk)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: trk_nodes,
    };
    let tdb_name = root
        .find("TrackDB")
        .and_then(|n| n.first_arg())
        .map(|s| s.to_string());
    let tdb = tdb_name
        .as_deref()
        .map(|name| folder.join(name.replace('\\', "/")))
        .filter(|p| p.is_file())
        .or_else(|| files_with_extension(folder, "tdb").into_iter().next());

    let sections = read_sections(folder, tdb.as_deref())?;
    // Plan the running path through the .tdb track node graph (junctions,
    // loops, sidings) instead of taking sections in file order.
    let mut order: Vec<usize> = Vec::new();
    let mut junction_count = 0usize;
    if let Some(tdb_path) = tdb.as_deref() {
        match crate::topology::tdb_plan(tdb_path, branches) {
            Ok(plan) => {
                order = plan.sections;
                junction_count = plan.junctions;
            }
            Err(error) => {
                bevy::log::warn!(
                    "OpenRails .tdb graph could not be read ({error}); using file order"
                );
            }
        }
    }
    if order.is_empty() {
        order = read_tdb_order(tdb.as_deref());
    }
    let mut ordered: Vec<(usize, f32, f32, f32)> = Vec::with_capacity(sections.len());
    for index in order {
        if let Some(section) = sections.iter().find(|s| s.0 == index) {
            if !ordered.iter().any(|s| s.0 == index) {
                ordered.push(*section);
            }
        }
    }
    for section in &sections {
        if !ordered.iter().any(|s| s.0 == section.0) {
            ordered.push(*section);
        }
    }
    let total_m: f32 = ordered.iter().map(|s| s.1).sum();

    // Build the track through the RON route format, so the same baking code
    // is used for built-in and OpenRails routes.
    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    // Line speed limit from the .trk file, in km/h (OpenRails MaxLineSpeed).
    let max_line_kmh = node_quantity(&root, "MaxLineSpeed", quantity_kmh)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(crate::route::DEFAULT_LIMIT_KMH);
    let mut ron = format!(
        "(name: \"{}\", description: \"{}\", speed_limit_kmh: {:.1}, segments: [\n",
        escape(&info.name),
        escape(&info.description),
        max_line_kmh
    );
    for (index, length, curvature, grade) in &ordered {
        let curve = if curvature.abs() < 1e-7 {
            "Straight".to_string()
        } else if *curvature > 0.0 {
            format!("Left(radius_m: {:.3})", 1.0 / curvature)
        } else {
            format!("Right(radius_m: {:.3})", 1.0 / -curvature)
        };
        ron.push_str(&format!(
            "    (name: \"Section {index}\", length_m: {length}, curve: {curve}, grade_percent: {grade}),\n"
        ));
    }
    ron.push_str("])");

    let (world_track, roads, scenery) = world_summary(folder);
    let track = TrackPath::from_ron(&ron).map_err(|e| format!("OpenRails track: {e}"))?;
    bevy::log::info!(
        "OpenRails route {}: {} sections, {:.0} m, {junction_count} junction(s); world: {world_track} track, {roads} road, {scenery} scenery objects; {} shapes",
        info.name,
        ordered.len(),
        total_m,
        shape_definitions(folder).len()
    );
    Ok(track)
}

// --- World / scenery summary ------------------------------------------------

/// Simple kind of a placed scenery object, chosen from the shape file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneryKind {
    Tree,
    Bush,
    Building,
    Box,
}

/// One scenery object from a `.w` world file, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneryItem {
    pub kind: SceneryKind,
    /// World position in metres (tile offset plus tile-local position).
    pub position: [f32; 3],
    /// Facing around the vertical axis, in radians.
    pub yaw: f32,
    /// Size multiplier from ScaleRange.
    pub scale: f32,
    /// Shape file name from the world file.
    pub shape: String,
}

/// Scenery objects for the route loaded from OpenRails world files.
#[derive(Resource, Default, Debug, Clone)]
pub struct SceneryItems(pub Vec<SceneryItem>);

/// Guess what to draw from a shape file name. Real routes use a very wide
/// range of names, so this is a small keyword list with a plain box fallback.
pub fn classify_shape(shape: &str) -> SceneryKind {
    let name = shape.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|key| name.contains(key));
    if has(&[
        "tree", "pine", "conifer", "fir", "spruce", "oak", "birch", "poplar", "willow", "forest",
        "wood",
    ]) {
        SceneryKind::Tree
    } else if has(&["bush", "shrub", "hedge", "fern"]) {
        SceneryKind::Bush
    } else if has(&[
        "house", "building", "station", "barn", "shed", "factory", "depot", "shelter", "platform",
        "hut", "hall", "mill", "church", "town", "sample",
    ]) {
        SceneryKind::Building
    } else {
        SceneryKind::Box
    }
}

/// Tile offset in metres from a world file name like `w-012034+014582.w`.
/// One MSTS world tile is 2048 m wide. Other names give no offset.
fn tile_offset(path: &Path) -> (f32, f32) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let lower = stem.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix('w') else {
        return (0.0, 0.0);
    };
    let bytes = rest.as_bytes();
    // Skip the sign of the first number, then split at the second sign.
    let mut split = None;
    for (i, b) in bytes.iter().enumerate().skip(1) {
        if *b == b'+' || *b == b'-' {
            split = Some(i);
            break;
        }
    }
    let Some(split) = split else {
        return (0.0, 0.0);
    };
    let (x, z) = (&rest[..split], &rest[split..]);
    match (x.parse::<i32>(), z.parse::<i32>()) {
        (Ok(x), Ok(z)) => (x as f32 * 2048.0, z as f32 * 2048.0),
        _ => (0.0, 0.0),
    }
}

/// Read every `.w` world file under `folder` and return the Static scenery
/// objects with a position, facing and scale. TrackObj and RoadObj are not
/// part of this list (they are counted by `world_summary`).
pub fn world_scenery(folder: &Path) -> Vec<SceneryItem> {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let mut out = Vec::new();
    for file in files {
        let (offset_x, offset_z) = tile_offset(&file);
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            let mut found = Vec::new();
            node.collect("Static", &mut found);
            for (index, item) in found.iter().enumerate() {
                if out.len() >= 5000 {
                    return out;
                }
                let shape = item
                    .child("FileName")
                    .and_then(|n| n.first_arg())
                    .unwrap_or("")
                    .to_string();
                let nums = item
                    .child("Position")
                    .map(|n| n.numbers())
                    .unwrap_or_default();
                let (x, y, z) = match nums.as_slice() {
                    [x, y, z, ..] => (*x, *y, *z),
                    [x, z, ..] => (*x, 0.0, *z),
                    // Objects without a Position are spread beside the line.
                    _ => (index as f32 * 16.0 - 24.0, 0.0, 60.0 + index as f32 * 22.0),
                };
                // QDirection ( x y z w ): only the turn around the vertical
                // axis is used.
                let yaw = item
                    .child("QDirection")
                    .map(|q| {
                        let q = q.numbers();
                        if q.len() >= 4 {
                            2.0 * q[1].atan2(q[3])
                        } else {
                            0.0
                        }
                    })
                    .unwrap_or(0.0);
                let scale = item
                    .child("ScaleRange")
                    .map(|s| {
                        let s = s.numbers();
                        if s.is_empty() {
                            1.0
                        } else {
                            (s.iter().sum::<f32>() / s.len() as f32).clamp(0.5, 3.0)
                        }
                    })
                    .unwrap_or(1.0);
                out.push(SceneryItem {
                    kind: classify_shape(&shape),
                    position: [x + offset_x, y, z + offset_z],
                    yaw,
                    scale,
                    shape,
                });
            }
        }
    }
    out
}

/// Count TrackObj, RoadObj and Static objects in every `.w` file under `folder`.
pub fn world_summary(folder: &Path) -> (usize, usize, usize) {
    let mut files = Vec::new();
    files_recursive(folder, "w", &mut files, 0);
    let (mut track, mut roads, mut scenery) = (0, 0, 0);
    for file in files {
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            let mut found = Vec::new();
            node.collect("TrackObj", &mut found);
            track += found.len();
            let mut found = Vec::new();
            node.collect("RoadObj", &mut found);
            roads += found.len();
            let mut found = Vec::new();
            node.collect("Static", &mut found);
            scenery += found.len();
        }
    }
    (track, roads, scenery)
}

/// Names of shapes referenced by `.sd` definition files in the folder.
pub fn shape_definitions(folder: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut files = Vec::new();
    files_recursive(folder, "sd", &mut files, 0);
    for file in files {
        let Ok(nodes) = parse_file(&file) else {
            continue;
        };
        for node in &nodes {
            if let Some(shape) = node.find("Shape") {
                if let Some(arg) = shape.first_arg() {
                    if !out.iter().any(|s| s == arg) {
                        out.push(arg.to_string());
                    }
                }
            }
        }
    }
    out
}

// --- Terrain heights --------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TerrainFileData {
    width_m: f32,
    depth_m: f32,
    nx: usize,
    nz: usize,
    heights_m: Vec<f32>,
}

/// Heights of a route terrain grid: `nx` rows across (X) and `nz` columns
/// along (Z) over an area `width_m` by `depth_m` metres, centred on the
/// middle of the loaded track. Heights are metres relative to that middle.
///
/// Open Rails itself stores terrain in binary `.t` files. This game does not
/// read that binary layout; it reads `terrain.ron` in the route folder, which
/// holds the same height grid and falls back to a flat plane when missing.
#[derive(Debug, Clone)]
pub struct TerrainGrid {
    pub width_m: f32,
    pub depth_m: f32,
    pub nx: usize,
    pub nz: usize,
    pub heights_m: Vec<f32>,
}

impl TerrainGrid {
    /// Height at `u` across (0..1, X) and `v` along (0..1, Z), bilinear.
    pub fn height_at(&self, u: f32, v: f32) -> f32 {
        if self.nx < 2 || self.nz < 2 || self.heights_m.len() != self.nx * self.nz {
            return 0.0;
        }
        let fx = (u.clamp(0.0, 1.0) * (self.nx - 1) as f32).clamp(0.0, (self.nx - 1) as f32);
        let fz = (v.clamp(0.0, 1.0) * (self.nz - 1) as f32).clamp(0.0, (self.nz - 1) as f32);
        let x0 = (fx.floor() as usize).min(self.nx - 2);
        let z0 = (fz.floor() as usize).min(self.nz - 2);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let at = |x: usize, z: usize| self.heights_m[z * self.nx + x];
        let a = at(x0, z0) * (1.0 - tx) + at(x0 + 1, z0) * tx;
        let b = at(x0, z0 + 1) * (1.0 - tx) + at(x0 + 1, z0 + 1) * tx;
        a * (1.0 - tz) + b * tz
    }
}

/// Read `terrain.ron` from a route folder (or its `terrain` sub-folder).
/// `Ok(None)` means the route has no terrain file; `Err` gives the reason a
/// file that exists could not be used.
pub fn world_terrain(folder: &Path) -> Result<Option<TerrainGrid>, String> {
    let candidates = [
        folder.join("terrain.ron"),
        folder.join("terrain/terrain.ron"),
    ];
    let Some(path) = candidates.into_iter().find(|p| p.is_file()) else {
        return Ok(None);
    };
    let text = read_text(&path).map_err(|e| format!("cannot read terrain.ron: {e}"))?;
    let data: TerrainFileData =
        ron::from_str(&text).map_err(|e| format!("terrain.ron is not valid: {e}"))?;
    if data.nx < 2 || data.nz < 2 || data.nx > 257 || data.nz > 257 {
        return Err(format!("grid size {}x{} is out of range", data.nx, data.nz));
    }
    if data.heights_m.len() != data.nx * data.nz {
        return Err(format!(
            "{} heights given, expected {} for a {}x{} grid",
            data.heights_m.len(),
            data.nx * data.nz,
            data.nx,
            data.nz
        ));
    }
    if !(data.width_m.is_finite() && data.depth_m.is_finite())
        || data.width_m <= 0.0
        || data.depth_m <= 0.0
        || data.width_m > 20_000.0
        || data.depth_m > 20_000.0
    {
        return Err("terrain size is not valid".to_string());
    }
    if data
        .heights_m
        .iter()
        .any(|h| !h.is_finite() || h.abs() > 400.0)
    {
        return Err("a terrain height is not finite or is over 400 m".to_string());
    }
    Ok(Some(TerrainGrid {
        width_m: data.width_m,
        depth_m: data.depth_m,
        nx: data.nx,
        nz: data.nz,
        heights_m: data.heights_m,
    }))
}

// --- Train loading (.eng / .wag) --------------------------------------------

fn parse_engine_spec(path: &Path, wagons: &[(String, f32, f32)]) -> Result<TrainInfo, String> {
    let nodes = parse_file(path)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let engine = root
        .find("Engine")
        .or_else(|| root.find("Diesel"))
        .or_else(|| root.find("Electric"))
        .or_else(|| root.find("Steam"))
        .ok_or_else(|| format!("{}: no Engine block", path.display()))?;
    let name = engine
        .first_arg()
        .map(|s| s.to_string())
        .or_else(|| root.find("EngineID").and_then(|n| n.args.first().cloned()))
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("OpenRails engine")
                .to_string()
        });
    let number = root
        .find("EngineID")
        .and_then(|n| n.args.get(1).cloned())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("OR")
                .to_string()
        });
    let loco_mass_t = node_quantity(&root, "Mass", quantity_tonnes)
        .unwrap_or(120.0)
        .max(1.0);
    let power_kw = node_quantity(&root, "MaxPower", quantity_kw)
        .unwrap_or(1500.0)
        .max(50.0);
    let traction_kn = node_quantity(&root, "MaxTractiveEffort", quantity_kn)
        .unwrap_or(250.0)
        .max(10.0);
    let max_speed_kmh = node_quantity(&root, "MaxVelocity", quantity_kmh)
        .unwrap_or(100.0)
        .clamp(20.0, 350.0);
    let brake_loco_kn = node_quantity(&root, "MaxBrakingForce", quantity_kn)
        .unwrap_or(180.0)
        .max(10.0);

    let mut vehicles = vec![VehicleSpec {
        kind: VehicleKind::Loco,
        length_m: 18.0,
        livery: Livery::Gbrf,
        label: number.clone(),
    }];
    let mut mass_kg = loco_mass_t * 1000.0;
    let mut brake_kn = brake_loco_kn * 1000.0;
    for (wagon_name, wagon_mass_t, wagon_brake_kn) in wagons.iter().take(8) {
        vehicles.push(VehicleSpec {
            kind: VehicleKind::Wagon,
            length_m: 12.1,
            livery: Livery::Coal,
            label: wagon_name.clone(),
        });
        mass_kg += wagon_mass_t * 1000.0;
        brake_kn += wagon_brake_kn * 1000.0;
    }
    // Specs are expressed as totals for the whole consist.
    let power_total_kw = power_kw;
    let traction_total_kn = traction_kn;
    let brake_total_kn = brake_kn / 1000.0;
    let description = format!(
        "OpenRails train from {}. {} kW, {:.0} kN tractive effort, {:.1} t total, {:.0} km/h, {:.0} kN brake. {} wagon(s).",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
        power_total_kw,
        traction_total_kn,
        mass_kg / 1000.0,
        max_speed_kmh,
        brake_total_kn,
        wagons.len().min(8)
    );
    Ok(TrainInfo {
        name: format!("{name} (OpenRails)"),
        description,
        spec: TrainSpec {
            name,
            number,
            description: String::new(),
            kind: TrainKind::DieselLoco,
            mass_kg,
            power_kw: power_total_kw,
            max_tractive_kn: traction_total_kn,
            max_brake_kn: brake_total_kn,
            max_speed_kmh,
            vehicles,
        },
    })
}

/// Load every `.eng` train in a folder (with the `.wag` files beside it).
pub fn load_trains(folder: &Path) -> Vec<TrainInfo> {
    let mut engines = Vec::new();
    files_recursive(folder, "eng", &mut engines, 0);
    let mut out = Vec::new();
    for engine in engines {
        let parent = engine.parent().unwrap_or(folder);
        let wagons: Vec<(String, f32, f32)> = files_with_extension(parent, "wag")
            .iter()
            .filter_map(|path| {
                let nodes = parse_file(path).ok()?;
                let root = Node {
                    name: String::new(),
                    args: Vec::new(),
                    children: nodes,
                };
                let name = root
                    .find("Wagon")
                    .and_then(|n| n.first_arg())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Wagon")
                            .to_string()
                    });
                let mass = node_quantity(&root, "Mass", quantity_tonnes).unwrap_or(30.0);
                let brake = node_quantity(&root, "MaxBrakingForce", quantity_kn).unwrap_or(40.0);
                Some((name, mass, brake))
            })
            .collect();
        match parse_engine_spec(&engine, &wagons) {
            Ok(info) => out.push(info),
            Err(error) => bevy::log::warn!("Skipping OpenRails train: {error}"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_route() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/SampleLine")
    }

    fn sample_trains() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/Trains/Sample")
    }

    #[test]
    fn parses_blocks_args_and_children() {
        let nodes = parse_text(
            "SIMISA@@@@@@@@@@JINX0T1t______\ninclude ( \"a.tdb\" )\nTrackDB ( TrackNodes ( 2 ) TrackNode ( 0 TrackSection ( 3 ) ) )",
        );
        let root = Node {
            name: String::new(),
            args: vec![],
            children: nodes,
        };
        let db = root.find("TrackDB").expect("TrackDB");
        assert_eq!(db.child("TrackNodes").unwrap().numbers(), vec![2.0]);
        assert_eq!(db.find("TrackSection").unwrap().numbers(), vec![3.0]);
    }

    #[test]
    fn decodes_utf16_and_units() {
        assert_eq!(quantity_kw("2.5MW"), Some(2500.0));
        assert_eq!(quantity_kn("409 kN"), Some(409.0));
        assert_eq!(quantity_kn("300000N"), Some(300.0));
        assert_eq!(quantity_tonnes("125t"), Some(125.0));
        assert!((quantity_kmh("90mph").unwrap() - 144.84).abs() < 0.05);
        assert_eq!(quantity_kmh("145 km/h"), Some(145.0));
        assert_eq!(parse_text("A ( 1 )")[0].numbers(), vec![1.0]);
    }

    #[test]
    fn bundled_sample_route_loads() {
        let folder = sample_route();
        assert!(!scan_routes(&folder).is_empty());
        let info = route_info(&folder).unwrap();
        assert_eq!(info.name, "Sample OpenRails Line");
        let track = load_route_track(&folder).unwrap();
        assert!(
            (track.length - 2200.0).abs() < 1.0,
            "length {}",
            track.length
        );
        let end = track.sample(track.length);
        assert!(end.position.x.abs() > 5.0 || end.position.z.abs() > 100.0);
        let (t, r, s) = world_summary(&folder);
        assert_eq!((t, r, s), (1, 1, 2));
        let shapes = shape_definitions(&folder);
        assert!(shapes.contains(&"sample.s".to_string()));
        assert!(shapes.contains(&"sample_tree.s".to_string()));
        // The sample route takes its line limit from MaxLineSpeed (100).
        assert!((track.speed_limit_at(0.0).limit_kmh - 100.0).abs() < 0.01);
        // Two placed scenery objects: a building and a tree.
        let scenery = world_scenery(&folder);
        assert_eq!(scenery.len(), 2);
        assert_eq!(scenery[0].kind, SceneryKind::Building);
        assert_eq!(scenery[1].kind, SceneryKind::Tree);
    }

    #[test]
    fn reads_real_layout_tsection_trk_tdb_and_world_files() {
        // Build a small route in the real MSTS / OpenRails layout:
        // - UTF-16LE .trk file with nested Route blocks
        // - tsection.dat with SectionSize and SectionCurve children,
        //   plus a _Skip block that must be ignored
        // - .tdb ordering the sections through TrackNode
        // - a tile-named world file with positioned Static objects
        let dir = std::env::temp_dir().join(format!("lts_real_layout_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let trk = "SIMISA@@@@@@@@@@JINX0T1t______\n".to_string()
            + "include ( \"Real.tdb\" )\n"
            + "Route (\n"
            + "  RouteID ( \"RealLayout\" )\n"
            + "  Name ( \"Real Layout Line\" )\n"
            + "  Description ( \"Test route in real layout\" )\n"
            + "  TrackDB ( \"Real.tdb\" )\n"
            + "  MaxLineSpeed ( 75 )\n"
            + ")\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in trk.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(dir.join("Real.trk"), bytes).unwrap();

        let tsection = "SIMISA@@@@@@@@@@JINX0D0t______\n\
TrackSections ( 4\n\
  _Skip (\n\
    TrackSection ( 99 SectionSize ( 1.435 9999.0 ) )\n\
  )\n\
  TrackSection ( 10 SectionSize ( 1.435 100.0 ) )\n\
  TrackSection ( 11 SectionCurve ( 500.0 20.0 ) )\n\
  TrackSection ( 12 SectionSize ( 1.0 50.0 ) )\n\
)\n";
        fs::write(dir.join("Real.tsection.dat"), tsection).unwrap();

        let tdb = "SIMISA@@@@@@@@@@JINX0T1t______\n\
TrackDB (\n\
  TrackNodes ( 2\n\
    TrackNode ( 0 TrackSection ( 11 ) )\n\
    TrackNode ( 1 TrackSection ( 10 ) )\n\
  )\n\
)\n";
        fs::write(dir.join("Real.tdb"), tdb).unwrap();

        let world = "SIMISA@@@@@@@@@@JINX0T1t______\n\
World (\n\
  WorldObjects ( 4\n\
    TrackObj ( UiD ( 1 ) FileName ( \"track.s\" ) SectionIdx ( 0 0 0 0 0 0 ) )\n\
    RoadObj ( UiD ( 2 ) FileName ( \"road.s\" ) )\n\
    Static ( UiD ( 3 ) FileName ( \"StationHouse.s\" ) Position ( 10.0 0.0 20.0 ) QDirection ( 0 0.7071 0 0.7071 ) ScaleRange ( 1.0 1.0 ) )\n\
    Static ( UiD ( 4 ) FileName ( \"oak_tree.s\" ) Position ( -15.0 2.0 5.0 ) )\n\
  )\n\
)\n";
        fs::write(dir.join("w000001-000002.w"), world).unwrap();

        let info = route_info(&dir).unwrap();
        assert_eq!(info.name, "Real Layout Line");
        let track = load_route_track(&dir).unwrap();
        // Curve 500 m, 20 degrees = 174.53 m; then the 100 m and 50 m straights.
        // The section in _Skip (9999 m) must not be part of the route.
        let expected = 500.0 * 20.0_f32.to_radians() + 100.0 + 50.0;
        assert!(
            (track.length - expected).abs() < 0.5,
            "length {} expected {expected}",
            track.length
        );
        assert!((track.speed_limit_at(0.0).limit_kmh - 75.0).abs() < 0.01);
        let (t, r, s) = world_summary(&dir);
        assert_eq!((t, r, s), (1, 1, 2));
        let scenery = world_scenery(&dir);
        assert_eq!(scenery.len(), 2);
        assert_eq!(scenery[0].kind, SceneryKind::Building);
        assert_eq!(scenery[1].kind, SceneryKind::Tree);
        // Tile w000001-000002 is at (2048, -4096) m; the house is 10 m and 20 m in.
        assert!((scenery[0].position[0] - 2058.0).abs() < 0.01);
        assert!((scenery[0].position[2] - (-4076.0)).abs() < 0.01);
        assert!((scenery[1].scale - 1.0).abs() < 0.01);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn section_layouts_and_shape_kinds() {
        let flat = parse_text("TrackSection ( 3 120.0 0.002 1.5 )");
        assert_eq!(section_from_node(&flat[0]), Some((3, 120.0, 0.002, 1.5)));
        let straight = parse_text("TrackSection ( 4 SectionSize ( 1.435 25.0 ) )");
        assert_eq!(section_from_node(&straight[0]), Some((4, 25.0, 0.0, 0.0)));
        let curve = parse_text("TrackSection ( 5 SectionCurve ( 200.0 10.0 ) )");
        let (index, length, curvature, grade) = section_from_node(&curve[0]).unwrap();
        assert_eq!(index, 5);
        assert!((length - 200.0_f32 * 10.0_f32.to_radians()).abs() < 0.01);
        assert!((curvature - 1.0 / 200.0).abs() < 1e-6);
        assert_eq!(grade, 0.0);
        // Empty or broken sections give None instead of a bad value.
        let broken = parse_text("TrackSection ( 6 SectionCurve ( 0 10 ) )");
        assert_eq!(section_from_node(&broken[0]), None);
        assert_eq!(classify_shape("birch_tree_1.s"), SceneryKind::Tree);
        assert_eq!(classify_shape("hedge_row.s"), SceneryKind::Bush);
        assert_eq!(classify_shape("StationBuilding.s"), SceneryKind::Building);
        assert_eq!(classify_shape("SK_1m_fence.s"), SceneryKind::Box);
    }

    #[test]
    fn bundled_sample_train_loads() {
        let trains = load_trains(&sample_trains());
        assert_eq!(trains.len(), 1);
        let spec = &trains[0].spec;
        assert!(spec.name.contains("Sample OpenRails Diesel"));
        assert!(
            (spec.mass_kg - (125.0 + 70.0) * 1000.0).abs() < 1.0,
            "mass {}",
            spec.mass_kg
        );
        assert!((spec.power_kw - 1800.0).abs() < 1.0);
        assert!((spec.max_tractive_kn - 300.0).abs() < 1.0);
        assert!((spec.max_speed_kmh - 90.0 * 1.609_344).abs() < 0.1);
        assert_eq!(spec.vehicles.len(), 2);
        assert!(spec.consist_length_m() > 30.0);
    }
}
