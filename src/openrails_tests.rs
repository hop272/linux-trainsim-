use super::track::section_from_node;
use super::*;
use bevy::prelude::Vec3;
use std::collections::HashMap;

fn sample_route() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/SampleLine")
}

fn sample_trains() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/openrails/Trains/Sample")
}

fn utf16le(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

#[test]
fn reads_activity_name_time_weather_and_consist() {
    let dir = std::env::temp_dir().join(format!("lts_activity_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let route = dir.join("ROUTES/TestRoute");
    std::fs::create_dir_all(route.join("ACTIVITIES")).unwrap();
    std::fs::create_dir_all(route.join("SERVICES")).unwrap();
    let act = "SIMISA@@@@@@@@@@JINX0a0t______\r\n\
Tr_Activity (\r\n\
\tTr_Activity_Header (\r\n\
\t\tName ( \"Test Run\" )\r\n\
\t\tDescription ( \"A short test activity.\" )\r\n\
\t\tStartTime ( 6 30 0 )\r\n\
\t\tSeason ( 1 )\r\n\
\t\tWeather ( 3 )\r\n\
\t\tPlayer_Service_Definition ( TestService\r\n\
\t\t) )\r\n\
\t) )\r\n";
    std::fs::write(route.join("ACTIVITIES/test.act"), utf16le(act)).unwrap();
    let srv = "SIMISA@@@@@@@@@@JINX0v0t______\r\n\
Service_Definition (\r\n\
\tName ( \"TestService\" )\r\n\
\tTrain_Config ( \"Test Consist\" )\r\n\
)\r\n";
    std::fs::write(route.join("SERVICES/TestService.srv"), utf16le(srv)).unwrap();

    let activities = load_activities(&route);
    assert_eq!(activities.len(), 1);
    let activity = &activities[0];
    assert_eq!(activity.name, "Test Run");
    assert_eq!(activity.description, "A short test activity.");
    assert!((activity.start_hours - 6.5).abs() < 0.01);
    assert_eq!(activity.weather_index, 3);
    assert_eq!(activity.consist_name.as_deref(), Some("Test Consist"));
    assert_eq!(activity.weather(), crate::settings::Weather::Rain);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn route_without_activities_folder_has_none() {
    let dir = std::env::temp_dir().join(format!("lts_no_act_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert!(load_activities(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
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
    assert_eq!((t, r, s), (10, 1, 2));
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
    // Route-specific tsection.dat layout used by real routes.
    let route_straight = parse_text("TrackSection ( SectionCurve ( 0 ) 40125 53.13 0 )");
    assert_eq!(
        section_from_node(&route_straight[0]),
        Some((40125, 53.13, 0.0, 0.0))
    );
    let route_curve = parse_text("TrackSection ( SectionCurve ( 1 ) 40126 -0.5 370 )");
    let (route_index, route_length, route_curvature, route_grade) =
        section_from_node(&route_curve[0]).unwrap();
    assert_eq!(route_index, 40126);
    assert!((route_length - 185.0).abs() < 0.01);
    assert!((route_curvature + 1.0 / 370.0).abs() < 1e-6);
    assert_eq!(route_grade, 0.0);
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
    // The sample has no Shape block, so the built-in vehicle mesh is used.
    assert!(spec.vehicles[0].shape.is_none());
    assert!((spec.vehicles[0].length_m - 18.0).abs() < 0.01);
    assert!((spec.vehicles[1].length_m - 12.1).abs() < 0.01);
}

#[test]
fn coupler_face_length_spaces_cars_from_vehicle_data() {
    use crate::trains::{
        Livery, TrainKind, TrainSpec, VehicleKind, VehiclePhysicsSpec, VehicleSpec,
    };
    let car = |length: f32, face: f32, body: f32| VehicleSpec {
        kind: VehicleKind::Coach,
        length_m: length,
        livery: Livery::Intercity,
        label: "Coach".to_string(),
        shape: Some("coach.s".to_string()),
        shape_folder: None,
        physics: VehiclePhysicsSpec {
            length_coupler_face_m: Some(face),
            length_carbody_m: Some(body),
            r0_x_m: Some(0.2),
            ..Default::default()
        },
        sound_sms: Vec::new(),
        cab: None,
        exhaust_stack: None,
    };
    let spec = TrainSpec {
        name: "Test".to_string(),
        number: "1".to_string(),
        description: String::new(),
        kind: TrainKind::Hst,
        mass_kg: 200_000.0,
        power_kw: 3000.0,
        max_tractive_kn: 200.0,
        max_brake_kn: 200.0,
        max_speed_kmh: 200.0,
        vehicles: vec![car(20.0, 21.0, 20.2), car(20.0, 21.5, 20.7)],
    };
    assert!((spec.vehicle_coupler_face_length_m(0) - 21.0).abs() < 1e-4);
    assert!((spec.vehicle_coupler_face_length_m(1) - 21.5).abs() < 1e-4);
    let spacing = spec.vehicle_center_offset(1) - spec.vehicle_center_offset(0);
    let expected = (21.0 + 21.5) * 0.5 + 0.2;
    assert!((spacing - expected).abs() < 1e-4, "spacing {spacing}");
    assert!((spec.consist_length_m() - (21.0 + 21.5 + 0.2)).abs() < 1e-4);
    let physics = spec.vehicle_physics(0);
    assert!((physics.coupler_face_length_m - 21.0).abs() < 1e-4);
    assert!((physics.car_body_length_m - 20.2).abs() < 1e-4);
    let runtime = crate::physics::TrainRuntime::new(spec.vehicle_physics_list());
    // Car 0 is the front; car 1 sits behind it at a lower track distance.
    let gap = runtime.cars[0].s_m - runtime.cars[1].s_m;
    assert!((gap - expected).abs() < 1e-4, "runtime gap {gap}");
}

#[test]
fn folder_scan_finds_nested_routes_trains_and_compressed_trk() {
    let dir = std::env::temp_dir().join(format!("lts_folder_scan_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ROUTES/My Route/Sub")).unwrap();
    fs::create_dir_all(dir.join("ROUTES/Other")).unwrap();
    fs::create_dir_all(dir.join("ROUTES/Zipped")).unwrap();
    fs::create_dir_all(dir.join("TRAINS/TRAINSET/Diesel")).unwrap();
    fs::create_dir_all(dir.join("Empty")).unwrap();

    fs::write(
        dir.join("ROUTES/My Route/Sub/Real.trk"),
        "SIMISA@@@@@@@@@@JINX0T1t______\nRoute ( Name ( \"Nested Line\" ) Description ( \"Nested test\" ) )\n",
    )
    .unwrap();
    // A .trk file in an OpenRails-like folder two levels down.
    fs::write(
        dir.join("ROUTES/Other/O.trk"),
        "Route ( Name ( \"Other Line\" ) )\n",
    )
    .unwrap();
    // Compressed SIMISA@F text with a zlib stream (stored blocks).
    let body = b"JINX0T1t______\nRoute ( Name ( \"Zipped Line\" ) )\n";
    let mut compressed = Vec::from(*b"SIMISA@F");
    compressed.extend_from_slice(&(body.len() as u32).to_le_bytes());
    compressed.extend_from_slice(b"@@@@");
    compressed.extend_from_slice(&crate::simisa::zlib_stored(body));
    fs::write(dir.join("ROUTES/Zipped/Z.trk"), compressed).unwrap();

    fs::write(
        dir.join("TRAINS/TRAINSET/Diesel/D.eng"),
        "Engine ( \"Folder Diesel\" Type ( Diesel ) )\n\
EngineID ( \"Folder Diesel\" 1234 )\n\
Mass ( 125t )\n\
MaxPower ( 1800kW )\n\
MaxTractiveEffort ( 300kN )\n\
MaxVelocity ( 90mph )\n\
MaxBrakingForce ( 280kN )\n\
Wagon ( \"Folder Diesel\" WagonShape ( \"diesel.s\" ) Size ( 3.0 4.2 21.5 ) )\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/Diesel/D.wag"),
        "Wagon ( \"Folder Hopper\" Mass ( 70t ) MaxBrakingForce ( 200kN ) Shape ( \"hopper.s\" ) Size ( 3.0m 3.5m 14.2m ) )\n",
    )
    .unwrap();

    let folders = scan_routes(&dir);
    assert_eq!(folders.len(), 3, "{folders:?}");
    assert!(folders.contains(&dir.join("ROUTES/My Route/Sub")));
    assert!(folders.contains(&dir.join("ROUTES/Zipped")));

    let mut routes = RouteCatalog { routes: Vec::new() };
    let mut trains = TrainCatalog { trains: Vec::new() };
    let findings = load_folder(&dir, &mut routes, &mut trains);
    assert_eq!(findings.found_routes, 3);
    assert_eq!(findings.added_routes, 3);
    assert_eq!(findings.found_trains, 1);
    assert_eq!(findings.added_trains, 1);
    assert!(
        findings.message.contains("Found 3 route(s) and 1 train(s)"),
        "{}",
        findings.message
    );
    let names: Vec<&str> = routes.routes.iter().map(|r| r.name.as_str()).collect();
    assert!(names.contains(&"Nested Line"), "{names:?}");
    assert!(names.contains(&"Other Line"), "{names:?}");
    assert!(names.contains(&"Zipped Line"), "{names:?}");

    assert_eq!(trains.trains.len(), 1);
    let train = &trains.trains[0];
    assert!(train.name.contains("Folder Diesel"));
    let loco = &train.spec.vehicles[0];
    assert_eq!(loco.shape.as_deref(), Some("diesel.s"));
    assert_eq!(
        loco.shape_folder.as_deref(),
        Some(dir.join("TRAINS/TRAINSET/Diesel").as_path())
    );
    assert!((loco.length_m - 21.5).abs() < 0.01, "{}", loco.length_m);
    let wagon = &train.spec.vehicles[1];
    assert_eq!(wagon.shape.as_deref(), Some("hopper.s"));
    assert!((wagon.length_m - 14.2).abs() < 0.01, "{}", wagon.length_m);

    // A second scan does not make duplicates.
    let again = load_folder(&dir, &mut routes, &mut trains);
    assert_eq!(again.added_routes, 0);
    assert_eq!(routes.routes.len(), 3);
    assert_eq!(trains.trains.len(), 1);
    assert!(again.message.contains("Found 3 route(s) and 1 train(s)"));

    // An empty folder gives a clear line to show in the menu.
    let none = load_folder(&dir.join("Empty"), &mut routes, &mut trains);
    assert_eq!(none.found_routes, 0);
    assert!(none.message.contains("Nothing found"), "{}", none.message);
    assert!(none.message.contains("no .trk route file"));
    // Trains from a folder with no routes are still reported.
    let trains_only = load_folder(&dir.join("TRAINS"), &mut routes, &mut trains);
    assert_eq!(trains_only.found_routes, 0);
    assert_eq!(trains_only.found_trains, 1);
    assert!(trains_only.message.contains("no .trk route file"));
    assert!(trains_only.message.contains("Found 1 train(s)"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn utf16_text_without_bom_and_missing_folder_are_handled() {
    let dir = std::env::temp_dir().join(format!("lts_utf16_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let text = "Route ( Name ( \"Wide Line\" ) )";
    let mut bytes = Vec::new();
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(dir.join("Wide.trk"), bytes).unwrap();
    let info = route_info(&dir).unwrap();
    assert_eq!(info.name, "Wide Line");

    let mut routes = RouteCatalog { routes: Vec::new() };
    let mut trains = TrainCatalog { trains: Vec::new() };
    let missing = load_folder(&dir.join("does-not-exist"), &mut routes, &mut trains);
    assert!(
        missing.message.contains("Folder not found"),
        "{}",
        missing.message
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn terrain_tile_name_decodes_to_world_tile_coordinates() {
    assert_eq!(decode_terrain_tile_name("-01b5e210"), Some((-12886, 14743)));
    assert_eq!(decode_terrain_tile_name("-01b5ac0c"), Some((-12832, 14734)));
    assert_eq!(decode_terrain_tile_name("bad"), None);
    assert_eq!(decode_terrain_tile_name("-1234"), None);
}

#[test]
fn consist_file_builds_full_train_rake() {
    let dir = std::env::temp_dir().join(format!("lts_consist_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("TRAINS/TRAINSET/SetOne")).unwrap();
    fs::create_dir_all(dir.join("TRAINS/consists")).unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/Loco.eng"),
        "Engine ( \"Loco One\" Type ( Diesel ) )\nEngineID ( \"Loco One\" 5817 )\nMass ( 120t )\nMaxPower ( 3300kW )\nMaxTractiveEffort ( 600kN )\nMaxVelocity ( 70mph )\nMaxBrakingForce ( 250kN )\nWagon ( \"Loco One\" WagonShape ( \"loco.s\" ) Size ( 3.0 4.2 22.0 ) )\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/Loco2.eng"),
        "Engine ( \"Loco Two\" Type ( Diesel ) )\nEngineID ( \"Loco Two\" 5818 )\nMass ( 120t )\nMaxPower ( 3300kW )\nMaxTractiveEffort ( 600kN )\nMaxVelocity ( 70mph )\nMaxBrakingForce ( 250kN )\nWagon ( \"Loco Two\" WagonShape ( \"loco2.s\" ) Size ( 3.0 4.2 22.0 ) )\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/Box.wag"),
        "Wagon ( \"Box Car\" Mass ( 30t ) MaxBrakingForce ( 80kN ) Shape ( \"box.s\" ) Size ( 3.0 3.8 18.0 ) )\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/consists/Test Train.con"),
        "SIMISA@@@@@@@@@@JINX0D0t______\nTrain (\n TrainCfg ( \"Test Train\" MaxVelocity ( 31.2 0.27 ) Serial ( 1 )\n Engine ( UiD ( 68 ) EngineData ( Loco SetOne ) )\n Engine ( UiD ( 69 ) EngineData ( Loco2 SetOne ) )\n Wagon ( UiD ( 14 ) WagonData ( Box SetOne ) )\n)\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/consists/Test Train AI.con"),
        "Train ( TrainCfg ( \"AI Copy\" ) Engine ( EngineData ( Loco SetOne ) ) )\n",
    )
    .unwrap();
    let trains = load_trains(&dir);
    let consist = trains
        .iter()
        .find(|t| t.name == "Test Train (OpenRails)")
        .expect("consist should load");
    assert_eq!(consist.spec.vehicles.len(), 3);
    assert_eq!(consist.spec.vehicles[0].kind, VehicleKind::Loco);
    assert_eq!(consist.spec.vehicles[1].kind, VehicleKind::Loco);
    assert_eq!(consist.spec.vehicles[2].kind, VehicleKind::Wagon);
    assert_eq!(consist.spec.vehicles[2].shape.as_deref(), Some("box.s"));
    assert_eq!(consist.spec.number, "5817");
    assert!((consist.spec.mass_kg - 270_000.0).abs() < 1.0);
    assert!((consist.spec.power_kw - 6600.0).abs() < 1.0);
    assert!((consist.spec.max_speed_kmh - 70.0 * 1.609_344).abs() < 0.5);
    // Brake forces are summed in kN (250 + 250 + 80), not divided by 1000.
    assert!(
        (consist.spec.max_brake_kn - 580.0).abs() < 1.0,
        "consist brake {} kN",
        consist.spec.max_brake_kn
    );
    assert!(trains.iter().all(|t| !t.name.contains("AI Copy")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn engine_effects_exhaust_stack_is_read_for_each_diesel() {
    let dir = std::env::temp_dir().join(format!("lts_exhaust_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("TRAINS/TRAINSET/SetOne")).unwrap();
    fs::create_dir_all(dir.join("TRAINS/consists")).unwrap();
    let engine_text = |name: &str, z: f32| {
        format!(
            "Engine ( \"{name}\" Type ( Diesel ) )\nEngineID ( \"{name}\" 100 )\nMass ( 120t )\nMaxPower ( 3300kW )\nMaxTractiveEffort ( 600kN )\nMaxVelocity ( 70mph )\nMaxBrakingForce ( 250kN )\nWagon ( \"{name}\" WagonShape ( \"loco.s\" ) Size ( 3.0 4.2 22.0 ) )\nEngine ( \"{name}\" Type ( Diesel ) Effects ( DieselSpecialEffects ( Exhaust1 ( 0 4.83 {z} 0 1 0 0.2 ) ) ) )\n"
        )
    };
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/LocoA.eng"),
        engine_text("Loco A", -3.683),
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/LocoB.eng"),
        engine_text("Loco B", -2.5),
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/TRAINSET/SetOne/Box.wag"),
        "Wagon ( \"Box Car\" Mass ( 30t ) MaxBrakingForce ( 80kN ) Shape ( \"box.s\" ) Size ( 3.0 3.8 18.0 ) )\n",
    )
    .unwrap();
    fs::write(
        dir.join("TRAINS/consists/Exhaust Test.con"),
        "Train ( TrainCfg ( \"Exhaust Test\" Serial ( 1 ) Engine ( EngineData ( LocoA SetOne ) ) Engine ( EngineData ( LocoB SetOne ) ) Wagon ( WagonData ( Box SetOne ) ) ) )\n",
    )
    .unwrap();
    let trains = load_trains(&dir);
    let consist = trains
        .iter()
        .find(|t| t.name == "Exhaust Test (OpenRails)")
        .expect("consist should load");
    let spec = &consist.spec;
    assert_eq!(spec.vehicles.len(), 3);
    // OpenRails negates MSTS Z, so -3.683 becomes +3.683 local forward.
    assert_eq!(spec.vehicles[0].exhaust_stack, Some([0.0, 4.83, 3.683]));
    assert_eq!(spec.vehicles[1].exhaust_stack, Some([0.0, 4.83, 2.5]));
    assert_eq!(spec.vehicles[2].exhaust_stack, None);
    assert_eq!(spec.exhaust_stack_offset(0), Some([0.0, 4.83, 3.683]));
    assert_eq!(spec.exhaust_stack_offset(1), Some([0.0, 4.83, 2.5]));
    assert_eq!(spec.exhaust_stack_offset(2), None);
    let _ = fs::remove_dir_all(&dir);
}

/// TrackShape path data used by the renderer placement test.
struct SampleShapePath {
    x: f32,
    z: f32,
    sections: Vec<usize>,
}

fn sample_shape_table(
    folder: &Path,
) -> (
    HashMap<u32, Vec<SampleShapePath>>,
    HashMap<usize, (usize, f32, f32, f32)>,
) {
    let nodes = parse_file(&folder.join("sample.tsection.dat")).unwrap();
    let mut shapes: HashMap<u32, Vec<SampleShapePath>> = HashMap::new();
    let mut sections: HashMap<usize, (usize, f32, f32, f32)> = HashMap::new();
    for node in &nodes {
        let mut found = Vec::new();
        node.collect("TrackShape", &mut found);
        for shape in found {
            let Some(id) = shape.args.iter().find_map(|a| a.parse::<u32>().ok()) else {
                continue;
            };
            let mut paths = Vec::new();
            for child in &shape.children {
                if !child.name.eq_ignore_ascii_case("SectionIdx") {
                    continue;
                }
                let nums = child.numbers();
                let count = nums.first().copied().unwrap_or(0.0) as usize;
                if nums.len() >= 5 + count && count > 0 {
                    paths.push(SampleShapePath {
                        x: nums[1],
                        z: nums[3],
                        sections: nums[5..5 + count].iter().map(|v| *v as usize).collect(),
                    });
                }
            }
            shapes.insert(id, paths);
        }
        let mut found = Vec::new();
        node.collect("TrackSection", &mut found);
        for section in found {
            if let Some(parsed) = section_from_node(section) {
                sections.insert(parsed.0, parsed);
            }
        }
    }
    (shapes, sections)
}

fn arc_point_and_heading(x: f32, z: f32, heading: f32, curvature: f32, u: f32) -> (f32, f32, f32) {
    if curvature.abs() < 1e-7 {
        (x + heading.sin() * u, z + heading.cos() * u, heading)
    } else {
        let turn = curvature * u;
        let along = turn.sin() / curvature;
        let sideways = (1.0 - turn.cos()) / curvature;
        (
            x + heading.sin() * along + heading.cos() * sideways,
            z + heading.cos() * along - heading.sin() * sideways,
            heading + turn,
        )
    }
}

fn point_segment_distance_2d(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dz = b[1] - a[1];
    let len2 = dx * dx + dz * dz;
    let t = if len2 < 1e-9 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / len2).clamp(0.0, 1.0)
    };
    let q = [a[0] + dx * t, a[1] + dz * t];
    ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt()
}

/// Compare the driven path with the renderer's own TrackObj placement and
/// tsection shape geometry over the built-in OpenRails sample track.
#[test]
fn train_path_matches_renderer_piece_placement_on_sample_track() {
    let folder = sample_route();
    let track = load_route_track(&folder).unwrap();
    let (shape_paths, sections) = sample_shape_table(&folder);
    // The first piece is a two-track shape; its TDB row uses one track.
    assert_eq!(shape_paths[&100].len(), 2);
    assert!((shape_paths[&100][0].x + 3.5).abs() < 1e-3);

    let shapes = load_track_shapes(&folder);
    let roads = HashMap::new();
    let mut pieces = Vec::new();
    for (_key, path) in world_tile_files(&folder) {
        pieces.extend(load_world_tile(&path, &roads, &shapes).tracks);
    }
    assert_eq!(pieces.len(), 10, "renderer must place every sample piece");

    let tdb = folder.join("sample.tdb");
    let plan = crate::topology::tdb_plan_with_main_routes(&tdb, &[], &HashMap::new()).unwrap();
    assert_eq!(plan.rows.len(), 10);
    assert!(plan.reversals.iter().all(|r| !*r));

    let mut s_piece = 0.0_f32;
    let mut worst_gap = 0.0_f32;
    let mut worst_heading = 0.0_f32;
    for (index, row) in plan.rows.iter().enumerate() {
        let piece = pieces
            .iter()
            .find(|p| p.uid == row.uid as u32)
            .unwrap_or_else(|| panic!("no renderer TrackObj for row {index} UID {}", row.uid));
        let origin = [
            (piece.precise[0] - track.world_origin_precise[0]) as f32,
            piece.position[1],
            (piece.precise[1] - track.world_origin_precise[1]) as f32,
        ];
        let q = track_piece_rotation(piece.quat);
        let yaw = 2.0 * q.y.atan2(q.w);
        let row_start = [
            (row.x - track.world_origin_precise[0]) as f32,
            (row.z - track.world_origin_precise[1]) as f32,
        ];
        let paths = shape_paths.get(&(row.shape as u32)).unwrap();
        // Pick the drawn shape path that starts on this TDB row.
        let selected = paths
            .iter()
            .map(|p| {
                let local = q * Vec3::new(p.x, 0.0, p.z);
                let start = [origin[0] + local.x, origin[2] + local.z];
                let d =
                    ((start[0] - row_start[0]).powi(2) + (start[1] - row_start[1]).powi(2)).sqrt();
                (d, p, start)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        assert!(
            selected.0 < 0.05,
            "renderer path starts {:.3} m from TDB row {index}",
            selected.0
        );
        let mut polyline: Vec<[f32; 2]> = Vec::new();
        let mut px = selected.2[0];
        let mut pz = selected.2[1];
        let mut heading = yaw;
        polyline.push([px, pz]);
        let mut path_length = 0.0_f32;
        for sid in &selected.1.sections {
            let (_, length, curvature, _) = sections[sid];
            path_length += length;
            let step = 0.25_f32;
            let count = (length / step).ceil() as usize;
            for k in 1..=count {
                let u = (k as f32 * step).min(length);
                let (nx, nz, nh) = arc_point_and_heading(px, pz, heading, curvature, u);
                polyline.push([nx, nz]);
                let _ = nh;
            }
            let (nx, nz, nh) = arc_point_and_heading(px, pz, heading, curvature, length);
            px = nx;
            pz = nz;
            heading = nh;
        }
        let piece_len = path_length;
        for k in 0..=8 {
            let u = piece_len * k as f32 / 8.0;
            let s = s_piece + u;
            let sample = track.sample(s);
            let p = [sample.position.x, sample.position.z];
            let mut best = f32::INFINITY;
            for w in polyline.windows(2) {
                best = best.min(point_segment_distance_2d(p, w[0], w[1]));
            }
            worst_gap = worst_gap.max(best);
            let mut dh = (sample.heading - (heading_at_start(yaw, selected.1, &sections, u)))
                .rem_euclid(std::f32::consts::TAU);
            if dh > std::f32::consts::PI {
                dh -= std::f32::consts::TAU;
            }
            worst_heading = worst_heading.max(dh.abs());
        }
        s_piece += piece_len;
    }
    assert!(
        (s_piece - track.length).abs() < 0.05,
        "path length {:.3} != renderer pieces {:.3}",
        track.length,
        s_piece
    );
    println!(
        "sample track: largest wheel-to-rail gap {:.4} m, heading gap {:.5} rad",
        worst_gap, worst_heading
    );
    assert!(
        worst_gap < 0.05,
        "train path drifts {:.3} m from the rendered track pieces",
        worst_gap
    );
    assert!(
        worst_heading < 0.01,
        "train heading drifts {:.4} rad from the rendered track pieces",
        worst_heading
    );
}

/// Heading at distance `u` along the selected shape path.
fn heading_at_start(
    yaw: f32,
    path: &SampleShapePath,
    sections: &HashMap<usize, (usize, f32, f32, f32)>,
    u: f32,
) -> f32 {
    let mut heading = yaw;
    let mut left = u;
    for sid in &path.sections {
        let (_, length, curvature, _) = sections[sid];
        let step = left.min(length);
        heading += curvature * step;
        left -= step;
        if left <= 0.0 {
            break;
        }
    }
    heading
}

#[test]
fn speed_posts_use_route_units_direction_and_limits() {
    // Straight 1000 m track, heading north (+Z). World tile 0, so the
    // TrItemRData X/Z values are local route coordinates.
    let track = TrackPath::from_ron(
        "(name: \"Posts\", description: \"\", speed_limit_kmh: 100.0, segments: [(name: \"Line\", length_m: 1000.0, curve: Straight, grade_percent: 0.0)])",
    )
    .unwrap();
    let item = |id: u32, z: f32, flags: u32, value: Option<f32>, angle: f32| {
        let mut args = format!("{flags}");
        if let Some(v) = value {
            args.push_str(&format!(" {v}"));
        }
        args.push_str(&format!(" {angle}"));
        format!(
            "SpeedPostItem ( TrItemId ( {id} ) TrItemSData ( 0.0 00000006 ) TrItemRData ( 0.0 0.0 {z} 0 0 ) SpeedpostTrItemData ( {args} ) )"
        )
    };
    // Forward-facing signs (angle -3 pi/4), 30 mph limit and 50 mph raise.
    // Reverse-facing sign (angle +3 pi/4), 25 mph. One milepost is ignored.
    let text = format!(
        "TrackDB ( TrItemTable ( {} {} {} {} {} ) )",
        item(0, 300.0, 384, Some(1700.0), 0.0),
        item(1, 300.0, 386, Some(30.0), -2.356),
        item(2, 700.0, 386, Some(50.0), -2.356),
        item(3, 600.0, 386, Some(25.0), 2.356),
        item(4, 800.0, 386, Some(45.0), -2.356),
    );
    let posts = super::track::parse_speed_posts(&text, &track, 100.0);
    let limits: Vec<_> = posts.iter().filter(|p| !p.resume).collect();
    assert_eq!(limits.len(), 4, "milepost must be skipped: {posts:?}");
    let forward: Vec<_> = limits.iter().filter(|p| p.direction == 1).collect();
    let reverse: Vec<_> = limits.iter().filter(|p| p.direction == -1).collect();
    assert_eq!(forward.len(), 3, "forward signs: {posts:?}");
    assert_eq!(reverse.len(), 1, "reverse signs: {posts:?}");
    let first = forward.iter().find(|p| (p.at_m - 300.0).abs() < 5.0).unwrap();
    assert!((first.limit_kmh - 30.0 * 1.609_344).abs() < 0.1, "30 mph in km/h");
    assert!((reverse[0].at_m - 600.0).abs() < 5.0);
    assert!((reverse[0].limit_kmh - 25.0 * 1.609_344).abs() < 0.1);
}

#[test]
fn reads_route_electric_supply_and_trk_speed_limit() {
    let dir = std::env::temp_dir().join(format!("lts_electric_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let trk = "SIMISA@@@@@@@@@@JINX0T1t______\n\
Route (\n\
  RouteID ( \"Elec\" )\n\
  Name ( \"Electric Test Line\" )\n\
  Description ( \"Test\" )\n\
  TrackDB ( \"Elec.tdb\" )\n\
  Electrified ( 1 )\n\
  MaxLineVoltage ( 15000 )\n\
  SpeedLimit ( 22.352 )\n\
)\n";
    fs::write(dir.join("Elec.trk"), trk).unwrap();
    let tsection = "SIMISA@@@@@@@@@@JINX0D0t______\n\
TrackSections ( 1\n\
TrackSection ( 10 SectionSize ( 1.435 200.0 ) )\n\
)\n";
    fs::write(dir.join("Elec.tsection.dat"), tsection).unwrap();
    let tdb = "SIMISA@@@@@@@@@@JINX0T1t______\n\
TrackDB (\n\
  TrackNodes ( 1\n\
TrackNode ( 0 TrackSection ( 10 ) )\n\
  )\n\
)\n";
    fs::write(dir.join("Elec.tdb"), tdb).unwrap();
    let track = load_route_track(&dir).unwrap();
    assert!(track.electrified, "Electrified ( 1 ) must mean overhead supply");
    assert!((track.max_line_voltage - 15000.0).abs() < 0.1);
    // .trk SpeedLimit is in m/s: 22.352 m/s = 80.47 km/h.
    assert!((track.default_limit_kmh - 80.4672).abs() < 0.05);
    assert!((track.speed_limit_for(50.0, 20.0, true) - 80.4672).abs() < 0.05);
    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn terrain_edge_sample_wraps_to_neighbour_like_openrails() {
    let mut tiles = TerrainTiles::default();
    let make = |tx: i32, tz: i32, base: f32| {
        let n = 4usize;
        let mut heights = Vec::with_capacity(n * n);
        for iz in 0..n {
            for ix in 0..n {
                heights.push(base + ix as f32 * 10.0 + iz as f32);
            }
        }
        TerrainTile {
            tile_x: tx,
            tile_z: tz,
            sample_size: 512.0,
            sample_count: n,
            heights,
            shaders: Vec::new(),
            patches: Vec::new(),
            patch_count: 0,
            texture: None,
            water: None,
        }
    };
    let a = make(0, 0, 100.0);
    let east = make(1, 0, 500.0);
    let north = make(0, -1, 900.0);
    let north_east = make(1, -1, 1300.0);
    // Without neighbours, index 4 repeats the edge sample (no cliff).
    assert_eq!(tiles.tile_sample_height(&a, 4, 0), 100.0 + 3.0 * 10.0);
    assert_eq!(tiles.tile_sample_height(&a, 0, 4), 100.0 + 3.0);
    tiles.tiles.insert((0, 0), a.clone());
    tiles.tiles.insert((1, 0), east.clone());
    tiles.tiles.insert((0, -1), north.clone());
    tiles.tiles.insert((1, -1), north_east);
    // East edge sample 4 takes sample 0 of the tile to the east.
    assert_eq!(tiles.tile_sample_height(&a, 4, 0), 500.0);
    // The north-east corner takes the north-east tile's sample 0.
    assert_eq!(tiles.tile_sample_height(&a, 4, 4), 1300.0);
    // North edge sample 4 takes sample 0 of the tile to the north.
    assert_eq!(tiles.tile_sample_height(&a, 0, 4), 900.0);
    // West/south wrapping reads the last sample of the west/south tile.
    let west = make(-1, 0, 700.0);
    tiles.tiles.insert((-1, 0), west);
    assert_eq!(tiles.tile_sample_height(&a, -1, 0), 700.0 + 3.0 * 10.0);
}

#[test]
fn trackside_clearance_removes_plants_and_rocks_from_ballast() {
    use crate::openrails::{align_scenery, SceneryItem};
    use crate::route::TrackPath;
    let mut track = TrackPath::from_ron(
        "(name: \"Clear\", description: \"\", speed_limit_kmh: 100.0, segments: [(name: \"Line\", length_m: 1000.0, curve: Straight, grade_percent: 0.0)])",
    )
    .unwrap();
    // A real route path uses local coords directly; avoid the sample-route
    // recenter branch.
    track.world_path = vec![([0.0, 0.0], 0.0), ([0.0, 1000.0], 1000.0)];
    track.world_origin_precise = [0.0, 0.0];
    let item = |kind: SceneryKind, shape: &str, x: f64, z: f64| SceneryItem {
        kind,
        position: [x as f32, 0.0, z as f32],
        yaw: 0.0,
        scale: 1.0,
        shape: shape.to_string(),
        s: 0.0,
        lateral: 0.0,
        world: [x as f32, z as f32],
        precise: [x, z],
    };
    let mut near_tree = [item(SceneryKind::Tree, "ENRFir6.s", 4.5, 500.0)];
    align_scenery(&track, &mut near_tree);
    assert!(near_tree[0].s < -1.0e8, "tree on the ballast shoulder must be removed");
    let mut clear_tree = [item(SceneryKind::Tree, "ENRFir6.s", 4.6, 500.0)];
    align_scenery(&track, &mut clear_tree);
    assert!((clear_tree[0].s - 500.0).abs() < 2.0);
    assert!((clear_tree[0].lateral.abs() - 4.6).abs() < 0.1, "lateral {}", clear_tree[0].lateral);
    for (kind, shape) in [
        (SceneryKind::Bush, "ENRBushClump3.s"),
        (SceneryKind::Box, "tall_grass.s"),
        (SceneryKind::Box, "rockface.s"),
    ] {
        let mut one = [item(kind, shape, 1.0, 500.0)];
        align_scenery(&track, &mut one);
        assert!(one[0].s < -1.0e8, "{shape} on the track must be removed");
    }
    for (kind, shape) in [
        (SceneryKind::Box, "trestle_wood_ns_long.s"),
        (SceneryKind::Box, "stone_wall.s"),
        (SceneryKind::Building, "StationBuilding.s"),
    ] {
        let mut one = [item(kind, shape, 1.0, 500.0)];
        align_scenery(&track, &mut one);
        assert!(one[0].s > 0.0, "{shape} is a structure and must stay");
    }
    // Fused real coordinates keep their true lateral offset in f64.
    let ox = -26_250_660.0_f64;
    let oz = 30_134_298.0_f64;
    track.world_origin_precise = [ox, oz];
    let mut exact = [item(SceneryKind::Box, "SK_1m_fence.s", ox + 5.0, oz + 500.0)];
    exact[0].position = [ox as f32, 0.0, oz as f32];
    align_scenery(&track, &mut exact);
    assert!((exact[0].lateral.abs() - 5.0).abs() < 0.1, "lateral {}", exact[0].lateral);
    assert_eq!(classify_shape("trestle_wood_ns_long.s"), SceneryKind::Box);
}

#[test]
fn classifier_does_not_treat_timber_trestles_as_trees() {
    assert_eq!(classify_shape("trestle_blk_woodns.s"), SceneryKind::Box);
    assert_eq!(classify_shape("ENRFir6.s"), SceneryKind::Tree);
    assert_eq!(classify_shape("ENRBushClump3.s"), SceneryKind::Bush);
}




