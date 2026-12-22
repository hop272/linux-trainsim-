//! Menu unit tests (included as the `tests` child module of menu.rs).
use super::actions::{apply_activity, cycle_activity, cycle_route, cycle_train};
#[allow(unused_imports)]
use super::*;
use crate::{
    route::{ActivityInfo, RouteCatalog, RouteInfo, RouteSource},
    settings::{Settings, Weather},
    trains::TrainCatalog,
};
use std::path::PathBuf;

#[test]
fn menu_cycles_stay_in_range() {
    let routes = RouteCatalog::builtin();
    let trains = TrainCatalog::builtin();
    let mut settings = Settings::default();
    cycle_route(&mut settings, &routes, -1);
    assert_eq!(settings.selected_route, routes.routes.len() - 1);
    cycle_route(&mut settings, &routes, 1);
    assert_eq!(settings.selected_route, 0);
    cycle_train(&mut settings, &trains, 1);
    assert_eq!(settings.selected_train, 1 % trains.trains.len());
}

#[test]
fn folder_browser_lists_only_sorted_subfolders_with_parent_first() {
    let dir = std::env::temp_dir().join(format!("lts_browser_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("zeta")).unwrap();
    std::fs::create_dir_all(dir.join("Alpha")).unwrap();
    std::fs::create_dir_all(dir.join(".hidden")).unwrap();
    std::fs::write(dir.join("note.txt"), "x").unwrap();
    std::fs::write(dir.join("route.trk"), "x").unwrap();
    let entries = list_dir(&dir).unwrap();
    assert!(entries[0].is_parent);
    assert_eq!(entries[1].name, "Alpha");
    assert_eq!(entries[2].name, "zeta");
    assert_eq!(entries.len(), 3);
    assert!(
        !entries
            .iter()
            .any(|e| e.name == ".hidden" || e.name == "note.txt")
    );
    // Selecting the folder marks it as a route folder.
    assert!(dir_has_trk(&dir));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn folder_browser_moves_selection_and_keeps_it_visible() {
    let mut browser = FolderBrowser::default();
    browser.entries = (0..30)
        .map(|i| BrowseEntry {
            name: format!("dir{i}"),
            path: PathBuf::from(format!("/dir{i}")),
            is_parent: false,
            has_trk: false,
            has_routes: false,
        })
        .collect();
    browser.go_up(); // "/" has no parent: resets selection
    assert_eq!(browser.selected, 0);
    browser.move_selection(20);
    assert_eq!(browser.selected, 20);
    assert!(browser.scroll <= browser.selected);
    assert!(browser.selected < browser.scroll + BROWSER_ROWS);
    browser.move_selection(-100);
    assert_eq!((browser.selected, browser.scroll), (0, 0));
    browser.move_selection(100);
    assert_eq!(browser.selected, 29);
    assert_eq!(browser.scroll, 20);
    browser.move_selection(5);
    assert_eq!(browser.selected, 29);
}

#[test]
fn list_window_keeps_selection_visible() {
    assert_eq!(list_window_start(0, 3, 5), 0);
    assert_eq!(list_window_start(0, 12, 5), 0);
    assert_eq!(list_window_start(6, 12, 5), 4);
    assert_eq!(list_window_start(11, 12, 5), 7);
}

#[test]
fn report_text_wraps_and_scroll_is_clamped() {
    let long = format!("start {} end", "word ".repeat(60));
    let wrapped = wrap_report_text(&long, 40);
    assert!(wrapped.len() > 2);
    assert!(wrapped.iter().all(|l| l.chars().count() <= 40));
    let empty = wrap_report_text("", REPORT_WRAP);
    assert_eq!(empty.len(), 1);
    assert_eq!(report_max_start(5, REPORT_ROWS), 0);
    assert_eq!(report_max_start(100, REPORT_ROWS), 76);
}

#[test]
fn activity_cycles_between_explore_and_route_activities() {
    let mut routes = RouteCatalog::builtin();
    routes.routes.push(RouteInfo {
        name: "Test route".to_string(),
        description: String::new(),
        source: RouteSource::Builtin(""),
        activities: vec![ActivityInfo {
            name: "1. Test Run".to_string(),
            description: "Desc".to_string(),
            start_hours: 6.5,
            weather_index: 3,
            consist_name: Some("InterCity 125 HST".to_string()),
        }],
    });
    let trains = TrainCatalog::builtin();
    let mut settings = Settings::default();
    settings.selected_route = routes.routes.len() - 1;
    assert_eq!(settings.selected_activity, 0);
    cycle_activity(&mut settings, &routes, &trains, 1);
    assert_eq!(settings.selected_activity, 1);
    assert!((settings.time_of_day - 6.5).abs() < 0.01);
    assert_eq!(settings.weather, Weather::Rain);
    assert_eq!(trains.trains[settings.selected_train].name, "InterCity 125 HST");
    cycle_activity(&mut settings, &routes, &trains, 1);
    assert_eq!(settings.selected_activity, 0);
    settings.selected_activity = 9;
    apply_activity(&mut settings, &routes, &trains);
    assert_eq!(settings.selected_activity, 0);
}

#[test]
fn key_list_uses_the_real_bindings() {
    // Each of these is handled in camera.rs, main.rs, environment.rs,
    // signals.rs, audio.rs, menu_actions.rs or menu_pause.rs.
    for needle in [
        "W / Up",
        "A / Left",
        "R .....................",
        "Space",
        "X .....................",
        "G .....................",
        "F7 / F8",
        "Y .....................",
        "1 .....................",
        "6 .....................",
        "C .....................",
        "B .....................",
        "T .....................",
        "F6",
        "F1",
        "F10",
        "Backspace",
        "F12",
        "F2 or Tab",
        "F9",
        "F5",
    ] {
        assert!(CONTROLS_TEXT.contains(needle), "missing key help: {needle}");
    }
    assert!(!CONTROLS_TEXT.contains("F4: save"));
}
