//! Corridor data for the Open World world builder.
//!
//! One Overpass request fetches everything the world builder needs for a
//! corridor box: railway lines with all their tags, stations, platforms,
//! signals and masts, buildings, roads and paths, water, land use, woodland
//! and trees. The reply is cached per corridor under the user's data folder.
//! Nothing here is stored in the repository.

use std::collections::HashSet;
use std::fmt;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;

use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::LatLon;
use super::fetch::{
    CORRIDOR_OVERPASS_LIMITS, DownloadProgress, is_yes, overpass_attempts, parse_layer, tag,
};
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
    /// Live OSM rail ways before OS maps or the Network Rail Track Model
    /// replace the rail geometry. Kept for OSM bridge and tunnel tags.
    pub osm_live_ways: Vec<RailWay>,
    /// Way IDs of the NWR links followed by the planned route, so they are
    /// not built a second time as other rails.
    pub nwr_routed_way_ids: Vec<i64>,
    /// Network Rail Track Model nodes with 3 links (switch nodes).
    pub nwr_switches: Vec<LatLon>,
    /// Network Rail Track Model nodes with 4 links (diamond crossings).
    pub nwr_diamonds: Vec<LatLon>,
    /// How many NWR links were flagged by alignment fit / kept raw.
    pub nwr_fit_flagged: usize,
    pub nwr_raw_fallback: usize,
    /// Railway vertical profile from the NWR Track Gradient table along the
    /// planned route. None means the rail profile falls back to DEM ground.
    pub nwr_vertical: Option<super::nwr::NwrVerticalProfile>,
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
    /// Add the features of another fetched chunk, keeping one copy of each
    /// mapped object. Chunk boxes overlap a little, so the same way or node
    /// can arrive twice.
    pub fn merge_from(&mut self, other: &CorridorData) {
        if self.osm_timestamp.is_empty() {
            self.osm_timestamp = other.osm_timestamp.clone();
        }
        self.bbox = Bbox::new(
            self.bbox.south.min(other.bbox.south),
            self.bbox.west.min(other.bbox.west),
            self.bbox.north.max(other.bbox.north),
            self.bbox.east.max(other.bbox.east),
        );
        let rail_ids: HashSet<i64> = self.rail.ways.iter().map(|w| w.tags.way_id).collect();
        for w in &other.rail.ways {
            if !rail_ids.contains(&w.tags.way_id) {
                self.rail.ways.push(w.clone());
            }
        }
        for st in &other.rail.stations {
            if !self.rail.stations.iter().any(|s| {
                s.name == st.name
                    && (s.pos.lat - st.pos.lat).abs() < 1e-6
                    && (s.pos.lon - st.pos.lon).abs() < 1e-6
            }) {
                self.rail.stations.push(st.clone());
            }
        }
        let platform_ids: HashSet<i64> = self.platforms.iter().map(|p| p.id).collect();
        for p in &other.platforms {
            if !platform_ids.contains(&p.id) {
                self.platforms.push(p.clone());
            }
        }
        for n in &other.rail_nodes {
            if !self.rail_nodes.iter().any(|x| {
                x.kind == n.kind
                    && (x.pos.lat - n.pos.lat).abs() < 1e-7
                    && (x.pos.lon - n.pos.lon).abs() < 1e-7
            }) {
                self.rail_nodes.push(n.clone());
            }
        }
        let building_ids: HashSet<i64> = self.buildings.iter().map(|b| b.id).collect();
        for b in &other.buildings {
            if !building_ids.contains(&b.id) {
                self.buildings.push(b.clone());
            }
        }
        let road_ids: HashSet<i64> = self.roads.iter().map(|r| r.id).collect();
        for r in &other.roads {
            if !road_ids.contains(&r.id) {
                self.roads.push(r.clone());
            }
        }
        let water_ids: HashSet<i64> = self.water.iter().map(|w| w.id).collect();
        for w in &other.water {
            if !water_ids.contains(&w.id) {
                self.water.push(w.clone());
            }
        }
        let area_ids: HashSet<i64> = self.areas.iter().map(|a| a.id).collect();
        for a in &other.areas {
            if !area_ids.contains(&a.id) {
                self.areas.push(a.clone());
            }
        }
        for t in &other.trees {
            if !self.trees.iter().any(|x| {
                x.kind == t.kind
                    && (x.pos.lat - t.pos.lat).abs() < 1e-7
                    && (x.pos.lon - t.pos.lon).abs() < 1e-7
            }) {
                self.trees.push(t.clone());
            }
        }
        for row in &other.tree_rows {
            if !self
                .tree_rows
                .iter()
                .any(|r| r.len() == row.len() && r.first() == row.first())
            {
                self.tree_rows.push(row.clone());
            }
        }
        for h in &other.hedges {
            if !self
                .hedges
                .iter()
                .any(|r| r.len() == h.len() && r.first() == h.first())
            {
                self.hedges.push(h.clone());
            }
        }
        for l in &other.lamps {
            if !self
                .lamps
                .iter()
                .any(|x| (x.lat - l.lat).abs() < 1e-7 && (x.lon - l.lon).abs() < 1e-7)
            {
                self.lamps.push(*l);
            }
        }
        for b in &other.barriers {
            if !self.barriers.iter().any(|x| {
                x.kind == b.kind
                    && x.points.len() == b.points.len()
                    && x.points.first() == b.points.first()
            }) {
                self.barriers.push(b.clone());
            }
        }
        for f in &other.furniture {
            if !self.furniture.iter().any(|x| {
                x.kind == f.kind
                    && (x.pos.lat - f.pos.lat).abs() < 1e-7
                    && (x.pos.lon - f.pos.lon).abs() < 1e-7
            }) {
                self.furniture.push(f.clone());
            }
        }
        for g in &other.gantries {
            if !self
                .gantries
                .iter()
                .any(|x| x.len() == g.len() && x.first() == g.first())
            {
                self.gantries.push(g.clone());
            }
        }
        for s in &other.traffic_signals {
            if !self
                .traffic_signals
                .iter()
                .any(|x| (x.lat - s.lat).abs() < 1e-7 && (x.lon - s.lon).abs() < 1e-7)
            {
                self.traffic_signals.push(*s);
            }
        }
        let osm_ids: HashSet<i64> = self.osm_live_ways.iter().map(|w| w.tags.way_id).collect();
        for w in &other.osm_live_ways {
            if !osm_ids.contains(&w.tags.way_id) {
                self.osm_live_ways.push(w.clone());
            }
        }
        for id in &other.nwr_routed_way_ids {
            if !self.nwr_routed_way_ids.contains(id) {
                self.nwr_routed_way_ids.push(*id);
            }
        }
        for sw in &other.nwr_switches {
            if !self
                .nwr_switches
                .iter()
                .any(|x| (x.lat - sw.lat).abs() < 1e-7 && (x.lon - sw.lon).abs() < 1e-7)
            {
                self.nwr_switches.push(*sw);
            }
        }
        for d in &other.nwr_diamonds {
            if !self
                .nwr_diamonds
                .iter()
                .any(|x| (x.lat - d.lat).abs() < 1e-7 && (x.lon - d.lon).abs() < 1e-7)
            {
                self.nwr_diamonds.push(*d);
            }
        }
        self.nwr_fit_flagged = self.nwr_fit_flagged.max(other.nwr_fit_flagged);
        self.nwr_raw_fallback = self.nwr_raw_fallback.max(other.nwr_raw_fallback);
        if self.nwr_vertical.is_none() {
            self.nwr_vertical = other.nwr_vertical.clone();
        }
    }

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
    /// Closed outer outline in degrees (first point not repeated).
    pub outline: Vec<LatLon>,
    /// Inner rings (courtyards, light wells) in degrees, first point not repeated.
    pub inners: Vec<Vec<LatLon>>,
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
    /// OSM `cutting=yes` / `embankment=yes` tags on the way.
    pub cutting: bool,
    pub embankment: bool,
    pub layer: i32,
    /// `bridge:height` or `height` on the road way, metres.
    pub height_m: Option<f32>,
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
relation[\"building\"]({b});\
relation[\"building:part\"]({b});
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
    super::fetch::cache_root().join("corridor")
}

fn corridor_cache_file(bbox: Bbox) -> PathBuf {
    corridor_cache_dir().join(format!(
        "corridor_{:.4}_{:.4}_{:.4}_{:.4}.zjson",
        bbox.south, bbox.west, bbox.north, bbox.east
    ))
}

/// Streams the Overpass reply into the compressed corridor cache file while
/// it is parsed. Only a finished, valid reply is renamed into place.
struct CorridorCacheWriter {
    encoder: Option<flate2::write::ZlibEncoder<BufWriter<std::fs::File>>>,
    tmp: PathBuf,
    final_path: PathBuf,
}

impl CorridorCacheWriter {
    fn new(final_path: &PathBuf) -> Option<Self> {
        let dir = corridor_cache_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            return None;
        }
        let tmp = final_path.with_extension(format!("zjson.tmp{}", std::process::id()));
        let file = std::fs::File::create(&tmp).ok()?;
        let encoder =
            flate2::write::ZlibEncoder::new(BufWriter::new(file), flate2::Compression::default());
        Some(Self {
            encoder: Some(encoder),
            tmp,
            final_path: final_path.clone(),
        })
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(enc) = self.encoder.as_mut() {
            if enc.write_all(bytes).is_err() {
                self.encoder = None;
                let _ = std::fs::remove_file(&self.tmp);
            }
        }
    }

    /// Finish the compressed file and move it into place. Returns its size.
    fn finish(mut self) -> Option<u64> {
        let enc = self.encoder.take()?;
        let mut out = match enc.finish() {
            Ok(w) => w,
            Err(_) => {
                let _ = std::fs::remove_file(&self.tmp);
                return None;
            }
        };
        let _ = out.flush();
        drop(out);
        let size = std::fs::metadata(&self.tmp)
            .ok()
            .map(|m| m.len())
            .unwrap_or(0);
        if std::fs::rename(&self.tmp, &self.final_path).is_err() {
            let _ = std::fs::remove_file(&self.tmp);
            return None;
        }
        Some(size)
    }
}

impl Drop for CorridorCacheWriter {
    fn drop(&mut self) {
        if self.encoder.is_some() {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// Read wrapper that tees the reply into the corridor cache file.
struct CacheTee<'a> {
    inner: &'a mut dyn Read,
    cache: &'a mut Option<CorridorCacheWriter>,
}

impl Read for CacheTee<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            if let Some(writer) = self.cache.as_mut() {
                writer.write(&buf[..n]);
                if writer.encoder.is_none() {
                    *self.cache = None;
                }
            }
        }
        Ok(n)
    }
}

/// Parse a cached corridor reply from its compressed file, streaming. The
/// cap fits a 53 km corridor reply (about 85 MB as plain JSON).
fn cache_parse_corridor(path: &PathBuf, bbox: Bbox) -> Option<CorridorData> {
    let file = std::fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    let decoder = flate2::read::ZlibDecoder::new(reader);
    let mut limited = decoder.take(256 * 1024 * 1024);
    let (parsed, elements) = parse_overpass_corridor_reader(&mut limited, bbox).ok()?;
    if elements == 0 {
        return None;
    }
    Some(parsed)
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
    fetch_corridor_with_progress(bbox, &|_, _| {})
}

/// Same as `fetch_corridor`, but reports download progress and which mirror
/// is being tried or failed to the loading screen.
pub fn fetch_corridor_with_progress(
    bbox: Bbox,
    progress: DownloadProgress<'_>,
) -> (Result<CorridorData, String>, bool) {
    if let Ok(file) = std::env::var("OW_PROOF_CORRIDOR_FILE") {
        if let Ok(text) = std::fs::read_to_string(&file) {
            if let Ok(parsed) = parse_overpass_corridor(&text, bbox) {
                return (Ok(parsed), false);
            }
        }
    }
    let path = corridor_cache_file(bbox);
    if let Some(parsed) = cache_parse_corridor(&path, bbox) {
        // Touch the file so pruning keeps the corridors in recent use.
        let _ = std::fs::OpenOptions::new().write(true).open(&path);
        return (Ok(parsed), true);
    }
    let query = corridor_query(bbox);
    let result = overpass_attempts(
        &query,
        CORRIDOR_OVERPASS_LIMITS,
        progress,
        |reader, _total| {
            let mut cache = CorridorCacheWriter::new(&path);
            let (parsed, elements) = {
                let mut tee = CacheTee {
                    inner: reader,
                    cache: &mut cache,
                };
                parse_overpass_corridor_reader(&mut tee, bbox)?
            };
            if elements == 0 {
                return Err("empty Overpass reply".to_string());
            }
            if let Some(writer) = cache {
                if let Some(size) = writer.finish() {
                    if std::env::var_os("OPENWORLD_HTTP_DEBUG").is_some() {
                        eprintln!(
                            "[http] corridor cache: {size} bytes compressed ({:.1} MB)",
                            size as f64 / 1_048_576.0
                        );
                    }
                    prune_corridor_cache(4);
                }
            }
            Ok(parsed)
        },
    );
    match result {
        Ok(parsed) => {
            (progress)(1.0, "Map data ready.");
            (Ok(parsed), false)
        }
        Err(error) => {
            (progress)(1.0, "Map data download failed.");
            (Err(error), false)
        }
    }
}

#[derive(Deserialize)]
struct GeoPoint {
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
}

/// One Overpass element with typed geometry. Tags stay a small JSON map.
#[derive(Deserialize)]
struct RawMember {
    #[serde(default)]
    role: String,
    #[serde(default)]
    geometry: Option<Vec<GeoPoint>>,
}

#[derive(Deserialize)]
struct RawElement {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    id: i64,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    tags: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    geometry: Option<Vec<Option<GeoPoint>>>,
    #[serde(default)]
    members: Vec<RawMember>,
}

impl RawElement {
    fn points(&self) -> Vec<LatLon> {
        let mut points = Vec::new();
        if let Some(geometry) = &self.geometry {
            for p in geometry {
                if let Some(GeoPoint {
                    lat: Some(lat),
                    lon: Some(lon),
                }) = p
                {
                    points.push(LatLon::new(*lat, *lon));
                }
            }
        }
        points
    }

    /// True when the geometry is absent or contains a missing node. Such a
    /// way cannot be joined at its shared nodes, so it is skipped as broken
    /// data instead of leaving an end in space.
    fn broken_geometry(&self) -> bool {
        let Some(geometry) = &self.geometry else {
            return true;
        };
        geometry.iter().any(|p| {
            p.as_ref()
                .and_then(|p| p.lat.zip(p.lon))
                .map_or(true, |(lat, lon)| !lat.is_finite() || !lon.is_finite())
        })
    }
}

impl RawMember {
    fn points(&self) -> Vec<LatLon> {
        let mut points = Vec::new();
        if let Some(geometry) = &self.geometry {
            for p in geometry {
                if let (Some(lat), Some(lon)) = (p.lat, p.lon) {
                    points.push(LatLon::new(lat, lon));
                }
            }
        }
        points
    }
}

fn same_latlon(a: LatLon, b: LatLon) -> bool {
    (a.lat - b.lat).abs() < 1e-8 && (a.lon - b.lon).abs() < 1e-8
}

/// Join member way geometries of one multipolygon role into closed rings.
fn relation_rings(members: &[RawMember], role: &str) -> Vec<Vec<LatLon>> {
    let mut pieces: Vec<Vec<LatLon>> = members
        .iter()
        .filter(|m| m.role == role)
        .map(|m| m.points())
        .filter(|p| p.len() >= 2)
        .collect();
    let mut rings = Vec::new();
    while let Some(mut ring) = pieces.pop() {
        if ring.len() >= 4 && same_latlon(ring[0], *ring.last().unwrap()) {
            let closed = open_outline(&ring);
            if closed.len() >= 3 {
                rings.push(closed);
            }
            continue;
        }
        loop {
            let tail = *ring.last().unwrap();
            let next = pieces
                .iter()
                .position(|p| same_latlon(p[0], tail) || same_latlon(*p.last().unwrap(), tail));
            let Some(i) = next else { break };
            let mut seg = pieces.remove(i);
            if same_latlon(*seg.last().unwrap(), tail) {
                seg.reverse();
            }
            ring.extend_from_slice(&seg[1..]);
            if same_latlon(ring[0], *ring.last().unwrap()) {
                let closed = open_outline(&ring);
                if closed.len() >= 3 {
                    rings.push(closed);
                }
                break;
            }
        }
    }
    rings
}

fn latlon_in_ring(p: LatLon, ring: &[LatLon]) -> bool {
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        if (a.lat > p.lat) != (b.lat > p.lat)
            && p.lon < (b.lon - a.lon) * (p.lat - a.lat) / (b.lat - a.lat) + a.lon
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[derive(Deserialize, Default)]
struct Osm3s {
    #[serde(default)]
    timestamp_osm_base: Option<String>,
}

struct RootSeed<'a> {
    parser: &'a mut CorridorParser,
}

impl<'de> DeserializeSeed<'de> for RootSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(RootVisitor {
            parser: self.parser,
        })
    }
}

struct RootVisitor<'a> {
    parser: &'a mut CorridorParser,
}

impl<'de> Visitor<'de> for RootVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an Overpass JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "osm3s" => {
                    let osm: Osm3s = map.next_value()?;
                    if let Some(t) = osm.timestamp_osm_base {
                        self.parser.data.osm_timestamp = t;
                    }
                }
                "elements" => {
                    self.parser.saw_elements = true;
                    map.next_value_seed(ElementsSeed {
                        parser: self.parser,
                    })?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

struct ElementsSeed<'a> {
    parser: &'a mut CorridorParser,
}

impl<'de> DeserializeSeed<'de> for ElementsSeed<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(ElementsVisitor {
            parser: self.parser,
        })
    }
}

struct ElementsVisitor<'a> {
    parser: &'a mut CorridorParser,
}

impl<'de> Visitor<'de> for ElementsVisitor<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of Overpass elements")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(el) = seq.next_element::<RawElement>()? {
            self.parser.push(el);
        }
        Ok(())
    }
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

/// Parse an Overpass `out tags geom` reply for a corridor box from a
/// reader. Elements are parsed one at a time and dropped, so a 55 MB reply
/// does not build a full JSON tree in memory. Returns the data and the
/// element count (0 means an empty reply).
pub fn parse_overpass_corridor_reader<R: Read>(
    reader: R,
    bbox: Bbox,
) -> Result<(CorridorData, usize), String> {
    let mut parser = CorridorParser::new(bbox);
    let mut de = serde_json::Deserializer::from_reader(reader);
    RootSeed {
        parser: &mut parser,
    }
    .deserialize(&mut de)
    .map_err(|e| format!("bad Overpass JSON: {e}"))?;
    de.end().map_err(|e| format!("bad Overpass JSON: {e}"))?;
    if !parser.saw_elements {
        return Err("Overpass response has no elements".to_string());
    }
    let count = parser.elements;
    Ok((parser.finish(), count))
}

/// Parse an Overpass `out tags geom` reply for a corridor box.
pub fn parse_overpass_corridor(json: &str, bbox: Bbox) -> Result<CorridorData, String> {
    parse_overpass_corridor_reader(json.as_bytes(), bbox).map(|(parsed, _)| parsed)
}

struct CorridorParser {
    bbox: Bbox,
    data: CorridorData,
    seen_rail: HashSet<i64>,
    seen_station: HashSet<(String, i64, i64)>,
    dead_lines: Vec<Vec<LatLon>>,
    elements: usize,
    saw_elements: bool,
}

impl CorridorParser {
    fn new(bbox: Bbox) -> Self {
        Self {
            bbox,
            data: CorridorData {
                bbox,
                ..Default::default()
            },
            seen_rail: HashSet::new(),
            seen_station: HashSet::new(),
            dead_lines: Vec::new(),
            elements: 0,
            saw_elements: false,
        }
    }

    fn push(&mut self, el: RawElement) {
        self.elements += 1;
        let kind = el.kind.as_str();
        let id = el.id;
        let Some(tags) = el.tags.as_ref() else {
            return;
        };

        if kind == "node" {
            let (Some(lat), Some(lon)) = (el.lat, el.lon) else {
                return;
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
                        if self.seen_station.insert(key) {
                            self.data.rail.stations.push(Station {
                                name,
                                pos,
                                kind: railway.to_string(),
                            });
                        }
                    }
                    "platform" => self.data.platforms.push(Platform {
                        id,
                        name: tag(tags, "name").unwrap_or("").to_string(),
                        reference: tag(tags, "ref").unwrap_or("").to_string(),
                        points: vec![pos],
                        area: false,
                    }),
                    other => self.data.rail_nodes.push(RailNode {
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
                self.data.trees.push(Tree {
                    pos,
                    kind: tree_kind(tags),
                    height_m: parse_metres(tag(tags, "height")),
                });
            }
            if tag(tags, "highway") == Some("street_lamp") {
                self.data.lamps.push(pos);
            }
            if tag(tags, "highway") == Some("traffic_signals") {
                self.data.traffic_signals.push(pos);
            }
            if tag(tags, "power") == Some("catenary_mast") {
                self.data.rail_nodes.push(RailNode {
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
                    self.data.furniture.push(Furniture {
                        pos,
                        kind,
                        name: tag(tags, "name").unwrap_or("").to_string(),
                    });
                }
            }
            return;
        }

        // Building multipolygons: each outer ring is one building and every
        // inner ring that lies inside it is a courtyard or light well.
        if kind == "relation" {
            if let Some(building) = tag(tags, "building").or_else(|| tag(tags, "building:part")) {
                if building != "no" {
                    let outers = relation_rings(&el.members, "outer");
                    let inners = relation_rings(&el.members, "inner");
                    for (k, outline) in outers.into_iter().enumerate() {
                        if outline.len() < 3 {
                            continue;
                        }
                        let own: Vec<Vec<LatLon>> = inners
                            .iter()
                            .filter(|h| h.len() >= 3 && latlon_in_ring(h[0], &outline))
                            .cloned()
                            .collect();
                        let id = if k == 0 {
                            id
                        } else {
                            id.wrapping_mul(1000) + k as i64
                        };
                        self.data.buildings.push(Building {
                            id,
                            outline,
                            inners: own,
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
                            shop: tag(tags, "shop").is_some(),
                        });
                    }
                }
            }
            return;
        }

        if kind != "way" {
            return;
        }
        if tag(tags, "railway").is_some() && el.broken_geometry() {
            if tag(tags, "railway").is_some_and(|r| RAIL_KINDS.split('|').any(|k| k == r)) {
                bevy::log::warn!(
                    "Open World OSM rail way {id}: missing node or broken geometry; way skipped"
                );
            }
            return;
        }
        let points = el.points();
        if points.len() < 2 {
            if tag(tags, "railway").is_some_and(|r| RAIL_KINDS.split('|').any(|k| k == r)) {
                bevy::log::warn!(
                    "Open World OSM rail way {id}: fewer than two points; way skipped"
                );
            }
            return;
        }

        // A way tagged only with a dead key (`abandoned:railway=rail` and
        // the like) is a dead line too: never load it, but remember where
        // it is.
        if tag(tags, "railway").is_none() && has_dead_rail_key(|k| tag(tags, k)) {
            self.dead_lines.push(points);
            return;
        }

        // Railway lines.
        if let Some(railway) = tag(tags, "railway") {
            if railway == "platform" {
                if !rail_feature_is_live(|k| tag(tags, k)) {
                    self.dead_lines.push(points);
                    return;
                }
                let closed = points.len() >= 4
                    && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                    && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
                self.data.platforms.push(Platform {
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
                return;
            }
            if RAIL_KINDS.split('|').any(|k| k == railway) {
                // Shared filter: a line that is not in use never loads.
                if !rail_feature_is_live(|k| tag(tags, k)) {
                    self.dead_lines.push(points);
                    return;
                }
            }
            if RAIL_KINDS.split('|').any(|k| k == railway) && self.seen_rail.insert(id) {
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
                self.data.rail.ways.push(RailWay { tags: rt, points });
                return;
            }
        }

        // Buildings and building parts.
        if let Some(building) = tag(tags, "building").or_else(|| tag(tags, "building:part")) {
            if building != "no" && points.len() >= 4 {
                let outline = open_outline(&points);
                if outline.len() >= 3 {
                    self.data.buildings.push(Building {
                        id,
                        outline,
                        inners: Vec::new(),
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
            return;
        }

        // Roads and paths.
        if let Some(highway) = tag(tags, "highway") {
            let kind = RoadKind::from_highway(highway);
            if kind != RoadKind::Other || highway == "construction" {
                self.data.roads.push(Road {
                    id,
                    points,
                    kind,
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    bridge: is_bridge_tag(tag(tags, "bridge")),
                    tunnel: is_tunnel_tag(tag(tags, "tunnel"))
                        || tag(tags, "tunnel") == Some("culvert"),
                    cutting: is_yes(tag(tags, "cutting")),
                    embankment: is_yes(tag(tags, "embankment")),
                    layer: parse_layer(tag(tags, "layer")),
                    height_m: parse_height_m(tag(tags, "bridge:height"))
                        .or_else(|| parse_height_m(tag(tags, "height"))),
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
            return;
        }

        // Water lines and areas.
        if let Some((wkind, area)) = water_kind(tags) {
            let closed = points.len() >= 4
                && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
            let is_area = area && closed;
            self.data.water.push(Water {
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
            return;
        }

        // Tree rows.
        if tag(tags, "natural") == Some("tree_row") {
            self.data.tree_rows.push(points);
            return;
        }

        // Hedgerows: planted as a dense line of bushes.
        if tag(tags, "barrier") == Some("hedge") {
            self.data.hedges.push(points);
            return;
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
                self.data.barriers.push(Barrier { kind, points });
                return;
            }
        }

        // Gantries over the tracks.
        if tag(tags, "man_made") == Some("gantry") {
            self.data.gantries.push(points);
            return;
        }

        // Land use and vegetation areas.
        if let Some(akind) = area_kind(tags) {
            let closed = points.len() >= 4
                && (points[0].lat - points[points.len() - 1].lat).abs() < 1e-9
                && (points[0].lon - points[points.len() - 1].lon).abs() < 1e-9;
            if closed {
                self.data.areas.push(LandArea {
                    id,
                    kind: akind,
                    outline: open_outline(&points),
                    name: tag(tags, "name").unwrap_or("").to_string(),
                    leaf_type: tag(tags, "leaf_type").unwrap_or("").to_string(),
                });
            }
        }
    }

    fn finish(mut self) -> CorridorData {
        // Drop the platforms, signals, masts, buffer stops and station labels
        // that sit only on a dropped dead line. An open station or platform
        // with a live track within reach stays.
        if !self.dead_lines.is_empty() {
            let live = &self.data.rail.ways;
            self.data.rail.stations.retain(|s| {
                !hangs_only_on_dead_line(s.pos, &self.dead_lines, live, STATION_ON_DEAD_LINE_M)
            });
            self.data.rail_nodes.retain(|n| {
                !hangs_only_on_dead_line(n.pos, &self.dead_lines, live, RAIL_NODE_ON_DEAD_LINE_M)
            });
            self.data.platforms.retain(|pf| {
                let near_dead = pf
                    .points
                    .iter()
                    .any(|p| near_lines_m(*p, &self.dead_lines, PLATFORM_ON_DEAD_LINE_M));
                let near_live = pf
                    .points
                    .iter()
                    .any(|p| near_rail_ways_m(*p, live, PLATFORM_ON_DEAD_LINE_M));
                !(near_dead && !near_live)
            });
        }
        self.data.rail.boxes = vec![self.bbox];
        self.data
    }
}
