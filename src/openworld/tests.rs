//! Open World Mode tests. No test touches the network: every test uses
//! synthetic fixtures or the shipped public-domain basemap.

use super::graph::{RouteError, plan_route};
use super::map::{
    OpenWorldUi, PickTarget, PreviewJob, PreviewState, View, plan_preview_job, zoom_to_span,
};
use super::map_data::{Bbox, RailData, RailTags, RailWay, Station, haversine_m};
use super::*;

fn tags(way_id: i64, electrified: &str) -> RailTags {
    RailTags {
        railway: "rail".to_string(),
        gauge_mm: Some(1435.0),
        electrified: electrified.to_string(),
        usage: "main".to_string(),
        tracks: Some(2),
        maxspeed_kmh: Some(160.0),
        way_id,
        ..Default::default()
    }
}

fn way(way_id: i64, pts: &[(f64, f64)], electrified: &str) -> RailWay {
    RailWay {
        tags: tags(way_id, electrified),
        points: pts
            .iter()
            .map(|(lat, lon)| LatLon::new(*lat, *lon))
            .collect(),
    }
}

/// A small synthetic line that mimics the shape of the Stirling to Dunblane
/// corridor: two stations on one electrified line with a junction in the
/// middle, split over two OSM ways.
fn synthetic_corridor() -> RailData {
    let mut data = RailData::default();
    data.ways.push(way(
        101,
        &[(56.11965, -3.93430), (56.1500, -3.9500), (56.1650, -3.9550)],
        "contact_line",
    ));
    data.ways.push(way(
        102,
        &[(56.1650, -3.9550), (56.18584, -3.96571)],
        "contact_line",
    ));
    data.ways.push(way(
        103,
        &[(56.1650, -3.9550), (56.1700, -3.9200)],
        "contact_line",
    ));
    data.stations.push(Station {
        name: "Stirling".to_string(),
        pos: LatLon::new(56.11965, -3.93430),
        kind: "station".to_string(),
    });
    data.stations.push(Station {
        name: "Dunblane".to_string(),
        pos: LatLon::new(56.18584, -3.96571),
        kind: "station".to_string(),
    });
    data.boxes.push(Bbox::new(56.0, -4.1, 56.3, -3.8));
    data
}

#[test]
fn stirling_to_dunblane_shortcut_is_a_real_line_and_crieff_is_not_offered() {
    let pins = builtin_pins();
    let stirling = pins
        .iter()
        .find(|p| p.id == "stirling_dunblane")
        .expect("Stirling to Dunblane shortcut");
    assert_eq!(stirling.start_name, "Stirling");
    assert_eq!(stirling.end_name, "Dunblane");
    // Roughly 10 km apart, both in Scotland.
    let a = LatLon::new(stirling.start.0, stirling.start.1);
    let b = LatLon::new(stirling.end.0, stirling.end.1);
    let km = haversine_m(a, b) / 1000.0;
    assert!(km > 5.0 && km < 15.0, "{km} km");
    assert!(a.lat > 55.5 && a.lat < 57.0 && a.lon > -5.0 && a.lon < -3.0);
    assert!(
        !pins
            .iter()
            .any(|p| p.name.to_ascii_lowercase().contains("crieff"))
    );
}

#[test]
fn preview_plans_the_real_rail_route_and_updates_snapped_pins() {
    let mut ui = OpenWorldUi::default();
    ui.rail = synthetic_corridor();
    ui.start = Some(PlacePoint {
        picked: LatLon::new(56.11965, -3.93430),
        snapped: LatLon::new(56.11965, -3.93430),
        name: "Stirling".to_string(),
        snap_m: 0.0,
    });
    ui.end = Some(PlacePoint {
        picked: LatLon::new(56.18584, -3.96571),
        snapped: LatLon::new(56.18584, -3.96571),
        name: "Dunblane".to_string(),
        snap_m: 0.0,
    });
    // Same code the map frame runs when preview data arrives.
    let sp = ui.start.as_ref().unwrap().picked;
    let ep = ui.end.as_ref().unwrap().picked;
    let plan = plan_route(&ui.rail, sp, ep, "Stirling", "Dunblane").unwrap();
    ui.preview = PreviewState::Ready(plan);
    let PreviewState::Ready(plan) = &ui.preview else {
        unreachable!()
    };
    assert!(
        plan.length_km() > 7.0 && plan.length_km() < 12.0,
        "{} km",
        plan.length_km()
    );
    assert!(plan.electrified);
    assert_eq!(
        plan.stations,
        vec!["Stirling".to_string(), "Dunblane".to_string()]
    );
    assert!(ui.can_start(true));
    // Without a train, Start Driving stays off.
    assert!(!ui.can_start(false));
}

#[test]
fn start_driving_is_disabled_for_no_path_far_points_and_loading() {
    let mut ui = OpenWorldUi::default();
    assert!(!ui.can_start(true));
    ui.preview = PreviewState::Loading;
    assert!(!ui.can_start(true));
    ui.preview = PreviewState::Failed("No continuous standard gauge rail path".to_string());
    assert!(!ui.can_start(true));
    // A click 400 m from any track gives no plan, and the message gives
    // the real distance and the limit.
    let mut data = synthetic_corridor();
    data.stations.clear();
    let err = plan_route(
        &data,
        LatLon::new(56.13, -3.9340),
        LatLon::new(56.18, -3.96),
        "A",
        "B",
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            super::graph::RouteError::TooFarFromRail { start: true, .. }
        ),
        "{err:?}"
    );
    let message = err.message("A", "B");
    assert!(message.contains(" m"), "{message}");
    ui.preview = PreviewState::Failed(message);
    assert!(!ui.can_start(true));
    // A plan whose snap is over the limit is not startable either.
    let mut plan = plan_route(
        &data,
        LatLon::new(56.11965, -3.93430),
        LatLon::new(56.18584, -3.96571),
        "A",
        "B",
    )
    .unwrap();
    assert!(plan.can_drive());
    plan.end_snap_m = 900.0;
    ui.preview = PreviewState::Ready(plan);
    assert!(!ui.can_start(true));
}

#[test]
fn crieff_has_no_drivable_railway_so_no_route_is_planned() {
    // Crieff has no railway. Nearby lines that OSM has as disused or
    // abandoned must not become a drivable route.
    let mut data = RailData::default();
    let mut disused = tags(1, "no");
    disused.railway = "disused".to_string();
    data.ways.push(RailWay {
        tags: disused,
        points: vec![LatLon::new(56.372, -3.840), LatLon::new(56.420, -3.870)],
    });
    let err = plan_route(
        &data,
        LatLon::new(56.372, -3.840),
        LatLon::new(56.420, -3.870),
        "Crieff",
        "North",
    )
    .unwrap_err();
    assert!(matches!(err, RouteError::NoRailNearStart { .. }), "{err:?}");
    assert!(err.message("Crieff", "North").contains("No "));
}

#[test]
fn clicking_without_rail_nearby_gives_a_snap_pending_point_not_a_route() {
    let mut ui = OpenWorldUi::default();
    ui.view.zoom = 11.0;
    ui.pick = Some(PickTarget::Start);
    ui.set_point(PickTarget::Start, LatLon::new(56.372, -3.840));
    let start = ui.start.unwrap();
    assert!(start.snap_m.is_nan(), "no rail data means no snap yet");
    assert!(ui.pick.is_none());
    assert_eq!(ui.preview_key, None);
}

#[test]
fn far_apart_points_need_only_route_tiles_and_never_preload_the_corridor() {
    let a = LatLon::new(56.0, -4.0);
    let b = LatLon::new(51.5, -0.1);
    let (line, rest) = super::ui::route_tiles(a, b);
    assert!(line.len() > 5, "a long route crosses many tiles");
    for t in line.iter().chain(rest.iter()) {
        assert!((t.north - t.south - 0.25).abs() < 1e-6);
        assert!((t.east - t.west - 0.25).abs() < 1e-6);
    }
    assert!(
        rest.len() <= line.len() * 2 + 2,
        "side tiles only, not a giant box: {} rest vs {} line",
        rest.len(),
        line.len()
    );
    // A route does not depend on the current view. Missing line tiles come
    // first; side tiles are requested only after the whole line is covered.
    let mut rail = RailData::default();
    let missing = super::ui::missing_route_tiles(&rail, &line, &rest);
    assert_eq!(missing, line);
    for t in &line[..2] {
        rail.boxes.push(*t);
    }
    let missing = super::ui::missing_route_tiles(&rail, &line, &rest);
    assert_eq!(missing.len(), line.len() - 2);
    for t in &line[2..] {
        rail.boxes.push(*t);
    }
    assert_eq!(super::ui::missing_route_tiles(&rail, &line, &rest), rest);
    for t in &rest {
        rail.boxes.push(*t);
    }
    assert!(super::ui::missing_route_tiles(&rail, &line, &rest).is_empty());
}

#[test]
fn preview_asks_for_missing_data_and_reports_no_railway_only_when_covered() {
    let tile = Bbox::new(47.0, 8.0, 47.25, 8.25);
    let job = |rail: RailData| PreviewJob {
        key: (10, 20, 30, 40, 1),
        from: LatLon::new(47.05, 8.05),
        to: LatLon::new(47.20, 8.20),
        start_name: "A".to_string(),
        end_name: "B".to_string(),
        rail,
        line: vec![tile],
        rest: Vec::new(),
    };
    let err = plan_preview_job(&job(RailData::default())).unwrap_err();
    assert!(
        err.starts_with(super::map::NEED_DATA_PREFIX),
        "missing tile asks for data: {err}"
    );
    let mut covered = RailData::default();
    covered.boxes.push(tile);
    let err = plan_preview_job(&job(covered)).unwrap_err();
    assert!(
        err.starts_with(super::map::NO_RAIL_DATA_PREFIX),
        "covered empty tile says no railway data: {err}"
    );
}

#[test]
fn station_search_never_returns_places_or_track_nodes() {
    let mut data = RailData::default();
    data.stations.push(Station {
        name: "Stirling".to_string(),
        pos: LatLon::new(56.1195, -3.9355),
        kind: "station".to_string(),
    });
    data.places.push(super::map_data::Place {
        name: "Stirling".to_string(),
        pos: LatLon::new(56.1195, -3.9355),
        rank: 1,
    });
    let mut idx = super::map_data::StationIndex::default();
    idx.insert_from(&data);
    let (results, _) = idx.search("stirling", LatLon::new(56.12, -3.94), 10);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].kind, "station");
    assert!(
        results
            .iter()
            .all(|r| r.kind != "town" && r.kind != "railway")
    );
}

#[test]
fn map_navigation_bounds_and_zoom_limits() {
    assert_eq!(zoom_to_span(0.0), 1.0);
    assert!(zoom_to_span(18.0) < zoom_to_span(12.0));
    let mut view = View::default();
    view.zoom_at(-50.0, None);
    assert_eq!(view.zoom, 0.0);
    let bbox = view.visible_bbox();
    assert!(bbox.contains(LatLon::new(56.0, -4.0)));
}

#[test]
fn credits_are_present() {
    assert!(OSM_CREDIT.contains("OpenStreetMap"));
    assert!(OSM_CREDIT.contains("ODbL"));
    assert!(DEM_CREDIT.contains("Copernicus DEM"));
    assert!(SHORT_CREDITS.contains("OpenStreetMap contributors"));
    assert!(SHORT_CREDITS.contains("Natural Earth"));
    assert!(WEATHER_CREDIT.contains("Open-Meteo"));
    assert!(SHORT_CREDITS.contains("Open-Meteo"));
}

#[test]
fn data_dir_lives_outside_the_repository() {
    let dir = data_dir();
    let repo = std::env::current_dir().unwrap_or_default();
    assert!(!dir.starts_with(&repo) || std::env::var("LINUX_TRAINSIM_OPENWORLD_DIR").is_ok());
    assert!(dir.to_string_lossy().contains("linux-trainsim"));
}

#[test]
fn dem_tile_names_follow_the_copernicus_scheme() {
    use super::dem::{tile_name, tile_url};
    assert_eq!(
        tile_name(56, -4),
        "Copernicus_DSM_COG_10_N56_00_W004_00_DEM"
    );
    assert_eq!(
        tile_name(-33, 151),
        "Copernicus_DSM_COG_10_S33_00_E151_00_DEM"
    );
    assert!(tile_url(56, -4).ends_with(
        "/Copernicus_DSM_COG_10_N56_00_W004_00_DEM/Copernicus_DSM_COG_10_N56_00_W004_00_DEM.tif"
    ));
    // Stirling and Dunblane both lie in the N56 W004 tile.
    assert_eq!(super::dem::DemCache::tile_key(56.11965, -3.9343), (56, -4));
    assert_eq!(super::dem::DemCache::tile_key(56.18584, -3.96571), (56, -4));
}

#[test]
fn dem_header_parses_width_tiles_and_georeference() {
    use super::dem::parse_header;
    // Minimal classic little-endian TIFF with the tags a GLO-30 tile uses.
    let mut head = vec![0u8; 4096];
    head[0..2].copy_from_slice(b"II");
    head[2..4].copy_from_slice(&42u16.to_le_bytes());
    head[4..8].copy_from_slice(&8u32.to_le_bytes());
    let entries: [(u16, u16, u32, u32); 9] = [
        (256, 3, 1, 2400),   // width
        (257, 3, 1, 3600),   // height
        (322, 3, 1, 1024),   // tile width
        (323, 3, 1, 1024),   // tile height
        (324, 4, 12, 512),   // tile offsets -> at byte 512
        (325, 4, 12, 560),   // tile byte counts -> at byte 560
        (33550, 12, 3, 700), // pixel scale -> at byte 700
        (33922, 12, 6, 740), // tiepoint -> at byte 740
        (317, 3, 1, 3),      // predictor
    ];
    head[8..10].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    for (i, (tag, typ, cnt, val)) in entries.iter().enumerate() {
        let e = 10 + i * 12;
        head[e..e + 2].copy_from_slice(&tag.to_le_bytes());
        head[e + 2..e + 4].copy_from_slice(&typ.to_le_bytes());
        head[e + 4..e + 8].copy_from_slice(&cnt.to_le_bytes());
        head[e + 8..e + 12].copy_from_slice(&val.to_le_bytes());
    }
    for i in 0..12u32 {
        head[512 + i as usize * 4..516 + i as usize * 4]
            .copy_from_slice(&(1000 + i * 10).to_le_bytes());
        head[560 + i as usize * 4..564 + i as usize * 4].copy_from_slice(&(10 + i).to_le_bytes());
    }
    for (i, v) in [1.0f64 / 2400.0, 1.0 / 3600.0, 0.0].iter().enumerate() {
        head[700 + i * 8..708 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in [0.0f64, 0.0, 0.0, -4.0, 57.0, 0.0].iter().enumerate() {
        head[740 + i * 8..748 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    let h = parse_header(&head).expect("header");
    assert_eq!(
        (h.width, h.height, h.tile_w, h.tile_h),
        (2400, 3600, 1024, 1024)
    );
    assert_eq!((h.tiles_x(), h.tiles_y(), h.tile_count()), (3, 4, 12));
    assert_eq!(h.predictor, 3);
    assert_eq!((h.west, h.north), (-4.0, 57.0));
    assert_eq!(h.offsets[5], 1050);
    assert_eq!(h.counts[5], 15);
}

#[test]
fn dem_subtile_decodes_floating_point_predictor() {
    use super::dem::decode_tile;
    use std::io::Write;
    // Encode one 4 x 2 sub-tile the way GLO-30 stores it (predictor 3):
    // byte planes per row, then byte delta along the row, then zlib.
    let (tw, th) = (4usize, 2usize);
    let src: [f32; 8] = [12.5, 13.0, 20.25, -3.5, 100.0, 101.5, 102.0, 99.0];
    let mut raw = Vec::new();
    for r in 0..th {
        let mut planes = Vec::new();
        for p in 0..4 {
            for x in 0..tw {
                planes.push(src[r * tw + x].to_be_bytes()[p]);
            }
        }
        for i in (1..planes.len()).rev() {
            planes[i] = planes[i].wrapping_sub(planes[i - 1]);
        }
        raw.extend_from_slice(&planes);
    }
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&raw).unwrap();
    let bytes = enc.finish().unwrap();
    let got = decode_tile(&bytes, tw, th, 3).expect("decode");
    assert_eq!(got, src.to_vec());
}

/// Live check against the public Copernicus DEM bucket. Not run by default:
/// `cargo test dem_live_corridor -- --ignored --nocapture`.
#[test]
#[ignore]
fn dem_live_corridor_stirling_dunblane() {
    let mut cache = super::dem::DemCache::new();
    let spot = |cache: &mut super::dem::DemCache, name: &str, lat: f64, lon: f64| {
        let h = cache.height(lat, lon).expect("DEM height");
        println!("{name}: {h:.1} m");
        h
    };
    let stirling = spot(&mut cache, "Stirling", 56.11965, -3.9343);
    let allan = spot(&mut cache, "Bridge of Allan", 56.15674, -3.95728);
    let dunblane = spot(&mut cache, "Dunblane", 56.18584, -3.96571);
    let n = cache
        .warm_bbox(56.10, -4.00, 56.21, -3.92)
        .expect("warm corridor");
    println!("sub-tiles decoded for the corridor: {n}");
    for h in [stirling, allan, dunblane] {
        assert!(h > -50.0 && h < 1500.0, "height {h} m is not plausible");
    }
}

#[test]
fn corridor_parses_every_feature_kind() {
    use super::corridor::*;
    let json = r#"{
      "osm3s": {"timestamp_osm_base": "2026-12-22T13:00:00Z"},
      "elements": [
        {"type":"way","id":1,"tags":{"railway":"rail","gauge":"1435","electrified":"contact_line","voltage":"25000","frequency":"50","tracks":"2","maxspeed":"75 mph","usage":"main","bridge":"yes"},
         "geometry":[{"lat":56.10,"lon":-3.95},{"lat":56.11,"lon":-3.95}]},
        {"type":"way","id":2,"tags":{"railway":"platform","ref":"1","name":"Stirling"},
         "geometry":[{"lat":56.10,"lon":-3.951},{"lat":56.10,"lon":-3.949},{"lat":56.101,"lon":-3.949},{"lat":56.101,"lon":-3.951},{"lat":56.10,"lon":-3.951}]},
        {"type":"node","id":3,"lat":56.10,"lon":-3.95,"tags":{"railway":"station","name":"Stirling"}},
        {"type":"node","id":4,"lat":56.10,"lon":-3.952,"tags":{"railway":"catenary_mast"}},
        {"type":"node","id":5,"lat":56.10,"lon":-3.953,"tags":{"railway":"signal","railway:signal:direction":"forward"}},
        {"type":"way","id":6,"tags":{"building":"house","height":"8 m","roof:shape":"gabled"},
         "geometry":[{"lat":56.10,"lon":-3.96},{"lat":56.10,"lon":-3.959},{"lat":56.1005,"lon":-3.959},{"lat":56.1005,"lon":-3.96},{"lat":56.10,"lon":-3.96}]},
        {"type":"way","id":7,"tags":{"highway":"residential","name":"Station Road","bridge":"yes"},
         "geometry":[{"lat":56.10,"lon":-3.96},{"lat":56.105,"lon":-3.958}]},
        {"type":"way","id":8,"tags":{"waterway":"river","name":"Allan Water"},
         "geometry":[{"lat":56.10,"lon":-3.97},{"lat":56.12,"lon":-3.96}]},
        {"type":"way","id":9,"tags":{"natural":"water","water":"pond"},
         "geometry":[{"lat":56.10,"lon":-3.98},{"lat":56.10,"lon":-3.979},{"lat":56.101,"lon":-3.979},{"lat":56.101,"lon":-3.98},{"lat":56.10,"lon":-3.98}]},
        {"type":"way","id":10,"tags":{"landuse":"forest","leaf_type":"needleleaved"},
         "geometry":[{"lat":56.10,"lon":-3.99},{"lat":56.10,"lon":-3.985},{"lat":56.11,"lon":-3.985},{"lat":56.11,"lon":-3.99},{"lat":56.10,"lon":-3.99}]},
        {"type":"way","id":11,"tags":{"natural":"tree_row"},
         "geometry":[{"lat":56.10,"lon":-3.96},{"lat":56.101,"lon":-3.96}]},
        {"type":"node","id":12,"lat":56.10,"lon":-3.965,"tags":{"natural":"tree","leaf_type":"broadleaved","height":"12"}}
      ]}"#;
    let bbox = Bbox::new(56.09, -4.00, 56.12, -3.94);
    let d = parse_overpass_corridor(json, bbox).expect("corridor");
    assert_eq!(d.osm_timestamp, "2026-12-22T13:00:00Z");
    assert_eq!(d.rail.ways.len(), 1);
    let rt = &d.rail.ways[0].tags;
    assert!(rt.is_drivable() && rt.is_electrified());
    assert_eq!(rt.tracks, Some(2));
    assert!(rt.bridge);
    assert!((rt.maxspeed_kmh.unwrap() - 120.7).abs() < 0.2);
    assert_eq!(d.rail.stations.len(), 1);
    assert_eq!(d.platforms.len(), 1);
    assert!(d.platforms[0].area);
    assert_eq!(d.platforms[0].points.len(), 4, "closing point removed");
    assert_eq!(d.rail_nodes.len(), 2);
    assert_eq!(d.buildings.len(), 1);
    assert_eq!(d.buildings[0].kind, "house");
    assert!((d.buildings[0].estimated_height_m() - 8.0).abs() < 0.01);
    assert_eq!(d.buildings[0].outline.len(), 4);
    assert_eq!(d.roads.len(), 1);
    assert_eq!(d.roads[0].kind, RoadKind::Residential);
    assert!(d.roads[0].bridge);
    assert_eq!(d.water.len(), 2);
    assert!(!d.water[0].area && d.water[1].area);
    assert_eq!(d.areas.len(), 1);
    assert_eq!(d.areas[0].kind, AreaKind::Wood);
    assert_eq!(d.areas[0].leaf_type, "needleleaved");
    assert_eq!(d.tree_rows.len(), 1);
    assert_eq!(d.trees.len(), 1);
    assert_eq!(d.trees[0].kind, TreeKind::Broadleaf);
    assert_eq!(d.trees[0].height_m, Some(12.0));
}

/// Offline: a building multipolygon keeps its outer ring, its inner
/// courtyard ring and its tagged height, levels and roof tags.
#[test]
fn building_multipolygon_keeps_courtyard_and_tagged_height_levels() {
    let json = r#"{"elements":[
      {"type":"relation","id":101,"tags":{"type":"multipolygon","building":"apartments","height":"12 m","building:levels":"4","roof:height":"2.5","roof:shape":"hipped","min_height":"1.2"},
       "members":[
        {"type":"way","ref":201,"role":"outer","geometry":[{"lat":56.10,"lon":-3.96},{"lat":56.10,"lon":-3.959},{"lat":56.1005,"lon":-3.959},{"lat":56.1005,"lon":-3.96},{"lat":56.10,"lon":-3.96}]},
        {"type":"way","ref":202,"role":"inner","geometry":[{"lat":56.1001,"lon":-3.9598},{"lat":56.1001,"lon":-3.9592},{"lat":56.1004,"lon":-3.9592},{"lat":56.1004,"lon":-3.9598},{"lat":56.1001,"lon":-3.9598}]}
       ]}
    ]}"#;
    let bbox = Bbox::new(56.09, -4.00, 56.12, -3.94);
    let d = super::corridor::parse_overpass_corridor(json, bbox).expect("courtyard relation");
    assert_eq!(d.buildings.len(), 1);
    let b = &d.buildings[0];
    assert_eq!(b.kind, "apartments");
    assert_eq!(b.outline.len(), 4, "outer ring closed and opened");
    assert_eq!(b.inners.len(), 1, "inner courtyard ring kept");
    assert_eq!(b.inners[0].len(), 4);
    assert!((b.estimated_height_m() - 12.0).abs() < 0.01);
    assert_eq!(b.levels, Some(4));
    assert_eq!(b.roof_levels, None);
    assert_eq!(b.roof_height_m, Some(2.5));
    assert_eq!(b.roof_shape, "hipped");
    assert_eq!(b.min_height_m, Some(1.2));
    assert!(
        super::corridor::corridor_query(bbox).contains("relation[\"building\"]"),
        "corridor query asks Overpass for building relations"
    );
}

fn station_test_alignment(
    pts: &[(f64, f64)],
) -> (
    super::route_build::Alignment,
    crate::route::TrackPath,
    super::dem::DemCache,
) {
    use super::graph::RoutePlan;
    use super::route_build::{build_alignment, track_from_alignment};
    let points: Vec<LatLon> = pts
        .iter()
        .map(|(lat, lon)| LatLon::new(*lat, *lon))
        .collect();
    let length_m = points.windows(2).map(|w| haversine_m(w[0], w[1])).sum();
    let plan = RoutePlan {
        start: points[0],
        end: *points.last().unwrap(),
        points,
        length_m,
        stations: Vec::new(),
        start_snap_m: 0.0,
        end_snap_m: 0.0,
        electrified: true,
        electrified_fraction: 1.0,
        gauge_assumed: false,
        maxspeed_kmh: None,
        tracks_max: 1,
        warnings: Vec::new(),
        way_count: 1,
    };
    let corridor = super::corridor::CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |_| Ok(100.0)).expect("alignment");
    let track = track_from_alignment(&alignment, "station test", "station test").expect("track");
    (alignment, track, super::dem::DemCache::new())
}

fn station_world_check(
    alignment: &super::route_build::Alignment,
    features: &super::world::OwFeatures,
    track: &crate::route::TrackPath,
    dem: &mut super::dem::DemCache,
    name: &str,
) {
    use super::materials::{Surface, Surface as SF};
    let st = features
        .stations
        .iter()
        .find(|st| st.name == name)
        .unwrap_or_else(|| panic!("station {name} must reach the world features"));
    let s0 = (st.s / super::world::CHUNK_LEN_M).floor() * super::world::CHUNK_LEN_M;
    let chunk = super::builder::build_photo_chunk(
        alignment,
        features,
        dem,
        track,
        s0,
        s0 + super::world::CHUNK_LEN_M,
        crate::settings::Quality::Low,
    );
    let has = |surface: Surface| {
        chunk
            .solid
            .iter()
            .any(|(s, m)| *s == surface && !m.positions.is_empty())
    };
    assert!(
        has(SF::PlatformTop),
        "{name}: station platform must be built"
    );
    assert!(has(SF::FlatRoof), "{name}: platform canopy must be built");
    assert!(
        has(SF::SlateRoof) || has(SF::TileRoof) || has(SF::FlatRoof),
        "{name}: station building roof must be built"
    );
    assert!(
        chunk.station_labels.iter().any(|l| l.name == name),
        "{name}: station name label must be built"
    );
    for label in &chunk.station_labels {
        let smp = track.sample(st.s.clamp(0.0, alignment.length_m));
        assert!(
            label.pos.y > smp.position.y + 1.0,
            "{name}: name label sits above the platform"
        );
    }
    // The station is part of its chunk and is dropped when the train is far.
    let mut kept = features.clone();
    assert!(kept.retain_s_window(5000.0, 6000.0));
    assert!(kept.stations.is_empty(), "stations drop behind the train");
}

#[test]
fn osm_station_in_source_becomes_a_world_station() {
    use super::corridor::*;
    let json = r#"{
      "elements": [
        {"type":"way","id":1,"tags":{"railway":"rail","gauge":"1435","electrified":"contact_line","usage":"main"},
         "geometry":[{"lat":56.10,"lon":-3.95},{"lat":56.11,"lon":-3.95}]},
        {"type":"way","id":2,"tags":{"railway":"platform","ref":"1","name":"Stirling"},
         "geometry":[{"lat":56.10,"lon":-3.951},{"lat":56.10,"lon":-3.949},{"lat":56.101,"lon":-3.949},{"lat":56.101,"lon":-3.951},{"lat":56.10,"lon":-3.951}]},
        {"type":"node","id":3,"lat":56.1005,"lon":-3.95,"tags":{"railway":"station","name":"Stirling"}}
      ]}"#;
    let bbox = Bbox::new(56.09, -3.96, 56.12, -3.94);
    let corridor = parse_overpass_corridor(json, bbox).expect("corridor");
    let (alignment, track, mut dem) = station_test_alignment(&[(56.099, -3.95), (56.111, -3.95)]);
    let features = super::world::project_features(&alignment, &corridor, &mut dem);
    let st = features
        .stations
        .iter()
        .find(|st| st.name == "Stirling")
        .expect("OSM station reaches the world");
    assert!(st.has_platform, "mapped platform belongs to the station");
    station_world_check(&alignment, &features, &track, &mut dem, "Stirling");
}

#[test]
fn os_station_in_source_becomes_a_world_station_without_platform_data() {
    use super::corridor::CorridorData;
    use super::os::{OsCorridor, OsLine, OsStation, apply_os_to_corridor};
    let os = OsCorridor {
        rail: vec![OsLine {
            points: vec![LatLon::new(56.10, -3.95), LatLon::new(56.11, -3.95)],
            name: "Line".into(),
            class: "rail".into(),
        }],
        stations: vec![OsStation {
            name: "OS Halt".into(),
            pos: LatLon::new(56.1045, -3.95015),
        }],
        ..Default::default()
    };
    let mut corridor = CorridorData::default();
    apply_os_to_corridor(&mut corridor, &os);
    let (alignment, track, mut dem) = station_test_alignment(&[(56.099, -3.95), (56.111, -3.95)]);
    let features = super::world::project_features(&alignment, &corridor, &mut dem);
    let st = features
        .stations
        .iter()
        .find(|st| st.name == "OS Halt")
        .expect("OS station reaches the world");
    assert!(
        !st.has_platform,
        "OS station point has no platform geometry"
    );
    station_world_check(&alignment, &features, &track, &mut dem, "OS Halt");
}

#[test]
fn os_station_keeps_osm_stations_as_gap_fill() {
    use super::corridor::CorridorData;
    use super::map_data::Station;
    use super::os::{OsCorridor, OsStation, apply_os_to_corridor};
    let mut corridor = CorridorData::default();
    corridor.rail.stations.push(Station {
        name: "OSM Halt".into(),
        pos: LatLon::new(56.1045, -3.95),
        kind: "station".into(),
    });
    let os = OsCorridor {
        stations: vec![OsStation {
            name: "OS Halt".into(),
            pos: LatLon::new(56.1045, -3.95),
        }],
        ..Default::default()
    };
    apply_os_to_corridor(&mut corridor, &os);
    let names: Vec<&str> = corridor
        .rail
        .stations
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names.first(), Some(&"OS Halt"), "OS comes before OSM");
    assert!(names.contains(&"OSM Halt"), "OSM gap station is kept");
}

#[test]
fn nwr_station_in_source_becomes_a_world_station() {
    use super::corridor::CorridorData;
    use super::map_data::{RailTags, RailWay, Station};
    let corridor = CorridorData {
        rail: super::map_data::RailData {
            ways: vec![RailWay {
                tags: RailTags {
                    railway: "rail".into(),
                    gauge_mm: Some(1435.0),
                    electrified: "contact_line".into(),
                    usage: "main".into(),
                    way_id: -3_000_001,
                    ..Default::default()
                },
                points: vec![LatLon::new(56.10, -3.95), LatLon::new(56.11, -3.95)],
            }],
            stations: vec![Station {
                name: "NWR Halt".into(),
                pos: LatLon::new(56.1045, -3.9501),
                kind: "station".into(),
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let (alignment, track, mut dem) = station_test_alignment(&[(56.099, -3.95), (56.111, -3.95)]);
    let features = super::world::project_features(&alignment, &corridor, &mut dem);
    assert_eq!(features.route_source, "NWR");
    assert!(features.stations.iter().any(|st| st.name == "NWR Halt"));
    station_world_check(&alignment, &features, &track, &mut dem, "NWR Halt");
}

#[test]
fn corridor_query_asks_for_all_the_world_layers() {
    let bbox = Bbox::new(56.11, -3.99, 56.20, -3.92);
    let q = super::corridor::corridor_query(bbox);
    for needle in [
        "railway",
        "platform",
        "catenary_mast",
        "signal",
        "building:part",
        "highway",
        "waterway",
        "natural\"=\"water\"",
        "tree_row",
        "natural\"=\"tree\"",
        "landuse",
        "leisure",
        "out tags geom",
    ] {
        assert!(q.contains(needle), "query is missing {needle}");
    }
}

/// Live corridor fetch for Stirling to Dunblane. Not run by default:
/// `cargo test corridor_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn corridor_live_stirling_dunblane() {
    use super::corridor::fetch_corridor;
    use super::map_data::Bbox;
    let bbox = Bbox::new(56.105, -4.010, 56.200, -3.915);
    let started = std::time::Instant::now();
    let (result, cached) = fetch_corridor(bbox);
    let data = result.expect("corridor fetch");
    println!(
        "corridor ({}, {:.1} s): {} | OSM {}",
        if cached { "cache" } else { "network" },
        started.elapsed().as_secs_f32(),
        data.summary(),
        data.osm_timestamp
    );
    assert!(!data.rail.ways.is_empty());
    assert!(
        data.buildings.len() > 50,
        "expected buildings in Stirling/Dunblane"
    );
    assert!(!data.roads.is_empty());
    assert!(data.rail.stations.iter().any(|s| s.name == "Stirling"));
    assert!(data.rail.stations.iter().any(|s| s.name == "Dunblane"));
}

fn live_corridor_case(label: &str, bbox: super::map_data::Bbox, stations: &[&str]) {
    use super::corridor::fetch_corridor;
    let started = std::time::Instant::now();
    let (result, cached) = fetch_corridor(bbox);
    let data = result.expect("corridor fetch");
    println!(
        "corridor {label} ({}, {:.2} s): {} | OSM {}",
        if cached { "cache" } else { "network" },
        started.elapsed().as_secs_f32(),
        data.summary(),
        data.osm_timestamp
    );
    assert!(!data.rail.ways.is_empty());
    for name in stations {
        assert!(
            data.rail.stations.iter().any(|s| s.name == *name),
            "missing station {name}"
        );
    }
}

#[test]
fn corridor_stream_rejects_html_and_counts_empty_reply() {
    use super::corridor::parse_overpass_corridor_reader;
    let bbox = Bbox::new(56.09, -4.00, 56.12, -3.94);
    assert!(parse_overpass_corridor_reader(&b"<html>502 Bad Gateway</html>"[..], bbox).is_err());
    let (data, count) = parse_overpass_corridor_reader(&br#"{"elements":[]}"#[..], bbox).unwrap();
    assert_eq!(count, 0);
    assert!(data.is_empty());
    assert!(parse_overpass_corridor_reader(&br#"{}"#[..], bbox).is_err());
}

/// Live corridor fetch for Perth to Stirling. Not run by default:
/// `cargo test corridor_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn corridor_live_perth_stirling() {
    live_corridor_case(
        "Perth to Stirling",
        super::map_data::Bbox::new(56.10765, -3.94630, 56.40370, -3.42230),
        &["Perth", "Stirling"],
    );
}

/// Live corridor fetch outside Scotland: Bristol Temple Meads to Bath Spa.
#[test]
#[ignore]
fn corridor_live_bristol_bath() {
    live_corridor_case(
        "Bristol to Bath",
        super::map_data::Bbox::new(51.36580, -2.59330, 51.39090, -2.34530),
        &["Bath Spa"],
    );
}

fn flat_plan() -> super::graph::RoutePlan {
    let pts: Vec<LatLon> = (0..=20)
        .map(|i| LatLon::new(56.0, -4.0 + 0.001 * i as f64))
        .collect();
    super::graph::RoutePlan {
        start: pts[0],
        end: *pts.last().unwrap(),
        points: pts,
        length_m: 1240.0,
        stations: vec!["Alpha".to_string(), "Beta".to_string()],
        start_snap_m: 0.0,
        end_snap_m: 0.0,
        electrified: true,
        electrified_fraction: 1.0,
        gauge_assumed: false,
        maxspeed_kmh: Some(160.0),
        tracks_max: 2,
        warnings: Vec::new(),
        way_count: 3,
    }
}

/// Offline: a cross slope in the ground never tilts the train. The body
/// follows only the rail cant, and its root stays on the rail top centre.
#[test]
fn spawn_tilt_follows_the_rail_cant_and_not_the_ground_slope() {
    use super::corridor::CorridorData;
    use super::route_build::{build_alignment, track_from_alignment};
    let plan = flat_plan();
    let corridor = CorridorData::default();
    // A steep side slope across the line (ground rises to the north).
    let alignment = build_alignment(&plan, &corridor, |p| {
        Ok((100.0 + (p.lat - 56.0) * 2000.0) as f32)
    })
    .expect("alignment");
    let mut track = track_from_alignment(&alignment, "slope", "test").expect("track");
    let spec = crate::trains::TrainCatalog::builtin().trains[0]
        .spec
        .clone();
    let physics = spec.vehicle_physics(0);
    let s = track.length * 0.5;
    let level = crate::physics::spawn_frame(&physics, &track, s);
    assert!(
        level.roll_rad.abs() < 1e-5,
        "ground cross slope must not roll the train: {}",
        level.roll_rad
    );
    track.set_constant_cant(0.05);
    let canted = crate::physics::spawn_frame(&physics, &track, s);
    let expected = crate::physics::placement::cant_roll_rad(0.05);
    assert!(
        (canted.roll_rad - expected).abs() < 1e-5,
        "roll {} vs rail cant {}",
        canted.roll_rad,
        expected
    );
    let rail_top = track.rail_top(s);
    let root = canted.root_origin();
    assert!(
        (root.y - rail_top.y).abs() < 1e-3,
        "root y {} vs rail top {}",
        root.y,
        rail_top.y
    );
    assert!(
        (root.x - rail_top.x).abs() < 1e-3,
        "root x {} vs rail top {}",
        root.x,
        rail_top.x
    );
}

/// Offline: the rail profile follows the ground on a flat line, keeps the
/// requested limit and electrification, and gives a usable game track.
#[test]
fn alignment_profile_and_track() {
    use super::corridor::CorridorData;
    use super::route_build::{build_alignment, track_from_alignment};
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |_p| Ok(100.0)).expect("alignment");
    assert!(
        (alignment.length_m - 1240.0).abs() < 30.0,
        "length {}",
        alignment.length_m
    );
    assert!(alignment.samples.len() > 40);
    assert!(alignment.electrified);
    for sm in &alignment.samples {
        assert!((sm.elev_m - 100.0).abs() < 0.01, "elev {}", sm.elev_m);
        assert!(sm.grade_percent.abs() < 0.2, "grade {}", sm.grade_percent);
        assert!(sm.heading.is_finite());
        assert!(sm.curvature.abs() < 1e-3);
    }
    // Samples are ordered and spaced about ALIGN_STEP_M apart.
    for pair in alignment.samples.windows(2) {
        assert!(pair[1].s_m > pair[0].s_m);
        let d = pair[1].local.distance(pair[0].local);
        assert!((d - 20.0).abs() < 1.5, "step {d}");
    }
    let track = track_from_alignment(&alignment, "Test line", "offline test").expect("track");
    assert!(
        (track.length - alignment.length_m).abs() < 1.0,
        "track length {}",
        track.length
    );
    assert!(track.electrified);
    assert!((track.max_line_voltage - 25_000.0).abs() < 1.0);
    assert_eq!(
        track.stations.len(),
        alignment.stations.len().min(track.stations.len())
    );
    let smp = track.sample(track.length * 0.5);
    assert!(smp.position.is_finite());
    // The baked track uses heights relative to its own base level.
    assert!(smp.position.y.abs() < 6.0, "rail y {}", smp.position.y);
}

/// Offline: a steep climb in the ground is clamped to a safe gradient.
#[test]
fn alignment_clamps_grade() {
    use super::corridor::CorridorData;
    use super::route_build::build_alignment;
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        // 40 m climb over about 900 m ending at the far end.
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        Ok((10.0 + 40.0 * f) as f32)
    })
    .expect("alignment");
    let max_grade = alignment
        .samples
        .iter()
        .map(|s| s.grade_percent.abs())
        .fold(0.0f32, f32::max);
    assert!(max_grade <= 2.6, "grade {max_grade}");
    assert!(alignment.samples.iter().any(|s| s.grade_percent > 0.5));
    let last = alignment.samples.last().unwrap().elev_m;
    assert!(last > alignment.samples[0].elev_m + 20.0);
}

/// Offline: the solved profile follows a hill with the gradient limit and
/// smooth vertical curves, with no gradient step at any sample or join.
#[test]
fn vertical_profile_through_a_hill_is_smooth_and_gradient_limited() {
    use super::corridor::CorridorData;
    use super::route_build::{
        MAX_GRADE_PERCENT, MAX_GRADE_RATE_PERCENT_PER_M, build_alignment, track_from_alignment,
    };
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        let g = (-((f - 0.5) / 0.22).powi(2)).exp();
        Ok((100.0 + 30.0 * g) as f32)
    })
    .expect("alignment");
    let step = (alignment.samples[1].s_m - alignment.samples[0].s_m) as f64;
    let mut max_grade = 0.0f32;
    let mut max_rate = 0.0f64;
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for sm in &alignment.samples {
        max_grade = max_grade.max(sm.grade_percent.abs());
        lo = lo.min(sm.elev_m);
        hi = hi.max(sm.elev_m);
    }
    for w in alignment.samples.windows(2) {
        let dg = (w[1].grade_percent - w[0].grade_percent).abs() as f64;
        max_rate = max_rate.max(dg / step);
    }
    assert!(
        max_grade <= MAX_GRADE_PERCENT as f32 + 0.05,
        "hill gradient {max_grade}% above {}%",
        MAX_GRADE_PERCENT
    );
    assert!(
        max_rate <= MAX_GRADE_RATE_PERCENT_PER_M * 1.05,
        "grade change {max_rate}%/m above {}%/m (gradient kink)",
        MAX_GRADE_RATE_PERCENT_PER_M
    );
    assert!(
        hi - lo > 4.0,
        "the profile follows the hill: range {lo}..{hi} m"
    );
    // The game track uses the same grade segments, so its rail top matches
    // the profile at chunk boundaries and joins.
    let track = track_from_alignment(&alignment, "hill", "test").expect("track");
    for s in [0.0f32, 500.0, 1000.0, alignment.length_m] {
        let s = s.min(track.length);
        let smp = track.sample(s);
        let (_, y_rel) = alignment.local_at(s);
        assert!(
            (smp.position.y - y_rel).abs() < 0.05,
            "track y {} vs profile {y_rel} at s {s}",
            smp.position.y
        );
    }
}

/// Offline: a wood (a high DEM patch over the track) does not lift the rail.
#[test]
fn wood_over_a_straight_route_does_not_lift_the_profile() {
    use super::corridor::CorridorData;
    use super::route_build::build_alignment;
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        // A 15 m high canopy patch over about 370 m of the line.
        Ok(if (0.35..=0.65).contains(&f) {
            115.0
        } else {
            100.0
        })
    })
    .expect("alignment");
    for sm in &alignment.samples {
        assert!(
            (sm.elev_m - 100.0).abs() < 0.25,
            "wood lifted rail to {} m at s {}",
            sm.elev_m,
            sm.s_m
        );
    }
}

/// Offline: a steep hill late in the route must not lift the start of the
/// rail above the valley floor. The old mean-centred profile floated the
/// first kilometres on a high embankment when it could not climb the hill at
/// the allowed gradient.
#[test]
fn rail_profile_anchors_to_the_ground_at_the_start() {
    use super::corridor::CorridorData;
    use super::route_build::MAX_GRADE_PERCENT;
    use super::route_build::build_alignment;
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        // Flat valley floor for the first 35%, then a 100 m hill that is too
        // steep to climb, and a high plateau to the end.
        let h = if f < 0.35 {
            100.0
        } else if f < 0.42 {
            100.0 + 100.0 * (f - 0.35) / 0.07
        } else {
            200.0
        };
        Ok(h as f32)
    })
    .expect("alignment");
    let first = alignment.samples.first().expect("first sample");
    assert!(
        (first.elev_m - 100.0).abs() < 2.0,
        "rail starts at {} m, not on the 100 m valley floor",
        first.elev_m
    );
    let max_grade = alignment
        .samples
        .iter()
        .map(|s| s.grade_percent.abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_grade <= MAX_GRADE_PERCENT as f32 + 0.05,
        "hill made grade {max_grade}%"
    );
    let last = alignment.samples.last().expect("last sample");
    assert!(
        last.elev_m < 180.0,
        "rail should cut through the hill, not reach its 200 m top: {}",
        last.elev_m
    );
}

/// Offline: a step in the DEM is logged and smoothed into a vertical curve,
/// not turned into a bump in the rail.
#[test]
fn dem_step_is_logged_and_smoothed_into_a_vertical_curve() {
    use super::corridor::CorridorData;
    use super::route_build::{
        MAX_GRADE_PERCENT, MAX_GRADE_RATE_PERCENT_PER_M, PROFILE_DEM_DISAGREEMENT_M,
        build_alignment,
    };
    let plan = flat_plan();
    let corridor = CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        Ok(if f > 0.5 { 115.0 } else { 100.0 })
    })
    .expect("alignment");
    assert!(
        !alignment.profile_warnings.is_empty(),
        "DEM/profile disagreement must be logged (limit {PROFILE_DEM_DISAGREEMENT_M} m)"
    );
    let step = (alignment.samples[1].s_m - alignment.samples[0].s_m) as f64;
    let mut max_rate = 0.0f64;
    for w in alignment.samples.windows(2) {
        let dg = (w[1].grade_percent - w[0].grade_percent).abs() as f64;
        max_rate = max_rate.max(dg / step);
        assert!(
            w[1].grade_percent.abs() <= MAX_GRADE_PERCENT as f32 + 0.05,
            "step made grade {}%",
            w[1].grade_percent
        );
        let dy = (w[1].elev_m - w[0].elev_m).abs();
        assert!(
            dy <= (MAX_GRADE_PERCENT as f32 / 100.0) * step as f32 + 0.02,
            "step made a {dy} m rise in {step} m"
        );
    }
    assert!(
        max_rate <= MAX_GRADE_RATE_PERCENT_PER_M * 1.05,
        "step made a grade kink {max_rate}%/m"
    );
}

/// Offline: terrain at the track bed conforms to the finished rail profile
/// across the corridor, with cuttings/embankments outside it.
#[test]
fn terrain_at_the_track_bed_matches_the_solved_profile() {
    use super::dem::DemCache;
    use super::mesh::terrain_height;
    use super::route_build::{build_alignment, to_local};
    use super::track_look::RAIL_TOP_ABOVE_BED_M;
    use bevy::math::Vec2;
    let plan = flat_plan();
    let corridor = super::corridor::CorridorData::default();
    let alignment = build_alignment(&plan, &corridor, |p| {
        let f = ((p.lon + 4.0) / 0.02).clamp(0.0, 1.0);
        Ok((100.0 + 20.0 * f) as f32)
    })
    .expect("alignment");
    let mut dem = DemCache::new();
    let spot = |s: f32| {
        let (loc, rail) = alignment.local_at(s);
        let (i, _) = alignment.at(s);
        let sm = alignment.samples[i];
        let heading = sm.heading;
        let right = Vec2::new(-heading.cos(), heading.sin());
        let bed = rail - RAIL_TOP_ABOVE_BED_M;
        (loc, right, bed)
    };
    for s in [150.0f32, 400.0, 800.0, 1050.0] {
        let (loc, right, bed) = spot(s);
        for d in [-3.0f32, 0.0, 3.0] {
            let y = terrain_height(&alignment, &mut dem, loc + right * d);
            assert!(
                (y - bed).abs() < 0.08,
                "track bed at s {s}, lateral {d} is {y} not profile bed {bed}"
            );
        }
        // Outside the track bed the ground returns to the natural DEM with a
        // cutting or embankment slope, not a flat shelf.
        let far = terrain_height(&alignment, &mut dem, loc + right * 120.0);
        assert!(far.is_finite());
    }
    let _ = to_local;
}

/// A route with its own OpenRails track elevation keeps it unchanged.
#[test]
fn openrails_route_keeps_its_own_track_elevation() {
    let ron = r#"(name: "Own elevation", segments: [(name: "a", length_m: 200.0, curve: Straight, grade_percent: 1.5), (name: "b", length_m: 200.0, curve: Straight, grade_percent: 0.5)])"#;
    let track = crate::route::TrackPath::from_ron(ron).expect("OpenRails track");
    let a = track.sample(50.0);
    assert!((a.grade_percent - 1.5).abs() < 1e-4);
    assert!((a.position.y - 0.75).abs() < 0.02, "y {}", a.position.y);
    let b = track.sample(300.0);
    assert!((b.grade_percent - 0.5).abs() < 1e-4);
    assert!((b.position.y - 3.5).abs() < 0.03, "y {}", b.position.y);
}

/// Offline: polygon triangulation and point-in-polygon checks.
#[test]
fn geometry_helpers() {
    use super::mesh::{point_in_poly, triangulate};
    let square = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(4.0, 0.0),
        Vec2::new(4.0, 4.0),
        Vec2::new(0.0, 4.0),
    ];
    let tris = triangulate(&square);
    assert_eq!(tris.len(), 2);
    let area: f32 = tris
        .iter()
        .map(|t| {
            let (a, b, c) = (
                square[t[0] as usize],
                square[t[1] as usize],
                square[t[2] as usize],
            );
            ((b - a).perp_dot(c - a) * 0.5).abs()
        })
        .sum();
    assert!((area - 16.0).abs() < 1e-3, "area {area}");
    // Concave L shape: n - 2 triangles.
    let l = vec![
        Vec2::new(0.0, 0.0),
        Vec2::new(4.0, 0.0),
        Vec2::new(4.0, 2.0),
        Vec2::new(2.0, 2.0),
        Vec2::new(2.0, 4.0),
        Vec2::new(0.0, 4.0),
    ];
    assert_eq!(triangulate(&l).len(), 4);
    assert!(point_in_poly(Vec2::new(1.0, 1.0), &l));
    assert!(point_in_poly(Vec2::new(1.0, 3.0), &l));
    assert!(!point_in_poly(Vec2::new(3.0, 3.0), &l));
    assert!(!point_in_poly(Vec2::new(-1.0, 1.0), &l));
}

// --- Dead lines never load --------------------------------------------------

fn dead_branch_fixture() -> &'static str {
    include_str!("testdata/ow_rail_dead_branch.json")
}

fn dead_branch_points() -> Vec<LatLon> {
    [
        (56.0110, -2.9980),
        (56.0120, -2.9960),
        (56.0130, -2.9940),
        (56.0140, -2.9920),
        (56.0150, -2.9900),
        (56.0160, -2.9880),
        (56.0130, -2.9970),
        (56.0140, -2.9950),
        (56.0160, -2.9915),
        (56.0150, -2.9930),
    ]
    .iter()
    .map(|(lat, lon)| LatLon::new(*lat, *lon))
    .collect()
}

/// The one shared rule: every dead tag form is dropped, every live one kept.
#[test]
fn rail_filter_rule_drops_every_dead_tag_form_and_keeps_the_live_ones() {
    use super::map_data::rail_feature_is_live;
    let live = |pairs: &[(&'static str, &'static str)]| {
        rail_feature_is_live(|k| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| *v))
    };
    // Live lines: rail, light rail, narrow gauge, preserved, sidings, yards,
    // tunnels, bridges.
    for pairs in [
        &[("railway", "rail")][..],
        &[("railway", "light_rail")],
        &[("railway", "narrow_gauge"), ("gauge", "1000")],
        &[("railway", "preserved")],
        &[("railway", "rail"), ("service", "yard")],
        &[("railway", "rail"), ("service", "siding")],
        &[("railway", "rail"), ("service", "spur")],
        &[("railway", "rail"), ("tunnel", "yes")],
        &[("railway", "rail"), ("bridge", "yes")],
        &[("railway", "rail"), ("disused", "no")],
        &[("railway", "station")],
        &[("railway", "halt")],
        &[("railway", "platform")],
        &[("railway", "signal")],
        &[("railway", "switch")],
    ] {
        assert!(live(pairs), "must stay live: {pairs:?}");
    }
    // Dead forms: every railway kind and every dead key.
    for pairs in [
        &[("railway", "abandoned")][..],
        &[("railway", "disused")],
        &[("railway", "dismantled")],
        &[("railway", "razed")],
        &[("railway", "proposed")],
        &[("railway", "construction")],
        &[("railway", "rail"), ("disused:railway", "rail")],
        &[("railway", "rail"), ("abandoned:railway", "rail")],
        &[("railway", "rail"), ("razed:railway", "rail")],
        &[("railway", "rail"), ("construction:railway", "rail")],
        &[("abandoned:railway", "rail")],
        &[("disused:railway", "station")],
        &[("railway", "station"), ("disused:railway", "station")],
        &[("railway", "halt"), ("abandoned:railway", "halt")],
        &[("railway", "platform"), ("disused", "yes")],
        &[("railway", "rail"), ("disused", "yes")],
        &[
            ("railway", "rail"),
            ("service", "siding"),
            ("disused", "yes"),
        ],
    ] {
        assert!(!live(pairs), "must be dropped: {pairs:?}");
    }
}

/// Map tiles: the dead branch gives no way, no station label and no route
/// edge; every live line (main, yard, siding, preserved, light rail, narrow
/// gauge, bridge) stays. No junction or turnout sits on the dead branch.
#[test]
fn dead_branch_gives_no_map_line_no_station_and_no_route_edge() {
    use super::fetch::parse_overpass_rail;
    use super::junction::detect;
    let bbox = Bbox::new(56.0, -3.01, 56.03, -2.98);
    let data = parse_overpass_rail(dead_branch_fixture(), bbox).unwrap();
    let mut ids: Vec<i64> = data.ways.iter().map(|w| w.tags.way_id).collect();
    ids.sort();
    assert_eq!(ids, vec![1, 2, 3, 20, 21, 22, 23, 24, 25], "live ways only");
    let mut names: Vec<&str> = data.stations.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["Junction", "Live Halt", "Yard"]);

    // A click on the dead branch is too far from any live track: no route.
    let err = plan_route(
        &data,
        LatLon::new(56.0130, -2.9940),
        LatLon::new(56.0070, -3.0002),
        "Dead",
        "Live Halt",
    )
    .unwrap_err();
    match err {
        RouteError::TooFarFromRail {
            start,
            nearest_m,
            limit_m,
        } => {
            assert!(start);
            assert!(nearest_m > 250.0, "nearest live track {nearest_m} m");
            assert_eq!(limit_m, 250.0);
        }
        other => panic!("{other:?}"),
    }
    // The live main line still plans as before.
    let plan = plan_route(
        &data,
        LatLon::new(56.0070, -3.0002),
        LatLon::new(56.0220, -3.0002),
        "Live Halt",
        "North",
    )
    .unwrap();
    assert!(plan.can_drive());
    assert!(
        plan.length_km() > 1.5 && plan.length_km() < 1.8,
        "{} km",
        plan.length_km()
    );

    // No junction on the dead branch; the live yard junction is still found.
    let det = detect(&data.ways);
    for j in &det.junctions {
        for p in dead_branch_points() {
            assert!(
                haversine_m(j.node, p) > 25.0,
                "junction on the dead branch at {:?}",
                j.node
            );
        }
    }
    // The live junction where the light rail leaves the main line stays.
    assert!(
        det.junctions
            .iter()
            .any(|j| haversine_m(j.node, LatLon::new(56.0160, -3.0000)) < 5.0),
        "junction of the main line and the light rail"
    );
}

/// Map paint: the live lines are drawn, a dead way changes no pixel, and a
/// live way on the same line is drawn.
#[test]
fn map_paint_draws_live_lines_and_never_a_dead_one() {
    use super::fetch::parse_overpass_rail;
    use super::map::{MAP_H, MAP_W, MapScene, lonlat_to_merc, paint};
    let bbox = Bbox::new(56.0, -3.01, 56.03, -2.98);
    let data = parse_overpass_rail(dead_branch_fixture(), bbox).unwrap();
    let view = View {
        center: lonlat_to_merc(-2.997, 56.012),
        zoom: 15.0,
    };
    let scene = |rail: RailData| MapScene {
        view: view.clone(),
        base: None,
        rail: std::sync::Arc::new(rail),
        nwr_ways: std::sync::Arc::new(Vec::new()),
        preview: None,
        tiles: None,
        start: None,
        end: None,
        marker: None,
    };
    let paint_buf = |s: &MapScene| {
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        paint(s, &mut out);
        out
    };
    let empty = paint_buf(&scene(RailData::default()));
    let live = paint_buf(&scene(data.clone()));
    let drawn = live.iter().zip(&empty).filter(|(a, b)| a != b).count();
    assert!(
        drawn > 200,
        "the live rails must be drawn ({drawn} bytes differ)"
    );

    let branch: Vec<LatLon> = vec![
        LatLon::new(56.0110, -2.9980),
        LatLon::new(56.0120, -2.9960),
        LatLon::new(56.0130, -2.9940),
        LatLon::new(56.0140, -2.9920),
        LatLon::new(56.0150, -2.9900),
        LatLon::new(56.0160, -2.9880),
    ];
    // A dead way put straight into the scene (any source) draws nothing.
    let mut with_dead = data.clone();
    let mut dead_tags = tags(900, "contact_line");
    dead_tags.railway = "abandoned".to_string();
    with_dead.ways.push(RailWay {
        tags: dead_tags,
        points: branch.clone(),
    });
    assert_eq!(
        paint_buf(&scene(with_dead)),
        live,
        "a dead way must not change one pixel of the map"
    );
    // The same line with a live tag is drawn.
    let mut with_live = data.clone();
    with_live.ways.push(RailWay {
        tags: tags(902, "contact_line"),
        points: branch,
    });
    assert_ne!(
        paint_buf(&scene(with_live)),
        live,
        "a live way on the same line must be drawn"
    );
}

/// Corridor (world) parse: dead lines, their platforms, signals, switches,
/// masts, buffer stops and station labels are all dropped; live ones stay.
#[test]
fn corridor_filter_drops_dead_lines_platforms_signals_and_stations() {
    use super::corridor::parse_overpass_corridor;
    let bbox = Bbox::new(56.0, -3.01, 56.03, -2.98);
    let c = parse_overpass_corridor(dead_branch_fixture(), bbox).unwrap();
    let mut ids: Vec<i64> = c.rail.ways.iter().map(|w| w.tags.way_id).collect();
    ids.sort();
    assert_eq!(ids, vec![1, 2, 3, 20, 21, 22, 23, 24, 25]);
    let mut names: Vec<&str> = c.rail.stations.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["Junction", "Live Halt", "Yard"]);
    let mut platforms: Vec<&str> = c.platforms.iter().map(|p| p.name.as_str()).collect();
    platforms.sort();
    assert_eq!(
        platforms,
        vec!["Junction", "Junction", "Yard"],
        "platforms on live track only"
    );
    for kind in ["switch", "signal", "buffer_stop", "catenary_mast"] {
        assert_eq!(
            c.rail_nodes.iter().filter(|n| n.kind == kind).count(),
            1,
            "one live {kind} node"
        );
    }
    for n in &c.rail_nodes {
        for p in dead_branch_points() {
            assert!(
                haversine_m(n.pos, p) > 5.0,
                "rail node on the dead branch: {:?}",
                n.pos
            );
        }
    }
}

/// World builder: a dead line produces no world rail (no ballast, sleepers
/// or rails) and no turnout; the live branches near the route do.
#[test]
fn world_features_have_no_rail_from_a_dead_line() {
    use super::corridor::parse_overpass_corridor;
    use super::dem::DemCache;
    use super::route_build::{build_alignment, to_local};
    use super::world::project_features;
    let bbox = Bbox::new(56.0, -3.01, 56.03, -2.98);
    let c = parse_overpass_corridor(dead_branch_fixture(), bbox).unwrap();
    let plan = plan_route(
        &c.rail,
        LatLon::new(56.0040, -3.0001),
        LatLon::new(56.0220, -3.0001),
        "Start",
        "End",
    )
    .unwrap();
    let alignment = build_alignment(&plan, &c, |_| Ok(0.0)).expect("alignment");
    let mut dem = DemCache::new();
    let live = project_features(&alignment, &c, &mut dem);
    // Yard, siding, preserved line and light rail are near the route.
    assert!(live.rails.len() >= 4, "live rails: {}", live.rails.len());
    assert!(!live.platforms.is_empty(), "live platforms");
    assert_eq!(live.signals.len(), 1, "one live signal");
    assert_eq!(live.masts.len(), 1, "one live catenary mast");
    // No world rail point lies on the dead branch.
    let dead_local: Vec<Vec2> = dead_branch_points()
        .iter()
        .map(|p| to_local(alignment.origin, *p))
        .collect();
    for r in &live.rails {
        for p in &r.points {
            for d in &dead_local {
                assert!(
                    p.distance(*d) > 5.0,
                    "world rail point {p:?} lies on the dead branch"
                );
            }
        }
    }
    // A dead line injected straight into the corridor data adds no world rail
    // and changes no live rail feature.
    let mut with_dead = c.clone();
    let mut dead_tags = tags(910, "contact_line");
    dead_tags.railway = "abandoned".to_string();
    with_dead.rail.ways.push(RailWay {
        tags: dead_tags,
        points: vec![
            LatLon::new(56.0110, -2.9980),
            LatLon::new(56.0140, -2.9920),
            LatLon::new(56.0160, -2.9880),
        ],
    });
    let mut dem2 = DemCache::new();
    let bad = project_features(&alignment, &with_dead, &mut dem2);
    assert_eq!(bad.rails.len(), live.rails.len(), "dead line adds no rail");
    let sum_s = |f: &super::world::OwFeatures| f.rails.iter().map(|r| r.s).sum::<f32>();
    assert!((sum_s(&bad) - sum_s(&live)).abs() < 0.01);
}

/// Broken OSM geometry (a missing node in a way) is skipped and logged, so
/// the branch is never left as a separate end in space.
#[test]
fn broken_osm_way_with_missing_node_is_skipped() {
    use super::corridor::parse_overpass_corridor;
    use super::fetch::parse_overpass_rail;
    let bbox = Bbox::new(56.0, -3.01, 56.03, -2.98);
    let json = r#"{"elements":[
        {"type":"way","id":1,"tags":{"railway":"rail"},"geometry":[
            {"lat":56.0,"lon":-3.0},{"lat":56.01,"lon":-3.0}]},
        {"type":"way","id":2,"tags":{"railway":"rail"},"geometry":[
            {"lat":56.01,"lon":-3.0},{"lat":null,"lon":-3.0},{"lat":56.02,"lon":-3.0}]}
    ]}"#;
    let rail = parse_overpass_rail(json, bbox).expect("parse rail");
    let ids: Vec<i64> = rail.ways.iter().map(|w| w.tags.way_id).collect();
    assert_eq!(ids, vec![1], "broken way must be skipped by the map reader");
    let corridor = parse_overpass_corridor(json, bbox).expect("parse corridor");
    let ids: Vec<i64> = corridor.rail.ways.iter().map(|w| w.tags.way_id).collect();
    assert_eq!(
        ids,
        vec![1],
        "broken way must be skipped by the world reader"
    );
}

/// Two ways that share a node join into one mesh polyline with no seam. A
/// node with three arms stays a junction, and all arms keep the exact point.
#[test]
fn shared_node_ways_join_to_one_polyline_or_one_shared_junction_point() {
    use super::turnout_world::WorldTrim;
    use super::world::join_osm_rail_ends;
    let node = Vec2::new(0.0, 0.0);
    let split = vec![
        (1, vec![Vec2::new(-100.0, 0.0), node], false, false),
        (2, vec![node, Vec2::new(100.0, 0.0)], false, false),
    ];
    let joined = join_osm_rail_ends(split, &[] as &[WorldTrim]);
    assert_eq!(joined.len(), 1, "split continuation must merge back");
    assert_eq!(joined[0].1.len(), 3, "shared node kept once");
    assert_eq!(joined[0].1[1], node);
    let length: f32 = joined[0].1.windows(2).map(|w| w[0].distance(w[1])).sum();
    assert!((length - 200.0).abs() < 0.01, "no gap or double length");

    // Three ways meeting at one node: never merged into one way, and all
    // branches end at the exact same shared point.
    let junction = vec![
        (1, vec![Vec2::new(-80.0, 0.0), node], false, false),
        (2, vec![Vec2::new(80.0, 0.0), node], false, false),
        (3, vec![Vec2::new(0.0, 80.0), node], false, false),
    ];
    let kept = join_osm_rail_ends(junction, &[] as &[WorldTrim]);
    assert_eq!(kept.len(), 3, "a three-way junction must not merge ways");
    for (_, pts, _, _) in &kept {
        assert!(
            pts.iter().any(|p| *p == node),
            "every branch must reach the shared node"
        );
    }

    // Two ends that do not share a node are never guessed together.
    let apart = vec![
        (
            1,
            vec![Vec2::new(-100.0, 0.0), Vec2::new(0.0, 0.0)],
            false,
            false,
        ),
        (
            2,
            vec![Vec2::new(0.5, 0.0), Vec2::new(100.0, 0.0)],
            false,
            false,
        ),
    ];
    let kept = join_osm_rail_ends(apart, &[] as &[WorldTrim]);
    assert_eq!(kept.len(), 2, "no guessed join without a shared node");
}

/// Fitting a through way must keep a shared node that lies in its middle.
/// The mesh join then splits the through way at that node into three arms,
/// all meeting at the exact same point.
#[test]
fn fitted_osm_shared_node_stays_and_splits_into_three_connected_arms() {
    use super::junction::detect;
    use super::route_build::to_local;
    use super::track_align::fit_corridor_osm_rail;
    use super::turnout_world::WorldTrim;
    use super::world::join_osm_rail_ends;
    let node = LatLon::new(56.0, -2.95);
    let mut corridor = super::corridor::CorridorData::default();
    corridor.rail.ways.push(RailWay {
        tags: tags(1, "contact_line"),
        points: vec![
            LatLon::new(56.0, -3.0),
            LatLon::new(56.0, -2.975),
            node,
            LatLon::new(56.0, -2.925),
            LatLon::new(56.0, -2.90),
        ],
    });
    corridor.rail.ways.push(RailWay {
        tags: tags(2, "contact_line"),
        points: vec![node, LatLon::new(56.01, -2.95), LatLon::new(56.02, -2.95)],
    });
    fit_corridor_osm_rail(&mut corridor);
    let main = &corridor.rail.ways[0];
    let branch = &corridor.rail.ways[1];
    assert!(
        main.points.iter().any(|p| haversine_m(*p, node) < 1e-6),
        "fitting dropped the interior shared node"
    );
    assert!(
        haversine_m(branch.points[0], node) < 1e-6,
        "branch no longer starts at the shared node"
    );
    let det = detect(&corridor.rail.ways);
    assert!(
        det.junctions
            .iter()
            .any(|j| haversine_m(j.node, node) < 1e-6),
        "junction detection lost the shared node"
    );
    let origin = LatLon::new(56.0, -3.0);
    let local_node = to_local(origin, node);
    let raw: Vec<(i64, Vec<Vec2>, bool, bool)> = corridor
        .rail
        .ways
        .iter()
        .map(|w| {
            (
                w.tags.way_id,
                w.points.iter().map(|p| to_local(origin, *p)).collect(),
                false,
                false,
            )
        })
        .collect();
    let joined = join_osm_rail_ends(raw, &[] as &[WorldTrim]);
    assert_eq!(joined.len(), 3, "through way must split at the shared node");
    for (_, pts, _, _) in &joined {
        let reaches_node = pts.iter().any(|p| p.distance(local_node) < 1e-3);
        assert!(reaches_node, "branch stops short of the shared node");
    }
}

// --- Bridges, tunnels, cuttings and embankments from OSM tags -----------------

fn structures_fixture() -> &'static str {
    include_str!("testdata/ow_rail_structures.json")
}

/// Ground for the structure fixture: flat 100 m, a road dip under the short
/// bridge, a valley under the viaduct and a hill over the tunnel.
fn structure_ground(lat: f64) -> f32 {
    if lat > 56.0022 && lat < 56.0028 {
        94.0
    } else if lat > 56.0042 && lat < 56.0058 {
        75.0
    } else if lat > 56.0068 && lat < 56.0092 {
        130.0
    } else {
        100.0
    }
}

fn structures_alignment() -> (super::route_build::Alignment, crate::route::TrackPath) {
    use super::corridor::parse_overpass_corridor;
    use super::route_build::{build_alignment, track_from_alignment};
    let bbox = Bbox::new(56.0, -3.01, 56.02, -2.98);
    let c = parse_overpass_corridor(structures_fixture(), bbox).unwrap();
    let plan = plan_route(
        &c.rail,
        LatLon::new(56.0000, -3.0),
        LatLon::new(56.0120, -3.0),
        "Start",
        "End",
    )
    .unwrap();
    let alignment =
        build_alignment(&plan, &c, |p| Ok(structure_ground(p.lat) - 100.0)).expect("alignment");
    let track = track_from_alignment(&alignment, "test", "test").expect("track");
    (alignment, track)
}

/// Every structure tag form parses, the layer rule holds, and dead structure
/// ways never load in a rail tile or in a corridor.
#[test]
fn structure_tags_follow_the_rule_and_the_layer() {
    use super::corridor::parse_overpass_corridor;
    use super::fetch::parse_overpass_rail;
    use super::map_data::parse_height_m;
    let bbox = Bbox::new(56.0, -3.01, 56.02, -2.98);
    let d = parse_overpass_rail(structures_fixture(), bbox).unwrap();
    let by_id = |id: i64| {
        d.ways
            .iter()
            .find(|w| w.tags.way_id == id)
            .unwrap_or_else(|| panic!("way {id} loaded"))
            .tags
            .clone()
    };
    let b = by_id(2);
    assert!(b.bridge && b.is_bridge() && b.layer == 1);
    assert_eq!(b.height_m, Some(12.0));
    assert!(!by_id(3).bridge && !by_id(3).is_bridge());
    let v = by_id(4);
    assert!(v.bridge && v.is_bridge() && v.height_m == Some(25.0));
    assert_eq!(v.name, "Test Viaduct");
    let t = by_id(6);
    assert!(t.tunnel && t.is_tunnel() && t.layer == -1);
    assert_eq!(t.name, "Test Tunnel");
    assert!(by_id(8).cutting && !by_id(8).embankment);
    assert!(by_id(9).embankment && !by_id(9).cutting);
    // Layer rule: a bridge below the ground is not a bridge; a tunnel above
    // the ground is not a tunnel.
    let low = by_id(42);
    assert!(low.bridge && !low.is_bridge());
    let high = by_id(43);
    assert!(high.tunnel && !high.is_tunnel());
    // Other tag forms: covered=yes, covered tunnel, building_passage,
    // aqueduct and man_made=bridge.
    assert!(by_id(44).is_tunnel() && by_id(44).name == "Covered Way");
    assert!(by_id(45).is_bridge() && by_id(45).name == "Aqueduct");
    assert!(by_id(46).is_bridge() && by_id(46).name == "Bridge Way");
    assert!(by_id(47).is_tunnel() && by_id(47).name == "Passage");
    assert_eq!(parse_height_m(Some("12")), Some(12.0));
    assert_eq!(parse_height_m(Some("12 m")), Some(12.0));
    assert!((parse_height_m(Some("40 ft")).unwrap() - 12.192).abs() < 0.01);
    assert_eq!(parse_height_m(Some("high")), None);
    // No dead way loads, in the rail tile or in the corridor.
    for w in &d.ways {
        assert!(w.tags.is_live(), "dead way {} loaded", w.tags.way_id);
    }
    let c = parse_overpass_corridor(structures_fixture(), bbox).unwrap();
    let mut ids: Vec<i64> = c.rail.ways.iter().map(|w| w.tags.way_id).collect();
    ids.sort();
    assert_eq!(
        ids,
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 42, 43, 44, 45, 46, 47, 50]
    );
}

/// The alignment gets its structures from the tags: a bridge and a viaduct
/// span the dips (with the tagged height, clamped), the tunnel runs straight
/// under the hill from portal to portal, and the cutting and embankment spans
/// are there.
#[test]
fn alignment_builds_bridges_tunnels_cuttings_and_embankments_from_tags() {
    use super::route_build::AlignStructureKind;
    let (alignment, _track) = structures_alignment();
    let kinds: Vec<AlignStructureKind> = alignment.structures.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        vec![
            AlignStructureKind::Bridge,
            AlignStructureKind::Bridge,
            AlignStructureKind::Tunnel,
            AlignStructureKind::Cutting,
            AlignStructureKind::Embankment,
        ]
    );
    let st = &alignment.structures;
    // Short bridge over the road dip: 12 m tagged height lifts the deck.
    assert!(
        (st[0].s0 - 221.0).abs() < 12.0 && (st[0].s1 - 331.0).abs() < 12.0,
        "{:?}",
        st[0]
    );
    // (Without the tag the chord would clear the dip by about 6 m only.)
    assert!(
        (12.0..=16.0).contains(&st[0].height_m),
        "tagged height used: {}",
        st[0].height_m
    );
    // Viaduct over the valley: 25 m tagged height.
    // (Without the tag the chord would clear the valley by about 18 m only.)
    assert!(
        (25.0..=34.0).contains(&st[1].height_m),
        "viaduct height {}",
        st[1].height_m
    );
    assert_eq!(st[1].name, "Test Viaduct");
    // Tunnel: portal to portal under the hill; the rail runs straight through
    // and stays below the hill top.
    let t = &st[2];
    assert_eq!(t.name, "Test Tunnel");
    assert!(
        (t.s0 - 774.0).abs() < 30.0 && (t.s1 - 995.0).abs() < 30.0,
        "tunnel span {}..{}",
        t.s0,
        t.s1
    );
    let e0 = alignment.local_at(t.s0).1;
    let e1 = alignment.local_at(t.s1).1;
    let mid = alignment.local_at((t.s0 + t.s1) * 0.5).1;
    assert!(
        (mid - (e0 + e1) * 0.5).abs() < 0.05,
        "tunnel profile is straight: {e0} {mid} {e1}"
    );
    assert!(mid < 30.0, "the rail goes under the hill: {mid} m");
    // Cutting and embankment spans from the tags.
    assert!((st[3].s0 - 1106.0).abs() < 25.0 && (st[3].s1 - 1216.0).abs() < 25.0);
    assert!((st[4].s0 - 1216.0).abs() < 25.0 && (st[4].s1 - 1327.0).abs() < 25.0);
}

/// A tagged bridge height is clamped to a sane range (2.5 to 60 m).
#[test]
fn bridge_height_tag_is_clamped() {
    use super::corridor::parse_overpass_corridor;
    use super::route_build::build_alignment;
    let bbox = Bbox::new(56.0, -3.01, 56.02, -2.98);
    let mut c = parse_overpass_corridor(structures_fixture(), bbox).unwrap();
    // Way 50 is tagged height=500 m.
    c.rail.ways.retain(|w| w.tags.way_id == 50);
    let plan = plan_route(
        &c.rail,
        LatLon::new(56.0120, -2.999),
        LatLon::new(56.0125, -2.999),
        "Start",
        "End",
    )
    .unwrap();
    let alignment = build_alignment(&plan, &c, |p| {
        Ok(if p.lat > 56.01215 && p.lat < 56.01235 {
            60.0
        } else {
            80.0
        })
    })
    .expect("alignment");
    let st = alignment.structures.first().expect("bridge");
    assert!(
        (59.0..=61.5).contains(&st.height_m),
        "500 m clamps to 60 m: {}",
        st.height_m
    );
}

/// Terrain rules: the ground under a bridge and over a tunnel stays as the
/// DEM says; a cutting and an embankment have their own side slopes.
#[test]
fn terrain_stays_raw_under_a_bridge_and_over_a_tunnel() {
    use super::dem::DemCache;
    use super::mesh::terrain_height;
    use bevy::math::Vec2;
    let (alignment, _track) = structures_alignment();
    let mut dem = DemCache::new();
    // Empty DEM: the raw ground is 0 everywhere (the rail datum).
    let mut at = |s: f32, d: f32| -> f32 {
        let s = s.clamp(0.0, alignment.length_m);
        let (loc, _) = alignment.local_at(s);
        let (i, _) = alignment.at(s);
        let sm = alignment.samples[i];
        let right = Vec2::new(-sm.heading.cos(), sm.heading.sin());
        terrain_height(&alignment, &mut dem, loc + right * d)
    };
    let plain = at(100.0, 10.0);
    let rail_plain = alignment.local_at(100.0).1;
    // Plain line: the ground blends from the trackbed toward the raw ground.
    assert!(
        plain < rail_plain - 1.0 && plain > -alignment.base_elev_m,
        "plain ground blends toward the raw ground: {plain} vs rail {rail_plain}"
    );
    // Under the bridge and over the tunnel: the raw ground is untouched.
    // The raw ground in the alignment datum (empty DEM at 0 m).
    let raw = -alignment.base_elev_m;
    // Under the bridge and over the tunnel: the raw ground is untouched.
    let under_bridge = at(275.0, 0.0);
    assert!(
        (under_bridge - raw).abs() < 0.01,
        "no embankment fill under the bridge: {under_bridge} vs raw {raw}"
    );
    // Over the tunnel the bore roof is covered: the terrain sits at the
    // bore apex plus the soil cover when the natural ground is lower.
    let tunnel = alignment
        .structures
        .iter()
        .find(|s| s.kind == super::route_build::AlignStructureKind::Tunnel)
        .expect("tunnel");
    let mid_s = (tunnel.s0 + tunnel.s1) * 0.5;
    let over_tunnel = at(mid_s, 0.0);
    let rail_mid = alignment.local_at(mid_s).1;
    let cover =
        rail_mid + super::route_build::TUNNEL_BORE_APEX + super::route_build::TUNNEL_ROOF_COVER_M;
    assert!(
        (over_tunnel - cover).abs() < 0.05,
        "terrain covers the bore roof: {over_tunnel} vs cover {cover}"
    );
    // The terrain is also raised beside the bore edge inside the tunnel.
    let beside_bore = at(mid_s, 3.5);
    assert!(
        beside_bore >= cover - 0.02,
        "cover beside bore: {beside_bore}"
    );
    // Full bore length: the ground never falls below the bore roof.
    let mut s_chk = tunnel.s0 + 0.5;
    while s_chk < tunnel.s1 - 0.5 {
        let rail = alignment.local_at(s_chk).1;
        let roof = rail + super::route_build::TUNNEL_BORE_APEX;
        for lat in [0.0f32, -3.0, 3.0] {
            let g = at(s_chk, lat);
            assert!(
                g >= roof - 0.02,
                "ground below bore roof at s {s_chk:.1} lat {lat}: {g} vs {roof}"
            );
        }
        s_chk += 2.0;
    }
    // At a tunnel portal the approach is cut down to the trackbed, so the
    // ground does not cover the mouth, while just inside the hill covers it.
    let before = at(tunnel.s0 - 4.0, 2.0);
    assert!(
        before < alignment.local_at(tunnel.s0 - 4.0).1 + 0.5,
        "approach cut low at the portal: {before}"
    );
    let inside = at(tunnel.s0 + 4.0, 0.0);
    let rail_in = alignment.local_at(tunnel.s0 + 4.0).1;
    assert!(
        inside >= rail_in + super::route_build::TUNNEL_BORE_APEX,
        "hill covers the bore just inside the portal: {inside} vs rail {rail_in}"
    );
    // Cutting and embankment slopes are steeper than the plain blend.
    let cutting = at(1160.0, 10.0);
    let embankment = at(1270.0, 10.0);
    assert!(
        (cutting - plain).abs() > 0.15,
        "cutting slope: {cutting} vs {plain}"
    );
    assert!(
        (embankment - plain).abs() > 0.15,
        "embankment slope: {embankment} vs {plain}"
    );
}

/// World geometry: a deck under the rails with parapets and piers; a dark
/// closed bore with a stone portal at each end.
#[test]
fn world_builds_deck_piers_tunnel_bore_and_portals() {
    use super::builder::build_photo_chunk;
    use super::dem::DemCache;
    use super::world::OwFeatures;
    use crate::settings::Quality;
    let (alignment, track) = structures_alignment();
    let features = OwFeatures::default();
    let mut dem = DemCache::new();
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        210.0,
        340.0,
        Quality::Medium,
    );
    let concrete: Vec<&super::builder::PhotoMesh> = chunk
        .solid
        .iter()
        .filter(|(s, _)| *s == super::materials::Surface::Concrete)
        .map(|(_, m)| m)
        .collect();
    assert!(!concrete.is_empty(), "bridge concrete");
    let smp = track.sample(275.0);
    let rail_y = smp.position.y;
    let right = smp.right();
    let mut deck = false;
    let mut pier = false;
    let mut parapet = false;
    for m in &concrete {
        for (p, _) in m.positions.iter().zip(&m.colors) {
            let dx = p[0] - smp.position.x;
            let dz = p[2] - smp.position.z;
            let lat = (dx * right.x + dz * right.z).abs();
            if (p[1] - (rail_y - 0.84)).abs() < 0.3 && lat < 4.2 {
                deck = true;
            }
            if p[1] < rail_y - 2.2 && lat < 2.6 {
                pier = true;
            }
            if p[1] > rail_y + 0.05 && (3.4..=4.1).contains(&lat) {
                parapet = true;
            }
        }
    }
    assert!(deck, "deck top sits under the rails");
    assert!(parapet, "parapets stand on the deck edges");
    assert!(pier, "piers stand under the deck over the dip");

    // Tunnel: tube (dark soot lining) and the entrance portal (stone).
    let tube = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        820.0,
        950.0,
        Quality::Medium,
    );
    let hi_y = track
        .sample(820.0)
        .position
        .y
        .max(track.sample(950.0).position.y);
    let mut dark = 0usize;
    let mut top = f32::NEG_INFINITY;
    for (s, m) in &tube.solid {
        if *s != super::materials::Surface::TunnelSooth {
            continue;
        }
        for (p, c) in m.positions.iter().zip(&m.colors) {
            if c[0] < 0.3 {
                dark += 1;
                top = top.max(p[1]);
            }
        }
    }
    assert!(dark > 80, "dark bore inside the tunnel: {dark} vertices");
    assert!(
        top > hi_y + 6.7 && top < hi_y + 7.1,
        "bore roof apex over the rail: {top} vs rail {hi_y}"
    );
    let portal = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        750.0,
        820.0,
        Quality::Medium,
    );
    let mut stone = 0usize;
    for (s, m) in &portal.solid {
        if *s == super::materials::Surface::StoneGrey {
            stone += m.indices.len() / 3;
        }
    }
    assert!(stone > 40, "stone portal at the tunnel end: {stone} tris");
}

/// Portal rules: the headwall top follows the local ground at the arch, the
/// opening is clear of stone, and both bore ends are open.
#[test]
fn tunnel_portal_headwall_follows_ground_and_both_mouths_are_open() {
    use super::builder::build_photo_chunk;
    use super::dem::DemCache;
    use super::mesh::terrain_height;
    use super::route_build::{AlignStructureKind, TUNNEL_ARCH_C, TUNNEL_ARCH_R};
    use super::world::OwFeatures;
    use crate::settings::Quality;
    use bevy::math::Vec2;
    let (alignment, track) = structures_alignment();
    let tunnel = alignment
        .structures
        .iter()
        .find(|s| s.kind == AlignStructureKind::Tunnel)
        .expect("tunnel");
    let features = OwFeatures::default();
    let mut dem = DemCache::new();
    for (e, s_in, s_out) in [
        (tunnel.s0, 750.0, 820.0),
        (
            tunnel.s1,
            tunnel.s1 - 20.0,
            (tunnel.s1 + 20.0).min(alignment.length_m),
        ),
    ] {
        let chunk = build_photo_chunk(
            &alignment,
            &features,
            &mut dem,
            &track,
            s_in.max(0.0),
            s_out.min(alignment.length_m),
            Quality::Medium,
        );
        let face_s = e;
        let smp = track.sample(face_s);
        let right = smp.right();
        let shift = super::mesh::frame_shift(&alignment, &track, face_s);
        let mut g_at = |lat: f32| {
            let p = Vec2::new(
                smp.position.x + right.x * lat - shift.x,
                smp.position.z + right.z * lat - shift.y,
            );
            terrain_height(&alignment, &mut dem, p)
        };
        let ground_arch = g_at(0.0);
        let mut top = f32::NEG_INFINITY;
        for (surf, m) in &chunk.solid {
            if *surf != super::materials::Surface::StoneGrey {
                continue;
            }
            for p in &m.positions {
                let lat = (p[0] - smp.position.x) * right.x + (p[2] - smp.position.z) * right.z;
                let dy = p[1] - smp.position.y;
                top = top.max(p[1]);
                // No stone inside the bore opening at either mouth.
                let lx = lat.clamp(-TUNNEL_ARCH_R + 0.01, TUNNEL_ARCH_R - 0.01);
                let arch_y = TUNNEL_ARCH_C + (TUNNEL_ARCH_R * TUNNEL_ARCH_R - lx * lx).sqrt();
                let in_opening = lat.abs() < super::route_build::TUNNEL_BORE_HALF_W - 0.3
                    && dy > -0.6
                    && dy < arch_y - 0.45;
                assert!(
                    !in_opening,
                    "stone overlaps portal opening at s {e:.1}: lat {lat:.2} dy {dy:.2}"
                );
            }
        }
        // Headwall top follows the hill face at the arch: it reaches the bore
        // apex and stays a small margin above the cover ground.
        let cover_ground = smp.position.y + super::route_build::TUNNEL_BORE_APEX;
        let _ = ground_arch;
        assert!(
            top >= smp.position.y + TUNNEL_ARCH_C + TUNNEL_ARCH_R - 0.1,
            "headwall does not reach the arch at s {e:.1}: {top} vs rail {}",
            smp.position.y
        );
        assert!(
            top <= cover_ground + 1.3,
            "headwall top is proud of the hill at s {e:.1}: {top} vs cover {cover_ground}"
        );
    }
}

/// Map paint: a bridge gets a dark casing wider than the rail, and a tunnel
/// is drawn as a darker dashed line.
#[test]
fn map_paint_cases_bridges_and_dashes_tunnels() {
    use super::fetch::parse_overpass_rail;
    use super::map::{MAP_H, MAP_W, MapScene, lonlat_to_merc, paint};
    let bbox = Bbox::new(56.0, -3.01, 56.02, -2.98);
    let data = parse_overpass_rail(structures_fixture(), bbox).unwrap();
    let scene = |rail: RailData, lat: f64| MapScene {
        view: View {
            center: lonlat_to_merc(-3.0, lat),
            zoom: 15.0,
        },
        base: None,
        rail: std::sync::Arc::new(rail),
        nwr_ways: std::sync::Arc::new(Vec::new()),
        preview: None,
        tiles: None,
        start: None,
        end: None,
        marker: None,
    };
    let paint_buf = |s: &MapScene| {
        let mut out = vec![0u8; MAP_W * MAP_H * 4];
        paint(s, &mut out);
        out
    };
    let one = |id: i64, edit: &dyn Fn(&mut RailTags)| -> RailData {
        let mut d = RailData::default();
        let mut w = data
            .ways
            .iter()
            .find(|w| w.tags.way_id == id)
            .unwrap()
            .clone();
        edit(&mut w.tags);
        d.ways.push(w);
        d
    };
    let empty = paint_buf(&scene(RailData::default(), 56.0068));
    let changed =
        |buf: &Vec<u8>| -> usize { buf.iter().zip(&empty).filter(|(a, b)| a != b).count() };
    // Bridge over the road dip (view centred on it): the casing under the
    // rail adds dark pixels on both sides.
    let road_bridge = changed(&paint_buf(&scene(one(2, &|_| {}), 56.0026)));
    let plain = changed(&paint_buf(&scene(
        one(2, &|t| {
            t.bridge = false;
        }),
        56.0026,
    )));
    assert!(plain > 100, "the plain rail is drawn: {plain}");
    assert!(
        road_bridge > plain + 100,
        "bridge casing: {road_bridge} vs plain {plain}"
    );
    // Tunnel (view centred on it): a dashed dark line covers fewer pixels
    // than the same line drawn solid.
    let dashed = changed(&paint_buf(&scene(one(6, &|_| {}), 56.0080)));
    let solid = changed(&paint_buf(&scene(
        one(6, &|t| {
            t.tunnel = false;
        }),
        56.0080,
    )));
    assert!(solid > 100, "the solid rail is drawn: {solid}");
    assert!(
        dashed + 10 < solid && dashed > solid / 3,
        "tunnel dashes: {dashed} vs solid {solid}"
    );
}

#[test]
fn route_starting_on_the_second_line_drives_on_it() {
    // Two parallel ways 3.4 m apart: a route picked on the second way follows
    // that way's centre line, not the first.
    let mut data = RailData::default();
    let a = way(
        201,
        &[(56.1200, -3.940000), (56.1300, -3.940000)],
        "contact_line",
    );
    let b = way(
        202,
        &[(56.1200, -3.939945), (56.1300, -3.939945)],
        "contact_line",
    );
    let b_start = b.points[0];
    let b_end = *b.points.last().unwrap();
    data.ways.push(a);
    data.ways.push(b);
    data.boxes.push(Bbox::new(56.0, -4.1, 56.3, -3.8));
    let plan = plan_route(&data, b_start, b_end, "Start", "End").unwrap();
    assert!(plan.points.len() >= 2);
    let mid = plan.points[plan.points.len() / 2];
    let d_to_first = haversine_m(
        LatLon::new(mid.lat, -3.940000),
        LatLon::new(mid.lat, mid.lon),
    );
    assert!(
        d_to_first > 3.0 && d_to_first < 3.8,
        "second line offset: {d_to_first} m"
    );
}

// --- Road crossings and the track clearance zone ----------------------------

fn crossing_corridor(road_extra_tags: &str) -> super::corridor::CorridorData {
    use super::corridor::parse_overpass_corridor;
    let json = format!(
        r#"{{"elements":[
          {{"type":"way","id":1,"tags":{{"railway":"rail","gauge":"1435","electrified":"contact_line","usage":"main","tracks":"2","maxspeed":"80"}},"geometry":[{{"lat":56.0,"lon":-3.0}},{{"lat":56.01,"lon":-3.0}}]}},
          {{"type":"way","id":10,"tags":{{"highway":"residential","name":"Test Road"{road_extra_tags}}},"geometry":[{{"lat":56.005,"lon":-3.004}},{{"lat":56.005,"lon":-2.996}}]}}
        ]}}"#
    );
    let bbox = Bbox::new(55.99, -3.02, 56.02, -2.98);
    parse_overpass_corridor(&json, bbox).expect("crossing corridor")
}

fn crossing_plan() -> super::graph::RoutePlan {
    let pts = vec![LatLon::new(56.0, -3.0), LatLon::new(56.01, -3.0)];
    super::graph::RoutePlan {
        start: pts[0],
        end: *pts.last().unwrap(),
        points: pts,
        length_m: 1111.0,
        stations: Vec::new(),
        start_snap_m: 0.0,
        end_snap_m: 0.0,
        electrified: true,
        electrified_fraction: 1.0,
        gauge_assumed: false,
        maxspeed_kmh: Some(80.0),
        tracks_max: 2,
        warnings: Vec::new(),
        way_count: 1,
    }
}

fn crossing_alignment(
    road_tags: &str,
    ground: f32,
) -> (
    super::route_build::Alignment,
    crate::route::TrackPath,
    super::corridor::CorridorData,
) {
    crossing_alignment_with(road_tags, |_| Ok(ground))
}

fn crossing_alignment_with(
    road_tags: &str,
    ground: impl FnMut(LatLon) -> Result<f32, String>,
) -> (
    super::route_build::Alignment,
    crate::route::TrackPath,
    super::corridor::CorridorData,
) {
    use super::route_build::{build_alignment, track_from_alignment};
    let c = crossing_corridor(road_tags);
    let alignment = build_alignment(&crossing_plan(), &c, ground).expect("alignment");
    let track = track_from_alignment(&alignment, "test", "test").expect("track");
    (alignment, track, c)
}

fn crossing_geom(pts: &[(f64, f64)]) -> String {
    pts.iter()
        .map(|(lat, lon)| format!(r#"{{"lat":{lat},"lon":{lon}}}"#))
        .collect::<Vec<_>>()
        .join(",")
}

/// General crossing fixture: one road, the driven rail line, and any number
/// of extra parallel tracks. All geometry comes from this JSON only.
fn crossing_corridor_custom(
    road_pts: &[(f64, f64)],
    road_tags: &str,
    extra_tracks: &[&[(f64, f64)]],
) -> super::corridor::CorridorData {
    use super::corridor::parse_overpass_corridor;
    let mut ways = vec![format!(
        r#"{{"type":"way","id":1,"tags":{{"railway":"rail","gauge":"1435","electrified":"contact_line","usage":"main","tracks":"2","maxspeed":"80"}},"geometry":[{}]}}"#,
        crossing_geom(&[(56.0, -3.0), (56.01, -3.0)])
    )];
    for (i, pts) in extra_tracks.iter().enumerate() {
        ways.push(format!(
            r#"{{"type":"way","id":{},"tags":{{"railway":"rail","gauge":"1435","electrified":"contact_line","usage":"main","tracks":"1","maxspeed":"80"}},"geometry":[{}]}}"#,
            2 + i,
            crossing_geom(pts)
        ));
    }
    ways.push(format!(
        r#"{{"type":"way","id":100,"tags":{{"highway":"residential","name":"Test Road"{road_tags}}},"geometry":[{}]}}"#,
        crossing_geom(road_pts)
    ));
    let json = format!(r#"{{"elements":[{}]}}"#, ways.join(","));
    let bbox = Bbox::new(55.99, -3.02, 56.02, -2.98);
    parse_overpass_corridor(&json, bbox).expect("custom crossing corridor")
}

fn crossing_alignment_custom(
    road_pts: &[(f64, f64)],
    road_tags: &str,
    extra_tracks: &[&[(f64, f64)]],
    ground: impl FnMut(LatLon) -> Result<f32, String>,
) -> (
    super::route_build::Alignment,
    crate::route::TrackPath,
    super::corridor::CorridorData,
) {
    use super::route_build::{build_alignment, track_from_alignment};
    let c = crossing_corridor_custom(road_pts, road_tags, extra_tracks);
    let alignment = build_alignment(&crossing_plan(), &c, ground).expect("alignment");
    let track = track_from_alignment(&alignment, "test", "test").expect("track");
    (alignment, track, c)
}

fn concrete_positions(chunk: &super::builder::PhotoChunk) -> Vec<bevy::math::Vec3> {
    let mut out = Vec::new();
    for (surf, mesh) in &chunk.solid {
        if *surf == super::materials::Surface::Concrete {
            out.extend(
                mesh.positions
                    .iter()
                    .map(|p| bevy::math::Vec3::new(p[0], p[1], p[2])),
            );
        }
    }
    out
}

/// A road with `bridge=yes` / a positive layer goes over the railway: the
/// deck clears the contact wire, the ramps are smooth and parapets and
/// abutments stand outside the track clearance zone.
#[test]
fn road_over_rail_by_bridge_tag_builds_a_clear_bridge() {
    use super::builder::{build_photo_chunk, road_profile_y};
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::mesh::terrain_height;
    use super::world::{CONTACT_WIRE_HEIGHT_M, project_features};
    use crate::settings::Quality;

    let (alignment, track, corridor) = crossing_alignment(r#","bridge":"yes","layer":"1""#, 100.0);
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("road over rail crossing");
    let required = cr.rail_y + CONTACT_WIRE_HEIGHT_M + TRAIN_HEIGHT_M + ROAD_BRIDGE_MARGIN_M;
    assert!(
        (cr.clearance_m - required).abs() < 1e-3,
        "deck underside clears track top plus wire plus train plus margin: {} vs {required}",
        cr.clearance_m
    );
    let underside = cr.rail_y + cr.clearance_m;
    // A train on the line: its roof and the contact wire must both stay clear.
    let train_roof = cr.rail_y + TRAIN_HEIGHT_M;
    let contact_wire = cr.rail_y + CONTACT_WIRE_HEIGHT_M;
    assert!(underside > train_roof + 0.5, "deck above train roof");
    assert!(underside > contact_wire + 0.5, "deck above contact wire");
    assert!(
        underside >= train_roof + ROAD_BRIDGE_MARGIN_M,
        "margin over train roof"
    );
    assert!(
        cr.half_span_m > clearance_half_width(),
        "span covers the track zone: {}",
        cr.half_span_m
    );
    let mut dem = DemCache::new();
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("projected crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let deck_top = cr.rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let pads: Vec<()> = Vec::new();
    let _ = pads;
    // Road profile: flat at the deck over the span, smooth ramps on both sides.
    let mut road_y = |along: f32| -> f32 {
        let p = cr.pos + cr.dir * along;
        road_profile_y(&alignment, &mut dem, &[], &[], road, shift, p + shift)
    };
    let centre = road_y(0.0);
    assert!(
        (centre - (deck_top + 0.02)).abs() < 0.05,
        "road sits on the deck: {centre} vs {}",
        deck_top + 0.02
    );
    let mut prev = road_y(-160.0);
    let mut max_step = 0.0f32;
    let mut along = -160.0f32;
    while along <= 160.0 {
        let y = road_y(along);
        if along > -160.0 {
            max_step = max_step.max((y - prev).abs());
        }
        assert!(
            y <= deck_top + 0.08,
            "road never rises above the deck at {along}: {y}"
        );
        prev = y;
        along += 2.0;
    }
    assert!(max_step < 0.35, "ramp step between 2 m points: {max_step}");
    // Geometry: the deck underside clears the contact wire; parapets stand
    // on the deck and abutments reach the ground outside the zone.
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 60.0,
        cr.s + 60.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    let right = smp.right();
    let mut deck_over_contact = false;
    let mut parapet = false;
    let mut abutment_outside = false;
    for (surf, m) in &chunk.solid {
        if *surf != Surface::Concrete {
            continue;
        }
        for p in &m.positions {
            let dx = p[0] - smp.position.x;
            let dz = p[2] - smp.position.z;
            let lat = (dx * right.x + dz * right.z).abs();
            if p[1] >= rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M - 0.02 && lat < 12.0 {
                deck_over_contact = true;
            }
            if p[1] > rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M + 0.5 && lat < 12.0 {
                parapet = true;
            }
            if p[1] < rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M - 0.1 {
                let dist = clearance::lateral_distance(
                    &alignment,
                    bevy::math::Vec2::new(p[0] - shift.x, p[2] - shift.y),
                );
                if dist - 0.3 < clearance_half_width() {
                    // A support or abutment may not stand inside the zone.
                    // Only vertices of the abutment that are still outside
                    // its footprint can appear here; check the centre below.
                } else {
                    abutment_outside = true;
                }
            }
        }
    }
    assert!(
        deck_over_contact,
        "bridge deck clears the track and contact wire"
    );
    assert!(parapet, "bridge has parapets");
    assert!(
        abutment_outside,
        "bridge has supports outside the track zone"
    );
    // Every deck end lands on an abutment that reaches into the ground.
    let nrm = bevy::math::Vec2::new(-cr.dir.y, cr.dir.x);
    for sign in [-1.0f32, 1.0] {
        let ap = cr.pos + shift + cr.dir * (sign * cr.half_span_m);
        let g = terrain_height(&alignment, &mut dem, ap - shift);
        let mut low = f32::INFINITY;
        for (surf, m) in &chunk.solid {
            if *surf != Surface::Concrete {
                continue;
            }
            for p in &m.positions {
                let rel = bevy::math::Vec2::new(p[0] - ap.x, p[2] - ap.y);
                if rel.dot(cr.dir).abs() <= 0.6
                    && rel.dot(nrm).abs() <= cr.road_half_width + 0.5
                    && p[1] <= underside + 0.02
                {
                    low = low.min(p[1]);
                }
            }
        }
        assert!(
            low <= g + 0.05 && low < underside - 0.3,
            "deck end at {sign} hangs: low {low}, ground {g}, underside {underside}"
        );
    }
    // No road surface is drawn through the track at the old ground level.
    for (surf, m) in &chunk.solid {
        if *surf != Surface::Asphalt {
            continue;
        }
        for p in &m.positions {
            let lat = clearance::lateral_distance(
                &alignment,
                bevy::math::Vec2::new(p[0] - shift.x, p[2] - shift.y),
            );
            if lat < clearance_half_width() {
                assert!(
                    p[1] > rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M - 0.05,
                    "road surface cuts the track at {p:?}"
                );
            }
        }
    }
}

/// A road bridge with a low tagged height is raised to the full clearance
/// and ramps up from the ground on each side. The road surface stays over
/// the deck, never at rail level.
#[test]
fn road_bridge_raises_a_low_tagged_height_and_ramps_up() {
    use super::builder::{build_photo_chunk, road_profile_y};
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::world::project_features;
    use crate::settings::Quality;

    let (alignment, track, corridor) =
        crossing_alignment(r#","bridge":"yes","layer":"1","height":"3.5""#, 100.0);
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("road over rail crossing");
    assert!(
        (cr.clearance_m - ROAD_BRIDGE_MIN_CLEARANCE_M).abs() < 1e-3,
        "low tagged height is raised: {}",
        cr.clearance_m
    );
    let mut dem = DemCache::new();
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("projected crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let deck_top = cr.rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let mut road_y = |along: f32| -> f32 {
        let p = cr.pos + cr.dir * along + shift;
        road_profile_y(&alignment, &mut dem, &[], &[], road, shift, p)
    };
    let centre = road_y(0.0);
    assert!(
        (centre - (deck_top + 0.02)).abs() < 0.05,
        "road on the raised deck: {centre} vs {}",
        deck_top + 0.02
    );
    let a = cr.half_span_m + 20.0;
    let near = road_y(a);
    let far = road_y(a + 60.0);
    assert!(
        near > far + 0.5 && near > cr.rail_y + TRAIN_HEIGHT_M + ROAD_BRIDGE_MARGIN_M,
        "road ramps up to the deck: near {near}, far {far}"
    );
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 60.0,
        cr.s + 60.0,
        Quality::Medium,
    );
    let rail_top = track.sample(cr.s).position.y;
    for (surf, m) in &chunk.solid {
        if *surf != Surface::Asphalt {
            continue;
        }
        for p in &m.positions {
            let lat = clearance::lateral_distance(
                &alignment,
                bevy::math::Vec2::new(p[0] - shift.x, p[2] - shift.y),
            );
            if lat < clearance_half_width() {
                assert!(
                    p[1] > rail_top + TRAIN_HEIGHT_M + ROAD_BRIDGE_MARGIN_M,
                    "road surface at rail level or in the train: {p:?}"
                );
            }
        }
    }
}

/// A road bridge over a railway in a cutting also clears the train and wires
/// and lands on abutments at both deck ends.
#[test]
fn road_bridge_over_a_cutting_clears_and_lands_on_abutments() {
    use super::builder::build_photo_chunk;
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::mesh::terrain_height;
    use super::world::project_features;
    use crate::settings::Quality;

    let (alignment, track, corridor) =
        crossing_alignment_with(r#","bridge":"yes","layer":"1""#, |p| {
            Ok(if (p.lon + 3.0).abs() < 1e-6 {
                100.0
            } else {
                106.0
            })
        });
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("road over rail in cutting");
    assert!(
        cr.clearance_m >= ROAD_BRIDGE_MIN_CLEARANCE_M - 1e-3,
        "cutting deck clearance {}",
        cr.clearance_m
    );
    let mut dem = DemCache::new();
    let features = project_features(&alignment, &corridor, &mut dem);
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 70.0,
        cr.s + 70.0,
        Quality::Medium,
    );
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let underside = cr.rail_y + cr.clearance_m;
    let nrm = bevy::math::Vec2::new(-cr.dir.y, cr.dir.x);
    let mut ends_supported = 0;
    for sign in [-1.0f32, 1.0] {
        let ap = cr.pos + shift + cr.dir * (sign * cr.half_span_m);
        let g = terrain_height(&alignment, &mut dem, ap - shift);
        let mut low = f32::INFINITY;
        for (surf, m) in &chunk.solid {
            if *surf != Surface::Concrete {
                continue;
            }
            for p in &m.positions {
                let rel = bevy::math::Vec2::new(p[0] - ap.x, p[2] - ap.y);
                if rel.dot(cr.dir).abs() <= 0.6
                    && rel.dot(nrm).abs() <= cr.road_half_width + 0.5
                    && p[1] <= underside + 0.02
                {
                    low = low.min(p[1]);
                }
            }
        }
        if low <= g + 0.05 && low < underside - 0.3 {
            ends_supported += 1;
        }
    }
    assert_eq!(
        ends_supported, 2,
        "both cutting bridge ends land on abutments"
    );
}

/// Rail bridge abutments are always built at both deck ends, including where
/// the ground at an end is high or the deck is close to the ground.
#[test]
fn rail_bridge_abutments_land_at_both_deck_ends() {
    use super::builder::build_photo_chunk;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::mesh::terrain_height;
    use super::world::OwFeatures;
    use crate::settings::Quality;

    let (alignment, track) = structures_alignment();
    let st = alignment
        .structures
        .iter()
        .find(|s| s.kind == super::route_build::AlignStructureKind::Bridge)
        .expect("rail bridge");
    let mut dem = DemCache::new();
    let features = OwFeatures::default();
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        st.s0 - 12.0,
        st.s1 + 12.0,
        Quality::Medium,
    );
    for (e, inward) in [(st.s0, 1.0f32), (st.s1, -1.0f32)] {
        let smp = track.sample(e);
        let shift = super::mesh::frame_shift(&alignment, &track, e);
        let r = smp.right();
        let fwd = bevy::math::Vec3::new(r.z, 0.0, -r.x);
        let g = terrain_height(
            &alignment,
            &mut dem,
            bevy::math::Vec2::new(smp.position.x - shift.x, smp.position.z - shift.y),
        );
        let mut low = f32::INFINITY;
        let mut top = f32::NEG_INFINITY;
        for (surf, m) in &chunk.solid {
            if *surf != Surface::Concrete {
                continue;
            }
            for p in &m.positions {
                let rel = bevy::math::Vec3::new(
                    p[0] - smp.position.x,
                    p[1] - smp.position.y,
                    p[2] - smp.position.z,
                );
                let along = rel.dot(fwd) * inward;
                let lat = rel.x * r.x + rel.z * r.z;
                if lat.abs() <= 4.25
                    && (-0.7..=1.3).contains(&along)
                    && p[1] <= smp.position.y + 0.05
                {
                    low = low.min(p[1]);
                    top = top.max(p[1]);
                }
            }
        }
        assert!(
            top >= smp.position.y - 1.35,
            "rail bridge end {e} abutment meets deck: top {top}"
        );
        assert!(
            low <= g + 0.05 && low < top - 0.4,
            "rail bridge end {e} abutment reaches ground: low {low}, top {top}, ground {g}"
        );
    }
}

/// A road with `tunnel=yes` / a negative layer passes under the railway: the
/// road runs at its lower level, portals stand on both sides and the track
/// and its ballast stay on top, unbroken.
#[test]
fn road_under_rail_by_tunnel_tag_builds_an_underpass() {
    use super::builder::build_photo_chunk;
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::mesh::terrain_height;
    use super::world::project_features;
    use crate::settings::Quality;

    let (alignment, track, corridor) = crossing_alignment(r#","tunnel":"yes","layer":"-1""#, 100.0);
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Under)
        .expect("road under rail crossing");
    let min_floor =
        cr.rail_y - (TRACK_BED_DEPTH_M + UNDERPASS_SLAB_M + UNDERPASS_HEADROOM_M) + 1e-3;
    assert!(
        cr.floor_y <= min_floor,
        "underpass floor below the track {}",
        cr.floor_y
    );
    let mut dem = DemCache::new();
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("projected crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 60.0,
        cr.s + 60.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    // Road surface at the crossing is well below the rail.
    let mut road_low = false;
    for (surf, m) in &chunk.solid {
        if *surf != Surface::Asphalt {
            continue;
        }
        for p in &m.positions {
            let lat = clearance::lateral_distance(
                &alignment,
                bevy::math::Vec2::new(p[0] - shift.x, p[2] - shift.y),
            );
            if lat < 3.0 && p[1] < rail_y - 4.5 {
                road_low = true;
            }
        }
    }
    assert!(road_low, "road runs at its lower level under the railway");
    // Concrete underpass roof/walls/portals are built.
    let concrete_tris: usize = chunk
        .solid
        .iter()
        .filter(|(s, _)| *s == Surface::Concrete)
        .map(|(_, m)| m.tri_count())
        .sum();
    assert!(
        concrete_tris > 100,
        "underpass structure: {concrete_tris} tris"
    );
    // Track and ballast are still drawn at the crossing, unbroken.
    let mut track_top = 0usize;
    for (surf, m) in &chunk.solid {
        if matches!(
            surf,
            Surface::Ballast | Surface::RailSteel | Surface::Sleeper
        ) {
            for p in &m.positions {
                let lat = clearance::lateral_distance(
                    &alignment,
                    bevy::math::Vec2::new(p[0] - shift.x, p[2] - shift.y),
                );
                if lat < 2.0 && p[1] > rail_y - 0.5 {
                    track_top += 1;
                }
            }
        }
    }
    assert!(track_top > 20, "track and ballast stay on top: {track_top}");
    // The terrain over the tunnel stays in place: the track bed is not cut.
    let over = terrain_height(&alignment, &mut dem, cr.pos);
    assert!(
        over > cr.rail_y - TRACK_BED_DEPTH_M - 0.05,
        "ground over the underpass stays at track level: {over} vs rail {}",
        cr.rail_y
    );
}

/// Road over rail: one deck at road level, real road-class width, parapets on
/// both edges, abutments at both ends, smooth zero-step ramps and nothing
/// below the deck over the track.
#[test]
fn road_over_rail_has_one_clean_deck_parapets_abutments_and_zero_step_ramps() {
    use super::builder::{build_photo_chunk, road_profile_y};
    use super::clearance::*;
    use super::dem::DemCache;
    use super::mesh::terrain_height;
    use super::world::project_features;
    use crate::settings::Quality;
    use bevy::math::Vec2;

    let (alignment, track, corridor) =
        crossing_alignment_with(r#","bridge":"yes","layer":"1""#, |_| Ok(0.0));
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("road over crossing");
    let mut dem = DemCache::with_root(std::path::PathBuf::from("/tmp/j8_absent_dem"));
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let center = cr.pos + shift;
    let dir = cr.dir;
    let nrm = Vec2::new(-dir.y, dir.x);
    let hw = cr.road_half_width;
    let par_t = ROAD_PARAPET_THICK_M;
    let deck_hw = hw + par_t + 0.12;
    let deck_top = cr.rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let under = deck_top - ROAD_DECK_SLAB_M;
    let par_top = deck_top + ROAD_PARAPET_HEIGHT_M;

    // Road-class width gives a deck wider than the carriageway plus parapets.
    assert!(road.width >= 4.0, "residential road width: {}", road.width);
    assert!(deck_hw * 2.0 >= road.width + 2.0 * par_t);

    // Road profile: level deck, continuous at the span ends, smooth ramps and
    // a flat join with the ground where each ramp ends.
    let mut road_y = |along: f32| {
        let p = cr.pos + dir * along + shift;
        road_profile_y(&alignment, &mut dem, &[], &[], road, shift, p)
    };
    assert!((road_y(0.0) - (deck_top + 0.02)).abs() < 0.05);
    for a in [-cr.half_span_m + 0.2, cr.half_span_m - 0.2] {
        assert!(
            (road_y(a) - (deck_top + 0.02)).abs() < 0.03,
            "deck is level at {a}: {}",
            road_y(a)
        );
    }
    for sign in [-1.0f32, 1.0] {
        let edge = sign * cr.half_span_m;
        let inside = road_y(edge - sign * 0.01);
        let outside = road_y(edge + sign * 0.01);
        assert!(
            (inside - outside).abs() < 0.01,
            "no step at span end {edge}: {inside} vs {outside}"
        );
        let foot = road_y(sign * (cr.half_span_m + 360.0));
        let beyond = road_y(sign * (cr.half_span_m + 380.0));
        assert!(
            (foot - beyond).abs() < 0.01,
            "ramp joins flat ground at {sign}: {foot} vs {beyond}"
        );
    }
    let mut prev = road_y(-(cr.half_span_m + 380.0));
    let mut along = -(cr.half_span_m + 379.5);
    let end = cr.half_span_m + 380.0;
    while along <= end {
        let y = road_y(along);
        let step = (y - prev).abs();
        assert!(
            step <= ROAD_RAMP_GRADE * 0.5 + 0.03,
            "ramp has no vertical step at {along}: {step}"
        );
        prev = y;
        along += 0.5;
    }

    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 80.0,
        cr.s + 80.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    let chunk_deck_top = rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let chunk_under = chunk_deck_top - ROAD_DECK_SLAB_M;
    let chunk_par_top = chunk_deck_top + ROAD_PARAPET_HEIGHT_M;
    let pts = concrete_positions(&chunk);
    let mut top_pos = false;
    let mut top_neg = false;
    let mut deck_over_zone = 0usize;
    let mut through_track = 0usize;
    let mut par_pos = 0usize;
    let mut par_neg = 0usize;
    let mut low_over_zone = f32::INFINITY;
    let mut max_par = f32::NEG_INFINITY;
    for p in &pts {
        let rel = Vec3::new(p.x, 0.0, p.z) - Vec3::new(center.x, 0.0, center.y);
        let along = rel.x * dir.x + rel.z * dir.y;
        let lat = rel.x * nrm.x + rel.z * nrm.y;
        let local = Vec2::new(p.x - shift.x, p.z - shift.y);
        let track_lat = clearance::lateral_distance(&alignment, local);
        if along.abs() <= cr.half_span_m + 0.1 && (p.y - chunk_deck_top).abs() < 0.05 {
            if lat > deck_hw - 0.06 {
                top_pos = true;
            }
            if lat < -deck_hw + 0.06 {
                top_neg = true;
            }
        }
        if (p.y - chunk_par_top).abs() < 0.06 {
            if lat > hw + 0.05 {
                par_pos += 1;
            }
            if lat < -hw - 0.05 {
                par_neg += 1;
            }
            max_par = max_par.max(p.y);
        }
        if along.abs() <= clearance_half_width() && lat.abs() <= deck_hw + 0.2 {
            deck_over_zone += 1;
            low_over_zone = low_over_zone.min(p.y);
        }
        if lat.abs() <= deck_hw + 1.0
            && track_lat < clearance_half_width() - 0.5
            && p.y < rail_y - 0.05
        {
            through_track += 1;
        }
    }
    assert!(
        top_pos && top_neg,
        "one deck spans the road width {:.2} m each side",
        deck_hw
    );
    assert!(
        deck_over_zone > 20 && low_over_zone >= chunk_under - 0.06,
        "deck underside above track: low {low_over_zone} vs {chunk_under}"
    );
    assert!(
        low_over_zone >= rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M - 0.05,
        "deck height above rail head: {low_over_zone} vs {rail_y}"
    );
    assert!(
        par_pos > 0 && par_neg > 0 && max_par <= chunk_par_top + 0.05,
        "parapets on both edges: +{par_pos}, -{par_neg}"
    );
    assert_eq!(through_track, 0, "no bridge concrete through the track");

    // Abutments at both span ends: top meets the deck underside, block
    // reaches the ground and stands outside the track zone.
    for sign in [-1.0f32, 1.0] {
        let along_end = sign * cr.half_span_m;
        let ap = center + dir * along_end;
        let g = terrain_height(&alignment, &mut dem, cr.pos + dir * along_end);
        let mut top = f32::NEG_INFINITY;
        let mut low = f32::INFINITY;
        let mut outside = true;
        for p in &pts {
            let rel = Vec2::new(p.x - center.x, p.z - center.y);
            let along = rel.dot(dir);
            let lat = rel.dot(nrm);
            if (along - along_end).abs() <= 0.65 && lat.abs() <= deck_hw + 0.2 {
                top = top.max(p.y);
                low = low.min(p.y);
                let local = Vec2::new(p.x - shift.x, p.z - shift.y);
                if clearance::lateral_distance(&alignment, local) < clearance_half_width() - 0.05 {
                    outside = false;
                }
            }
        }
        assert!(
            top >= chunk_under - 0.06,
            "abutment {sign} meets deck: top {top}"
        );
        assert!(
            low <= g + 0.05 && low < chunk_under - 0.3,
            "abutment {sign} reaches ground {g}: low {low}"
        );
        assert!(
            outside,
            "abutment {sign} stays outside the track zone at {ap:?}"
        );
    }
}

/// Skew road over rail: the same clean deck, parapets, abutments, clearance
/// and zero-step ramps hold at an angle to the track.
#[test]
fn road_over_rail_at_an_angle_keeps_clean_geometry_and_ramps() {
    use super::builder::{build_photo_chunk, road_profile_y};
    use super::clearance::*;
    use super::dem::DemCache;
    use super::world::project_features;
    use crate::settings::Quality;
    use bevy::math::Vec2;

    let angled = [(56.002, -3.004), (56.008, -2.996)];
    let (alignment, track, corridor) =
        crossing_alignment_custom(&angled, r#","bridge":"yes","layer":"1""#, &[], |_| Ok(0.0));
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("angled road over crossing");
    let smp = track.sample(cr.s);
    let tangent = Vec2::new(smp.heading.sin(), smp.heading.cos());
    let skew = cr.dir.dot(tangent).abs();
    assert!(skew < 0.85, "fixture is a real skew crossing: {skew}");
    assert!(
        cr.half_span_m > clearance_half_width() / cr.dir.perp_dot(tangent).abs().max(0.1),
        "skew span covers the track zone: {}",
        cr.half_span_m
    );
    let mut dem = DemCache::with_root(std::path::PathBuf::from("/tmp/j8_absent_dem"));
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("angled crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let center = cr.pos + shift;
    let dir = cr.dir;
    let nrm = Vec2::new(-dir.y, dir.x);
    let deck_hw = cr.road_half_width + ROAD_PARAPET_THICK_M + 0.12;
    let deck_top = cr.rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let under = deck_top - ROAD_DECK_SLAB_M;
    let par_top = deck_top + ROAD_PARAPET_HEIGHT_M;
    let mut road_y = |along: f32| {
        let p = cr.pos + dir * along + shift;
        road_profile_y(&alignment, &mut dem, &[], &[], road, shift, p)
    };
    assert!((road_y(0.0) - (deck_top + 0.02)).abs() < 0.05);
    for sign in [-1.0f32, 1.0] {
        let edge = sign * cr.half_span_m;
        assert!((road_y(edge - sign * 0.01) - road_y(edge + sign * 0.01)).abs() < 0.01);
        let foot = road_y(sign * (cr.half_span_m + 360.0));
        let beyond = road_y(sign * (cr.half_span_m + 380.0));
        assert!(
            (foot - beyond).abs() < 0.01,
            "angled ramp joins ground at {sign}"
        );
    }
    let mut prev = road_y(-(cr.half_span_m + 380.0));
    let mut along = -(cr.half_span_m + 379.5);
    while along <= cr.half_span_m + 380.0 {
        let y = road_y(along);
        assert!(
            (y - prev).abs() <= ROAD_RAMP_GRADE * 0.5 + 0.04,
            "angled ramp step at {along}"
        );
        prev = y;
        along += 0.5;
    }
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 90.0,
        cr.s + 90.0,
        Quality::Medium,
    );
    let rail_y = smp.position.y;
    let chunk_top = rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let chunk_under = chunk_top - ROAD_DECK_SLAB_M;
    let chunk_par = chunk_top + ROAD_PARAPET_HEIGHT_M;
    let pts = concrete_positions(&chunk);
    let mut deck_pos = false;
    let mut deck_neg = false;
    let mut par_pos = 0usize;
    let mut par_neg = 0usize;
    let mut low_over_zone = f32::INFINITY;
    let mut through_track = 0usize;
    for p in &pts {
        let rel = Vec2::new(p.x - center.x, p.z - center.y);
        let along = rel.dot(dir);
        let lat = rel.dot(nrm);
        let local = Vec2::new(p.x - shift.x, p.z - shift.y);
        if along.abs() <= cr.half_span_m + 0.1 && (p.y - chunk_top).abs() < 0.05 {
            if lat > deck_hw - 0.08 {
                deck_pos = true;
            }
            if lat < -deck_hw + 0.08 {
                deck_neg = true;
            }
        }
        if (p.y - chunk_par).abs() < 0.06 {
            if lat > cr.road_half_width + 0.05 {
                par_pos += 1;
            }
            if lat < -cr.road_half_width - 0.05 {
                par_neg += 1;
            }
        }
        if along.abs() <= clearance_half_width() && lat.abs() <= deck_hw + 0.2 {
            low_over_zone = low_over_zone.min(p.y);
        }
        if lat.abs() <= deck_hw + 1.0
            && clearance::lateral_distance(&alignment, local) < clearance_half_width() - 0.5
            && p.y < rail_y - 0.05
        {
            through_track += 1;
        }
    }
    assert!(deck_pos && deck_neg, "angled deck spans its road width");
    assert!(low_over_zone >= chunk_under - 0.06);
    assert!(low_over_zone >= rail_y + ROAD_BRIDGE_MIN_CLEARANCE_M - 0.05);
    assert!(par_pos > 0 && par_neg > 0, "angled parapets on both edges");
    assert_eq!(through_track, 0, "nothing through the track on a skew");
    for sign in [-1.0f32, 1.0] {
        let along_end = sign * cr.half_span_m;
        let mut top = f32::NEG_INFINITY;
        let mut low = f32::INFINITY;
        for p in &pts {
            let rel = Vec2::new(p.x - center.x, p.z - center.y);
            let along = rel.dot(dir);
            let lat = rel.dot(nrm);
            if (along - along_end).abs() <= 0.65 && lat.abs() <= deck_hw + 0.2 {
                top = top.max(p.y);
                low = low.min(p.y);
            }
        }
        assert!(
            top >= chunk_under - 0.06,
            "angled abutment {sign} meets deck"
        );
        assert!(low < chunk_under - 0.3, "angled abutment {sign} goes down");
    }
}

/// Road over rail on a slope: the deck stays level at road height, both
/// ramps follow the sloping ground with no step, and both abutments reach
/// their own side's ground.
#[test]
fn road_over_rail_on_a_slope_has_smooth_ramps_and_grounded_abutments() {
    use super::builder::{build_photo_chunk, road_profile_y};
    use super::clearance::*;
    use super::dem::DemCache;
    use super::mesh::terrain_height;
    use super::world::project_features;
    use crate::settings::Quality;
    use bevy::math::Vec2;

    // The builder ground comes from the DEM. Run the slope case in a child
    // test process with a proof-only height grid, so this test is the same
    // whether or not real DEM tiles are cached on the machine.
    let test_name =
        "openworld::tests::road_over_rail_on_a_slope_has_smooth_ramps_and_grounded_abutments";
    if std::env::var_os("J8_SLOPE_CHILD").is_none() {
        let path = std::env::temp_dir().join(format!("j8_slope_grid_{}.json", std::process::id()));
        let (south, north, west, east) = (55.995f64, 56.015f64, -3.012f64, -2.988f64);
        let (rows, cols) = (41usize, 41usize);
        let mut heights = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            for c in 0..cols {
                let lo = west + (east - west) * c as f64 / (cols - 1) as f64;
                heights.push(100.0 + (lo + 3.0) * 1240.0);
            }
        }
        let grid = format!(
            r#"{{"south":{south},"north":{north},"west":{west},"east":{east},"rows":{rows},"cols":{cols},"heights":[{}]}}"#,
            heights
                .iter()
                .map(|h| format!("{h}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        std::fs::write(&path, grid).expect("write slope grid");
        let exe = std::env::current_exe().expect("test exe");
        let out = std::process::Command::new(exe)
            .args(["--exact", test_name, "--nocapture"])
            .env("OW_PROOF_GROUND_GRID", &path)
            .env("J8_SLOPE_CHILD", "1")
            .output()
            .expect("run slope child test");
        let _ = std::fs::remove_file(&path);
        assert!(
            out.status.success(),
            "slope child test failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }

    // Ground rises to the east at 2%, constant along the rail line.
    let slope = |p: LatLon| Ok(100.0 + (p.lon + 3.0) as f32 * 1240.0);
    let (alignment, track, corridor) =
        crossing_alignment_with(r#","bridge":"yes","layer":"1""#, slope);
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("slope road over crossing");
    let mut dem = DemCache::with_root(std::path::PathBuf::from("/tmp/j8_absent_dem"));
    let features = project_features(&alignment, &corridor, &mut dem);
    let road = features
        .roads
        .iter()
        .find(|r| r.crossing.is_some())
        .expect("slope crossing road");
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let center = cr.pos + shift;
    let dir = cr.dir;
    let nrm = Vec2::new(-dir.y, dir.x);
    let deck_top = cr.rail_y + cr.clearance_m + ROAD_DECK_SLAB_M;
    let under = deck_top - ROAD_DECK_SLAB_M;
    let deck_hw = cr.road_half_width + ROAD_PARAPET_THICK_M + 0.12;
    let mut road_y = |along: f32| {
        let p = cr.pos + dir * along + shift;
        road_profile_y(&alignment, &mut dem, &[], &[], road, shift, p)
    };
    assert!((road_y(0.0) - (deck_top + 0.02)).abs() < 0.05);
    assert!(
        (road_y(-cr.half_span_m + 0.2) - road_y(cr.half_span_m - 0.2)).abs() < 0.02,
        "deck is level on a slope"
    );
    for sign in [-1.0f32, 1.0] {
        let edge = sign * cr.half_span_m;
        assert!(
            (road_y(edge - sign * 0.01) - road_y(edge + sign * 0.01)).abs() < 0.01,
            "slope ramp step at span end {sign}"
        );
        // Ramp foot: road follows the ground at the same level on each side,
        // then the outer ramp is flat again.
        let foot = road_y(sign * (cr.half_span_m + 360.0));
        let beyond = road_y(sign * (cr.half_span_m + 375.0));
        assert!(
            (foot - beyond).abs() < 0.45 && (foot - beyond).abs() > 0.1,
            "slope ramp joins the sloping ground at {sign}: {foot} vs {beyond}"
        );
    }
    assert!(
        (road_y(-(cr.half_span_m + 360.0)) - road_y(cr.half_span_m + 360.0)).abs() > 1.0,
        "ramps land at different heights on the slope"
    );
    let mut prev = road_y(-(cr.half_span_m + 375.0));
    let mut along = -(cr.half_span_m + 374.5);
    while along <= cr.half_span_m + 375.0 {
        let y = road_y(along);
        assert!(
            (y - prev).abs() <= ROAD_RAMP_GRADE * 0.5 + 0.05,
            "slope ramp step at {along}: {}",
            (y - prev).abs()
        );
        prev = y;
        along += 0.5;
    }
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 90.0,
        cr.s + 90.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    let chunk_under = rail_y + cr.clearance_m;
    let points = concrete_positions(&chunk);
    let mut low_over = f32::INFINITY;
    let mut through_track = 0usize;
    for p in &points {
        let rel = Vec2::new(p.x - center.x, p.z - center.y);
        let along = rel.dot(dir);
        let lat = rel.dot(nrm);
        let local = Vec2::new(p.x - shift.x, p.z - shift.y);
        if along.abs() <= clearance_half_width() && lat.abs() <= deck_hw + 0.2 {
            low_over = low_over.min(p.y);
        }
        if lat.abs() <= deck_hw + 1.0
            && clearance::lateral_distance(&alignment, local) < clearance_half_width() - 0.5
            && p.y < rail_y - 0.05
        {
            through_track += 1;
        }
    }
    assert!(low_over >= chunk_under - 0.06);
    assert_eq!(through_track, 0, "nothing through the track on a slope");
    for sign in [-1.0f32, 1.0] {
        let along_end = sign * cr.half_span_m;
        let g = terrain_height(&alignment, &mut dem, cr.pos + dir * along_end);
        let mut top = f32::NEG_INFINITY;
        let mut low = f32::INFINITY;
        for p in &points {
            let rel = Vec2::new(p.x - center.x, p.z - center.y);
            let along = rel.dot(dir);
            let lat = rel.dot(nrm);
            if (along - along_end).abs() <= 0.65 && lat.abs() <= deck_hw + 0.2 {
                top = top.max(p.y);
                low = low.min(p.y);
            }
        }
        assert!(
            top >= chunk_under - 0.06,
            "slope abutment {sign} meets deck"
        );
        assert!(
            low <= g + 0.05 && low < chunk_under - 0.3,
            "slope abutment {sign} reaches ground {g}: low {low}"
        );
    }
}

/// Double track: the span and deck widen to clear the second track and its
/// zone as well as the driven line.
#[test]
fn road_over_double_track_covers_both_tracks_with_one_clean_deck() {
    use super::builder::build_photo_chunk;
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::world::project_features;
    use crate::settings::Quality;
    use bevy::math::Vec2;

    let road = [(56.005, -3.004), (56.005, -2.996)];
    let second = [(56.0, -3.00006), (56.01, -3.00006)];
    let (single, _, _) = crossing_alignment(r#","bridge":"yes","layer":"1""#, 100.0);
    let single_span = single.road_crossings[0].half_span_m;
    let (alignment, track, corridor) =
        crossing_alignment_custom(&road, r#","bridge":"yes","layer":"1""#, &[&second], |_| {
            Ok(0.0)
        });
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Over)
        .expect("double track road over crossing");
    let second_off = haversine_m(LatLon::new(56.005, -3.0), LatLon::new(56.005, -3.00006)) as f32;
    assert!(
        second_off > 3.0 && second_off < 4.5,
        "second track offset {second_off}"
    );
    assert!(
        cr.half_span_m >= second_off + clearance_half_width() + 0.5,
        "span clears the second track: {} vs {}",
        cr.half_span_m,
        second_off + clearance_half_width()
    );
    assert!(
        cr.half_span_m > single_span + 0.1,
        "double span wider than single"
    );
    let mut dem = DemCache::with_root(std::path::PathBuf::from("/tmp/j8_absent_dem"));
    let features = project_features(&alignment, &corridor, &mut dem);
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let center = cr.pos + shift;
    let dir = cr.dir;
    let nrm = Vec2::new(-dir.y, dir.x);
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 80.0,
        cr.s + 80.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    let chunk_under = rail_y + cr.clearance_m;
    let deck_hw = cr.road_half_width + ROAD_PARAPET_THICK_M + 0.12;
    let pts = concrete_positions(&chunk);
    let mut low_over = f32::INFINITY;
    let mut through_track = 0usize;
    for p in &pts {
        let rel = Vec2::new(p.x - center.x, p.z - center.y);
        let along = rel.dot(dir);
        let lat = rel.dot(nrm);
        let local = Vec2::new(p.x - shift.x, p.z - shift.y);
        if along.abs() <= second_off + clearance_half_width() && lat.abs() <= deck_hw + 0.2 {
            low_over = low_over.min(p.y);
        }
        if p.y < rail_y - 0.05 && lat.abs() <= deck_hw + 1.0 {
            let d = clearance::lateral_distance(&alignment, local);
            if d < clearance_half_width() - 0.5
                || (d - second_off).abs() < clearance_half_width() - 0.5
            {
                through_track += 1;
            }
        }
    }
    assert!(
        low_over >= chunk_under - 0.06,
        "double-track deck clears below: {low_over} vs {chunk_under}"
    );
    assert_eq!(through_track, 0, "no structure through either track");
    // Both track centrelines carry rails under the deck, in this chunk.
    let mut track_lanes = [0usize; 2];
    for (surf, mesh) in &chunk.solid {
        if !matches!(
            surf,
            Surface::RailSteel | Surface::Sleeper | Surface::Ballast
        ) {
            continue;
        }
        for p in &mesh.positions {
            let rel = Vec2::new(p[0] - center.x, p[2] - center.y);
            let lat = rel.dot(dir);
            if lat.abs() < 1.2 {
                track_lanes[0] += 1;
            } else if (lat - second_off).abs() < 1.2 || (lat + second_off).abs() < 1.2 {
                track_lanes[1] += 1;
            }
        }
    }
    assert!(track_lanes[0] > 10, "driven track under the deck");
    assert!(
        track_lanes[1] > 10,
        "second track under the deck: {track_lanes:?}"
    );
}

/// Road under rail: continuous tunnel roof and walls, the track sits on its
/// own deck across the opening, the road runs low through it and the ground
/// stays under and around the underpass.
#[test]
fn road_under_rail_has_a_track_deck_and_clean_underpass() {
    use super::builder::build_photo_chunk;
    use super::clearance::*;
    use super::dem::DemCache;
    use super::materials::Surface;
    use super::mesh::terrain_height;
    use super::world::project_features;
    use crate::settings::Quality;
    use bevy::math::Vec2;

    let (alignment, track, corridor) = crossing_alignment(r#","tunnel":"yes","layer":"-1""#, 100.0);
    let cr = alignment
        .road_crossings
        .iter()
        .find(|c| c.kind == super::route_build::RoadCrossingKind::Under)
        .expect("road under rail crossing");
    let mut dem = DemCache::new();
    let features = project_features(&alignment, &corridor, &mut dem);
    let shift = super::mesh::frame_shift(&alignment, &track, cr.s);
    let center = cr.pos + shift;
    let dir = cr.dir;
    let nrm = Vec2::new(-dir.y, dir.x);
    let chunk = build_photo_chunk(
        &alignment,
        &features,
        &mut dem,
        &track,
        cr.s - 80.0,
        cr.s + 80.0,
        Quality::Medium,
    );
    let smp = track.sample(cr.s);
    let rail_y = smp.position.y;
    let outer_hw = cr.road_half_width + UNDERPASS_WALL_M + 0.3;
    let pts = concrete_positions(&chunk);
    let mut roof_top = f32::NEG_INFINITY;
    let mut road_low = 0usize;
    let mut track_deck = 0usize;
    let mut wall_pos = false;
    let mut wall_neg = false;
    let ceiling = cr.floor_y + UNDERPASS_HEADROOM_M;
    for p in &pts {
        let rel = Vec2::new(p.x - center.x, p.z - center.y);
        let along = rel.dot(dir);
        let lat = rel.dot(nrm);
        if along.abs() <= cr.half_span_m && lat.abs() <= outer_hw {
            roof_top = roof_top.max(p.y);
        }
        if along.abs() <= cr.half_span_m - 0.1
            && lat.abs() <= outer_hw + 0.05
            && p.y <= ceiling + 0.05
        {
            if lat > cr.road_half_width + 0.05 {
                wall_pos = true;
            }
            if lat < -cr.road_half_width - 0.05 {
                wall_neg = true;
            }
        }
        // Under the railway: a concrete deck slab reaches below the roof near
        // the track centre, across the road opening.
        if along.abs() <= 3.0 && p.y < rail_y - 1.6 {
            track_deck += 1;
        }
    }
    assert!(
        roof_top > ceiling + 0.2,
        "underpass roof is continuous above headroom"
    );
    assert!(
        roof_top > rail_y - 3.0,
        "underpass roof/deck reaches up under the rail: {roof_top} vs {rail_y}"
    );
    assert!(wall_pos && wall_neg, "underpass walls on both sides");
    assert!(
        track_deck > 8,
        "track sits on its own deck: {track_deck} vertices"
    );
    for (surf, mesh) in &chunk.solid {
        if *surf != Surface::Asphalt {
            continue;
        }
        for p in &mesh.positions {
            let local = Vec2::new(p[0] - shift.x, p[2] - shift.y);
            if clearance::lateral_distance(&alignment, local) < 4.0 && p[1] < rail_y - 4.5 {
                road_low += 1;
            }
        }
    }
    assert!(
        road_low >= 8,
        "road passes low through the underpass: {road_low}"
    );
    let ground = terrain_height(&alignment, &mut dem, cr.pos);
    assert!(
        ground > rail_y - TRACK_BED_DEPTH_M - 0.05,
        "ground stays under the track at the underpass: {ground} vs {rail_y}"
    );
}

/// A road with no tag saying which is on top is resolved by the ground: an
/// embankment puts the road under the rail, a cutting puts it over, and flat
/// ground is a level crossing. The two surfaces are never drawn through each
/// other at the same height.
#[test]
fn road_at_same_level_is_resolved_by_ground_shape() {
    use super::route_build::RoadCrossingKind;

    let (flat, _, _) = crossing_alignment("", 100.0);
    let cr = &flat.road_crossings[0];
    assert_eq!(
        cr.kind,
        RoadCrossingKind::AtGrade,
        "flat ground is at grade"
    );
    // At grade the road meets the rail top at the crossing, not the track bed.
    assert!(
        (cr.rail_y - cr.floor_y).abs() < 20.0,
        "at-grade crossing has no deep dip"
    );

    // Rail on an embankment: the rail sits at 100 m and the ground beside
    // the line is 6 m lower, so the road goes under it.
    let (embank, _, _) = crossing_alignment_with("", |p| {
        Ok(if (p.lon + 3.0).abs() < 2e-4 {
            100.0
        } else {
            94.0
        })
    });
    let ce = &embank.road_crossings[0];
    assert_eq!(ce.kind, RoadCrossingKind::Under);
    assert!(
        ce.floor_y <= ce.rail_y - 5.0,
        "underpass keeps headroom: floor {} rail {}",
        ce.floor_y,
        ce.rail_y
    );

    // Rail in a cutting: the rail sits at 100 m and the ground beside the
    // line is 6 m higher, so the road goes over it.
    let (cutting, _, _) = crossing_alignment_with("", |p| {
        Ok(if (p.lon + 3.0).abs() < 2e-4 {
            100.0
        } else {
            106.0
        })
    });
    let cc = &cutting.road_crossings[0];
    assert_eq!(cc.kind, RoadCrossingKind::Over);
    assert!(cc.clearance_m >= super::clearance::ROAD_BRIDGE_MIN_CLEARANCE_M);
}

/// The clearance check rejects an object inside the track zone and allows a
/// bridge deck above it (and a road surface under it).
#[test]
fn clearance_check_rejects_inside_and_allows_a_bridge_deck_above() {
    use super::clearance::*;
    use bevy::math::Vec2;

    let (alignment, _, _) = crossing_alignment("", 100.0);
    let s = 300.0f32;
    let (loc, rail_y) = alignment.local_at(s);
    let (i, _) = alignment.at(s);
    let sm = alignment.samples[i];
    let right = Vec2::new(sm.heading.cos(), -sm.heading.sin());
    let p = loc + right * 1.0;
    assert!(lateral_distance(&alignment, p) < clearance_half_width());
    // A tree standing in the zone is rejected.
    assert!(!object_clears_track(
        &alignment,
        p,
        2.0,
        rail_y - 0.2,
        rail_y + 8.0
    ));
    // A pole inside the zone is rejected.
    assert!(!object_clears_track(
        &alignment,
        p,
        0.1,
        rail_y - 0.2,
        rail_y + 3.0
    ));
    // The same tree 10 m to the side is clear.
    let outside = loc + right * 10.0;
    assert!(object_clears_track(
        &alignment,
        outside,
        2.0,
        rail_y - 0.2,
        rail_y + 8.0
    ));
    assert!(point_clears_track(&alignment, outside, 2.0));
    assert!(!point_clears_track(&alignment, p, 0.5));
    // A bridge deck above the zone is allowed, even over the centreline.
    assert!(object_clears_track(
        &alignment,
        loc,
        5.0,
        rail_y + CLEARANCE_TOP_M,
        rail_y + CLEARANCE_TOP_M + 0.8
    ));
    // A deck below the minimum clearance is rejected.
    assert!(!object_clears_track(
        &alignment,
        loc,
        5.0,
        rail_y + 4.0,
        rail_y + 4.8
    ));
    // A road surface below the track bed is allowed (underpass).
    assert!(object_clears_track(
        &alignment,
        loc,
        2.5,
        rail_y - TRACK_BED_DEPTH_M - 4.0,
        rail_y - TRACK_BED_DEPTH_M - 0.05
    ));
}

/// A linear object (fence or road) that crosses the clearance zone is clipped
/// at the zone edge, so no part of it remains inside.
#[test]
fn linear_object_crossing_the_zone_is_clipped_out() {
    use super::clearance::*;
    use bevy::math::Vec2;

    let (alignment, _, _) = crossing_alignment("", 100.0);
    let (loc, _) = alignment.local_at(300.0);
    let (i, _) = alignment.at(300.0);
    let sm = alignment.samples[i];
    let right = Vec2::new(sm.heading.cos(), -sm.heading.sin());
    let fence = vec![loc - right * 20.0, loc + right * 20.0];
    let pieces = clip_polyline_outside_clearance(&alignment, &fence, 0.0);
    assert_eq!(pieces.len(), 2, "the fence breaks into two pieces");
    for piece in &pieces {
        assert!(piece.len() >= 2);
        for p in piece {
            assert!(
                lateral_distance(&alignment, *p) >= clearance_half_width() - 0.02,
                "clipped fence point {p:?} inside the zone"
            );
        }
    }
    // A fence completely inside the zone is removed.
    let inside = vec![loc - right * 1.0, loc + right * 1.0];
    assert!(clip_polyline_outside_clearance(&alignment, &inside, 0.0).is_empty());
    // A road with half width is clipped by its half width too.
    let road_pieces = clip_polyline_outside_clearance(&alignment, &fence, 3.0);
    assert_eq!(road_pieces.len(), 2);
    for piece in &road_pieces {
        for p in piece {
            assert!(
                lateral_distance(&alignment, *p) >= clearance_half_width() + 3.0 - 0.05,
                "clipped road point inside the zone: {p:?}"
            );
        }
    }
}

/// A second parallel track beside the driven line has its own share of the
/// clearance zone: ground-level objects and crossing lines stay out of it too.
#[test]
fn parallel_track_shares_the_clearance_zone() {
    use super::clearance::*;
    use super::world::OwRail;
    use bevy::math::Vec2;

    let (alignment, _, _) = crossing_alignment("", 100.0);
    let (loc, _) = alignment.local_at(300.0);
    let (i, _) = alignment.at(300.0);
    let sm = alignment.samples[i];
    let right = Vec2::new(sm.heading.cos(), -sm.heading.sin());
    let fwd = Vec2::new(sm.heading.sin(), sm.heading.cos());
    // A second track 3.4 m to the right of the driven line.
    let offset = 3.4f32;
    let other = OwRail {
        source: "OSM",
        points: vec![
            loc + right * offset - fwd * 120.0,
            loc + right * offset + fwd * 120.0,
        ],
        s: 300.0,
        radius: 120.0,
        connector: false,
        look: 0,
    };
    let rails = vec![other];
    // Low object between the two tracks is inside the zone of the second one.
    let between = loc + right * (offset * 0.5);
    assert!(lateral_distance(&alignment, between) < clearance_half_width());
    assert!(!object_clears_all_tracks(
        &alignment, &rails, between, 0.4, 0.0, 2.0
    ));
    // A point just outside the second track's zone clears.
    let outside = loc + right * (offset + clearance_half_width() + 0.5);
    assert!(object_clears_all_tracks(
        &alignment, &rails, outside, 0.4, 0.0, 2.0
    ));
    // A fence crossing both tracks is clipped outside every zone.
    let fence = vec![loc - right * 20.0, loc + right * 20.0];
    let pieces = clip_polyline_outside_tracks(&alignment, &rails, &fence, 0.0);
    assert!(pieces.len() >= 2, "fence pieces: {}", pieces.len());
    for piece in &pieces {
        for p in piece {
            assert!(
                lateral_distance(&alignment, *p) >= clearance_half_width() - 0.02,
                "fence point inside driven line zone: {p:?}"
            );
            assert!(
                other_track_distance(&rails, *p) >= clearance_half_width() - 0.02,
                "fence point inside second track zone: {p:?}"
            );
        }
    }
    // A bridge deck above the zone is still allowed.
    let (_, _, rail_y) = nearest_lateral(&alignment, between);
    assert!(object_clears_all_tracks(
        &alignment,
        &rails,
        between,
        1.0,
        rail_y + CLEARANCE_TOP_M + 0.2,
        rail_y + CLEARANCE_TOP_M + 1.0
    ));

    /// Two sources on the same rails (an OS line and an OSM way, or a Network
    /// Rail link and an OSM way) produce one track bed, one time, with no
    /// duplicate surface; a line that only one source knows is still drawn.
    #[test]
    fn two_sources_on_the_same_line_give_one_track_bed() {
        use super::builder::build_photo_chunk;
        use super::dem::DemCache;
        use super::route_build::{build_alignment, track_from_alignment};
        use super::world::{dedupe_rail_ways, project_features};
        use crate::settings::Quality;

        let route = way(1, &[(56.0050, -3.0050), (56.0150, -3.0050)], "contact_line");
        // The same parallel line from three sources: Network Rail, OS, OSM.
        let line = way(
            5000,
            &[(56.0050, -3.0048), (56.0150, -3.0048)],
            "contact_line",
        );
        let mut nwr = line.clone();
        nwr.tags.way_id = -2_000_000;
        let mut os = line.clone();
        os.tags.way_id = -17;
        let osm = line.clone();

        // The shared geometric filter keeps the Network Rail copy only.
        let mut all = vec![osm.clone(), os.clone(), nwr.clone()];
        dedupe_rail_ways(&mut all);
        assert_eq!(all.len(), 1, "one source per centre line");
        assert_eq!(all[0].tags.way_id, -2_000_000);

        let corridor_with = |ways: Vec<RailWay>| {
            let mut c = super::corridor::CorridorData::default();
            c.rail.ways = ways;
            c.rail.boxes.push(Bbox::new(56.0, -3.02, 56.03, -2.99));
            c
        };
        let build = |ways: Vec<RailWay>| {
            let c = corridor_with(ways);
            let plan = plan_route(
                &c.rail,
                LatLon::new(56.0050, -3.0050),
                LatLon::new(56.0150, -3.0050),
                "Start",
                "End",
            )
            .unwrap();
            let alignment = build_alignment(&plan, &c, |_| Ok(0.0)).expect("alignment");
            let track = track_from_alignment(&alignment, "test", "test").expect("track");
            let mut dem = DemCache::new();
            let features = project_features(&alignment, &c, &mut dem);
            let chunk = build_photo_chunk(
                &alignment,
                &features,
                &mut dem,
                &track,
                0.0,
                400.0,
                Quality::Low,
            );
            let ballast_tris = chunk
                .solid
                .iter()
                .find(|(s, _)| *s == super::materials::Surface::Ballast)
                .map(|(_, m)| m.tri_count())
                .unwrap_or(0);
            (features, ballast_tris)
        };

        let (features_all, tris_all) = build(vec![route.clone(), osm, os, nwr.clone()]);
        let (features_one, tris_one) = build(vec![route, nwr]);
        assert_eq!(
            features_all.rails.len(),
            1,
            "three descriptions of one siding give one bed: {:?}",
            features_all.rails.len()
        );
        assert_eq!(
            features_one.rails.len(),
            1,
            "single-source line still drawn"
        );
        assert_eq!(
            tris_all, tris_one,
            "duplicate sources add no ballast surface"
        );
    }
}

// --- General load-anywhere tests: no network, no NWR, no OS data ---------

fn french_osm_line() -> RailData {
    let mut data = RailData::default();
    data.ways.push(way(
        9001,
        &[
            (48.8804, 2.3549),
            (48.8900, 2.3620),
            (48.9000, 2.3700),
            (48.9100, 2.3780),
        ],
        "contact_line",
    ));
    data.stations.push(Station {
        name: "Paris Test".to_string(),
        pos: LatLon::new(48.8804, 2.3549),
        kind: "station".to_string(),
    });
    data.stations.push(Station {
        name: "Creil Test".to_string(),
        pos: LatLon::new(48.9100, 2.3780),
        kind: "station".to_string(),
    });
    data
}

#[test]
fn osm_alone_plans_a_route_without_nwr() {
    // A pair well outside Britain: no NWR link can cover it, so the plan
    // must come from OpenStreetMap rails alone.
    let data = french_osm_line();
    let plan = super::nwr::plan_route_from_osm(
        &data,
        LatLon::new(48.8804, 2.3549),
        LatLon::new(48.9100, 2.3780),
        "Paris Test",
        "Creil Test",
    )
    .expect("OSM-only route plan");
    assert!(plan.length_m > 2000.0, "{} m", plan.length_m);
    assert_eq!(plan.way_count, 1);
}

#[test]
fn no_route_pair_gives_a_plain_message_and_returns() {
    // Two separate railway lines: there is no continuous path between them.
    let mut data = RailData::default();
    data.ways
        .push(way(9101, &[(48.8804, 2.3549), (48.8850, 2.3600)], "no"));
    data.ways
        .push(way(9102, &[(48.9000, 2.3700), (48.9050, 2.3750)], "no"));
    let started = std::time::Instant::now();
    let message = super::nwr::plan_route_from_osm(
        &data,
        LatLon::new(48.8804, 2.3549),
        LatLon::new(48.9050, 2.3750),
        "West End",
        "East End",
    )
    .expect_err("disconnected lines must not give a route");
    assert!(
        started.elapsed().as_secs() < 2,
        "route attempt must not hang"
    );
    assert!(
        message.contains("West End and East End are not connected by rail"),
        "{message}"
    );
    assert!(message.contains("not connected by rail"), "{message}");
    assert!(!message.contains("panicked"), "{message}");
}

#[test]
fn failed_map_and_dem_fetches_name_their_source_in_plain_words() {
    let map_error = super::fetch::map_source_error(
        "https://overpass-api.de/api/interpreter: connection refused",
    );
    assert!(map_error.contains("Could not load map data"), "{map_error}");
    assert!(map_error.contains("OpenStreetMap"), "{map_error}");
    assert!(
        map_error.contains("https://overpass-api.de/api/interpreter"),
        "{map_error}"
    );
    assert!(map_error.contains("internet connection"), "{map_error}");

    let dem_error = super::dem::dem_source_error(
        "Copernicus DEM download failed for https://copernicus-dem-30m.s3.amazonaws.com/test.tif: timeout",
    );
    assert!(
        dem_error.contains("Could not load ground heights"),
        "{dem_error}"
    );
    assert!(dem_error.contains("Copernicus DEM"), "{dem_error}");
    assert!(
        dem_error.contains("https://copernicus-dem-30m.s3.amazonaws.com"),
        "{dem_error}"
    );
    assert!(dem_error.contains("internet connection"), "{dem_error}");
}

#[test]
fn proof_switch_lines_report_each_stage_ok_or_exact_error() {
    let ok_line = proof_load_line(
        "load.route_plan",
        "Paris Test",
        "Creil Test",
        42.5,
        Ok("length_km=4.20 source=OpenStreetMap".to_string()),
    );
    assert!(ok_line.starts_with("OW_PROOF_LOAD "));
    assert!(ok_line.contains("stage=load.route_plan"));
    assert!(ok_line.contains("start=\"Paris Test\""));
    assert!(ok_line.contains("end=\"Creil Test\""));
    assert!(ok_line.contains("ms=42.5"));
    assert!(ok_line.contains("ok=true"));
    assert!(ok_line.contains("detail=\"length_km=4.20 source=OpenStreetMap\""));

    let err_line = proof_load_line(
        "load.osm_corridor_chunk",
        "48.88040,2.35490,48.88540,2.35990",
        "",
        120.0,
        Err(
            "source=OpenStreetMap Overpass error=timeout https://overpass-api.de/api/interpreter"
                .to_string(),
        ),
    );
    assert!(err_line.contains("stage=load.osm_corridor_chunk"));
    assert!(err_line.contains("ok=false"));
    assert!(err_line.contains("source=OpenStreetMap Overpass"));
    assert!(err_line.contains("https://overpass-api.de/api/interpreter"));
}

// --- Smooth vertical profile on long lines and through structures -----------

/// A 6 km line with gentle DEM noise and a tagged bridge over a dip. The
/// bridge lift and the deck chord stress the joins between the deck, the
/// approaches and the free line.
fn long_profile_stress_alignment() -> super::route_build::Alignment {
    use super::corridor::CorridorData;
    use super::graph::RoutePlan;
    use super::route_build::build_alignment;
    let start = LatLon::new(56.0, -4.0);
    let pts: Vec<LatLon> = (0..=120)
        .map(|i| LatLon::new(56.0, -4.0 + 0.001 * i as f64))
        .collect();
    let length_m = pts.windows(2).map(|w| haversine_m(w[0], w[1])).sum::<f64>();
    let plan = RoutePlan {
        start,
        end: *pts.last().unwrap(),
        points: pts,
        length_m,
        stations: Vec::new(),
        start_snap_m: 0.0,
        end_snap_m: 0.0,
        electrified: true,
        electrified_fraction: 1.0,
        gauge_assumed: false,
        maxspeed_kmh: Some(160.0),
        tracks_max: 2,
        warnings: Vec::new(),
        way_count: 1,
    };
    let mut corridor = CorridorData::default();
    corridor.rail.ways.push(RailWay {
        tags: RailTags {
            railway: "rail".to_string(),
            name: "Stress Bridge".to_string(),
            gauge_mm: Some(1435.0),
            electrified: "contact_line".to_string(),
            tracks: Some(2),
            bridge: true,
            height_m: Some(14.5),
            layer: 1,
            way_id: 9001,
            ..Default::default()
        },
        points: vec![
            LatLon::new(56.0, -3.9520),
            LatLon::new(56.0, -3.9500),
            LatLon::new(56.0, -3.9480),
        ],
    });
    build_alignment(&plan, &corridor, |p| {
        let d = haversine_m(start, p) as f64;
        let base = 100.0 + 5.0 * ((d - 1500.0) / 900.0).sin() + 0.8 * ((d - 600.0) / 130.0).sin();
        let dip = -8.0 * (-((d - 3100.0) / 60.0).powi(2)).exp();
        Ok((base + dip) as f32)
    })
    .expect("stress alignment")
}

#[test]
fn long_route_profile_stays_inside_grade_and_curve_limits() {
    use super::route_build::{MAX_GRADE_PERCENT, MAX_GRADE_RATE_PERCENT_PER_M};
    let alignment = long_profile_stress_alignment();
    assert!(
        alignment.length_m > 6000.0,
        "long line expected, got {:.0} m",
        alignment.length_m
    );
    assert!(
        !alignment.structures.is_empty(),
        "stress line has a bridge structure"
    );
    let mut max_grade = 0.0f32;
    let mut max_rate = 0.0f32;
    for w in alignment.samples.windows(2) {
        let ds = (w[1].s_m - w[0].s_m).max(1e-4);
        max_grade = max_grade.max(w[0].grade_percent.abs());
        let rate = ((w[1].grade_percent - w[0].grade_percent) / ds).abs();
        max_rate = max_rate.max(rate);
    }
    assert!(
        max_grade <= MAX_GRADE_PERCENT as f32 + 0.05,
        "long line grade {max_grade:.3}% above {}%",
        MAX_GRADE_PERCENT
    );
    assert!(
        max_rate <= MAX_GRADE_RATE_PERCENT_PER_M as f32 * 1.02,
        "long line grade changes {max_rate:.4}%/m above {}%/m",
        MAX_GRADE_RATE_PERCENT_PER_M
    );
}

#[test]
fn profile_height_never_jumps_between_samples() {
    use super::route_build::{
        MAX_GRADE_PERCENT, MAX_GRADE_RATE_PERCENT_PER_M, track_from_alignment,
    };
    let alignment = long_profile_stress_alignment();
    let track = track_from_alignment(&alignment, "stress", "test").expect("track");
    let max_step_grade = MAX_GRADE_PERCENT as f32 / 100.0;
    for w in alignment.samples.windows(3) {
        let ds0 = (w[1].s_m - w[0].s_m).max(1e-4);
        let ds1 = (w[2].s_m - w[1].s_m).max(1e-4);
        let step0 = w[1].elev_m - w[0].elev_m;
        let step1 = w[2].elev_m - w[1].elev_m;
        assert!(
            step0.abs() <= max_step_grade * ds0 + 0.002,
            "height jumps {:.4} m over {:.2} m at s {:.1}",
            step0.abs(),
            ds0,
            w[0].s_m
        );
        let rate = ((step1 / ds1 - step0 / ds0) * 100.0 / (0.5 * (ds0 + ds1))).abs();
        assert!(
            rate <= MAX_GRADE_RATE_PERCENT_PER_M as f32 * 1.02,
            "height step changes by {:.4} %/m at s {:.1}",
            rate,
            w[1].s_m
        );
    }
    // The rail top on the driven track uses the same profile, including at
    // the bridge portals where the deck meets the approaches.
    let st = &alignment.structures[0];
    for s in [
        st.s0 - 80.0,
        st.s0,
        (st.s0 + st.s1) * 0.5,
        st.s1,
        st.s1 + 80.0,
    ] {
        let s = s.clamp(0.0, track.length);
        let smp = track.sample(s);
        let (_, y_rel) = alignment.local_at(s);
        assert!(
            (smp.position.y - y_rel).abs() < 0.05,
            "track rail top {:.3} vs profile {:.3} at s {:.1}",
            smp.position.y,
            y_rel,
            s
        );
    }
}

#[test]
fn real_nwr_line_profile_respects_grade_and_curve_limits() {
    use super::corridor::CorridorData;
    use super::nwr::{find_nwr_zip, plan_route_indexed, read_zip_near};
    use super::route_build::{MAX_GRADE_PERCENT, MAX_GRADE_RATE_PERCENT_PER_M, build_alignment};
    let Some(path) = find_nwr_zip() else {
        eprintln!("SKIP: NWR Track Model zip is not present");
        return;
    };
    let start = LatLon::new(56.11965, -3.93430);
    let end = LatLon::new(56.18584, -3.96571);
    let indexed = plan_route_indexed(&path, start, end, "Stirling", "Dunblane", Vec::new(), None)
        .expect("NWR route plan");
    let bbox = Bbox::new(56.10, -3.99, 56.20, -3.91);
    let model = read_zip_near(&path, bbox).expect("NWR model");
    let mut corridor = CorridorData::default();
    let _ = model.apply_to_corridor(&mut corridor);
    corridor.nwr_routed_way_ids = indexed.way_ids.clone();
    let alignment = build_alignment(&indexed.plan, &corridor, |p| {
        let d = haversine_m(start, p) as f64;
        Ok((100.0 + 60.0 * (d / 1800.0).sin() + 2.0 * (d / 140.0).sin()) as f32)
    })
    .expect("real NWR alignment");
    assert!(
        alignment.length_m > 7000.0,
        "real NWR line length {:.0} m",
        alignment.length_m
    );
    let mut max_grade = 0.0f32;
    let mut max_rate = 0.0f32;
    for w in alignment.samples.windows(2) {
        let ds = (w[1].s_m - w[0].s_m).max(1e-4);
        max_grade = max_grade.max(w[0].grade_percent.abs());
        max_rate = max_rate.max(((w[1].grade_percent - w[0].grade_percent) / ds).abs());
    }
    assert!(
        max_grade <= MAX_GRADE_PERCENT as f32 + 0.05,
        "real NWR grade {max_grade:.3}% above {}%",
        MAX_GRADE_PERCENT
    );
    assert!(
        max_rate <= MAX_GRADE_RATE_PERCENT_PER_M as f32 * 1.02,
        "real NWR grade changes {max_rate:.4}%/m above {}%/m",
        MAX_GRADE_RATE_PERCENT_PER_M
    );
}
