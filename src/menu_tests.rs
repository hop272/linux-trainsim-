//! Menu unit tests (included as the `tests` child module of menu.rs).
use super::actions::{apply_activity, cycle_activity, cycle_route, cycle_train};
use super::combo::{COMBO_ROWS, ComboField, ComboState, ComboValue, apply_combo_pick};
#[allow(unused_imports)]
use super::*;
use crate::{
    route::{ActivityInfo, RouteCatalog, RouteInfo, RouteSource},
    settings::{
        SHARPEN_AMOUNT_DEFAULT, SHARPEN_AMOUNT_MAX, SHARPEN_AMOUNT_MIN, SHARPEN_AMOUNT_STEP,
        Settings, Weather,
    },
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
            is_zip: false,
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
        source: RouteSource::Builtin(crate::route::ROUTE_RON),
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
    assert_eq!(
        trains.trains[settings.selected_train].name,
        "InterCity 125 HST"
    );
    cycle_activity(&mut settings, &routes, &trains, 1);
    assert_eq!(settings.selected_activity, 0);
    settings.selected_activity = 9;
    apply_activity(&mut settings, &routes, &trains);
    assert_eq!(settings.selected_activity, 0);
}

#[test]
fn combo_lists_every_choice_and_loading_state() {
    let routes = RouteCatalog::builtin();
    let trains = TrainCatalog::builtin();
    let mut settings = Settings::default();
    let mut combos = ComboState::default();
    combos.sync(&settings, &routes, &trains);

    assert_eq!(combos.items(ComboField::Route).len(), routes.routes.len());
    assert_eq!(combos.items(ComboField::Activity)[0].label, "Explore Route");
    assert_eq!(combos.items(ComboField::Train).len(), trains.trains.len());
    let starts: Vec<&str> = combos
        .items(ComboField::Start)
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    assert!(starts.contains(&"Cedar Vale"), "starts: {starts:?}");
    assert!(starts.contains(&"Cedar Terminus"));
    // Heading to lists the stations that can be reached from the start.
    assert!(!combos.items(ComboField::Heading).is_empty());
    assert!(
        combos
            .items(ComboField::Heading)
            .iter()
            .any(|c| c.label == "Cedar Terminus")
    );
    let first_start = combos.items(ComboField::Start)[0].value.clone();
    assert!(matches!(first_start, ComboValue::Start(_)));
    // At the default start (start of line) the label is the plain fraction;
    // after picking a station fraction the station name is shown.
    if let ComboValue::Start(fraction) = first_start {
        settings.explore_start = fraction;
        assert_eq!(combos.start_label(&settings).as_deref(), Some("Cedar Vale"));
        settings.explore_start = 0.0;
    }

    // While a route loads, dependent lists hold no items and show <loading>.
    combos.begin_route_load();
    assert!(combos.is_loading(ComboField::Activity));
    assert!(combos.is_loading(ComboField::Start));
    assert!(combos.items(ComboField::Activity).is_empty());
    combos.open(ComboField::Activity, &settings);
    assert_eq!(combos.open, None, "loading field cannot open");
    combos.sync(&settings, &routes, &trains);
    assert!(!combos.is_loading(ComboField::Activity));
    assert!(!combos.items(ComboField::Activity).is_empty());
}

#[test]
fn combo_opens_moves_picks_and_closes() {
    let mut routes = RouteCatalog::builtin();
    routes.routes.push(RouteInfo {
        name: "Test route".to_string(),
        description: String::new(),
        source: RouteSource::Builtin(crate::route::ROUTE_RON),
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
    let mut combos = ComboState::default();
    combos.sync(&settings, &routes, &trains);

    // Open the train list, move down and pick.
    combos.open(ComboField::Train, &settings);
    assert_eq!(combos.open, Some(ComboField::Train));
    assert_eq!(combos.focused, Some(ComboField::Train));
    combos.move_selection(1);
    assert_eq!(combos.selected, 1);
    combos.move_selection(-100);
    assert_eq!(combos.selected, 0);
    combos.move_selection(100);
    assert_eq!(combos.selected, trains.trains.len() - 1);
    combos.move_selection(-1);
    let picked = combos.selected;
    assert!(apply_combo_pick(
        &mut combos,
        picked,
        &mut settings,
        &routes,
        &trains
    ));
    assert_eq!(settings.selected_train, picked);
    assert_eq!(combos.open, None);
    assert_eq!(combos.focused, None);

    // Escape closes the list and keeps focus on the field.
    combos.open(ComboField::Start, &settings);
    combos.close();
    assert_eq!(combos.open, None);
    assert_eq!(combos.focused, Some(ComboField::Start));

    // Route pick resets the activity and reloads its activity list.
    let route_index = routes.routes.len() - 1;
    combos.open(ComboField::Route, &settings);
    let route_row = combos
        .items(ComboField::Route)
        .iter()
        .position(|c| c.value == ComboValue::Route(route_index))
        .unwrap();
    combos.selected = route_row;
    assert!(apply_combo_pick(
        &mut combos,
        route_row,
        &mut settings,
        &routes,
        &trains
    ));
    assert_eq!(settings.selected_route, route_index);
    assert_eq!(settings.selected_activity, 0);
    let activities: Vec<&str> = combos
        .items(ComboField::Activity)
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    assert_eq!(activities, vec!["Explore Route", "1. Test Run"]);

    // Activity pick applies its time, weather and consist.
    combos.open(ComboField::Activity, &settings);
    let activity_row = combos
        .items(ComboField::Activity)
        .iter()
        .position(|c| c.label == "1. Test Run")
        .unwrap();
    combos.selected = activity_row;
    assert!(apply_combo_pick(
        &mut combos,
        activity_row,
        &mut settings,
        &routes,
        &trains
    ));
    assert_eq!(settings.selected_activity, activity_row);
    assert!((settings.time_of_day - 6.5).abs() < 0.01);
    assert_eq!(settings.weather, Weather::Rain);
    // The station lists are rebuilt for the new activity start point.
    assert!(!combos.items(ComboField::Start).is_empty());
    assert!(!combos.items(ComboField::Heading).is_empty());

    // Start station pick sets the start fraction.
    combos.open(ComboField::Start, &settings);
    let start_row = combos
        .items(ComboField::Start)
        .iter()
        .position(|c| c.label == "Mill Halt")
        .unwrap();
    combos.selected = start_row;
    assert!(apply_combo_pick(
        &mut combos,
        start_row,
        &mut settings,
        &routes,
        &trains
    ));
    assert!(settings.explore_start > 0.0 && settings.explore_start < 1.0);
    assert_eq!(combos.start_label(&settings).as_deref(), Some("Mill Halt"));

    // Heading station pick sets the direction for the destination.
    combos.open(ComboField::Heading, &settings);
    let (heading_row, reverse) = combos
        .items(ComboField::Heading)
        .iter()
        .enumerate()
        .find_map(|(index, c)| match c.value {
            ComboValue::Heading { reverse, .. } => Some((index, reverse)),
            _ => None,
        })
        .unwrap();
    combos.selected = heading_row;
    assert!(apply_combo_pick(
        &mut combos,
        heading_row,
        &mut settings,
        &routes,
        &trains
    ));
    assert_eq!(settings.explore_reverse, reverse);
    // Picking a row out of range does nothing.
    combos.open(ComboField::Train, &settings);
    assert!(!apply_combo_pick(
        &mut combos,
        9999,
        &mut settings,
        &routes,
        &trains
    ));
}

#[test]
fn combo_scrolls_long_lists_and_type_search_jumps() {
    let routes = RouteCatalog::builtin();
    let trains = TrainCatalog::builtin();
    let settings = Settings::default();
    let mut combos = ComboState::default();
    let labels: Vec<String> = (0..30).map(|i| format!("Consist {i:02}")).collect();
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    combos.set_test_items(ComboField::Train, &refs);
    combos.sync(&settings, &routes, &trains);
    // sync rebuilds Train from the catalog, so set the long list again.
    combos.set_test_items(ComboField::Train, &refs);

    combos.open(ComboField::Train, &settings);
    assert_eq!(combos.selected, 0);
    assert_eq!(combos.scroll, 0);

    // Moving down scrolls the window so the highlight stays visible.
    combos.move_selection(COMBO_ROWS as i32);
    assert_eq!(combos.selected, COMBO_ROWS);
    assert_eq!(combos.scroll, 1);
    combos.move_selection(21);
    assert_eq!(combos.selected, 29);
    assert_eq!(combos.scroll, 30 - COMBO_ROWS);
    // Moving back up scrolls the window back.
    combos.move_selection(-29);
    assert_eq!((combos.selected, combos.scroll), (0, 0));

    // Wheel scroll changes only the offset and stays in range.
    combos.scroll_by(5);
    assert_eq!((combos.selected, combos.scroll), (0, 5));
    combos.scroll_by(100);
    assert_eq!(combos.scroll, 30 - COMBO_ROWS);
    combos.scroll_by(-100);
    assert_eq!(combos.scroll, 0);

    // Typing jumps to the first matching entry and scrolls it into view.
    combos.type_search("consist 25");
    assert_eq!(combos.selected, 25);
    assert_eq!(combos.scroll, 25 + 1 - COMBO_ROWS);
    // Reopen to clear the type buffer, then type another entry.
    combos.close();
    combos.open(ComboField::Train, &settings);
    combos.type_search("consist 03");
    assert_eq!(combos.selected, 3);
    assert_eq!(combos.scroll, 0);
    // A string that matches nothing leaves the highlight where it was.
    combos.type_search("zzz");
    assert_eq!(combos.selected, 3);
    combos.close();
    assert_eq!(combos.open, None);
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

#[test]
fn sharpen_controls_toggle_step_clamp_and_keep_other_settings() {
    let mut settings = Settings::default();
    settings.quality = crate::settings::Quality::High;
    settings.master_volume = 0.3;
    settings.mouse_sensitivity = 2.5;
    settings.selected_route = 2;
    settings.weather = Weather::Snow;
    settings.fsr = false;
    assert!(settings.sharpen);
    assert!((settings.sharpen_amount - SHARPEN_AMOUNT_DEFAULT).abs() < 1e-6);

    // Toggle only flips sharpen.
    settings.toggle_sharpen();
    assert!(!settings.sharpen);
    settings.toggle_sharpen();
    assert!(settings.sharpen);

    // Steps reach the old 0.15..0.25 range and stop at 0.0.
    settings.sharpen_amount = 0.0;
    for _ in 0..3 {
        settings.step_sharpen_amount(SHARPEN_AMOUNT_STEP);
    }
    assert!((settings.sharpen_amount - 0.15).abs() < 1e-5);
    for _ in 0..20 {
        settings.step_sharpen_amount(SHARPEN_AMOUNT_STEP);
    }
    assert!((settings.sharpen_amount - SHARPEN_AMOUNT_MAX).abs() < 1e-6);
    for _ in 0..5 {
        settings.step_sharpen_amount(SHARPEN_AMOUNT_STEP);
    }
    assert!((settings.sharpen_amount - SHARPEN_AMOUNT_MAX).abs() < 1e-6);
    for _ in 0..50 {
        settings.step_sharpen_amount(-SHARPEN_AMOUNT_STEP);
    }
    assert!((settings.sharpen_amount - SHARPEN_AMOUNT_MIN).abs() < 1e-6);

    // A direct out-of-range step also clamps.
    settings.sharpen_amount = 0.5;
    settings.step_sharpen_amount(9.0);
    assert_eq!(settings.sharpen_amount, SHARPEN_AMOUNT_MAX);
    settings.step_sharpen_amount(-9.0);
    assert_eq!(settings.sharpen_amount, SHARPEN_AMOUNT_MIN);

    // Toggling and stepping leave every other setting alone.
    settings.step_sharpen_amount(0.5);
    settings.toggle_sharpen();
    assert_eq!(settings.quality, crate::settings::Quality::High);
    assert!((settings.master_volume - 0.3).abs() < 1e-6);
    assert!((settings.mouse_sensitivity - 2.5).abs() < 1e-6);
    assert_eq!(settings.selected_route, 2);
    assert_eq!(settings.weather, Weather::Snow);
    assert!(!settings.fsr);
    assert!(!settings.sharpen);
}

#[test]
fn sharpen_settings_round_trip_and_old_files_load() {
    let mut settings = Settings::default();
    settings.sharpen = false;
    settings.sharpen_amount = 0.25;
    let text = ron::ser::to_string_pretty(&settings, ron::ser::PrettyConfig::default()).unwrap();
    let back: Settings = ron::from_str(&text).unwrap();
    assert!(!back.sharpen);
    assert!((back.sharpen_amount - 0.25).abs() < 1e-6);

    // An old settings file without the sharpen fields uses the defaults and
    // keeps the other fields from the file.
    let old = "(quality: Low, fsr: true, master_volume: 0.4, weather: Fog)";
    let parsed: Settings = ron::from_str(old).unwrap();
    assert_eq!(parsed.quality, crate::settings::Quality::Low);
    assert!(parsed.fsr);
    assert!((parsed.master_volume - 0.4).abs() < 1e-6);
    assert_eq!(parsed.weather, Weather::Fog);
    assert!(parsed.sharpen);
    assert!((parsed.sharpen_amount - SHARPEN_AMOUNT_DEFAULT).abs() < 1e-6);
}
