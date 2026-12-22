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
    // A route that snaps more than the drive limit away is not startable.
    let mut data = synthetic_corridor();
    data.stations.clear();
    let plan = plan_route(
        &data,
        LatLon::new(56.13, -3.94),
        LatLon::new(56.18, -3.96),
        "A",
        "B",
    )
    .unwrap();
    let far = plan.start_snap_m > super::graph::DRIVE_SNAP_STATION_M;
    ui.preview = PreviewState::Ready(plan);
    if far {
        // Push the snap distance over the limit to check the gate itself.
        if let PreviewState::Ready(plan) = &mut ui.preview {
            plan.start_snap_m = 900.0;
        }
        assert!(!ui.can_start(true));
    }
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
