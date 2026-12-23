//! Open World Mode tests. No test touches the network: every test uses
//! synthetic fixtures or the shipped public-domain basemap.

use super::graph::{RouteError, plan_route};
use super::map::{OpenWorldUi, PickTarget, PreviewState, View, zoom_to_span};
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
    assert!(SHORT_CREDITS.contains("Nominatim"));
    assert!(SHORT_CREDITS.contains("Natural Earth"));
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
        preview: None,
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
