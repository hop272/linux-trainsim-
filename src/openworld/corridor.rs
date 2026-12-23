//! Corridor data for the Open World world builder.
//!
//! One Overpass request fetches everything the world builder needs for a
//! corridor box: railway lines with all their tags, stations, platforms,
//! signals and masts, buildings, roads and paths, water, land use, woodland
//! and trees. The reply is cached per corridor under the user's data folder.
//! Nothing here is stored in the repository.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;

use super::LatLon;
use super::data_dir;
use super::fetch::{http_post_overpass, is_yes, parse_layer, tag};
use super::map_data::{
    Bbox, PLATFORM_ON_DEAD_LINE_M, RAIL_NODE_ON_DEAD_LINE_M, RailData, RailTags, RailWay,
    STATION_ON_DEAD_LINE_M, Station, hangs_only_on_dead_line, has_dead_rail_key, near_lines_m,
    near_rail_ways_m, parse_gauge_mm, parse_maxspeed_kmh, rail_feature_is_live,
};
use super::map_data::{is_bridge_tag, is_tunnel_tag, parse_height_m};

/// Railway way kinds that are fetched (drivable and not drivable).
pub const RAIL_KINDS: &str = "rail|light_rail|narrow_gauge|tram|subway|disused|abandoned|dismantled|razed|preserved|construction";

/// Everything fetched for one corridor box.
#[derive(Debug, Clone, Default)]
pub struct CorridorData {
    pub bbox: Bbox,
    /// OSM data timestamp reported by Overpass (`osm3s.timestamp_osm_base`).
    pub osm_timestamp: String,
    /// Railway ways and stations, in the same form as the map overlay.
    pub rail: RailData,
    pub platforms: Vec<Platform>,
    /// Signals, catenary masts, buffer stops, crossings and other rail nodes.
    pub rail_nodes: Vec<RailNode>,
    pub buildings: Vec<Building>,
    pub roads: Vec<Road>,
    pub water: Vec<Water>,
    pub areas: Vec<LandArea>,
    pub trees: Vec<Tree>,
    pub tree_rows: Vec<Vec<LatLon>>,
    /// Hedgerows (`barrier=hedge`), as polylines.
    pub hedges: Vec<Vec<LatLon>>,
    /// Street lamps (`highway=street_lamp` nodes).
    pub lamps: Vec<LatLon>,
    /// Walls, fences and guard rails, as polylines.
    pub barriers: Vec<Barrier>,
    /// Benches, shelters, bins and other small street furniture near the line.
    pub furniture: Vec<Furniture>,
    /// Gantry ways (`man_made=gantry`) that span the tracks.
    pub gantries: Vec<Vec<LatLon>>,
    /// Road traffic signal nodes (`highway=traffic_signals`).
    pub traffic_signals: Vec<LatLon>,
}

/// A fence, wall, retaining wall or guard rail mapped along the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarrierKind {
    Fence,
    Wall,
    RetainingWall,
    GuardRail,
    CityWall,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Barrier {
    pub kind: BarrierKind,
    pub points: Vec<LatLon>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FurnitureKind {
    Bench,
    Shelter,
    Bin,
    CycleParking,
    PostBox,
    Fountain,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Furniture {
    pub pos: LatLon,
    pub kind: FurnitureKind,
    pub name: String,
}

impl CorridorData {
    pub fn is_empty(&self) -> bool {
        self.rail.ways.is_empty()
            && self.buildings.is_empty()
            && self.roads.is_empty()
            && self.water.is_empty()
            && self.areas.is_empty()
            && self.trees.is_empty()
    }

    /// Short summary for logs and the pause Content report.
    pub fn summary(&self) -> String {
        format!(
            "{} rail way(s), {} station(s), {} platform(s), {} building(s), {} road(s), {} water, {} area(s), {} tree(s), {} lamp(s), {} barrier(s), {} furniture, {} gantry(ies)",
            self.rail.ways.len(),
            self.rail.stations.len(),
            self.platforms.len(),
            self.buildings.len(),
            self.roads.len(),
            self.water.len(),
            self.areas.len(),
            self.trees.len() + self.tree_rows.iter().map(|r| r.len()).sum::<usize>(),
            self.lamps.len(),
            self.barriers.len(),
            self.furniture.len(),
            self.gantries.len(),
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Platform {
    pub id: i64,
    pub name: String,
    pub reference: String,
    pub points: Vec<LatLon>,
    /// True for a platform area (closed way), false for a platform edge line.
    pub area: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RailNode {
    pub pos: LatLon,
    /// `signal`, `catenary_mast`, `buffer_stop`, `crossing`, `level_crossing`, ...
    pub kind: String,
    pub name: String,
    /// `railway:signal:direction` or `direction` when tagged.
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Building {
    pub id: i64,
    /// Closed outline in degrees (first point not repeated).
    pub outline: Vec<LatLon>,
    /// `building` tag value: house, apartments, station, industrial, ...
    pub kind: String,
    pub name: String,
    pub height_m: Option<f32>,
    pub levels: Option<u32>,
    pub roof_levels: Option<u32>,
    pub roof_shape: String,
    pub roof_height_m: Option<f32>,
    pub min_height_m: Option<f32>,
    /// `building:colour` as sRGB bytes when tagged.
    pub wall_colour: Option<[u8; 3]>,
    /// `roof:colour` as sRGB bytes when tagged.
    pub roof_colour: Option<[u8; 3]>,
    /// A shop, cafe, pub, bank and so on (`shop` or a public `amenity` tag).
    pub shop: bool,
}

impl Building {
    /// Best height estimate in metres: explicit height, then levels, then a
    /// default for the building kind.
    pub fn estimated_height_m(&self) -> f32 {
        if let Some(h) = self.height_m {
            return h.clamp(2.0, 300.0);
        }
        if let Some(levels) = self.levels {
            return (levels as f32 * 3.1 + 0.6).clamp(2.0, 300.0);
        }
        match self.kind.as_str() {
            "house" | "detached" | "semidetached_house" | "bungalow" | "terrace" => 7.0,
            "apartments" | "residential" | "dormitory" => 12.0,
            "church" | "cathedral" | "chapel" => 14.0,
            "station" | "train_station" | "transportation" => 9.0,
            "industrial" | "warehouse" | "factory" | "hangar" => 10.0,
            "commercial" | "retail" | "office" | "supermarket" => 9.0,
            "school" | "university" | "college" | "hospital" => 11.0,
            "garage" | "garages" | "shed" | "hut" | "roof" | "carport" => 3.2,
            "greenhouse" | "glasshouse" => 4.0,
            _ => 8.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadKind {
    Motorway,
    Primary,
    Secondary,
    Tertiary,
    Residential,
    Service,
    Track,
    Path,
    Other,
}

impl RoadKind {
    pub fn from_highway(value: &str) -> RoadKind {
        match value {
            "motorway" | "motorway_link" | "trunk" | "trunk_link" => RoadKind::Motorway,
            "primary" | "primary_link" => RoadKind::Primary,
            "secondary" | "secondary_link" => RoadKind::Secondary,
            "tertiary" | "tertiary_link" => RoadKind::Tertiary,
            "residential" | "living_street" | "unclassified" | "road" => RoadKind::Residential,
            "service" | "busway" | "bus_guideway" => RoadKind::Service,
            "track" => RoadKind::Track,
            "footway" | "path" | "cycleway" | "bridleway" | "steps" | "pedestrian" | "corridor" => {
                RoadKind::Path
            }
            _ => RoadKind::Other,
        }
    }

    /// Default carriageway width in metres when the way has no width tag.
    pub fn default_width_m(self) -> f32 {
        match self {
            RoadKind::Motorway => 11.0,
            RoadKind::Primary => 9.0,
            RoadKind::Secondary => 7.5,
            RoadKind::Tertiary => 6.5,
            RoadKind::Residential => 5.5,
            RoadKind::Service => 3.5,
            RoadKind::Track => 2.6,
            RoadKind::Path => 1.6,
            RoadKind::Other => 3.0,
        }
    }

    pub fn is_path(self) -> bool {
        matches!(self, RoadKind::Path | RoadKind::Track)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Road {
    pub id: i64,
    pub points: Vec<LatLon>,
    pub kind: RoadKind,
    pub name: String,
    pub bridge: bool,
    pub tunnel: bool,
    pub layer: i32,
    pub width_m: Option<f32>,
    /// Number of lanes when tagged (`lanes`).
    pub lanes: Option<u32>,
    /// `oneway=yes` or `oneway=-1` (the way points against the traffic).
    pub oneway: bool,
    /// `oneway=-1`: the way direction is the reverse of travel.
    pub oneway_reverse: bool,
    /// Speed limit in km/h from `maxspeed` when tagged.
    pub maxspeed_kmh: Option<f32>,
    /// Sidewalk strips from `sidewalk` (`both`, `left`, `right`).
    pub sidewalk: Sidewalk,
    pub surface: String,
}

/// Which sides of a road have a sidewalk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sidewalk {
    #[default]
    None,
    Both,
    Left,
    Right,
}

/// Parse `sidewalk` tag values. Left and right follow the way direction.
pub fn parse_sidewalk(text: Option<&str>) -> Sidewalk {
    match text.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "both" | "yes" | "left;right" | "right;left" => Sidewalk::Both,
        "left" => Sidewalk::Left,
        "right" => Sidewalk::Right,
        _ => Sidewalk::None,
    }
}

impl Road {
    pub fn width_m(&self) -> f32 {
        if let Some(w) = self.width_m {
            return w;
        }
        // A lane count sets the carriageway width: about 3.3 m per lane plus
        // a little shoulder, kept within sane limits for the road class.
        if !self.kind.is_path() {
            if let Some(l) = self.lanes {
                let l = l.clamp(1, 8) as f32;
                return (l * 3.3 + 0.8).clamp(self.kind.default_width_m() * 0.75, 30.0);
            }
        }
        self.kind.default_width_m()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterKind {
    River,
    Stream,
    Canal,
    Drain,
    Lake,
    Pond,
    Reservoir,
    Basin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Water {
    pub id: i64,
    pub kind: WaterKind,
    /// Closed outline for areas, centre line for rivers and streams.
    pub points: Vec<LatLon>,
    pub area: bool,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AreaKind {
    Wood,
    Scrub,
    Grass,
    Farmland,
    Residential,
    Industrial,
    Park,
    Wetland,
    Heath,
    Orchard,
    Cemetery,
    Sand,
    Rock,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LandArea {
    pub id: i64,
    pub kind: AreaKind,
    pub outline: Vec<LatLon>,
    pub name: String,
    /// `broadleaved`, `needleleaved` or `mixed` for woods.
    pub leaf_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKind {
    Broadleaf,
    Conifer,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub pos: LatLon,
    pub kind: TreeKind,
    pub height_m: Option<f32>,
}

/// Overpass QL for a full corridor: rail, stations, platforms, rail nodes,
/// buildings, roads, water, land use, woodland and trees.
pub fn corridor_query(bbox: Bbox) -> String {
    let b = format!(
        "{:.5},{:.5},{:.5},{:.5}",
        bbox.south, bbox.west, bbox.north, bbox.east
    );
    format!(
        "[out:json][timeout:90];(\
way[\"railway\"~\"^({RAIL_KINDS})$\"]({b});\
way[\"railway\"=\"platform\"]({b});\
node[\"railway\"~\"^(station|halt|platform|signal|catenary_mast|buffer_stop|crossing|level_crossing|switch|derail|milestone|signal_box|trainee_signal)$\"]({b});\
way[\"building\"]({b});\
way[\"building:part\"]({b});\
way[\"highway\"]({b});\
way[\"waterway\"]({b});\
way[\"natural\"=\"water\"]({b});\
way[\"landuse\"=\"reservoir\"]({b});\
way[\"natural\"~\"^(wood|scrub|heath|grassland|wetland|tree_row|sand|beach|bare_rock|scree|shingle)$\"]({b});\
way[\"barrier\"~\"^(hedge|fence|wall|retaining_wall|guard_rail|city_wall|hedge_bank|ditch)$\"]({b});\
way[\"man_made\"=\"gantry\"]({b});\
way[\"landuse\"~\"^(forest|grass|meadow|farmland|farmyard|residential|industrial|commercial|retail|recreation_ground|orchard|vineyard|village_green|cemetery|quarry|brownfield|greenfield|railway|allotments|construction|landfill)$\"]({b});\
way[\"leisure\"~\"^(park|garden|pitch|golf_course|nature_reserve|common)$\"]({b});\
node[\"natural\"=\"tree\"]({b});\
node[\"highway\"~\"^(street_lamp|traffic_signals)$\"]({b});\
node[\"power\"=\"catenary_mast\"]({b});\
node[\"amenity\"~\"^(bench|waste_basket|bins|shelter|shelters|bicycle_parking|post_box|fountain|drinking_water)$\"]({b});\
node[\"shop\"]({b});\
);out tags geom;"
    )
}

fn corridor_cache_dir() -> PathBuf {
    data_dir().join("map").join("corridor")
}

fn corridor_cache_file(bbox: Bbox) -> PathBuf {
    corridor_cache_dir().join(format!(
        "corridor_{:.4}_{:.4}_{:.4}_{:.4}.zjson",
        bbox.south, bbox.west, bbox.north, bbox.east
    ))
}

/// Write the Overpass reply zlib compressed. A full corridor reply is mostly
/// coordinate text; zlib shrinks it about six to eight times.
fn cache_write_corridor(path: &PathBuf, body: &str) {
    let dir = corridor_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    if enc.write_all(body.as_bytes()).is_err() {
        return;
    }
    let Ok(bytes) = enc.finish() else {
        return;
    };
    let tmp = path.with_extension(format!("zjson.tmp{}", std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn cache_read_corridor(path: &PathBuf) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut out = String::new();
    flate2::read::ZlibDecoder::new(&bytes[..])
        // A large corridor reply (a 20 km line with a big town) can pass
        // 64 MB as plain JSON; keep room so the cache still hits next time.
        .take(256 * 1024 * 1024)
        .read_to_string(&mut out)
        .ok()?;
    Some(out)
}

/// Keep only the newest `keep` corridor files so the cache stays small.
pub fn prune_corridor_cache(keep: usize) {
    let dir = corridor_cache_dir();
    let Ok(read) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "zjson"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, e.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

/// Fetch corridor data for a box: from the local cache when present, else
/// from Overpass. Returns the data and whether it came from the cache.
pub fn fetch_corridor(bbox: Bbox) -> (Result<CorridorData, String>, bool) {
    let path = corridor_cache_file(bbox);
    if let Some(body) = cache_read_corridor(&path) {
        if let Ok(data) = parse_overpass_corridor(&body, bbox) {
            // Touch the file so pruning keeps the corridors in recent use.
            let _ = std::fs::OpenOptions::new().write(true).open(&path);
            return (Ok(data), true);
        }
    }
    let query = corridor_query(bbox);
    let body = match http_post_overpass(&query) {
        Ok(b) => b,
        Err(e) => return (Err(e), false),
    };
    match parse_overpass_corridor(&body, bbox) {
        Ok(data) => {
            cache_write_corridor(&path, &body);
            prune_corridor_cache(4);
            (Ok(data), false)
        }
        Err(e) => (Err(e), false),
    }
}

fn geometry_points(el: &serde_json::Value) -> Vec<LatLon> {
    let mut points = Vec::new();
    if let Some(geometry) = el.get("geometry").and_then(|g| g.as_array()) {
        for p in geometry {
            if let (Some(lat), Some(lon)) = (
                p.get("lat").and_then(|v| v.as_f64()),
                p.get("lon").and_then(|v| v.as_f64()),
            ) {
                points.push(LatLon::new(lat, lon));
            }
        }
    }
    points
}

/// Drop the repeated closing point of a closed outline.
fn open_outline(points: &[LatLon]) -> Vec<LatLon> {
    let mut out = points.to_vec();
    if out.len() > 3 {
        let (a, b) = (out[0], *out.last().unwrap());
        if (a.lat - b.lat).abs() < 1e-9 && (a.lon - b.lon).abs() < 1e-9 {
            out.pop();
        }
    }
    out
}

fn parse_metres(text: Option<&str>) -> Option<f32> {
    let t = text?.trim().to_ascii_lowercase();
    let number: String = t
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
        .collect();
    let v: f32 = number.replace(',', ".").parse().ok()?;
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    if t.contains("ft") || t.contains('\'') {
        Some(v * 0.3048)
    } else {
        Some(v)
    }
}

fn parse_count(text: Option<&str>) -> Option<u32> {
    let t = text?.trim();
    let number: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    number.parse::<u32>().ok().filter(|v| *v > 0 && *v < 200)
}

fn parse_width_m(text: Option<&str>) -> Option<f32> {
    parse_metres(text).map(|v| v.clamp(0.3, 60.0))
}

/// Parse an OSM colour tag (`building:colour`, `roof:colour`, ...): `#rgb`,
/// `#rrggbb` or a common CSS colour name. Returns sRGB bytes.
pub fn parse_osm_colour(text: Option<&str>) -> Option<[u8; 3]> {
    let t = text?.trim().to_ascii_lowercase();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let b = hex.as_bytes();
            let one = |c: u8| -> Option<u8> {
                u8::from_str_radix(&(c as char).to_string(), 16)
                    .ok()
                    .map(|v| v * 17)
            };
            return Some([one(b[0])?, one(b[1])?, one(b[2])?]);
        }
        if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some([
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            ]);
        }
        return None;
    }
    let rgb = match t.as_str() {
        "white" => [240, 240, 236],
        "black" => [34, 34, 34],
        "grey" | "gray" => [130, 130, 130],
        "lightgrey" | "lightgray" | "silver" => [190, 190, 190],
        "darkgrey" | "darkgray" => [82, 82, 82],
        "red" => [178, 46, 40],
        "darkred" | "maroon" => [120, 32, 30],
        "brown" => [128, 90, 60],
        "lightbrown" | "tan" | "beige" => [205, 180, 145],
        "cream" | "ivory" => [238, 228, 198],
        "yellow" | "gold" => [224, 194, 72],
        "orange" => [214, 132, 52],
        "green" | "darkgreen" => [72, 108, 70],
        "lightgreen" | "olive" => [150, 164, 100],
        "blue" | "darkblue" | "navy" => [72, 96, 144],
        "lightblue" | "skyblue" | "cyan" => [150, 190, 214],
        "purple" | "violet" => [120, 86, 140],
        "pink" => [214, 170, 176],
        "terracotta" => [190, 112, 82],
        _ => return None,
    };
    Some(rgb)
}

fn tree_kind(tags: &serde_json::Map<String, serde_json::Value>) -> TreeKind {
    match tag(tags, "leaf_type") {
        Some("broadleaved") | Some("broadleaf") => TreeKind::Broadleaf,
        Some("needleleaved") | Some("needleleaf") => TreeKind::Conifer,
        _ => match tag(tags, "genus") {
            Some("Pinus") | Some("Picea") | Some("Abies") | Some("Larix") | Some("Tsuga")
            | Some("Cupressus") | Some("Thuja") => TreeKind::Conifer,
            Some(_) => TreeKind::Broadleaf,
            None => TreeKind::Unknown,
        },
    }
}

fn water_kind(tags: &serde_json::Map<String, serde_json::Value>) -> Option<(WaterKind, bool)> {
    if let Some(w) = tag(tags, "waterway") {
        return match w {
            "river" => Some((WaterKind::River, false)),
            "stream" | "brook" => Some((WaterKind::Stream, false)),
            "canal" => Some((WaterKind::Canal, false)),
            "drain" | "ditch" => Some((WaterKind::Drain, false)),
            "riverbank" | "dock" | "boatyard" => Some((WaterKind::River, true)),
            _ => None,
        };
    }
    if tag(tags, "natural") == Some("water") || tag(tags, "landuse") == Some("reservoir") {
        let kind = match tag(tags, "water") {
            Some("pond") => WaterKind::Pond,
            Some("reservoir") => WaterKind::Reservoir,
            Some("basin") => WaterKind::Basin,
            Some("canal") => WaterKind::Canal,
            Some("river") => WaterKind::River,
            _ => {
                if tag(tags, "landuse") == Some("reservoir") {
                    WaterKind::Reservoir
                } else {
                    WaterKind::Lake
                }
            }
        };
        return Some((kind, true));
    }
    None
}

fn area_kind(tags: &serde_json::Map<String, serde_json::Value>) -> Option<AreaKind> {
    if let Some(n) = tag(tags, "natural") {
        let k = match n {
            "wood" => Some(AreaKind::Wood),
            "scrub" => Some(AreaKind::Scrub),
            "heath" => Some(AreaKind::Heath),
            "grassland" => Some(AreaKind::Grass),
            "wetland" => Some(AreaKind::Wetland),
            "sand" | "beach" => Some(AreaKind::Sand),
            "bare_rock" | "scree" | "shingle" => Some(AreaKind::Rock),
            _ => None,
        };
        if k.is_some() {
            return k;
        }
    }
    if let Some(l) = tag(tags, "landuse") {
        let k = match l {
            "forest" => Some(AreaKind::Wood),
            "grass" | "meadow" | "village_green" | "recreation_ground" => Some(AreaKind::Grass),
            "farmland" | "farmyard" | "orchard" | "vineyard" | "plant_nursery" => {
                if l == "orchard" {
                    Some(AreaKind::Orchard)
                } else {
                    Some(AreaKind::Farmland)
                }
            }
            "residential" => Some(AreaKind::Residential),
            "industrial" | "commercial" | "retail" | "quarry" | "brownfield" | "greenfield"
            | "railway" | "construction" | "landfill" | "allotments" => Some(AreaKind::Industrial),
            "cemetery" => Some(AreaKind::Cemetery),
            _ => None,
        };
        if k.is_some() {
            return k;
        }
    }
    if let Some(l) = tag(tags, "leisure") {
        let k = match l {
            "park" | "garden" | "golf_course" | "nature_reserve" | "pitch" | "common" => {
                Some(AreaKind::Park)
            }
            _ => None,
        };
        if k.is_some() {
            return k;
        }
    }
    None
}

/// Parse an Overpass `out tags geom` reply for a corridor box.
pub fn parse_overpass_corridor(json: &str, bbox: Bbox) -> Result<CorridorData, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("bad Overpass JSON: {e}"))?;
    let elements = root
        .get("elements")
        .and_then(|e| e.as_array())
        .ok_or_else(|| "Overpass response has no elements".to_string())?;
    let mut data = CorridorData {
        bbox,
        osm_timestamp: root
            .get("osm3s")
            .and_then(|o| o.get("timestamp_osm_base"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        ..Default::default()
    };
    let mut seen_rail: HashSet<i64> = HashSet::new();
    let mut seen_station: HashSet<(String, i64, i64)> = HashSet::new();
    // Geometry of every dead line that was dropped. The platforms, signals,
    // masts, buffer stops and station labels that sit only on these lines
    // are dropped as well, at the end of the parse.
    let mut dead_lines: Vec<Vec<LatLon>> = Vec::new();

    for el in elements {
        let kind = el.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let id = el.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let Some(tags) = el.get("tags").and_then(|v| v.as_object()) else {
            continue;
        };

        if kind == "node" {
            let (Some(lat), Some(lon)) = (
                el.get("lat").and_then(|v| v.as_f64()),
                el.get("lon").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            let pos = LatLon::new(lat, lon);
            if let Some(railway) = tag(tags, "railway") {
                let live = rail_feature_is_live(|k| tag(tags, k));
                match railway {
                    _ if !live => {}
                    "station" | "halt" => {
                        let name = tag(tags, "name").unwrap_or("Station").to_string();
                        let key = (
                            name.clone(),
                            (lat * 1e5).round() as i64,
                            (lon * 1e5).round() as i64,
                        );
                        if seen_station.insert(key) {
                            data.rail.stations.push(Station {
                                name,
                                pos,
                                kind: railway.to_string(),
                            });
                        }
                    }
                    "platform" => data.platforms.push(Platform {
                        id,
                        name: tag(tags, "name").unwrap_or("").to_string(),
                        reference: tag(tags, "ref").unwrap_or("").to_string(),
                        points: vec![pos],
                        area: false,
                    }),
                    other => data.rail_nodes.push(RailNode {
                        pos,
                        kind: other.to_string(),
                        name: tag(tags, "name").unwrap_or("").to_string(),
                        direction: tag(tags, "railway:signal:direction")
                            .or_else(|| tag(tags, "direction"))
                            .unwrap_or("")
                            .to_string(),
                    }),
                }
            }
            if tag(tags, "natural") == Some("tree") {
                data.trees.push(Tree {
                    pos,
                    kind: tree_kind(tags),
                    height_m: parse_metres(tag(tags, "height")),
                });
            }
            if tag(tags, "highway") == Some("street_lamp") {
                data.lamps.push(pos);
            }
            if tag(tags, "highway") == Some("traffic_signals") {
                data.traffic_signals.push(pos);
            }
            if tag(tags, "power") == Some("catenary_mast") {
                data.rail_nodes.push(RailNode {
                    pos,
                    kind: "catenary_mast".to_string(),
                    name: String::new(),
                    direction: String::new(),
                });
            }
            if let Some(a) = tag(tags, "amenity") {
                let kind = match a {
                    "bench" => Some(FurnitureKind::Bench),
                    "shelter" | "shelters" => Some(FurnitureKind::Shelter),
                    "waste_basket" | "bins" => Some(FurnitureKind::Bin),
                    "bicycle_parking" => Some(FurnitureKind::CycleParking),
                    "post_box" => Some(FurnitureKind::PostBox),
                    "fountain" | "drinking_water" => Some(FurnitureKind::Fountain),
                    _ => None,
                };
                if let Some(kind) = kind {
                    data.furniture.push(Furniture {
                        pos,
                        kind,
                        name: tag(tags, "name").unwrap_or("").to_string(),
                    });
                }
            }
            continue;
        }

        if kind != "way" {
            continue;
        }
        let points = geometry_points(el);
        if points.len() < 2 {
            continue;
        }

        // A way tagged only with a dead key (`abandoned:railway=rail` and
        // the like) is a dead line too: never load it, but remember where
        // it is.
        if tag(tags, "railway").is_none() && has_dead_rail_key(|k| tag(tags, k)) {
            dead_lines.push(points);
            continue;
        }

        // Railway lines.
        if let Some(railway) = tag(tags, "railway") {
            if railway == "platform" {
                if !rail_feature_is_live(|k| tag(tags, k)) {
                    dead_lines.push(points);
                    continue;
                }
                let closed = points.len() >= 4
                    && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                    && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
                data.platforms.push(Platform {
                    id,
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    reference: tag(tags, "ref").unwrap_or("").to_string(),
                    points: if closed {
                        open_outline(&points)
                    } else {
                        points
                    },
                    area: closed,
                });
                continue;
            }
            if RAIL_KINDS.split('|').any(|k| k == railway) {
                // Shared filter: a line that is not in use never loads.
                if !rail_feature_is_live(|k| tag(tags, k)) {
                    dead_lines.push(points);
                    continue;
                }
            }
            if RAIL_KINDS.split('|').any(|k| k == railway) && seen_rail.insert(id) {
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
                let rt = RailTags {
                    railway: railway.to_string(),
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    gauge_mm,
                    gauge_odd,
                    electrified: tag(tags, "electrified").unwrap_or("").to_string(),
                    tracks,
                    maxspeed_kmh: tag(tags, "maxspeed").and_then(parse_maxspeed_kmh),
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
                data.rail.ways.push(RailWay { tags: rt, points });
                continue;
            }
        }

        // Buildings and building parts.
        if let Some(building) = tag(tags, "building").or_else(|| tag(tags, "building:part")) {
            if building != "no" && points.len() >= 4 {
                let outline = open_outline(&points);
                if outline.len() >= 3 {
                    data.buildings.push(Building {
                        id,
                        outline,
                        kind: building.to_string(),
                        name: tag(tags, "name").unwrap_or("").to_string(),
                        height_m: parse_metres(tag(tags, "height")),
                        levels: parse_count(tag(tags, "building:levels")),
                        roof_levels: parse_count(tag(tags, "roof:levels")),
                        roof_shape: tag(tags, "roof:shape").unwrap_or("").to_string(),
                        roof_height_m: parse_metres(tag(tags, "roof:height")),
                        min_height_m: parse_metres(tag(tags, "min_height")),
                        wall_colour: parse_osm_colour(tag(tags, "building:colour")),
                        roof_colour: parse_osm_colour(tag(tags, "roof:colour")),
                        shop: tag(tags, "shop").is_some()
                            || matches!(
                                tag(tags, "amenity"),
                                Some(
                                    "restaurant"
                                        | "cafe"
                                        | "fast_food"
                                        | "pub"
                                        | "bar"
                                        | "bank"
                                        | "post_office"
                                        | "pharmacy"
                                        | "fuel"
                                        | "library"
                                        | "cinema"
                                        | "theatre"
                                        | "community_centre"
                                        | "place_of_worship"
                                        | "school"
                                        | "kindergarten"
                                        | "dentist"
                                        | "doctors"
                                        | "veterinary"
                                        | "marketplace"
                                        | "bus_station"
                                )
                            ),
                    });
                }
            }
            continue;
        }

        // Roads and paths.
        if let Some(highway) = tag(tags, "highway") {
            let kind = RoadKind::from_highway(highway);
            if kind != RoadKind::Other || highway == "construction" {
                data.roads.push(Road {
                    id,
                    points,
                    kind,
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    bridge: is_yes(tag(tags, "bridge")),
                    tunnel: is_yes(tag(tags, "tunnel")),
                    layer: parse_layer(tag(tags, "layer")),
                    width_m: parse_width_m(tag(tags, "width")),
                    lanes: tag(tags, "lanes").and_then(|t| {
                        t.trim()
                            .split(|c| c == ';' || c == ' ')
                            .next()
                            .and_then(|v| v.parse::<u32>().ok())
                    }),
                    oneway: matches!(tag(tags, "oneway"), Some("yes" | "true" | "1" | "-1")),
                    oneway_reverse: tag(tags, "oneway") == Some("-1"),
                    maxspeed_kmh: tag(tags, "maxspeed")
                        .and_then(parse_maxspeed_kmh)
                        .map(|v| v as f32),
                    sidewalk: parse_sidewalk(
                        tag(tags, "sidewalk")
                            .or_else(|| tag(tags, "sidewalk:both").map(|_| "both")),
                    ),
                    surface: tag(tags, "surface").unwrap_or("").to_string(),
                });
            }
            continue;
        }

        // Water lines and areas.
        if let Some((wkind, area)) = water_kind(tags) {
            let closed = points.len() >= 4
                && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
            let is_area = area && closed;
            data.water.push(Water {
                id,
                kind: wkind,
                points: if is_area {
                    open_outline(&points)
                } else {
                    points
                },
                area: is_area,
                name: tag(tags, "name").unwrap_or("").to_string(),
            });
            continue;
        }

        // Tree rows.
        if tag(tags, "natural") == Some("tree_row") {
            data.tree_rows.push(points);
            continue;
        }

        // Hedgerows: planted as a dense line of bushes.
        if tag(tags, "barrier") == Some("hedge") {
            data.hedges.push(points);
            continue;
        }

        // Fences, walls, retaining walls and guard rails.
        if let Some(b) = tag(tags, "barrier") {
            let kind = match b {
                "fence" => Some(BarrierKind::Fence),
                "guard_rail" => Some(BarrierKind::GuardRail),
                "wall" | "retaining_wall" | "city_wall" => Some(if b == "city_wall" {
                    BarrierKind::CityWall
                } else if b == "retaining_wall" || tag(tags, "wall") == Some("retaining_wall") {
                    BarrierKind::RetainingWall
                } else {
                    BarrierKind::Wall
                }),
                "hedge_bank" | "ditch" => Some(BarrierKind::Fence),
                _ => None,
            };
            if let Some(kind) = kind {
                data.barriers.push(Barrier { kind, points });
                continue;
            }
        }

        // Gantries over the tracks.
        if tag(tags, "man_made") == Some("gantry") {
            data.gantries.push(points);
            continue;
        }

        // Land use and vegetation areas.
        if let Some(akind) = area_kind(tags) {
            let closed = points.len() >= 4
                && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
            if closed {
                data.areas.push(LandArea {
                    id,
                    kind: akind,
                    outline: open_outline(&points),
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    leaf_type: tag(tags, "leaf_type").unwrap_or("").to_string(),
                });
            }
        }
    }
    // Drop the platforms, signals, masts, buffer stops and station labels
    // that sit only on a dropped dead line. An open station or platform
    // with a live track within reach stays.
    if !dead_lines.is_empty() {
        let live = &data.rail.ways;
        data.rail
            .stations
            .retain(|s| !hangs_only_on_dead_line(s.pos, &dead_lines, live, STATION_ON_DEAD_LINE_M));
        data.rail_nodes.retain(|n| {
            !hangs_only_on_dead_line(n.pos, &dead_lines, live, RAIL_NODE_ON_DEAD_LINE_M)
        });
        data.platforms.retain(|pf| {
            let near_dead = pf
                .points
                .iter()
                .any(|p| near_lines_m(*p, &dead_lines, PLATFORM_ON_DEAD_LINE_M));
            let near_live = pf
                .points
                .iter()
                .any(|p| near_rail_ways_m(*p, live, PLATFORM_ON_DEAD_LINE_M));
            !(near_dead && !near_live)
        });
    }
    data.rail.boxes = vec![bbox];
    Ok(data)
}
