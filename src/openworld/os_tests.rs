use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(name: &str) -> PathBuf {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "linux-trainsim-os-{name}-{}-{t}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn push_u32(wkb: &mut Vec<u8>, v: u32) {
    wkb.extend_from_slice(&v.to_le_bytes());
}

fn push_f64(wkb: &mut Vec<u8>, v: f64) {
    wkb.extend_from_slice(&v.to_le_bytes());
}

fn push_point(wkb: &mut Vec<u8>, x: f64, y: f64) {
    push_f64(wkb, x);
    push_f64(wkb, y);
}

fn envelope(points: &[(f64, f64)]) -> [f64; 4] {
    let mut env = [
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    for &(x, y) in points {
        env[0] = env[0].min(x);
        env[1] = env[1].max(x);
        env[2] = env[2].min(y);
        env[3] = env[3].max(y);
    }
    env
}

/// Build a small GeoPackage geometry blob (header + little-endian WKB).
fn gpkg_blob(wkb_type: u32, rings: &[Vec<(f64, f64)>], srs: i32) -> Vec<u8> {
    let all: Vec<(f64, f64)> = rings.iter().flatten().copied().collect();
    let env = envelope(&all);
    let mut out = Vec::new();
    out.extend_from_slice(b"GP");
    out.push(0); // version
    out.push(0x03); // little endian header + envelope [minx, maxx, miny, maxy]
    out.extend_from_slice(&srs.to_le_bytes());
    for v in env {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(1); // little endian WKB
    push_u32(&mut out, wkb_type);
    match wkb_type {
        1 => push_point(&mut out, rings[0][0].0, rings[0][0].1),
        2 => {
            let pts = &rings[0];
            push_u32(&mut out, pts.len() as u32);
            for &(x, y) in pts {
                push_point(&mut out, x, y);
            }
        }
        3 => {
            push_u32(&mut out, rings.len() as u32);
            for ring in rings {
                push_u32(&mut out, ring.len() as u32);
                for &(x, y) in ring {
                    push_point(&mut out, x, y);
                }
            }
        }
        _ => unreachable!(),
    }
    out
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
}

fn create_geom_table(conn: &Connection, table: &str, geom_type: &str, extra: &str) {
    conn.execute_batch(&format!(
        "CREATE TABLE \"{table}\" (
            fid INTEGER PRIMARY KEY,
            geom BLOB{extra}
        );"
    ))
    .unwrap();
    conn.execute(
        "INSERT INTO gpkg_geometry_columns VALUES (?1, 'geom', ?2, 4326, 0, 0)",
        rusqlite::params![table, geom_type],
    )
    .unwrap();
}

fn create_geometry_columns(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE gpkg_geometry_columns (
            table_name TEXT NOT NULL,
            column_name TEXT NOT NULL,
            geometry_type_name TEXT NOT NULL,
            srs_id INTEGER NOT NULL,
            z INTEGER NOT NULL,
            m INTEGER NOT NULL
        );",
    )
    .unwrap();
}

/// Make a tiny valid GeoPackage with the real OS Open Zoomstack table names
/// (lowercase snake_case) and their real attributes.
fn make_test_gpkg(path: &Path) {
    let conn = Connection::open(path).unwrap();
    create_geometry_columns(&conn);
    create_geom_table(&conn, "rail", "LineString", ", type TEXT");
    create_geom_table(&conn, "railway_stations", "Point", ", type TEXT, name TEXT");
    for table in ["roads_local", "roads_regional", "roads_national"] {
        create_geom_table(
            &conn,
            table,
            "LineString",
            ", type TEXT, name TEXT, number TEXT, level INTEGER",
        );
    }
    create_geom_table(&conn, "contours", "LineString", ", type TEXT, height REAL");
    create_geom_table(&conn, "local_buildings", "Polygon", ", type TEXT");
    create_geom_table(&conn, "district_buildings", "Polygon", ", type TEXT");
    create_geom_table(&conn, "woodland", "Polygon", ", type TEXT");
    create_geom_table(&conn, "surfacewater", "Polygon", ", type TEXT");

    // Rail: a curved line that turns from a bend to straight.
    let rail = vec![
        (-4.200, 56.100),
        (-4.195, 56.105),
        (-4.190, 56.112),
        (-4.180, 56.115),
    ];
    conn.execute(
        "INSERT INTO rail (fid, geom, type) VALUES (1, ?1, 'Multi Track')",
        [gpkg_blob(2, &[rail.clone()], 4326)],
    )
    .unwrap();
    let distant_rail = vec![(-3.0, 54.0), (-2.99, 54.01)];
    conn.execute(
        "INSERT INTO rail (fid, geom, type) VALUES (2, ?1, 'Multi Track')",
        [gpkg_blob(2, &[distant_rail], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO railway_stations (fid, geom, type, name) VALUES (1, ?1, 'Station', 'Test Halt')",
        [gpkg_blob(1, &[vec![(-4.190, 56.112)]], 4326)],
    )
    .unwrap();
    let road = vec![(-4.192, 56.110), (-4.188, 56.110), (-4.188, 56.114)];
    conn.execute(
        "INSERT INTO roads_local (fid, geom, type, name, number, level) VALUES (1, ?1, 'Local Access Road', 'Station Road', '', 0)",
        [gpkg_blob(2, &[road.clone()], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO roads_regional (fid, geom, type, name, number, level) VALUES (1, ?1, 'B Road', 'Hill Road', 'B1', 0)",
        [gpkg_blob(2, &[road.clone()], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO roads_national (fid, geom, type, name, number, level) VALUES (1, ?1, 'Motorway', 'Test Motorway', 'M1', 0)",
        [gpkg_blob(2, &[road], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_buildings (fid, geom, type) VALUES (1, ?1, 'Building')",
        [gpkg_blob(3, &[rect(-4.194, 56.111, -4.193, 56.112)], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO district_buildings (fid, geom, type) VALUES (1, ?1, 'Building')",
        [gpkg_blob(3, &[rect(-4.196, 56.111, -4.195, 56.112)], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO woodland (fid, geom, type) VALUES (1, ?1, 'National')",
        [gpkg_blob(3, &[rect(-4.210, 56.100, -4.205, 56.105)], 4326)],
    )
    .unwrap();
    let contour = vec![(-4.210, 56.110), (-4.180, 56.110)];
    conn.execute(
        "INSERT INTO contours (fid, geom, type, height) VALUES (1, ?1, 'Index', 123.5)",
        [gpkg_blob(2, &[contour], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO surfacewater (fid, geom, type) VALUES (1, ?1, 'Local')",
        [gpkg_blob(3, &[rect(-4.205, 56.115, -4.200, 56.118)], 4326)],
    )
    .unwrap();
    conn.close().unwrap();
}

/// Make a tiny valid GeoPackage with the older vector-tile table names.
fn make_old_name_test_gpkg(path: &Path) {
    let conn = Connection::open(path).unwrap();
    create_geometry_columns(&conn);
    for (table, geom_type, extra) in [
        ("Rail", "LineString", ", name TEXT, classification TEXT"),
        ("Railway Stations", "Point", ", name TEXT"),
        ("Roads", "LineString", ", name TEXT, classification TEXT"),
        ("Building", "Polygon", ", name TEXT"),
        ("Woodland", "Polygon", ", name TEXT"),
        ("Contours", "LineString", ", name TEXT, height REAL"),
        ("Surface Water", "Polygon", ", name TEXT"),
    ] {
        create_geom_table(&conn, table, geom_type, extra);
    }
    let rail = vec![(-4.200, 56.100), (-4.190, 56.112)];
    conn.execute(
        "INSERT INTO \"Rail\" (fid, geom, name, classification) VALUES (1, ?1, 'Old Rail', 'Rail')",
        [gpkg_blob(2, &[rail], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO \"Railway Stations\" (fid, geom, name) VALUES (1, ?1, 'Old Halt')",
        [gpkg_blob(1, &[vec![(-4.190, 56.112)]], 4326)],
    )
    .unwrap();
    let road = vec![(-4.192, 56.110), (-4.188, 56.110)];
    conn.execute(
        "INSERT INTO \"Roads\" (fid, geom, name, classification) VALUES (1, ?1, 'Old Road', 'Minor Road')",
        [gpkg_blob(2, &[road], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO \"Building\" (fid, geom, name) VALUES (1, ?1, 'Old Shed')",
        [gpkg_blob(3, &[rect(-4.194, 56.111, -4.193, 56.112)], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO \"Woodland\" (fid, geom, name) VALUES (1, ?1, 'Old Wood')",
        [gpkg_blob(3, &[rect(-4.210, 56.100, -4.205, 56.105)], 4326)],
    )
    .unwrap();
    let contour = vec![(-4.210, 56.110), (-4.180, 56.110)];
    conn.execute(
        "INSERT INTO \"Contours\" (fid, geom, name, height) VALUES (1, ?1, '', 88.0)",
        [gpkg_blob(2, &[contour], 4326)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO \"Surface Water\" (fid, geom, name) VALUES (1, ?1, 'Old Pond')",
        [gpkg_blob(3, &[rect(-4.205, 56.115, -4.200, 56.118)], 4326)],
    )
    .unwrap();
    conn.close().unwrap();
}

#[test]
fn reads_all_seven_layers_from_geopackage() {
    let dir = temp_dir("read");
    let path = dir.join("tiny.gpkg");
    make_test_gpkg(&path);
    let store = OsStore::open(&path).expect("open gpkg");
    let bbox = Bbox::new(56.09, -4.22, 56.13, -4.17);
    let os = store.read_corridor(bbox).expect("read corridor");
    assert_eq!(os.rail.len(), 1);
    assert_eq!(os.stations.len(), 1);
    assert_eq!(os.stations[0].name, "Test Halt");
    assert!((os.stations[0].pos.lat - 56.112).abs() < 1e-6);
    assert!((os.stations[0].pos.lon + 4.190).abs() < 1e-6);
    // All three road tables are read together.
    assert_eq!(os.roads.len(), 3);
    assert_eq!(os.roads[0].name, "Station Road");
    assert_eq!(os.roads[1].name, "Test Motorway");
    assert_eq!(os.roads[2].name, "Hill Road");
    // Both building tables are read together.
    assert_eq!(os.buildings.len(), 2);
    assert_eq!(os.woodland.len(), 1);
    assert_eq!(os.contours.len(), 1);
    assert!((os.contours[0].height_m - 123.5).abs() < 1e-4);
    assert_eq!(os.surface_water.len(), 1);
    assert!(os.summary().contains("1 OS rail line"));
    assert!(os.summary().contains("3 OS road(s)"));
    assert!(os.summary().contains("2 OS building(s)"));
    assert!(os.summary().contains("1 OS contour"));

    // The rail and station data become corridor ways and stations.
    let ways = os.rail_ways();
    assert_eq!(ways.len(), 1);
    assert_eq!(ways[0].points.len(), 4);
    assert!(ways[0].tags.is_live());
    assert_eq!(ways[0].tags.way_id, -1);
    let stations = os.station_list();
    assert_eq!(stations.len(), 1);
    assert_eq!(stations[0].name, "Test Halt");
    let roads = os.road_list();
    assert_eq!(roads.len(), 3);
    assert_eq!(roads[0].kind, RoadKind::Residential);
    assert_eq!(roads[1].kind, RoadKind::Motorway);
    assert_eq!(roads[2].kind, RoadKind::Secondary);

    // Contours steady a DEM value near the line.
    let p = LatLon::new(56.110, -4.195);
    let steady = os.steady_height(p, 100.0).expect("near contour");
    assert!(steady > 100.0 && steady < 123.5, "steady {steady}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn corridor_reads_only_nearby_features_reports_work_and_reuses_cache() {
    let dir = temp_dir("spatial-cache");
    let path = dir.join("tiny.gpkg");
    let cache_dir = dir.join("cache");
    make_test_gpkg(&path);
    let store = OsStore::open(&path).expect("open gpkg");
    let bbox = Bbox::new(56.09, -4.22, 56.13, -4.17);
    let mut progress = Vec::new();
    let (corridor, cached) = store
        .read_corridor_cached_in(bbox, &cache_dir, |done, total, layer| {
            progress.push((done, total, layer.to_string()));
        })
        .expect("read cached corridor");
    assert!(!cached);
    assert_eq!(corridor.rail.len(), 1, "distant rail must be excluded");
    assert_eq!(progress.len(), 7);
    assert_eq!(progress.last().map(|p| (p.0, p.1)), Some((7, 7)));

    let mut cache_progress = 0;
    let (cached_corridor, cached) = store
        .read_corridor_cached_in(bbox, &cache_dir, |_, _, _| cache_progress += 1)
        .expect("read cached corridor");
    assert!(cached);
    assert_eq!(cache_progress, 0);
    assert_eq!(cached_corridor.summary(), corridor.summary());
    fs::remove_dir_all(dir).expect("remove test files");
}

#[test]
fn snap_route_follows_os_rail_geometry() {
    let dir = temp_dir("snap");
    let path = dir.join("tiny.gpkg");
    make_test_gpkg(&path);
    let store = OsStore::open(&path).unwrap();
    let bbox = Bbox::new(56.09, -4.22, 56.13, -4.17);
    let os = store.read_corridor(bbox).unwrap();
    // A rough plan slightly off the real OS line.
    let plan = vec![
        LatLon::new(56.1006, -4.2006),
        LatLon::new(56.1056, -4.1956),
        LatLon::new(56.1114, -4.1906),
        LatLon::new(56.1144, -4.1806),
    ];
    let snapped = snap_route_to_rail(&plan, &os.rail).expect("snap");
    assert!(snapped.len() >= 2);
    // Snapped points lie on the OS line, including its bend vertex.
    let first = snapped.first().unwrap();
    let last = snapped.last().unwrap();
    assert!((first.lat - 56.100).abs() < 0.002);
    assert!((last.lon + 4.180).abs() < 0.002);
    assert!(snapped.len() >= 3, "keeps the OS bend: {}", snapped.len());
    assert!(
        snapped
            .iter()
            .any(|p| (p.lat - 56.112).abs() < 1e-5 && (p.lon + 4.190).abs() < 1e-5)
    );

    // A plan with no OS rail lines stays unchanged (missing data path).
    assert!(snap_route_to_rail(&plan, &[]).is_none());
    fs::remove_dir_all(dir).ok();
}

#[test]
fn applies_os_data_and_rejects_bad_files() {
    let dir = temp_dir("apply");
    let path = dir.join("tiny.gpkg");
    make_test_gpkg(&path);
    let store = OsStore::open(&path).unwrap();
    let os = store
        .read_corridor(Bbox::new(56.09, -4.22, 56.13, -4.17))
        .unwrap();
    let mut corridor = CorridorData::default();
    let summary = apply_os_to_corridor(&mut corridor, &os);
    assert!(summary.contains(OS_CREDIT));
    assert_eq!(corridor.rail.ways.len(), 1);
    assert_eq!(corridor.rail.stations.len(), 1);
    assert_eq!(corridor.roads.len(), 3);
    assert_eq!(corridor.buildings.len(), 2);
    assert!(corridor.buildings.iter().all(|building| building.id < 0));
    assert_eq!(corridor.areas.len(), 1);
    assert_eq!(corridor.areas[0].kind, AreaKind::Wood);
    assert_eq!(corridor.areas[0].leaf_type, "mixed");
    assert_eq!(corridor.water.len(), 1);

    // A fake file is rejected with a clear error, not read as data.
    let fake = dir.join("fake.gpkg");
    fs::write(&fake, b"this is not a GeoPackage").unwrap();
    let err = OsStore::open(&fake).err().expect("must fail");
    assert!(err.contains("not a SQLite"), "{err}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn old_vector_tile_table_names_still_work() {
    let dir = temp_dir("old-names");
    let path = dir.join("old_zoomstack.gpkg");
    make_old_name_test_gpkg(&path);
    assert!(is_zoomstack_gpkg(&path));
    assert_eq!(find_os_gpkg_in(&dir), Some(path.clone()));
    let store = OsStore::open(&path).unwrap();
    let os = store
        .read_corridor(Bbox::new(56.09, -4.22, 56.13, -4.17))
        .unwrap();
    assert_eq!(os.rail.len(), 1);
    assert_eq!(os.stations.len(), 1);
    assert_eq!(os.stations[0].name, "Old Halt");
    assert_eq!(os.roads.len(), 1);
    assert_eq!(os.roads[0].name, "Old Road");
    assert_eq!(os.buildings.len(), 1);
    assert_eq!(os.woodland.len(), 1);
    assert_eq!(os.contours.len(), 1);
    assert!((os.contours[0].height_m - 88.0).abs() < 1e-4);
    assert_eq!(os.surface_water.len(), 1);
    fs::remove_dir_all(dir).ok();
}

#[test]
fn paths_use_repo_localdata_then_user_data() {
    let cwd = temp_dir("cwd");
    let repo = temp_dir("repo");
    let user = temp_dir("user");
    // Run from a plain folder: goes under the user data folder.
    let p = os_data_dir_from(&cwd, &user);
    assert_eq!(p, user.join("localdata").join("os"));
    // Run from a folder with Cargo.toml and src: localdata/os under it.
    fs::write(repo.join("Cargo.toml"), "[package]\n").unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    let p = os_data_dir_from(&repo, &user);
    assert_eq!(p, repo.join("localdata").join("os"));
    fs::remove_dir_all(cwd).ok();
    fs::remove_dir_all(repo).ok();
    fs::remove_dir_all(user).ok();
}

#[test]
fn osgb_grid_converts_to_britain_lat_lon() {
    // A British National Grid point in central Scotland.
    let (lat, lon) = osgb36_to_wgs84(279700.0, 693600.0);
    assert!(lat > 55.9 && lat < 56.3, "lat {lat}");
    assert!(lon > -4.3 && lon < -3.6, "lon {lon}");
    let (e, n) = wgs84_to_osgb36(lat, lon);
    assert!((e - 279700.0).abs() < 10.0, "east {e}");
    assert!((n - 693600.0).abs() < 10.0, "north {n}");
}

#[test]
fn status_text_shows_size_and_credit() {
    let dl = OsDownload::new();
    let s = dl.status();
    assert_eq!(s.phase, OsPhase::Idle);
    // The state text for confirm shows the size and asks first.
    let shared = OsShared::new();
    shared.update(OsStatus {
        phase: OsPhase::Confirm {
            total: 4_320_000_000,
            existing: 0,
        },
        total: 4_320_000_000,
        done: 0,
        speed: 0.0,
        message: String::new(),
    });
    let dl = OsDownload {
        shared: Arc::new(shared),
        ..OsDownload::new()
    };
    let text = dl.status_text();
    assert!(text.contains("4.32 GB"), "{text}");
    assert!(text.contains("Download"), "{text}");
    // Downloading text shows progress, speed and remaining size.
    dl.shared.update(OsStatus {
        phase: OsPhase::Downloading,
        total: 2_000_000_000,
        done: 1_000_000_000,
        speed: 50_000_000.0,
        message: String::new(),
    });
    let text = dl.status_text();
    assert!(text.contains("50%"), "{text}");
    assert!(text.contains("50.0 MB/s"), "{text}");
    assert!(text.contains("1.00 GB left"), "{text}");
    // Done text gives the path, use and credit.
    dl.shared.update(OsStatus {
        phase: OsPhase::Done {
            path: "/tmp/zoomstack.gpkg".to_string(),
        },
        total: 10,
        done: 10,
        speed: 1.0,
        message: "OS maps data is ready at /tmp/zoomstack.gpkg. The sim will use it.".to_string(),
    });
    let text = dl.status_text();
    assert!(text.contains("zoomstack.gpkg"), "{text}");
    assert!(text.contains("The sim will use it"), "{text}");
    assert!(text.contains(OS_CREDIT), "{text}");
}

#[test]
fn finds_zoomstack_gpkg_with_another_name_and_extension_case() {
    let dir = temp_dir("other-name");
    let path = dir.join("OS-Open-Zoomstack-2026.GPKG");
    make_test_gpkg(&path);
    assert_eq!(find_os_gpkg_in(&dir), Some(path.clone()));
    let text = idle_status_text_in(&dir);
    assert!(text.contains(&path.display().to_string()), "{text}");
    assert!(text.contains("OS-Open-Zoomstack-2026.GPKG"), "{text}");
    assert!(text.contains(OS_CREDIT), "{text}");
    assert!(text.contains("The sim will use it"), "{text}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn finds_zoomstack_gpkg_in_a_subfolder() {
    let dir = temp_dir("subfolder");
    let sub = dir.join("zoomstack-data").join("nested");
    fs::create_dir_all(&sub).unwrap();
    let path = sub.join("os_zoomstack_renamed.gpkg");
    make_test_gpkg(&path);
    assert_eq!(find_os_gpkg_in(&dir), Some(path.clone()));
    let text = idle_status_text_in(&dir);
    assert!(text.contains(&path.display().to_string()), "{text}");
    assert!(text.contains(OS_CREDIT), "{text}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn picks_good_gpkg_next_to_a_non_geopackage_gpkg() {
    let dir = temp_dir("fake-next");
    // Sorted first: not a GeoPackage at all.
    let fake_bytes = dir.join("a-not-a-geopackage.gpkg");
    fs::write(&fake_bytes, b"this is not a GeoPackage").unwrap();
    // Sorted next: a SQLite file that has no Zoomstack layers.
    let fake_sqlite = dir.join("b-empty-sqlite.gpkg");
    let conn = Connection::open(&fake_sqlite).unwrap();
    conn.execute_batch("CREATE TABLE Other (id INTEGER PRIMARY KEY);")
        .unwrap();
    conn.close().unwrap();
    // Sorted last: the real Zoomstack GeoPackage.
    let good = dir.join("c-real-zoomstack.gpkg");
    make_test_gpkg(&good);

    assert!(find_os_gpkg_in(&dir).is_some());
    assert_eq!(find_os_gpkg_in(&dir), Some(good.clone()));
    let text = idle_status_text_in(&dir);
    assert!(text.contains("c-real-zoomstack.gpkg"), "{text}");
    assert!(text.contains(OS_CREDIT), "{text}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn no_gpkg_falls_back_to_osm_alone_with_clear_text() {
    let dir = temp_dir("none");
    assert_eq!(find_os_gpkg_in(&dir), None);
    let text = idle_status_text_in(&dir);
    assert!(
        text.contains("no OS GeoPackage was found in the folder"),
        "{text}"
    );
    assert!(text.contains("OpenStreetMap only"), "{text}");
    assert!(!text.contains("The sim will use it"), "{text}");

    // A folder with only a fake .gpkg gives the same clear fallback text.
    fs::write(dir.join("fake.gpkg"), b"not a GeoPackage").unwrap();
    assert_eq!(find_os_gpkg_in(&dir), None);
    let text = idle_status_text_in(&dir);
    assert!(
        text.contains("no OS GeoPackage was found in the folder"),
        "{text}"
    );
    assert!(text.contains("OpenStreetMap only"), "{text}");
    fs::remove_dir_all(dir).ok();
}

#[test]
fn unpack_path_keeps_subfolders_and_rejects_escape() {
    let dir = temp_dir("unpack");
    let p = safe_unpack_path(&dir, "sub/dir/OS Zoomstack.gpkg").unwrap();
    assert_eq!(p, dir.join("sub").join("dir").join("OS Zoomstack.gpkg"));
    let p = safe_unpack_path(&dir, "zoomstack.gpkg").unwrap();
    assert_eq!(p, dir.join("zoomstack.gpkg"));
    assert!(safe_unpack_path(&dir, "../escape.gpkg").is_none());
    assert!(safe_unpack_path(&dir, "/abs/escape.gpkg").is_none());
    fs::remove_dir_all(dir).ok();
}
