//! Main menu, settings screen, OpenRails folder browser and pause menu.
//! Mouse and keyboard both work. Every screen is laid out to fit a
//! 1280x720 window (the game's logical size): 720, 1080 and 1440 tall
//! displays all show the same layout without cutting anything off.

use bevy::{
    app::AppExit,
    ecs::system::SystemParam,
    input::{keyboard::KeyboardInput, mouse::MouseWheel},
    picking::hover::Hovered,
    ui::Pressed,
    ui_widgets::Activate,
};
use std::path::Path;

use crate::{
    camera::CameraRig,
    drive::{self, DriveMode},
    route::{RouteCatalog, RouteSource, TrackPath},
    save::{self, PendingLoad, SaveData, SaveNotice, SaveSlotState, SessionClock},
    settings::{
        AppState, Paused, Settings, format_clock_speed, format_time_of_day, format_visibility,
    },
    train::TrainState,
    trains::TrainCatalog,
};

use super::*;

// --- Labels -----------------------------------------------------------------

pub fn update_menu_labels(
    settings: Res<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    scan: Res<OpenRailsScan>,
    slot: Res<SaveSlotState>,
    notice: Res<SaveNotice>,
    browser: Res<FolderBrowser>,
    combos: Res<combo::ComboState>,
    mut report: ResMut<ReportPage>,
    os_download: Res<crate::openworld::os::OsDownload>,
    nwr_notice: Res<NwrImportNotice>,
    conditions: Option<Res<crate::openworld::conditions::OwConditions>>,
    ow_weather: Option<Res<crate::openworld::weather::OwWeather>>,
    kind: Option<Res<crate::openworld::SessionKind>>,
    mut labels: Query<(&mut Text, &mut TextColor, &MenuLabel)>,
) {
    let ow_playing = kind.as_deref() == Some(&crate::openworld::SessionKind::OpenWorld);
    let openrails_routes = routes
        .routes
        .iter()
        .filter(|r| matches!(r.source, RouteSource::OpenRails(_)))
        .count();
    let openrails_trains = trains
        .trains
        .iter()
        .filter(|t| t.name.contains("(OpenRails)"))
        .count();

    // Clamp the report window to the wrapped display lines.
    let wrapped = wrap_report_text(&crate::content::text(), REPORT_WRAP);
    let wrapped_total = wrapped.len();
    let max_start = report_max_start(wrapped_total, REPORT_ROWS);
    if report.start_line > max_start {
        report.start_line = max_start;
    }

    let route = routes.routes.get(settings.selected_route);
    let activity = if settings.selected_activity == 0 {
        None
    } else {
        route.and_then(|r| r.activities.get(settings.selected_activity - 1))
    };
    let train = trains.trains.get(settings.selected_train);
    let clean_name = |name: &str| name.replace(" (OpenRails)", "").trim().to_string();

    for (mut text, mut color, label) in &mut labels {
        match label {
            MenuLabel::RouteName => {
                if combos.is_loading(combo::ComboField::Route) {
                    text.0 = "<loading>".to_string();
                } else if let Some(route) = route {
                    text.0 = route.name.clone();
                }
            }
            MenuLabel::RouteDesc => {
                if let Some(route) = route {
                    let tag = if matches!(route.source, RouteSource::OpenRails(_)) {
                        "OpenRails route. "
                    } else {
                        ""
                    };
                    text.0 = format!("{tag}{}", route.description);
                }
            }
            MenuLabel::TrainName => {
                if let Some(train) = train {
                    text.0 = clean_name(&train.name);
                }
            }
            MenuLabel::TrainDesc => {
                if let Some(train) = train {
                    text.0 = train.description.clone();
                }
            }
            MenuLabel::ActivityName => {
                text.0 = if combos.is_loading(combo::ComboField::Activity) {
                    "<loading>".to_string()
                } else {
                    match activity {
                        Some(activity) => activity.name.clone(),
                        None => "Explore Route".to_string(),
                    }
                };
            }
            MenuLabel::DetailsRouteTitle => {
                text.0 = match route {
                    Some(route) => format!("Route: {}", route.name),
                    None => "Route: (none)".to_string(),
                };
            }
            MenuLabel::DetailsRouteDesc => {
                text.0 = route.map(|r| r.description.clone()).unwrap_or_default();
            }
            MenuLabel::DetailsActivityTitle => {
                text.0 = match activity {
                    Some(activity) => format!("Activity: {}", activity.name),
                    None => "Activity: Explore Route".to_string(),
                };
            }
            MenuLabel::DetailsActivityDesc => {
                text.0 = match activity {
                    Some(activity) if !activity.description.trim().is_empty() => {
                        activity.description.clone()
                    }
                    Some(_) => "No description in the activity file.".to_string(),
                    None => "Free drive. Pick a start point and direction. No schedule is forced."
                        .to_string(),
                };
            }
            MenuLabel::DetailsTrainTitle => {
                text.0 = match train {
                    Some(train) => format!("Locomotive / consist: {}", clean_name(&train.name)),
                    None => "Locomotive / consist: (none)".to_string(),
                };
            }
            MenuLabel::DetailsTrainDesc => {
                text.0 = train.map(|t| t.description.clone()).unwrap_or_default();
            }
            MenuLabel::DetailsTrainSpecs => {
                text.0 = match train {
                    Some(train) => format!(
                        "Number: {}\nVehicles: {}   Length: {:.0} m   Max. speed: {:.0} km/h",
                        train.spec.number,
                        train.spec.vehicles.len(),
                        train.spec.consist_length_m(),
                        train.spec.max_speed_kmh
                    ),
                    None => String::new(),
                };
            }
            MenuLabel::DetailsPath => {
                let start = combos
                    .start_label(&settings)
                    .unwrap_or_else(|| drive::start_label(settings.explore_start));
                let heading = combos.heading_label(&settings).unwrap_or_else(|| {
                    if settings.explore_reverse {
                        "Reverse".to_string()
                    } else {
                        "Forward".to_string()
                    }
                });
                text.0 = format!("Starting at: {start}\nHeading to: {heading}");
            }
            MenuLabel::DetailsContent => {
                text.0 = match route {
                    Some(route) => match &route.source {
                        RouteSource::OpenRails(_) => "Content: OpenRails route".to_string(),
                        RouteSource::Builtin(_) => "Content: Built-in route".to_string(),
                    },
                    None => String::new(),
                };
            }
            MenuLabel::ModeName => text.0 = settings.drive_mode.label().to_string(),
            MenuLabel::ModeDesc => {
                text.0 = match settings.drive_mode {
                    DriveMode::Explore => {
                        "Free drive on any route: pick a start point and direction. No timetable and no forced speed limit, unless you switch the assist on.".to_string()
                    }
                    DriveMode::Timetable => {
                        "Timetable mode is a stub for now: no timetable is loaded and nothing forces a schedule. Start point and direction are ignored.".to_string()
                    }
                };
            }
            MenuLabel::StartPoint => {
                if combos.is_loading(combo::ComboField::Start) {
                    text.0 = "<loading>".to_string();
                } else if let Some(station) = combos.start_label(&settings) {
                    text.0 = station;
                } else {
                    let pct = settings.explore_start * 100.0;
                    text.0 = format!(
                        "{} ({:.0}%)",
                        drive::start_label(settings.explore_start),
                        pct
                    );
                }
            }
            MenuLabel::Direction => {
                if combos.is_loading(combo::ComboField::Heading) {
                    text.0 = "<loading>".to_string();
                } else if let Some(station) = combos.heading_label(&settings) {
                    text.0 = station;
                } else if settings.explore_reverse {
                    text.0 = "Reverse".to_string();
                } else {
                    text.0 = "Forward".to_string();
                }
            }
            MenuLabel::Quality => text.0 = settings.quality.label().to_string(),
            MenuLabel::Fsr => {
                text.0 = if settings.fsr {
                    format!("On ({:.1}x)", settings.quality.fsr_render_scale())
                } else {
                    "Off".to_string()
                };
            }
            MenuLabel::Sharpen => {
                text.0 = if settings.sharpen {
                    "On".to_string()
                } else {
                    "Off".to_string()
                };
            }
            MenuLabel::SharpenAmount => {
                text.0 = format!("{:.2}", settings.sharpen_amount);
            }
            MenuLabel::Volume => {
                text.0 = format!("{:.0}%", settings.master_volume * 100.0);
            }
            MenuLabel::Sensitivity => text.0 = format!("{:.2}x", settings.mouse_sensitivity),
            MenuLabel::SpeedUnit => text.0 = settings.speed_unit.label().to_string(),
            MenuLabel::Enforce => {
                text.0 = if settings.enforce_speed_limit {
                    "On".to_string()
                } else {
                    "Off (warn)".to_string()
                };
            }
            MenuLabel::Aws => {
                text.0 = if settings.aws_enabled {
                    "On".to_string()
                } else {
                    "Off".to_string()
                };
            }
            MenuLabel::OwUseOsm => {
                text.0 = if settings.use_osm_openworld {
                    "On".to_string()
                } else {
                    "Off (NWR + OS + DEM only)".to_string()
                };
            }
            MenuLabel::TimeOfDay => {
                text.0 = format_time_of_day(settings.time_of_day);
            }
            MenuLabel::Weather => text.0 = settings.weather.label().to_string(),
            MenuLabel::OwTimeMode => text.0 = settings.ow_time_choice_label(),
            MenuLabel::OwTimeHour => text.0 = format_time_of_day(settings.ow_fixed_hour),
            MenuLabel::OwTimeStart => text.0 = format_time_of_day(settings.ow_start_hour),
            MenuLabel::OwTimeSpeed => text.0 = format_clock_speed(settings.ow_time_speed),
            MenuLabel::OwTimeNow => {
                text.0 = match (ow_playing, conditions.as_ref()) {
                    (true, Some(cond)) => format!(
                        "{} - now {}",
                        cond.time_label,
                        format_time_of_day(cond.time.local_time())
                    ),
                    _ => format!("Choice: {}", settings.ow_time_choice_label()),
                };
            }
            MenuLabel::OwWeatherMode => text.0 = settings.ow_weather_choice_label(),
            MenuLabel::OwWeatherWind => text.0 = format!("{:.0} m/s", settings.ow_wind_ms),
            MenuLabel::OwWeatherVisibility => text.0 = format_visibility(settings.ow_visibility_m),
            MenuLabel::OwWeatherNow => {
                text.0 = match (ow_playing, ow_weather.as_ref()) {
                    (true, Some(w)) => w.status.clone(),
                    _ => format!("Choice: {}", settings.ow_weather_choice_label()),
                };
            }
            MenuLabel::OsStatus => {
                text.0 = os_download.status_text();
            }
            MenuLabel::NwrStatus => {
                let status = crate::openworld::nwr::nwr_status_text_in(
                    &crate::openworld::nwr::nwr_data_dir(),
                );
                if nwr_notice.message.is_empty() {
                    text.0 = status;
                    color.0 = TEXT_DIM;
                } else {
                    text.0 = format!(
                        "{}
{status}",
                        nwr_notice.message
                    );
                    color.0 = if nwr_notice.error { TEXT_ERROR } else { ACCENT };
                }
            }
            MenuLabel::OpenRails => {
                let folder = settings.openrails_folder.trim();
                let mut line = if folder.is_empty() {
                    "No folder set yet. Click Browse... to pick one.".to_string()
                } else {
                    format!(
                        "Using folder: {folder}  ({openrails_routes} route(s), {openrails_trains} train(s) loaded)"
                    )
                };
                if !scan.0.is_empty() {
                    line.push_str("  |  ");
                    line.push_str(&scan.0);
                }
                text.0 = line;
            }
            MenuLabel::FolderInput => {
                let folder = settings.openrails_folder.trim();
                text.0 = if folder.is_empty() {
                    "Folder: not set".to_string()
                } else {
                    format!("Folder: {folder}")
                };
            }
            MenuLabel::BrowserPath => {
                text.0 = format!("Folder: {}", browser.dir.display());
            }
            MenuLabel::BrowserMessage => {
                if browser.mode == BrowserMode::NwrZip {
                    let (line, bad) = if !browser.error.is_empty() {
                        (format!("ERROR: {}", browser.error), true)
                    } else if !browser.message.is_empty() {
                        (browser.message.clone(), true)
                    } else {
                        (
                            "Pick the Track Model zip you downloaded (only .zip files are shown)."
                                .to_string(),
                            false,
                        )
                    };
                    text.0 = line;
                    color.0 = if bad { TEXT_ERROR } else { ACCENT };
                    continue;
                }
                let counts = format!(
                    "OpenRails loaded: {openrails_routes} route(s), {openrails_trains} train(s)"
                );
                let (line, bad) = if !browser.error.is_empty() {
                    (format!("ERROR: {}  |  {counts}", browser.error), true)
                } else if !browser.message.is_empty() {
                    let bad = browser.message.starts_with("No ")
                        || browser.message.starts_with("Folder not found")
                        || browser.message.starts_with("ERROR");
                    (format!("{}  |  {counts}", browser.message), bad)
                } else {
                    (
                        format!(
                            "Open a folder, then click 'Use this folder' to load its routes and trains.  |  {counts}"
                        ),
                        false,
                    )
                };
                text.0 = line;
                color.0 = if bad { TEXT_ERROR } else { ACCENT };
            }
            MenuLabel::ReportText => {
                let start = report.start_line.min(wrapped.len().saturating_sub(1));
                let end = (start + REPORT_ROWS).min(wrapped.len());
                text.0 = wrapped[start..end].join("\n");
            }
            MenuLabel::ReportStatus => {
                let start = report.start_line.min(wrapped.len().saturating_sub(1));
                let end = (start + REPORT_ROWS).min(wrapped.len());
                text.0 = format!("Lines {}..{} of {}", start + 1, end, wrapped.len());
            }
            MenuLabel::ResumeInfo => {
                text.0 = match (&slot.summary, &slot.error) {
                    (Some(summary), _) => format!("Resume last save: {summary}"),
                    (None, Some(error)) => format!("Save slot: {error}"),
                    _ => "No saved session yet.".to_string(),
                };
            }
            MenuLabel::SaveNoticeLabel => {
                text.0 = notice.0.clone();
            }
        }
    }
}

// --- Actions ----------------------------------------------------------------

/// Load the save file and prepare an automatic route rebuild and resume.
/// Used by F9 in the main menu, the pause menu and while driving. The route
/// is found again by its saved name (fallback index), so the player never
/// has to rebuild the route by hand.
pub(crate) fn load_saved_session(
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
    pending: &mut PendingLoad,
    slot: &mut SaveSlotState,
) -> Result<(), String> {
    let data = save::read_save()?;
    let route_index = routes
        .routes
        .iter()
        .position(|r| r.name == data.route_name)
        .or_else(|| (data.route_index < routes.routes.len()).then_some(data.route_index))
        .ok_or_else(|| {
            format!(
                "Saved route '{}' is not in the route list.",
                data.route_name
            )
        })?;
    let train_index = trains
        .trains
        .iter()
        .position(|t| t.name == data.train_name)
        .or_else(|| (data.train_index < trains.trains.len()).then_some(data.train_index))
        .ok_or_else(|| {
            format!(
                "Saved train '{}' is not in the train list.",
                data.train_name
            )
        })?;
    settings.selected_route = route_index;
    settings.selected_train = train_index;
    data.apply_settings(settings);
    info!("Resuming saved session: {}", data.summary());
    *pending = PendingLoad(Some(data));
    slot.refresh();
    Ok(())
}

pub(super) fn cycle_route(settings: &mut Settings, routes: &RouteCatalog, step: i32) {
    if routes.routes.is_empty() {
        return;
    }
    let count = routes.routes.len() as i32;
    settings.selected_route = (settings.selected_route as i32 + step).rem_euclid(count) as usize;
}

pub(super) fn cycle_train(settings: &mut Settings, trains: &TrainCatalog, step: i32) {
    if trains.trains.is_empty() {
        return;
    }
    let count = trains.trains.len() as i32;
    settings.selected_train = (settings.selected_train as i32 + step).rem_euclid(count) as usize;
}

/// Pick the next activity for the selected route. 0 is Explore Route, then
/// the route's activities in file name order.
pub(super) fn cycle_activity(
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
    step: i32,
) {
    let Some(route) = routes.routes.get(settings.selected_route) else {
        return;
    };
    let total = 1 + route.activities.len() as i32;
    settings.selected_activity =
        ((settings.selected_activity as i32 + step).rem_euclid(total)) as usize;
    apply_activity(settings, routes, trains);
}

/// Apply the chosen activity's start time, weather and (when a matching
/// consist is in the catalog) its consist. Explore Route leaves them alone.
pub(crate) fn apply_activity(
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
) {
    let Some(route) = routes.routes.get(settings.selected_route) else {
        settings.selected_activity = 0;
        return;
    };
    if settings.selected_activity == 0 {
        return;
    }
    let Some(activity) = route.activities.get(settings.selected_activity - 1) else {
        settings.selected_activity = 0;
        return;
    };
    settings.time_of_day = activity.start_hours.rem_euclid(24.0);
    settings.weather = activity.weather();
    settings.explore_start = 0.0;
    settings.explore_reverse = false;
    if let Some(name) = activity.consist_name.as_deref() {
        let wanted = name.trim().to_ascii_lowercase();
        let clean = |n: &str| n.replace(" (OpenRails)", "").trim().to_ascii_lowercase();
        if let Some(index) = trains.trains.iter().position(|t| {
            let have = clean(&t.name);
            have == wanted || have.contains(&wanted)
        }) {
            settings.selected_train = index;
        }
    }
}

/// Session resources needed by the resume and save actions. Bundled so the
/// menu systems stay under Bevy's parameter limit.
#[derive(SystemParam)]
pub struct SessionRefs<'w> {
    pending: ResMut<'w, PendingLoad>,
    slot: ResMut<'w, SaveSlotState>,
    notice: ResMut<'w, SaveNotice>,
    track: Res<'w, TrackPath>,
    state: Res<'w, TrainState>,
    rig: Res<'w, CameraRig>,
    clock: Res<'w, SessionClock>,
    os: Res<'w, crate::openworld::os::OsDownload>,
    nwr_notice: ResMut<'w, NwrImportNotice>,
}

/// Everything a menu action may read or change.
pub(super) struct ActionCtx<'a> {
    settings: &'a mut Settings,
    routes: &'a mut RouteCatalog,
    trains: &'a mut TrainCatalog,
    browser: &'a mut FolderBrowser,
    combos: &'a mut combo::ComboState,
    report: &'a mut ReportPage,
    scan: &'a mut OpenRailsScan,
    screen: &'a mut MenuScreen,
    dirty: &'a mut MenuDirty,
    paused: &'a mut Paused,
    next: &'a mut NextState<AppState>,
    pending: &'a mut PendingLoad,
    slot: &'a mut SaveSlotState,
    notice: &'a mut SaveNotice,
    track: &'a TrackPath,
    state: &'a TrainState,
    rig: &'a CameraRig,
    clock: &'a SessionClock,
    os: &'a crate::openworld::os::OsDownload,
    nwr_notice: &'a mut NwrImportNotice,
    quit: bool,
}

/// Label text is shown on the main menu, in Settings and in the pause menu.
pub fn labels_visible(state: Res<State<AppState>>) -> bool {
    matches!(state.get(), AppState::Menu | AppState::Playing)
}

/// Save the running session to the save file and report the result.
pub(super) fn save_session(
    settings: &Settings,
    track: &TrackPath,
    state: &TrainState,
    rig: &CameraRig,
    clock: &SessionClock,
    notice: &mut SaveNotice,
    slot: &mut SaveSlotState,
) {
    let data = SaveData::capture(settings, track, state, rig, clock.elapsed_s);
    match save::write_save(&data) {
        Ok(()) => {
            notice.0 = format!("Session saved: {}", data.summary());
            info!("Session saved to {}", save::save_path().display());
            slot.refresh();
        }
        Err(error) => {
            notice.0 = format!("Save failed: {error}");
            warn!("Save failed: {error}");
        }
    }
}

/// Copy the chosen Track Model zip into `localdata/nwr`, then go back to
/// Options so the Network Rail Track Model row shows the result.
fn import_nwr_zip_into_options(
    source: &Path,
    browser: &mut FolderBrowser,
    nwr_notice: &mut NwrImportNotice,
    screen: &mut MenuScreen,
) {
    let dir = crate::openworld::nwr::nwr_data_dir();
    match crate::openworld::nwr::import_track_model_zip(source, &dir) {
        Ok(done) => {
            let name = done
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Track Model zip");
            let replaced = if done.removed.is_empty() {
                String::new()
            } else {
                format!(" Replaced {} older zip(s).", done.removed.len())
            };
            nwr_notice.message = format!("Imported {name} into {}.{replaced}", dir.display());
            nwr_notice.error = false;
            info!(
                "Network Rail Track Model: imported {} into {} ({} older zip(s) replaced)",
                done.path.display(),
                dir.display(),
                done.removed.len()
            );
        }
        Err(error) => {
            warn!("Network Rail Track Model: import failed: {error}");
            nwr_notice.message = error;
            nwr_notice.error = true;
        }
    }
    browser.mode = BrowserMode::Folders;
    browser.message.clear();
    browser.error.clear();
    *screen = MenuScreen::Settings;
}

pub(super) fn rescan_folder(
    settings: &mut Settings,
    routes: &mut RouteCatalog,
    trains: &mut TrainCatalog,
    scan: &mut OpenRailsScan,
) -> String {
    let folder = settings.openrails_folder.trim().to_string();
    if folder.is_empty() {
        scan.0 = "No OpenRails folder set: click Browse... and pick a folder".to_string();
        info!("OpenRails rescan: {}", scan.0);
        return scan.0.clone();
    }
    let path = Path::new(&folder);
    if !path.exists() {
        scan.0 = format!("Folder not found: {folder}");
        warn!("OpenRails rescan: {}", scan.0);
        return scan.0.clone();
    }
    let findings = crate::openrails::load_folder(path, routes, trains);
    ensure_route_train(settings, routes, trains);
    scan.0 = findings.message.clone();
    info!("OpenRails rescan: {}", scan.0);
    scan.0.clone()
}

/// When an OpenRails route is selected and the current train is a built-in
/// British train, pick the first real consist that suits the route instead.
pub(crate) fn ensure_route_train(
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
) {
    let Some(route) = routes.routes.get(settings.selected_route) else {
        return;
    };
    if !matches!(route.source, crate::route::RouteSource::OpenRails(_)) || trains.trains.is_empty()
    {
        return;
    }
    let current_is_builtin = trains
        .trains
        .get(settings.selected_train)
        .is_none_or(|train| train.spec.vehicles.iter().all(|v| v.shape.is_none()));
    if !current_is_builtin {
        return;
    }
    let hint = route
        .name
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    // A real freight consist: one locomotive plus about 40 wagons. A single
    // locomotive consist is only used when it is the only shape train.
    let score = |train: &crate::trains::TrainInfo| -> Option<usize> {
        let shaped = train
            .spec
            .vehicles
            .iter()
            .filter(|v| v.shape.is_some())
            .count();
        if shaped == 0 {
            return None;
        }
        let name = train.name.to_ascii_lowercase();
        let route_match = name.contains(&hint);
        let freight = name.contains("manifest") || name.contains("intermodal");
        let count = train.spec.vehicles.len();
        let wagon_pref = if count > 1 { count.abs_diff(41) } else { 1000 };
        Some((if route_match { 0 } else { 10000 }) + (if freight { 0 } else { 500 }) + wagon_pref)
    };
    let pick = trains
        .trains
        .iter()
        .enumerate()
        .filter_map(|(index, train)| score(train).map(|value| (value, index)))
        .min_by_key(|(value, index)| (*value, *index))
        .map(|(_, index)| index);
    if let Some(index) = pick {
        settings.selected_train = index;
        info!(
            "Route train selected automatically: {} (route {})",
            trains.trains[index].name, route.name
        );
    }
}

pub(super) fn apply_action(action: MenuAction, ctx: &mut ActionCtx) {
    let settings = &mut *ctx.settings;
    let routes = &mut *ctx.routes;
    let trains = &mut *ctx.trains;
    let browser = &mut *ctx.browser;
    let combos = &mut *ctx.combos;
    let report = &mut *ctx.report;
    let scan = &mut *ctx.scan;
    let screen = &mut *ctx.screen;
    let dirty = &mut *ctx.dirty;
    let paused = &mut *ctx.paused;
    let next = &mut *ctx.next;
    let nwr_notice = &mut *ctx.nwr_notice;
    match action {
        MenuAction::CycleRoute(step) => {
            cycle_route(settings, routes, step);
            settings.selected_activity = 0;
            ensure_route_train(settings, routes, trains);
            combos.begin_route_load();
        }
        MenuAction::SelectRoute(index) => {
            if index < routes.routes.len() {
                settings.selected_route = index;
            }
            settings.selected_activity = 0;
            ensure_route_train(settings, routes, trains);
            combos.begin_route_load();
        }
        MenuAction::OpenCombo(field) => {
            if combos.open == Some(field) {
                combos.close();
            } else {
                combos.open(field, settings);
            }
        }
        MenuAction::PickCombo(index) => {
            combo::apply_combo_pick(combos, index, settings, routes, trains);
        }
        MenuAction::CloseCombo => {
            // Escape closes the list but keeps keyboard focus on the field.
            combos.close();
        }
        MenuAction::DismissCombo => {
            combos.close();
            combos.focused = None;
        }
        MenuAction::CycleTrain(step) => cycle_train(settings, trains, step),
        MenuAction::SelectTrain(index) => {
            if index < trains.trains.len() {
                settings.selected_train = index;
            }
        }
        MenuAction::CycleActivity(step) => {
            cycle_activity(settings, routes, trains, step);
            combos.sync(settings, routes, trains);
        }
        MenuAction::CycleMode(step) => {
            settings.drive_mode = settings.drive_mode.next(step);
        }
        MenuAction::CycleStart(step) => {
            drive::cycle_start(settings, step);
            combos.sync(settings, routes, trains);
        }
        MenuAction::ToggleDirection => {
            settings.explore_reverse = !settings.explore_reverse;
            combos.sync(settings, routes, trains);
        }
        MenuAction::Screen(target) => {
            if target == MenuScreen::Browser {
                browser.open(&settings.openrails_folder);
                browser.message = scan.0.clone();
            }
            *screen = target;
        }
        MenuAction::CycleQuality(step) => settings.quality = settings.quality.next(step),
        MenuAction::ToggleFsr => settings.fsr = !settings.fsr,
        MenuAction::ToggleSharpen => settings.toggle_sharpen(),
        MenuAction::SharpenAmount(delta) => settings.step_sharpen_amount(delta),
        MenuAction::Volume(delta) => {
            settings.master_volume = (settings.master_volume + delta).clamp(0.0, 1.0);
        }
        MenuAction::Sensitivity(delta) => {
            settings.mouse_sensitivity = (settings.mouse_sensitivity + delta).clamp(0.2, 4.0);
        }
        MenuAction::CycleSpeedUnit(step) => {
            settings.speed_unit = settings.speed_unit.next(step);
        }
        MenuAction::ToggleEnforce => {
            settings.enforce_speed_limit = !settings.enforce_speed_limit;
        }
        MenuAction::ToggleAws => {
            settings.aws_enabled = !settings.aws_enabled;
        }
        MenuAction::ToggleOwOsm => {
            settings.use_osm_openworld = !settings.use_osm_openworld;
            info!(
                "Settings: Use OSM in Open World = {}",
                if settings.use_osm_openworld {
                    "On"
                } else {
                    "Off"
                }
            );
        }
        MenuAction::TimeStep(step) => {
            settings.time_of_day = (settings.time_of_day
                + step as f32 * crate::environment::TIME_STEP_HOURS)
                .rem_euclid(24.0);
        }
        MenuAction::CycleWeather(step) => {
            settings.weather = settings.weather.next(step);
        }
        MenuAction::OwTimeMode(step) => settings.cycle_ow_time_mode(step),
        MenuAction::OwFixedHour(step) => settings.step_ow_fixed_hour(step as f32 * 0.5),
        MenuAction::OwStartHour(step) => settings.step_ow_start_hour(step as f32 * 0.5),
        MenuAction::OwTimeSpeed(step) => settings.cycle_ow_time_speed(step),
        MenuAction::OwTimeLive => settings.set_ow_time_live(),
        MenuAction::OwWeatherCycle(step) => settings.cycle_ow_weather(step),
        MenuAction::OwWind(step) => settings.step_ow_wind(step as f32),
        MenuAction::OwVisibility(step) => settings.step_ow_visibility(step as f32 * 500.0),
        MenuAction::OwWeatherLive => settings.set_ow_weather_live(),
        MenuAction::BrowseFolder => {
            browser.open(&settings.openrails_folder);
            browser.message = scan.0.clone();
            *screen = MenuScreen::Browser;
        }
        MenuAction::ReloadFolder => {
            rescan_folder(settings, routes, trains, scan);
            *dirty = MenuDirty(true);
        }
        MenuAction::StartOsDownload => ctx.os.start(),
        MenuAction::ConfirmOsDownload => ctx.os.confirm(),
        MenuAction::CancelOsDownload => ctx.os.cancel(),
        MenuAction::StopOsDownload => ctx.os.stop(),
        MenuAction::ResumeOsDownload => ctx.os.resume(),
        MenuAction::OpenNwrSite => {
            let url = crate::openworld::nwr::NWR_SITE_URL;
            match crate::openworld::nwr::open_in_browser(url) {
                Ok(()) => {
                    info!("Network Rail Track Model: opened {url} in the web browser");
                }
                Err(error) => {
                    warn!("Network Rail Track Model: {error}");
                    nwr_notice.message = error;
                    nwr_notice.error = true;
                }
            }
        }
        MenuAction::ChooseNwrZip => {
            browser.open_zip_picker();
            nwr_notice.clear();
            *screen = MenuScreen::Browser;
            dirty.changed();
        }
        MenuAction::BrowserUp => browser.go_up(),
        MenuAction::BrowserEnter(index) => {
            let entry = browser.entries.get(index).cloned();
            if let Some(entry) = entry {
                if browser.mode == BrowserMode::NwrZip && entry.is_zip {
                    import_nwr_zip_into_options(&entry.path, browser, nwr_notice, screen);
                    dirty.changed();
                } else {
                    browser.enter(entry.path);
                }
            }
        }
        MenuAction::BrowserSelect => {
            if browser.mode == BrowserMode::NwrZip {
                let selected = browser.entries.get(browser.selected).cloned();
                match selected {
                    Some(entry) if entry.is_zip => {
                        import_nwr_zip_into_options(&entry.path, browser, nwr_notice, screen);
                        dirty.changed();
                    }
                    _ => {
                        browser.message = "Choose a .zip file from the list.".to_string();
                    }
                }
            } else {
                settings.openrails_folder = browser.dir.to_string_lossy().into_owned();
                let message = rescan_folder(settings, routes, trains, scan);
                browser.error.clear();
                browser.message = message;
            }
        }
        MenuAction::BrowserPage(step) => browser.move_selection(step * BROWSER_ROWS as i32),
        MenuAction::BrowserCancel => {
            browser.mode = BrowserMode::Folders;
            *screen = MenuScreen::Settings;
        }
        MenuAction::SaveFolder => {
            settings.openrails_folder = settings.openrails_folder.trim().to_string();
            rescan_folder(settings, routes, trains, scan);
        }
        MenuAction::CancelFolder => {}
        MenuAction::OpenWorldMap => {
            *screen = MenuScreen::OpenWorldMap;
            dirty.changed();
        }
        MenuAction::Start => next.set(AppState::Loading),
        MenuAction::ResumeSaved => {
            match load_saved_session(settings, routes, trains, ctx.pending, ctx.slot) {
                Ok(()) => {
                    ctx.paused.0 = false;
                    next.set(AppState::Loading);
                }
                Err(error) => {
                    warn!("Resume refused: {error}");
                    ctx.slot.summary = None;
                    ctx.slot.error = Some(error.clone());
                    ctx.notice.0 = format!("Resume refused: {error}");
                }
            }
        }
        MenuAction::SaveSession => {
            save_session(
                settings, ctx.track, ctx.state, ctx.rig, ctx.clock, ctx.notice, ctx.slot,
            );
        }
        MenuAction::Resume => paused.0 = false,
        MenuAction::Restart => {
            paused.0 = false;
            next.set(AppState::Restarting);
        }
        MenuAction::BackToMenu => {
            paused.0 = false;
            next.set(AppState::Menu);
        }
        MenuAction::Quit => {
            ctx.quit = true;
        }
        MenuAction::ToggleReport => {
            report.open = !report.open;
            report.help_open = false;
            if report.open {
                report.start_line = 0;
            }
        }
        MenuAction::ToggleHelp => {
            report.help_open = !report.help_open;
            report.open = false;
        }
        MenuAction::ReportPage(step) => {
            let next = report.start_line as i64 + step as i64;
            report.start_line = next.max(0) as usize;
        }
        MenuAction::ReportClose => {
            report.open = false;
        }
    }
    // Any click can change a selection, the catalogs or the report; rebuild
    // the menu so rows, highlights and counts match.
    dirty.changed();
}

/// Change button colours to show hover, press and selection.
pub fn update_button_colors(
    mut buttons: Query<
        (
            &MenuButton,
            &mut BackgroundColor,
            Option<&Hovered>,
            Option<&Pressed>,
        ),
        Without<PauseButton>,
    >,
) {
    let hover_blue = Color::srgb(0.898, 0.945, 0.984);
    let press_blue = Color::srgb(0.80, 0.894, 0.969);
    for (button, mut color, hovered, pressed) in &mut buttons {
        let held = pressed.is_some();
        let hover = hovered.is_some_and(|h| h.0) || held;
        let base = match button.style {
            ButtonStyle::Field => {
                if held {
                    press_blue
                } else if hover {
                    hover_blue
                } else {
                    FIELD_BG
                }
            }
            ButtonStyle::Row => {
                if button.selected {
                    if held {
                        SELECTED_PRESSED
                    } else if hover {
                        SELECTED_HOVER
                    } else {
                        SELECTED
                    }
                } else if held {
                    press_blue
                } else if hover {
                    hover_blue
                } else {
                    LIST_BG
                }
            }
            ButtonStyle::Backdrop => Color::srgba(0.0, 0.0, 0.0, 0.001),
            ButtonStyle::Primary => {
                if held {
                    PRIMARY_PRESSED
                } else if hover {
                    PRIMARY_HOVER
                } else {
                    PRIMARY
                }
            }
            ButtonStyle::Button => {
                if held {
                    BUTTON_PRESSED
                } else if hover {
                    BUTTON_HOVER
                } else {
                    BUTTON
                }
            }
        };
        if color.0 != base {
            color.0 = base;
        }
    }
}

/// Runs when a menu button is clicked (or activated with Enter/Space).
pub fn on_menu_activate(
    activate: On<Activate>,
    buttons: Query<&MenuButton>,
    mut settings: ResMut<Settings>,
    mut routes: ResMut<RouteCatalog>,
    mut trains: ResMut<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    mut exit: MessageWriter<AppExit>,
    mut session: SessionRefs,
    mut browser: ResMut<FolderBrowser>,
    mut combos: ResMut<combo::ComboState>,
    mut report: ResMut<ReportPage>,
    mut scan: ResMut<OpenRailsScan>,
) {
    let Ok(button) = buttons.get(activate.entity) else {
        return;
    };
    // Clicking any other control closes an open list first.
    if combos.open.is_some()
        && !matches!(
            button.action,
            MenuAction::PickCombo(_)
                | MenuAction::OpenCombo(_)
                | MenuAction::CloseCombo
                | MenuAction::DismissCombo
        )
    {
        combos.close();
        combos.focused = None;
    }
    let session = &mut session;
    let mut ctx = ActionCtx {
        settings: &mut settings,
        routes: &mut routes,
        trains: &mut trains,
        browser: &mut browser,
        combos: &mut combos,
        report: &mut report,
        scan: &mut scan,
        screen: &mut screen,
        dirty: &mut dirty,
        paused: &mut paused,
        next: &mut next,
        pending: &mut session.pending,
        slot: &mut session.slot,
        notice: &mut session.notice,
        track: &session.track,
        state: &session.state,
        rig: &session.rig,
        clock: &session.clock,
        os: &*session.os,
        nwr_notice: &mut session.nwr_notice,
        quit: false,
    };
    apply_action(button.action, &mut ctx);
    if ctx.quit {
        exit.write(AppExit::Success);
    }
    settings.sanitize();
    settings.save();
}

pub fn menu_keyboard(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<Settings>,
    mut routes: ResMut<RouteCatalog>,
    mut trains: ResMut<TrainCatalog>,
    mut scan: ResMut<OpenRailsScan>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut paused: ResMut<Paused>,
    mut next: ResMut<NextState<AppState>>,
    mut exit: MessageWriter<AppExit>,
    mut session: SessionRefs,
    mut key_events: MessageReader<KeyboardInput>,
    mut browser: ResMut<FolderBrowser>,
    mut combos: ResMut<combo::ComboState>,
    mut report: ResMut<ReportPage>,
    mut wheel: MessageReader<MouseWheel>,
) {
    // Collect typed characters for combo jump-to-entry, then drain the queue
    // so events do not pile up.
    let mut typed: Vec<char> = Vec::new();
    for event in key_events.read() {
        if event.repeat {
            continue;
        }
        match &event.logical_key {
            bevy::input::keyboard::Key::Character(text) => {
                for ch in text.chars() {
                    if ch.is_ascii_alphanumeric() || ch == ' ' {
                        typed.push(ch);
                    }
                }
            }
            bevy::input::keyboard::Key::Space => typed.push(' '),
            _ => {}
        }
    }
    let session = &mut session;
    macro_rules! act {
        ($action:expr) => {{
            let mut ctx = ActionCtx {
                settings: &mut settings,
                routes: &mut routes,
                trains: &mut trains,
                browser: &mut browser,
                combos: &mut combos,
                report: &mut report,
                scan: &mut scan,
                screen: &mut screen,
                dirty: &mut dirty,
                paused: &mut paused,
                next: &mut next,
                pending: &mut session.pending,
                slot: &mut session.slot,
                notice: &mut session.notice,
                track: &session.track,
                state: &session.state,
                rig: &session.rig,
                clock: &session.clock,
                os: &*session.os,
                nwr_notice: &mut session.nwr_notice,
                quit: false,
            };
            apply_action($action, &mut ctx);
            if ctx.quit {
                exit.write(AppExit::Success);
            }
        }};
    }
    let mut changed = false;
    match *screen {
        MenuScreen::Main => {
            // An open drop-down takes every key and the wheel.
            if combos.open.is_some() {
                let mut ui_changed = false;
                for event in wheel.read() {
                    if event.y > 0.0 {
                        combos.scroll_by(-1);
                        ui_changed = true;
                    } else if event.y < 0.0 {
                        combos.scroll_by(1);
                        ui_changed = true;
                    }
                }
                if keys.just_pressed(KeyCode::ArrowUp) {
                    combos.move_selection(-1);
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::ArrowDown) {
                    combos.move_selection(1);
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::PageUp) {
                    combos.move_selection(-(combo::COMBO_ROWS as i32));
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::PageDown) {
                    combos.move_selection(combo::COMBO_ROWS as i32);
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::Home) {
                    combos.selected = 0;
                    combos.scroll = 0;
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::End) {
                    let len = combos
                        .open
                        .map(|field| combos.items(field).len())
                        .unwrap_or(0);
                    combos.move_selection(len as i32);
                    ui_changed = true;
                }
                for ch in typed.drain(..) {
                    combos.type_char(ch);
                    ui_changed = true;
                }
                if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                    let index = combos.selected;
                    act!(MenuAction::PickCombo(index));
                }
                if keys.just_pressed(KeyCode::Escape) {
                    act!(MenuAction::CloseCombo);
                }
                if ui_changed {
                    dirty.changed();
                }
                return;
            }
            for event in wheel.read() {
                if event.y > 0.0 {
                    cycle_route(&mut settings, &routes, -1);
                    combos.begin_route_load();
                    changed = true;
                } else if event.y < 0.0 {
                    cycle_route(&mut settings, &routes, 1);
                    combos.begin_route_load();
                    changed = true;
                }
            }
            if keys.just_pressed(KeyCode::ArrowLeft) {
                cycle_route(&mut settings, &routes, -1);
                settings.selected_activity = 0;
                ensure_route_train(&mut settings, &routes, &trains);
                combos.begin_route_load();
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowRight) {
                cycle_route(&mut settings, &routes, 1);
                settings.selected_activity = 0;
                ensure_route_train(&mut settings, &routes, &trains);
                combos.begin_route_load();
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowUp) {
                cycle_train(&mut settings, &trains, -1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowDown) {
                cycle_train(&mut settings, &trains, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyM) {
                cycle_activity(&mut settings, &routes, &trains, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::BracketLeft) {
                drive::cycle_start(&mut settings, -1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::BracketRight) {
                drive::cycle_start(&mut settings, 1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyV) {
                settings.explore_reverse = !settings.explore_reverse;
                changed = true;
            }
            if keys.just_pressed(KeyCode::Space) {
                if let Some(field) = combos.focused {
                    act!(MenuAction::OpenCombo(field));
                }
            }
            if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                if let Some(field) = combos.focused {
                    act!(MenuAction::OpenCombo(field));
                } else {
                    act!(MenuAction::Start);
                }
            }
            if keys.just_pressed(KeyCode::F9) {
                act!(MenuAction::ResumeSaved);
            }
            if keys.just_pressed(KeyCode::F2) || keys.just_pressed(KeyCode::Tab) {
                act!(MenuAction::Screen(MenuScreen::Settings));
            }
            if keys.just_pressed(KeyCode::F1) {
                act!(MenuAction::Screen(MenuScreen::Help));
            }
            if keys.just_pressed(KeyCode::Escape) {
                exit.write(AppExit::Success);
            }
        }
        MenuScreen::Help => {
            for _ in wheel.read() {}
            if keys.just_pressed(KeyCode::Escape)
                || keys.just_pressed(KeyCode::Enter)
                || keys.just_pressed(KeyCode::NumpadEnter)
                || keys.just_pressed(KeyCode::Backspace)
                || keys.just_pressed(KeyCode::F1)
            {
                act!(MenuAction::Screen(MenuScreen::Main));
            }
        }
        MenuScreen::Settings => {
            for _ in wheel.read() {}
            if keys.just_pressed(KeyCode::Escape)
                || keys.just_pressed(KeyCode::Backspace)
                || keys.just_pressed(KeyCode::Tab)
            {
                act!(MenuAction::Screen(MenuScreen::Main));
            }
            if keys.just_pressed(KeyCode::KeyB) {
                act!(MenuAction::BrowseFolder);
            }
            if keys.just_pressed(KeyCode::KeyG) {
                settings.quality = settings.quality.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Minus) {
                settings.master_volume = (settings.master_volume - 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Equal) {
                settings.master_volume = (settings.master_volume + 0.1).clamp(0.0, 1.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Comma) {
                settings.mouse_sensitivity = (settings.mouse_sensitivity - 0.1).clamp(0.2, 4.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::Period) {
                settings.mouse_sensitivity = (settings.mouse_sensitivity + 0.1).clamp(0.2, 4.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyU) {
                settings.speed_unit = settings.speed_unit.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyL) {
                settings.enforce_speed_limit = !settings.enforce_speed_limit;
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyK) {
                settings.aws_enabled = !settings.aws_enabled;
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyS) {
                settings.toggle_sharpen();
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyZ) {
                settings.step_sharpen_amount(-crate::settings::SHARPEN_AMOUNT_STEP);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyX) {
                settings.step_sharpen_amount(crate::settings::SHARPEN_AMOUNT_STEP);
                changed = true;
            }
            if keys.just_pressed(KeyCode::F7) {
                settings.time_of_day = (settings.time_of_day - 0.5).rem_euclid(24.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::F8) {
                settings.time_of_day = (settings.time_of_day + 0.5).rem_euclid(24.0);
                changed = true;
            }
            if keys.just_pressed(KeyCode::KeyY) {
                settings.weather = settings.weather.next(1);
                changed = true;
            }
            if keys.just_pressed(KeyCode::F5) {
                rescan_folder(&mut settings, &mut routes, &mut trains, &mut scan);
                changed = true;
            }
        }
        MenuScreen::OpenWorldMap => {
            // The map screen handles its own keys and pointer input.
            for _ in wheel.read() {}
        }
        MenuScreen::Browser => {
            let mut ui_changed = false;
            for event in wheel.read() {
                if event.y > 0.0 {
                    browser.move_selection(-2);
                    ui_changed = true;
                } else if event.y < 0.0 {
                    browser.move_selection(2);
                    ui_changed = true;
                }
            }
            if keys.just_pressed(KeyCode::ArrowUp) {
                browser.move_selection(-1);
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::ArrowDown) {
                browser.move_selection(1);
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::PageUp) {
                browser.move_selection(-(BROWSER_ROWS as i32));
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::PageDown) {
                browser.move_selection(BROWSER_ROWS as i32);
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
                let index = browser.selected;
                let zip = browser.entries.get(index).is_some_and(|entry| entry.is_zip);
                if browser.mode == BrowserMode::NwrZip && zip {
                    act!(MenuAction::BrowserEnter(index));
                } else if let Some(entry) = browser.entries.get(index) {
                    let path = entry.path.clone();
                    browser.enter(path);
                }
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::Backspace) {
                browser.go_up();
                ui_changed = true;
            }
            if keys.just_pressed(KeyCode::Space) {
                act!(MenuAction::BrowserSelect);
                settings.save();
            }
            if keys.just_pressed(KeyCode::Escape) {
                act!(MenuAction::BrowserCancel);
            }
            if ui_changed {
                dirty.changed();
            }
        }
    }
    if changed {
        dirty.changed();
        settings.sanitize();
        settings.save();
    }
}
