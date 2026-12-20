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

fn number_prefix(t: &str) -> Option<f32> {
    t.trim_end_matches(|c: char| {
        c.is_ascii_alphabetic() || c == '/' || c == '_' || c.is_whitespace()
    })
    .parse()
    .ok()
}

fn quantity_kw(s: &str) -> Option<f32> {
    let t = s.trim().to_ascii_lowercase();
    let value = number_prefix(&t)?;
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
    let value = number_prefix(&t)?;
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
    let value = number_prefix(&t)?;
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
    let value = number_prefix(&t)?;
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
    let trk = find_trk(folder).ok_or_else(|| format!("no .trk route file in {}", folder.display()))?;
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

/// Add every OpenRails route found in `folder` (a route folder or a folder of
/// routes) to the catalog. Returns how many routes were added.
pub fn add_openrails(catalog: &mut RouteCatalog, folder: &Path) -> usize {
    let mut added = 0;
    for path in scan_routes(folder) {
        if catalog.routes.iter().any(|route| {
            matches!(&route.source, RouteSource::OpenRails(existing) if *existing == path)
        }) {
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

/// One track section: `(index, length in metres, curvature in rad/m (+ left), grade in %)`.
fn read_sections(folder: &Path, tdb: Option<&Path>) -> Result<Vec<(usize, f32, f32, f32)>, String> {
    let mut sections = Vec::new();
    let mut candidates: Vec<PathBuf> = Vec::new();
    files_recursive(folder, "dat", &mut candidates, 0);
    candidates.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().contains("tsection"))
    });
    for path in candidates {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        let mut found = Vec::new();
        for node in &nodes {
            node.collect("TrackSection", &mut found);
        }
        for node in found {
            let values = node.numbers();
            // Layout: ( index length curvature grade ).
            if values.len() >= 4 && values[1] > 0.0 {
                sections.push((values[0] as usize, values[1], values[2], values[3]));
            }
        }
        if !sections.is_empty() {
            break;
        }
    }
    if sections.is_empty() {
        if let Some(tdb_path) = tdb {
            if let Ok(nodes) = parse_file(tdb_path) {
                let mut found = Vec::new();
                for node in &nodes {
                    node.collect("TrackSection", &mut found);
                }
                for node in found {
                    let values = node.numbers();
                    if values.len() >= 4 && values[1] > 0.0 {
                        sections.push((values[0] as usize, values[1], values[2], values[3]));
                    }
                }
            }
        }
    }
    if sections.is_empty() {
        return Err(format!(
            "no track sections found in {} (expected *.tsection.dat with TrackSection ( index length curvature grade ) blocks)",
            folder.display()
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
    out
}

/// Load an OpenRails route folder as a track for driving.
pub fn load_route_track(folder: &Path) -> Result<TrackPath, String> {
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
    let order = read_tdb_order(tdb.as_deref());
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
    let mut ron = format!(
        "(name: \"{}\", description: \"{}\", segments: [\n",
        escape(&info.name),
        escape(&info.description)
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
        "OpenRails route {}: {} sections, {:.0} m; world: {world_track} track, {roads} road, {scenery} scenery objects; {} shapes",
        info.name,
        ordered.len(),
        total_m,
        shape_definitions(folder).len()
    );
    Ok(track)
}

// --- World / scenery summary ------------------------------------------------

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
    let name = engine.first_arg().map(|s| s.to_string()).unwrap_or_else(|| {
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
    let brake_total_kn = brake_kn / 1000.0;
    let description = format!(
        "OpenRails train from {}. {} kW, {:.0} kN tractive effort, {:.1} t total, {:.0} km/h, {:.0} kN brake. {} wagon(s).",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
        power_kw,
        traction_kn,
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
            power_kw,
            max_tractive_kn: traction_kn,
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
        assert!((track.length - 2200.0).abs() < 1.0, "length {}", track.length);
        let end = track.sample(track.length);
        assert!(end.position.x.abs() > 5.0 || end.position.z.abs() > 100.0);
        let (t, r, s) = world_summary(&folder);
        assert_eq!((t, r, s), (1, 1, 2));
        assert_eq!(shape_definitions(&folder), vec!["sample.s".to_string()]);
    }

    #[test]
    fn bundled_sample_train_loads() {
        let trains = load_trains(&sample_trains());
        assert_eq!(trains.len(), 1);
        let spec = &trains[0].spec;
        assert!(spec.name.contains("Sample OpenRails Diesel"));
        assert!((spec.mass_kg - (125.0 + 70.0) * 1000.0).abs() < 1.0, "mass {}", spec.mass_kg);
        assert!((spec.power_kw - 1800.0).abs() < 1.0);
        assert!((spec.max_tractive_kn - 300.0).abs() < 1.0);
        assert!((spec.max_speed_kmh - 90.0 * 1.609_344).abs() < 0.1);
        assert_eq!(spec.vehicles.len(), 2);
        assert!(spec.consist_length_m() > 30.0);
    }
}
