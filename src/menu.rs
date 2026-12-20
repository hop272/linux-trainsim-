//! Main menu, settings screen, OpenRails folder browser and pause menu.
//! Mouse and keyboard both work. Every screen is laid out to fit a
//! 1280x720 window (the game's logical size): 720, 1080 and 1440 tall
//! displays all show the same layout without cutting anything off.

use bevy::prelude::*;
use std::path::{Path, PathBuf};

use crate::{route::RouteCatalog, save::SaveSlotState, settings::Settings, trains::TrainCatalog};

#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScreen {
    #[default]
    Main,
    Settings,
    /// Filesystem folder browser for the OpenRails content folder.
    Browser,
}

#[derive(Resource, Default, Debug)]
pub struct MenuDirty(pub bool);

/// Result text of the last OpenRails folder scan.
#[derive(Resource, Default, Debug)]
pub struct OpenRailsScan(pub String);

/// Kept so older resource registration stays valid; folder paths are now
/// picked with the folder browser (`FolderBrowser`), not typed in.
#[derive(Resource, Default, Debug)]
pub struct FolderEdit {
    pub active: bool,
    pub text: String,
}

/// One row in the folder browser list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_parent: bool,
    /// The folder directly holds a `.trk` route file.
    pub has_trk: bool,
    /// The folder holds a `Routes` / `ROUTES` sub-folder.
    pub has_routes: bool,
}

/// Folder browser state. Kept in a resource so it survives menu rebuilds.
#[derive(Resource, Debug)]
pub struct FolderBrowser {
    pub dir: PathBuf,
    pub entries: Vec<BrowseEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub error: String,
    pub message: String,
}

impl Default for FolderBrowser {
    fn default() -> Self {
        Self {
            dir: PathBuf::from("/"),
            entries: Vec::new(),
            selected: 0,
            scroll: 0,
            error: String::new(),
            message: String::new(),
        }
    }
}

/// Pause menu content report page state.
#[derive(Resource, Default, Debug)]
pub struct ReportPage {
    pub open: bool,
    pub start_line: usize,
}

const LIST_ROWS: usize = 5;
const BROWSER_ROWS: usize = 10;
const REPORT_ROWS: usize = 24;
const REPORT_WRAP: usize = 150;

#[derive(Component)]
pub struct MenuRoot;

#[derive(Component)]
pub struct PauseRoot;

#[derive(Component)]
pub struct MenuCamera;

#[derive(Debug, Clone, Copy)]
enum MenuAction {
    CycleRoute(i32),
    SelectRoute(usize),
    CycleTrain(i32),
    SelectTrain(usize),
    CycleMode(i32),
    CycleStart(i32),
    ToggleDirection,
    Screen(MenuScreen),
    CycleQuality(i32),
    Volume(f32),
    Sensitivity(f32),
    ToggleEnforce,
    ToggleAws,
    TimeStep(i32),
    CycleWeather(i32),
    BrowseFolder,
    ReloadFolder,
    BrowserUp,
    BrowserEnter(usize),
    BrowserSelect,
    BrowserPage(i32),
    BrowserCancel,
    SaveFolder,
    CancelFolder,
    Start,
    ResumeSaved,
    SaveSession,
    Resume,
    Restart,
    BackToMenu,
    Quit,
    ToggleReport,
    ReportPage(i32),
    ReportClose,
}

#[derive(Component)]
pub struct MenuButton {
    action: MenuAction,
    primary: bool,
    selected: bool,
}

#[derive(Component, Clone, Copy)]
pub enum MenuLabel {
    RouteName,
    RouteDesc,
    TrainName,
    TrainDesc,
    ModeName,
    ModeDesc,
    StartPoint,
    Direction,
    Quality,
    Volume,
    Sensitivity,
    Enforce,
    Aws,
    TimeOfDay,
    Weather,
    OpenRails,
    FolderInput,
    ResumeInfo,
    SaveNoticeLabel,
    BrowserPath,
    BrowserMessage,
    ReportText,
    ReportStatus,
}

const BG: Color = Color::srgb(0.035, 0.055, 0.085);
const PANEL: Color = Color::srgba(0.055, 0.095, 0.15, 0.96);
const ROW_BG: Color = Color::srgba(0.09, 0.14, 0.22, 0.9);
const LIST_BG: Color = Color::srgba(0.045, 0.075, 0.12, 0.95);
const BUTTON: Color = Color::srgb(0.11, 0.17, 0.26);
const BUTTON_HOVER: Color = Color::srgb(0.17, 0.26, 0.39);
const BUTTON_PRESSED: Color = Color::srgb(0.24, 0.36, 0.52);
const SELECTED: Color = Color::srgb(0.38, 0.27, 0.09);
const SELECTED_HOVER: Color = Color::srgb(0.48, 0.34, 0.11);
const SELECTED_PRESSED: Color = Color::srgb(0.58, 0.41, 0.13);
const PRIMARY: Color = Color::srgb(0.74, 0.43, 0.07);
const PRIMARY_HOVER: Color = Color::srgb(0.90, 0.56, 0.12);
const PRIMARY_PRESSED: Color = Color::srgb(0.56, 0.31, 0.04);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.75, 0.84);
const TEXT_ERROR: Color = Color::srgb(1.0, 0.55, 0.45);
const ACCENT: Color = Color::srgb(0.96, 0.72, 0.24);

const CONTROLS_TEXT: &str = "\
DRIVING
W/Up throttle up    S/Down throttle down
A/Left release brake    D/Right apply brake
R reverser (Fwd/Neutral/Rev)    Space horn
Esc pause    X cancel AWS warning

CAMERAS (1..6: cab, chase, side, overhead, trackside, free)
C cab/chase    B snap behind train    T next trackside spot
Right mouse look/orbit    Wheel zoom
Free view: I/K along line    J/L strafe    Q/E down/up    Shift 4x
Free view: N next station    M next speed limit sign

MENU
Left/Right route    Up/Down train    M drive mode
[ / ] Explore start    V direction    Enter start
F9 resume last save    F2 settings    Esc back / quit

SETTINGS
B browse folder    G quality    -/= volume    ,/. sensitivity
L speed limit assist    K AWS warning
F7/F8 time of day    Y weather    F5 reload OpenRails folder

PAUSE
Esc/Enter resume    F6 save session    F10 content report
Backspace restart

SPEED, TIME, WEATHER
Over the limit the speed turns amber, then red. Brake assist
can be switched off in Settings; it never stops the train.
F7/F8 time back/forward (30 min)    Y weather: clear, rain, fog

OPENRAILS
Settings: Browse... opens the folder browser. Pick the folder
that holds Routes and Trains (or one route folder with a .trk),
then click \"Use this folder\". Routes and trains appear in the
lists on the main menu.";

// --- Lifecycle --------------------------------------------------------------

pub fn enter_menu(
    mut commands: Commands,
    mut settings: ResMut<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    mut screen: ResMut<MenuScreen>,
    mut dirty: ResMut<MenuDirty>,
    mut slot: ResMut<SaveSlotState>,
    mut report: ResMut<ReportPage>,
) {
    slot.refresh();
    report.open = false;
    report.start_line = 0;
    settings.sanitize();
    if !routes.routes.is_empty() {
        settings.selected_route %= routes.routes.len();
    }
    if !trains.trains.is_empty() {
        settings.selected_train %= trains.trains.len();
    }
    *screen = MenuScreen::Main;
    dirty.0 = true;
    commands.spawn((MenuCamera, Camera2d));
}

pub fn exit_menu(
    mut commands: Commands,
    roots: Query<Entity, Or<(With<MenuRoot>, With<MenuCamera>)>>,
    mut dirty: ResMut<MenuDirty>,
) {
    for entity in &roots {
        commands.entity(entity).despawn();
    }
    dirty.0 = false;
}

// --- Folder browser helpers -------------------------------------------------

fn default_start_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn dir_has_trk(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("trk"))
        {
            return true;
        }
    }
    false
}

fn dir_has_routes(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("routes"))
        {
            return true;
        }
    }
    false
}

fn parent_entry(dir: &Path) -> Option<BrowseEntry> {
    let parent = dir.parent()?;
    Some(BrowseEntry {
        name: ".. (up one folder)".to_string(),
        path: parent.to_path_buf(),
        is_parent: true,
        has_trk: false,
        has_routes: false,
    })
}

/// List the sub-folders of `dir`: parent link first, then folders sorted by
/// name (hidden folders skipped). Files are not listed. Unreadable folders
/// give an error line.
fn list_dir(dir: &Path) -> Result<Vec<BrowseEntry>, String> {
    let mut entries = Vec::new();
    if let Some(parent) = parent_entry(dir) {
        entries.push(parent);
    }
    let read = std::fs::read_dir(dir).map_err(|e| format!("Cannot read {}: {e}", dir.display()))?;
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        dirs.push((name, path));
    }
    dirs.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    dirs.truncate(500);
    for (name, path) in dirs {
        entries.push(BrowseEntry {
            has_trk: dir_has_trk(&path),
            has_routes: dir_has_routes(&path),
            name,
            path,
            is_parent: false,
        });
    }
    Ok(entries)
}

impl FolderBrowser {
    /// Open the browser at the saved folder (or its nearest existing parent),
    /// else the home folder, else `/`.
    pub fn open(&mut self, saved: &str) {
        self.message.clear();
        self.error.clear();
        let candidate = saved.trim();
        let mut dir = if candidate.is_empty() {
            default_start_dir()
        } else {
            PathBuf::from(candidate)
        };
        if dir.is_file() {
            if let Some(parent) = dir.parent() {
                dir = parent.to_path_buf();
            }
        }
        let mut probe = dir.clone();
        loop {
            if probe.is_dir() {
                dir = probe;
                break;
            }
            match probe.parent() {
                Some(parent) => probe = parent.to_path_buf(),
                None => {
                    dir = default_start_dir();
                    break;
                }
            }
        }
        self.enter(dir);
    }

    pub fn enter(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.selected = 0;
        self.scroll = 0;
        match list_dir(&self.dir) {
            Ok(entries) => {
                self.entries = entries;
                self.error.clear();
            }
            Err(error) => {
                self.error = error;
                self.entries = parent_entry(&self.dir).into_iter().collect();
            }
        }
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = self.dir.parent() {
            self.enter(parent.to_path_buf());
        } else {
            self.selected = 0;
            self.scroll = 0;
        }
    }

    pub fn move_selection(&mut self, delta: i32) {
        if self.entries.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let max = self.entries.len() as i64 - 1;
        let next = self.selected as i64 + delta as i64;
        self.selected = next.clamp(0, max) as usize;
        self.keep_visible(BROWSER_ROWS);
    }

    fn keep_visible(&mut self, visible: usize) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
        let max_scroll = self.entries.len().saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }
}

/// First row shown for a list of `len` items keeping `selected` in a window
/// of `visible` rows.
pub fn list_window_start(selected: usize, len: usize, visible: usize) -> usize {
    if len <= visible || visible == 0 {
        return 0;
    }
    selected.saturating_sub(visible / 2).min(len - visible)
}

/// Wrap the report text to display lines no wider than `width` characters.
pub fn wrap_report_text(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let count = raw.chars().count();
        if count <= width {
            out.push(raw.to_string());
            continue;
        }
        let mut line = String::new();
        for word in raw.split(' ') {
            let word_len = word.chars().count();
            let line_len = line.chars().count();
            if !line.is_empty() && line_len + 1 + word_len > width {
                out.push(std::mem::take(&mut line));
            }
            if word_len > width {
                for ch in word.chars() {
                    if line.chars().count() >= width {
                        out.push(std::mem::take(&mut line));
                    }
                    line.push(ch);
                }
                continue;
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn report_max_start(total_lines: usize, visible: usize) -> usize {
    total_lines.saturating_sub(visible)
}

// --- Building the UI --------------------------------------------------------

pub fn refresh_menu(
    mut commands: Commands,
    dirty: Res<MenuDirty>,
    screen: Res<MenuScreen>,
    settings: Res<Settings>,
    routes: Res<RouteCatalog>,
    trains: Res<TrainCatalog>,
    browser: Res<FolderBrowser>,
    roots: Query<Entity, With<MenuRoot>>,
) {
    if !dirty.0 {
        return;
    }
    for entity in &roots {
        commands.entity(entity).despawn();
    }
    commands
        .spawn((
            MenuRoot,
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                row_gap: px(8),
                padding: UiRect::all(px(8)),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(BG),
        ))
        .with_children(|root| match *screen {
            MenuScreen::Main => build_main(root, &settings, &routes, &trains),
            MenuScreen::Settings => build_settings(root),
            MenuScreen::Browser => build_browser(root, &browser),
        });
}

impl MenuDirty {
    fn changed(&mut self) {
        self.0 = true;
    }
}

// --- Submodules -------------------------------------------------------------

#[path = "menu_actions.rs"]
mod actions;
#[path = "menu_pause.rs"]
mod pause;
#[path = "menu_settings_ui.rs"]
mod settings_ui;
#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
#[path = "menu_ui.rs"]
mod ui;

use self::settings_ui::{build_browser, build_settings};
use self::ui::build_main;

#[allow(unused_imports)]
pub use actions::{
    SessionRefs, labels_visible, menu_keyboard, on_menu_activate, update_button_colors,
    update_menu_labels,
};
pub use pause::{pause_keys, sync_pause_ui, toggle_pause};
