//! OpenRails SMS sound playback for Bevy audio.
//!
//! The loader reads the sound files named by the player's train (`.eng` /
//! `.wag` `Sound (...)` lines), the route's `ingame.sms` and `crossing.sms`,
//! and the route `.ws` world sound sources. Each SMS source is a small state
//! machine over its streams. OpenRails curve and trigger formulas are used
//! for volume and pitch; 3D sources use the OpenRails inverse-distance gain
//! and Bevy spatial panning. No OpenRails source code is used.

use bevy::{
    audio::{
        AudioPlayer, AudioSink, AudioSinkPlayback, AudioSource, PlaybackMode, PlaybackSettings,
        Volume,
    },
    prelude::*,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    camera::{CameraMode, CameraRig},
    openrails,
    openrails::sms::{
        self, Action, Activation, SmsStream, SoundEnv, Trigger, TriggerDir, Variable, WavInfo,
        WorldSound, crossed,
    },
    route::TrackPath,
    settings::{Paused, SessionEntity, Settings},
    train::{Reverser, TrainState},
    world::MainCamera,
};

const REFERENCE_DISTANCE_M: f32 = 8.0;
const GAIN_AT_MAX_DISTANCE: f32 = 0.025;
const MAX_DISTANCE_M: f32 = 2000.0;
/// OpenRails default `ExternalSoundPassThruPercent` is 75.
const EXTERNAL_PASS_THROUGH: f32 = 0.75;

#[derive(Component)]
pub struct SmsOneShot {
    owner: usize,
}

#[derive(Component)]
pub struct SoundInfoPanel;

#[derive(Component)]
pub struct SoundInfoText;

#[derive(Debug, Clone, Copy)]
enum Placement {
    Vehicle { center_offset: f32, index: usize },
    World { position: [f32; 3] },
    Unspatial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Viewpoint {
    Cab,
    External,
}

struct SmsAsset {
    path: PathBuf,
    display: String,
    group_index: i32,
    activation: Activation,
    deactivation: Activation,
    stereo: bool,
    ignore_3d: bool,
    group_volume: f32,
    streams: Vec<SmsStream>,
    resolved: HashMap<String, Option<PathBuf>>,
    present: usize,
    referenced: usize,
}

struct StreamRt {
    def: SmsStream,
    enabled: Vec<bool>,
    prev: Vec<f32>,
    random_timer: Vec<Option<f32>>,
    volume: f32,
    file_index: usize,
    loop_entity: Option<Entity>,
    loop_file: Option<PathBuf>,
}

impl StreamRt {
    fn new(def: SmsStream) -> Self {
        let count = def.triggers.len();
        let volume = def.volume;
        Self {
            def,
            enabled: vec![true; count],
            prev: vec![0.0; count],
            random_timer: vec![None; count],
            volume,
            file_index: 0,
            loop_entity: None,
            loop_file: None,
        }
    }
}

struct SmsSource {
    label: String,
    placement: Placement,
    asset: Arc<SmsAsset>,
    streams: Vec<StreamRt>,
    active: bool,
}

#[derive(Resource)]
pub struct SmsAudio {
    pub train_sms_active: bool,
    sources: Vec<SmsSource>,
    handles: HashMap<PathBuf, Handle<AudioSource>>,
    wav_infos: HashMap<PathBuf, WavInfo>,
    loaded_sms: Vec<String>,
    loaded_wav_names: Vec<String>,
    missing_refs: usize,
    world_source_count: usize,
    train_source_count: usize,
    pub muted: bool,
    show_info: bool,
    rpm_ratio: f32,
    prev_throttle: i32,
    prev_brake: i32,
    prev_reverser: i32,
    events: Vec<u32>,
    rng: u64,
    panel_line_count: usize,
}

// --- Case-insensitive path lookup -------------------------------------------

fn find_dir_ci(parent: &Path, name: &str) -> Option<PathBuf> {
    let direct = parent.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        if entry.path().is_dir()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        {
            return Some(entry.path());
        }
    }
    None
}

fn find_file_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.path().is_file()
            && entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
        {
            return Some(entry.path());
        }
    }
    None
}

/// Join a relative path under `base`, matching folder and file names without
/// case. `..` and `.` components are resolved first.
fn join_ci(base: &Path, relative: &str) -> Option<PathBuf> {
    let relative = relative.trim().replace('\\', "/");
    if relative.is_empty() {
        return None;
    }
    let path = Path::new(&relative);
    if path.is_absolute() {
        return path.exists().then(|| path.to_path_buf());
    }
    let mut current = base.to_path_buf();
    for component in relative.split('/') {
        match component {
            "" | "." => {}
            ".." => current = current.parent()?.to_path_buf(),
            name => {
                let direct = current.join(name);
                if direct.exists() {
                    current = direct;
                    continue;
                }
                let entries = fs::read_dir(&current).ok()?;
                let mut found = None;
                for entry in entries.flatten() {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(name)
                    {
                        found = Some(entry.path());
                        break;
                    }
                }
                current = found?;
            }
        }
    }
    current.exists().then_some(current)
}

fn resolve_in_dirs(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    if name.contains('/') || name.contains('\\') {
        for dir in dirs {
            if let Some(path) = join_ci(dir, name) {
                return Some(path);
            }
        }
        return None;
    }
    for dir in dirs {
        if let Some(path) = find_file_ci(dir, name) {
            return Some(path);
        }
    }
    None
}

fn collect_files(folder: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, ext, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            out.push(path);
        }
    }
}

// --- Loader -----------------------------------------------------------------

struct Loader<'a> {
    audio: &'a mut Assets<AudioSource>,
    handles: HashMap<PathBuf, Handle<AudioSource>>,
    infos: HashMap<PathBuf, WavInfo>,
    loaded_wavs: Vec<PathBuf>,
    missing_refs: usize,
    assets: HashMap<PathBuf, Arc<SmsAsset>>,
}

impl<'a> Loader<'a> {
    fn new(audio: &'a mut Assets<AudioSource>) -> Self {
        Self {
            audio,
            handles: HashMap::new(),
            infos: HashMap::new(),
            loaded_wavs: Vec::new(),
            missing_refs: 0,
            assets: HashMap::new(),
        }
    }

    fn load_wav(&mut self, path: &Path) -> Option<WavInfo> {
        if let Some(info) = self.infos.get(path) {
            return Some(*info);
        }
        let bytes = fs::read(path).ok()?;
        let info = sms::wav_info(&bytes)?;
        let handle = self.audio.add(AudioSource {
            bytes: Arc::from(bytes),
        });
        self.handles.insert(path.to_path_buf(), handle);
        self.infos.insert(path.to_path_buf(), info);
        self.loaded_wavs.push(path.to_path_buf());
        Some(info)
    }

    fn load_asset(
        &mut self,
        sms_path: &Path,
        extra_dirs: &[PathBuf],
    ) -> Result<Arc<SmsAsset>, String> {
        if let Some(asset) = self.assets.get(sms_path) {
            return Ok(asset.clone());
        }
        let text = openrails::read_text(sms_path)?;
        let file = sms::parse_sms_text(&text)?;
        let group = file
            .best_group()
            .ok_or_else(|| "no scalability group".to_string())?
            .clone();
        let sms_dir = sms_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut wav_dirs = vec![sms_dir];
        for dir in extra_dirs {
            if !wav_dirs.contains(dir) {
                wav_dirs.push(dir.clone());
            }
        }
        let mut resolved = HashMap::new();
        let mut referenced = 0usize;
        let mut present = 0usize;
        let mut seen = Vec::new();
        for stream in &group.streams {
            for name in stream.referenced_files() {
                if seen.iter().any(|n: &String| n.eq_ignore_ascii_case(&name)) {
                    continue;
                }
                seen.push(name.clone());
                referenced += 1;
                let key = name.to_ascii_lowercase();
                let found = resolve_in_dirs(&wav_dirs, &name);
                let usable = found.filter(|path| self.load_wav(path).is_some());
                if usable.is_some() {
                    present += 1;
                } else {
                    self.missing_refs += 1;
                    let missing_path = wav_dirs
                        .first()
                        .map(|dir| dir.join(&name))
                        .unwrap_or_else(|| PathBuf::from(&name));
                    crate::content::missing_resource(
                        "Audio",
                        missing_path,
                        &format!(
                            "SMS {} references WAV {name} that is missing or unreadable; that sound stream stays silent",
                            sms_path.display()
                        ),
                    );
                }
                resolved.insert(key, usable);
            }
        }
        let display = sms_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sound.sms")
            .to_string();
        let asset = Arc::new(SmsAsset {
            path: sms_path.to_path_buf(),
            display,
            group_index: group.index,
            activation: group.activation,
            deactivation: group.deactivation,
            stereo: group.stereo,
            ignore_3d: group.ignore_3d,
            group_volume: group.volume,
            streams: group.streams,
            resolved,
            present,
            referenced,
        });
        self.assets.insert(sms_path.to_path_buf(), asset.clone());
        Ok(asset)
    }
}

fn make_source(asset: Arc<SmsAsset>, placement: Placement, label: String) -> SmsSource {
    let streams = asset.streams.iter().cloned().map(StreamRt::new).collect();
    SmsSource {
        label,
        placement,
        asset,
        streams,
        active: false,
    }
}

fn short_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string()
}

// --- Setup ------------------------------------------------------------------

pub fn setup_sms_audio(
    commands: &mut Commands,
    audio_sources: &mut Assets<AudioSource>,
    state: &TrainState,
    track: &TrackPath,
    folder: Option<&Path>,
    settings: &Settings,
) -> SmsAudio {
    let mut loader = Loader::new(audio_sources);
    let route_sound = folder.and_then(|route| find_dir_ci(route, "SOUND"));
    let base_sound = folder
        .and_then(|route| route.parent())
        .and_then(|routes| routes.parent())
        .and_then(|content| find_dir_ci(content, "SOUND"));
    let mut extra_dirs = Vec::new();
    if let Some(dir) = &route_sound {
        extra_dirs.push(dir.clone());
    }
    if let Some(dir) = &base_sound {
        if !extra_dirs.contains(dir) {
            extra_dirs.push(dir.clone());
        }
    }

    let mut sources = Vec::new();
    let mut train_sources_with_audio = 0usize;
    let mut train_source_count = 0usize;

    // Player train: every vehicle's Sound(...) lines, in car order.
    for (vehicle_index, vehicle) in state.train.vehicles.iter().enumerate() {
        let Some(vehicle_folder) = vehicle.shape_folder.as_ref() else {
            continue;
        };
        let sound_dir =
            find_dir_ci(vehicle_folder, "SOUND").unwrap_or_else(|| vehicle_folder.join("SOUND"));
        let center_offset = state.train.vehicle_center_offset(vehicle_index);
        for sms_ref in &vehicle.sound_sms {
            let Some(sms_path) = join_ci(&sound_dir, sms_ref) else {
                crate::content::missing_resource(
                    "Audio",
                    sound_dir.join(sms_ref),
                    &format!(
                        "SMS for vehicle {} ({}) missing; no SMS audio for this vehicle, built-in sounds continue",
                        vehicle_index, vehicle.label
                    ),
                );
                continue;
            };
            match loader.load_asset(&sms_path, &extra_dirs) {
                Ok(asset) => {
                    if asset.streams.is_empty() {
                        continue;
                    }
                    train_source_count += 1;
                    if asset.present > 0 {
                        train_sources_with_audio += 1;
                    }
                    let label = format!("car{} {}", vehicle_index, asset.display);
                    sources.push(make_source(
                        asset,
                        Placement::Vehicle {
                            center_offset,
                            index: vehicle_index,
                        },
                        label,
                    ));
                }
                Err(error) => crate::content::missing_resource(
                    "Audio",
                    &sms_path,
                    &format!(
                        "SMS for vehicle {} ({}) cannot be read ({error}); built-in sounds continue",
                        vehicle_index, vehicle.label
                    ),
                ),
            }
        }
    }

    // Route sound files: ingame.sms, crossing.sms, world .ws sources.
    let mut world_source_count = 0usize;
    if let Some(route_folder) = folder {
        let route_sound_dir = route_sound
            .clone()
            .unwrap_or_else(|| route_folder.join("SOUND"));

        // ingame.sms: route-wide messages. BNSF's files are absent, so the
        // asset loads for the report but creates no source when empty.
        if let Some(path) = find_file_ci(&route_sound_dir, "ingame.sms") {
            match loader.load_asset(&path, &extra_dirs) {
                Ok(asset) => {
                    if asset.streams.is_empty() || asset.present == 0 {
                        crate::content::problem(
                            "Audio",
                            format!(
                                "route ingame.sms loaded ({} streams) but has no playable WAV files ({} missing)",
                                asset.streams.len(),
                                asset.referenced.saturating_sub(asset.present)
                            ),
                        );
                    } else {
                        sources.push(make_source(
                            asset,
                            Placement::Unspatial,
                            "route ingame.sms".into(),
                        ));
                    }
                }
                Err(error) => {
                    crate::content::problem("Audio", format!("route ingame.sms skipped: {error}"))
                }
            }
        }
        // crossing.sms: loaded for the file list. The route does not store a
        // crossing trigger position that this simulator can use yet.
        if let Some(path) = find_file_ci(&route_sound_dir, "crossing.sms") {
            match loader.load_asset(&path, &extra_dirs) {
                Ok(_) => {}
                Err(error) => {
                    crate::content::problem("Audio", format!("route crossing.sms skipped: {error}"))
                }
            }
        }
        if let Some(path) =
            find_dir_ci(route_folder, "WORLD").or_else(|| Some(route_folder.join("WORLD")))
        {
            let mut ws_files = Vec::new();
            collect_files(&path, "ws", &mut ws_files, 0);
            ws_files.sort();
            let mut world_sounds: Vec<WorldSound> = Vec::new();
            for ws in &ws_files {
                let text = match openrails::read_text(ws) {
                    Ok(text) => text,
                    Err(error) => {
                        crate::content::missing_resource(
                            "Audio",
                            ws,
                            &format!(
                                "world sound script unreadable ({error}); its sounds are skipped"
                            ),
                        );
                        continue;
                    }
                };
                world_sounds.extend(sms::parse_world_sounds(&text));
            }
            let mut world_assets: HashMap<String, Option<Arc<SmsAsset>>> = HashMap::new();
            for sound in &world_sounds {
                let key = sound.file_name.to_ascii_lowercase();
                if !world_assets.contains_key(&key) {
                    let asset =
                        resolve_in_dirs(std::slice::from_ref(&route_sound_dir), &sound.file_name)
                            .and_then(|sms_path| loader.load_asset(&sms_path, &extra_dirs).ok());
                    if asset.is_none() {
                        crate::content::missing_resource(
                            "Audio",
                            route_sound_dir.join(&sound.file_name),
                            &format!(
                                "world sound SMS {} missing or unreadable; that world sound is skipped",
                                sound.file_name
                            ),
                        );
                    }
                    world_assets.insert(key, asset);
                }
            }
            for sound in &world_sounds {
                let key = sound.file_name.to_ascii_lowercase();
                let Some(Some(asset)) = world_assets.get(&key) else {
                    continue;
                };
                if asset.streams.is_empty() || asset.present == 0 {
                    continue;
                }
                let (local, _, _) = openrails::align_real_point(track, sound.position);
                world_source_count += 1;
                let label = format!("world {}", asset.display);
                sources.push(make_source(
                    asset.clone(),
                    Placement::World { position: local },
                    label,
                ));
            }
        }
    }

    // Log loaded SMS and WAV files with counts.
    let mut loaded_sms = Vec::new();
    let mut assets_sorted: Vec<&Arc<SmsAsset>> = loader.assets.values().collect();
    assets_sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for asset in &assets_sorted {
        let line = format!(
            "{}: group {} ({} streams), {}/{} WAV present",
            asset.display,
            asset.group_index,
            asset.streams.len(),
            asset.present,
            asset.referenced
        );
        loaded_sms.push(line);
    }
    let mut loaded_wavs: Vec<String> = loader
        .loaded_wavs
        .iter()
        .map(|path| short_name(path))
        .collect();
    loaded_wavs.sort_by_key(|name| name.to_ascii_lowercase());
    loaded_wavs.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let mut sms_info = String::new();
    for asset in &assets_sorted {
        if !sms_info.is_empty() {
            sms_info.push_str("; ");
        }
        sms_info.push_str(&format!(
            "{} group {} ({} streams, {}/{} WAV)",
            asset.display,
            asset.group_index,
            asset.streams.len(),
            asset.present,
            asset.referenced
        ));
    }
    crate::content::info(
        "Audio",
        format!(
            "SMS loaded: {} file(s), {} WAV file(s) unique, {} missing WAV reference(s)",
            assets_sorted.len(),
            loaded_wavs.len(),
            loader.missing_refs
        ),
    );
    if !sms_info.is_empty() {
        crate::content::info("Audio", format!("SMS files: {sms_info}"));
    }
    if !loaded_wavs.is_empty() {
        crate::content::info("Audio", format!("WAV files: {}", loaded_wavs.join(", ")));
    }
    crate::content::info(
        "Audio",
        format!(
            "SMS sources: {} train source(s) ({} with audio), {} route world source(s) from .ws files; {}",
            train_source_count,
            train_sources_with_audio,
            world_source_count,
            if train_sources_with_audio > 0 {
                "OpenRails SMS playback active for the train"
            } else {
                "no train SMS audio, built-in fallback sounds active"
            }
        ),
    );

    let train_sms_active = train_sources_with_audio > 0;
    let loaded_count = assets_sorted.len();
    let wav_count = loaded_wavs.len();
    let missing_refs = loader.missing_refs;

    let panel_text = format!(
        "SOUND FILES  (F4 to close)\nLoaded: {loaded_count} SMS, {wav_count} WAV unique, {missing_refs} missing\n\nSources:\n{}\n\nFiles:\n{}",
        if loaded_sms.is_empty() {
            "none".to_string()
        } else {
            loaded_sms.join("\n")
        },
        if loaded_wavs.is_empty() {
            "none".to_string()
        } else {
            loaded_wavs.join(", ")
        }
    );

    let panel_line_count = panel_text.lines().count();
    commands
        .spawn((
            SessionEntity,
            SoundInfoPanel,
            Node {
                position_type: PositionType::Absolute,
                right: px(12),
                top: px(150),
                width: px(430),
                max_height: px(520),
                padding: UiRect::axes(px(10), px(8)),
                flex_direction: FlexDirection::Column,
                overflow: Overflow::clip(),
                border_radius: BorderRadius::all(px(8)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.015, 0.025, 0.045, 0.84)),
            Visibility::Hidden,
        ))
        .with_children(|panel| {
            panel.spawn((
                SoundInfoText,
                Text::new(panel_text),
                TextFont::from_font_size(9.5),
                TextColor(Color::srgb(0.82, 0.90, 0.92)),
            ));
        });

    let _ = settings;
    let prev_reverser = match state.reverser {
        Reverser::Forward => 1,
        Reverser::Neutral => 0,
        Reverser::Reverse => -1,
    };
    SmsAudio {
        train_sms_active,
        sources,
        handles: loader.handles,
        wav_infos: loader.infos,
        loaded_sms,
        loaded_wav_names: loaded_wavs,
        missing_refs,
        world_source_count,
        train_source_count,
        muted: false,
        show_info: false,
        rpm_ratio: 0.0,
        prev_throttle: state.throttle,
        prev_brake: state.brake,
        prev_reverser,
        events: Vec::new(),
        rng: 0x9E37_79B9_7F4A_7C15,
        panel_line_count,
    }
}

// --- Runtime helpers --------------------------------------------------------

fn activation_allows(activation: &Activation, viewpoint: Viewpoint) -> bool {
    match viewpoint {
        Viewpoint::Cab => activation.cab,
        Viewpoint::External => activation.external,
    }
}

fn inverse_distance_gain(distance: f32, deactivation_distance: f32) -> f32 {
    let max_distance = if deactivation_distance > 0.0 {
        deactivation_distance.min(MAX_DISTANCE_M)
    } else {
        MAX_DISTANCE_M
    }
    .max(REFERENCE_DISTANCE_M + 1.0);
    let rolloff = REFERENCE_DISTANCE_M * (1.0 / GAIN_AT_MAX_DISTANCE - 1.0)
        / (max_distance - REFERENCE_DISTANCE_M);
    if distance <= REFERENCE_DISTANCE_M {
        1.0
    } else {
        let gain = REFERENCE_DISTANCE_M
            / (REFERENCE_DISTANCE_M + rolloff * (distance - REFERENCE_DISTANCE_M));
        gain.max(GAIN_AT_MAX_DISTANCE)
    }
}

fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(2_685_821_657_736_338_717)
}

fn rand_range(state: &mut u64, min: f32, max: f32) -> f32 {
    let unit = (next_rand(state) >> 11) as f32 / ((1u64 << 53) as f32);
    min + unit * (max - min)
}

fn pick_file(
    files: &[String],
    random: bool,
    file_index: &mut usize,
    rng: &mut u64,
) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let index = if random {
        (next_rand(rng) as usize) % files.len()
    } else {
        *file_index = (*file_index + 1) % files.len();
        *file_index
    };
    Some(files[index].clone())
}

fn base_volume(
    stream: &StreamRt,
    env: &SoundEnv,
    group_volume: f32,
    base_gain: f32,
    master: f32,
) -> f32 {
    let mut volume = group_volume * stream.volume * base_gain * master;
    for curve in &stream.def.volume_curves {
        volume *= curve.eval_env(env);
    }
    if volume.is_finite() {
        volume.clamp(0.0, 4.0)
    } else {
        0.0
    }
}

fn playback_speed(stream: &StreamRt, info: &WavInfo, stereo: bool, env: &SoundEnv) -> f32 {
    let Some(curve) = &stream.def.frequency_curve else {
        return 1.0;
    };
    let target_hz = curve.eval_env(env);
    let rate = info.sample_rate.max(1) as f32;
    let mut speed = if target_hz.abs() > 1e-3 {
        target_hz / rate
    } else {
        1.0
    };
    // OpenRails/MSTS Stereo() rule: a mono WAV in a Stereo() group is doubled
    // to stereo and played at twice the frequency curve value.
    if stereo && info.channels == 1 {
        speed *= 2.0;
    }
    if speed.is_finite() && speed > 0.0 {
        speed.clamp(0.05, 4.0)
    } else {
        1.0
    }
}

fn spatial_volume(base: f32, is_3d: bool, distance: f32) -> f32 {
    if is_3d {
        // Bevy/rodio's spatial player multiplies by 1/d^2. Compensate so the
        // final gain follows the OpenRails inverse-distance formula above.
        base * distance.max(1.0).powi(2)
    } else {
        base
    }
}

fn trigger_fire(
    trigger: &Trigger,
    enabled: bool,
    prev: &mut f32,
    timer: &mut Option<f32>,
    env: &SoundEnv,
    events: &[u32],
    dt: f32,
    rng: &mut u64,
) -> Option<(String, Vec<Action>, Option<f32>)> {
    match trigger {
        Trigger::Initial { .. } => None,
        Trigger::Variable {
            variable,
            dir,
            threshold,
            actions,
        } => {
            let now = env.value(*variable);
            let was = *prev;
            *prev = now;
            if enabled && crossed(*dir, was, now, *threshold) {
                let direction = match dir {
                    TriggerDir::IncPast => "Inc_Past",
                    TriggerDir::DecPast => "Dec_Past",
                };
                let name = match variable {
                    Variable::Distance => "Distance",
                    Variable::Speed => "Speed",
                    Variable::Variable1 => "Variable1",
                    Variable::Variable2 => "Variable2",
                    Variable::Variable3 => "Variable3",
                    Variable::BrakeCyl => "BrakeCyl",
                    Variable::CurveForce => "CurveForce",
                    Variable::Other => "Other",
                };
                Some((
                    format!("{name}_{direction} {threshold}"),
                    actions.clone(),
                    None,
                ))
            } else {
                None
            }
        }
        Trigger::Discrete { id, actions } => {
            if enabled && events.contains(id) {
                Some((format!("Discrete {id}"), actions.clone(), None))
            } else {
                None
            }
        }
        Trigger::Random {
            delay_min,
            delay_max,
            volume_min,
            volume_max,
            actions,
        } => {
            if !enabled {
                return None;
            }
            let remaining = match *timer {
                Some(value) => value,
                None => {
                    let value = rand_range(rng, *delay_min, *delay_max);
                    *timer = Some(value);
                    value
                }
            };
            let remaining = remaining - dt;
            if remaining <= 0.0 {
                let next_delay = rand_range(rng, *delay_min, *delay_max).max(0.05);
                *timer = Some(next_delay);
                let volume = rand_range(rng, *volume_min, *volume_max);
                Some((
                    format!("Random ({}..{} s)", delay_min, delay_max),
                    actions.clone(),
                    Some(volume),
                ))
            } else {
                *timer = Some(remaining);
                None
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_action(
    action: Action,
    reason: &str,
    source_index: usize,
    source_label: &str,
    stream_index: usize,
    stream: &mut StreamRt,
    asset: &SmsAsset,
    env: &SoundEnv,
    base_gain: f32,
    master: f32,
    is_3d: bool,
    distance: f32,
    position: Vec3,
    handles: &HashMap<PathBuf, Handle<AudioSource>>,
    wav_infos: &HashMap<PathBuf, WavInfo>,
    commands: &mut Commands,
    rng: &mut u64,
) {
    match action {
        Action::PlayOneShot { files, random } => {
            let Some(name) = pick_file(&files, random, &mut stream.file_index, rng) else {
                return;
            };
            let Some(Some(path)) = asset.resolved.get(&name.to_ascii_lowercase()) else {
                return;
            };
            let (Some(handle), Some(info)) = (handles.get(path), wav_infos.get(path)) else {
                return;
            };
            let base = base_volume(stream, env, asset.group_volume, base_gain, master);
            let speed = playback_speed(stream, info, asset.stereo, env);
            let volume = spatial_volume(base, is_3d, distance);
            commands.spawn((
                SessionEntity,
                SmsOneShot {
                    owner: source_index,
                },
                AudioPlayer(handle.clone()),
                PlaybackSettings {
                    mode: PlaybackMode::Despawn,
                    volume: Volume::Linear(volume),
                    speed,
                    spatial: is_3d,
                    ..default()
                },
                Transform::from_translation(position),
            ));
            crate::content::info(
                "Audio",
                format!(
                    "played {} stream {} {} [{}] one-shot",
                    source_label,
                    stream_index,
                    short_name(path),
                    reason
                ),
            );
        }
        Action::StartLoop { files, random } | Action::StartLoopRelease { files, random } => {
            let Some(name) = pick_file(&files, random, &mut stream.file_index, rng) else {
                return;
            };
            let Some(Some(path)) = asset.resolved.get(&name.to_ascii_lowercase()) else {
                return;
            };
            let path = path.clone();
            if stream.loop_entity.is_some() && stream.loop_file.as_deref() == Some(path.as_path()) {
                return;
            }
            if let Some(old) = stream.loop_entity.take() {
                commands.entity(old).try_despawn();
            }
            let (Some(handle), Some(info)) = (handles.get(&path), wav_infos.get(&path)) else {
                stream.loop_file = None;
                return;
            };
            let base = base_volume(stream, env, asset.group_volume, base_gain, master);
            let speed = playback_speed(stream, info, asset.stereo, env);
            let volume = spatial_volume(base, is_3d, distance);
            let entity = commands
                .spawn((
                    SessionEntity,
                    AudioPlayer(handle.clone()),
                    PlaybackSettings {
                        mode: PlaybackMode::Loop,
                        volume: Volume::Linear(volume),
                        speed,
                        spatial: is_3d,
                        ..default()
                    },
                    Transform::from_translation(position),
                ))
                .id();
            stream.loop_entity = Some(entity);
            stream.loop_file = Some(path.clone());
            crate::content::info(
                "Audio",
                format!(
                    "played {} stream {} {} [{}] loop",
                    source_label,
                    stream_index,
                    short_name(&path),
                    reason
                ),
            );
        }
        Action::ReleaseLoopRelease | Action::ReleaseLoopReleaseWithJump => {
            if let Some(entity) = stream.loop_entity.take() {
                commands.entity(entity).try_despawn();
                let file = stream
                    .loop_file
                    .take()
                    .map(|p| short_name(&p))
                    .unwrap_or_default();
                crate::content::info(
                    "Audio",
                    format!(
                        "released {} stream {} {} [{}]",
                        source_label, stream_index, file, reason
                    ),
                );
            }
        }
        Action::EnableTrigger(index) => {
            if index >= 1 && index <= stream.enabled.len() {
                stream.enabled[index - 1] = true;
            }
        }
        Action::DisableTrigger(index) => {
            if index >= 1 && index <= stream.enabled.len() {
                stream.enabled[index - 1] = false;
            }
        }
        Action::SetStreamVolume(volume) => {
            stream.volume = volume.max(0.0);
        }
    }
}

fn source_state_at(
    state: &TrainState,
    track: &TrackPath,
    camera: CameraMode,
    camera_position: Vec3,
    placement: Placement,
) -> (Vec3, Viewpoint, f32) {
    match placement {
        Placement::Vehicle {
            center_offset,
            index,
        } => {
            let sample = track.sample((state.s_front - center_offset).max(0.0));
            let position = sample.position + Vec3::Y * 1.5;
            let viewpoint = if camera == CameraMode::Cab && index == 0 {
                Viewpoint::Cab
            } else {
                Viewpoint::External
            };
            (position, viewpoint, sample.curvature.abs())
        }
        Placement::World { position } => {
            let viewpoint = if camera == CameraMode::Cab {
                Viewpoint::Cab
            } else {
                Viewpoint::External
            };
            (Vec3::from_array(position), viewpoint, 0.0)
        }
        Placement::Unspatial => {
            let viewpoint = if camera == CameraMode::Cab {
                Viewpoint::Cab
            } else {
                Viewpoint::External
            };
            (camera_position, viewpoint, 0.0)
        }
    }
}

// --- Update -----------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn update_sms_audio(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<TrainState>,
    track: Res<TrackPath>,
    rig: Res<CameraRig>,
    paused: Res<Paused>,
    mut settings: ResMut<Settings>,
    mut sms: ResMut<SmsAudio>,
    camera: Query<&GlobalTransform, With<MainCamera>>,
    mut sinks: Query<&mut AudioSink>,
    one_shots: Query<(Entity, &SmsOneShot)>,
    mut panel_roots: Query<&mut Visibility, With<SoundInfoPanel>>,
    mut panel_texts: Query<&mut Text, With<SoundInfoText>>,
) {
    let dt = time.delta_secs().min(0.1);
    let camera_transform = camera
        .single()
        .copied()
        .unwrap_or(GlobalTransform::IDENTITY);
    let camera_position = camera_transform.translation();
    let camera_mode = rig.mode;

    // Keys: O mute, -/= master volume, F4 sound file panel.
    if keys.just_pressed(KeyCode::KeyO) {
        sms.muted = !sms.muted;
        crate::content::info(
            "Audio",
            format!("Sound mute: {}", if sms.muted { "on" } else { "off" }),
        );
    }
    let mut volume_changed = false;
    if keys.just_pressed(KeyCode::Minus) {
        settings.master_volume = (settings.master_volume - 0.1).clamp(0.0, 1.0);
        volume_changed = true;
    }
    if keys.just_pressed(KeyCode::Equal) {
        settings.master_volume = (settings.master_volume + 0.1).clamp(0.0, 1.0);
        volume_changed = true;
    }
    if volume_changed {
        settings.save();
        crate::content::info(
            "Audio",
            format!("Master volume: {:.0}%", settings.master_volume * 100.0),
        );
    }
    if keys.just_pressed(KeyCode::F4) {
        sms.show_info = !sms.show_info;
    }
    for mut visibility in &mut panel_roots {
        *visibility = if sms.show_info {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
    if sms.show_info {
        let status = if sms.muted { "MUTED" } else { "on" };
        for mut text in &mut panel_texts {
            text.0 = format!(
                "SOUND FILES  (F4 to close)\nMaster {} {:.0}% | {} sources ({} train, {} world) | mute O, volume -/=\nLoaded: {} SMS, {} WAV unique, {} missing\n\nSources:\n{}\n\nFiles:\n{}",
                status,
                settings.master_volume * 100.0,
                sms.sources.len(),
                sms.train_source_count,
                sms.world_source_count,
                sms.loaded_sms.len(),
                sms.loaded_wav_names.len(),
                sms.missing_refs,
                if sms.loaded_sms.is_empty() {
                    "none".to_string()
                } else {
                    sms.loaded_sms.join("\n")
                },
                if sms.loaded_wav_names.is_empty() {
                    "none".to_string()
                } else {
                    sms.loaded_wav_names.join(", ")
                }
            );
        }
    }

    // Discrete events: horn, bell, throttle, reverser, brake controls.
    sms.events.clear();
    if keys.just_pressed(KeyCode::Space) {
        sms.events.push(8);
    }
    if keys.just_released(KeyCode::Space) {
        sms.events.push(9);
    }
    if keys.just_pressed(KeyCode::KeyH) {
        sms.events.push(10);
    }
    if keys.just_released(KeyCode::KeyH) {
        sms.events.push(11);
    }
    if state.throttle != sms.prev_throttle {
        sms.events.push(16);
        sms.prev_throttle = state.throttle;
    }
    if state.brake > sms.prev_brake {
        sms.events.extend([21, 142, 17, 14]);
    } else if state.brake < sms.prev_brake {
        sms.events.extend([140, 143, 17, 54, 141]);
    }
    sms.prev_brake = state.brake;
    let reverser_code = match state.reverser {
        Reverser::Forward => 1,
        Reverser::Neutral => 0,
        Reverser::Reverse => -1,
    };
    if reverser_code != sms.prev_reverser {
        sms.events.push(15);
        sms.prev_reverser = reverser_code;
    }

    // Engine RPM ratio (Variable2) follows the throttle with a short lag.
    let target_ratio = state.throttle_fraction();
    let step = 0.15 * dt;
    sms.rpm_ratio += (target_ratio - sms.rpm_ratio).clamp(-step, step);
    sms.rpm_ratio = sms.rpm_ratio.clamp(0.0, 1.0);

    let base_env = SoundEnv {
        speed_mps: state.speed_mps.abs(),
        variable1: state.throttle_fraction(),
        variable2: sms.rpm_ratio,
        variable3: 0.0,
        brake_psi: state.brake_fraction() * 100.0,
        curve_force_n: 0.0,
        distance_sq: 0.0,
    };
    let master = if paused.0 || sms.muted {
        0.0
    } else {
        settings.master_volume.clamp(0.0, 1.0)
    };
    let vehicle_count = state.train.vehicles.len().max(1) as f32;
    let mass_per_vehicle = state.mass_kg / vehicle_count;

    let mut inactive_owners: Vec<usize> = Vec::new();
    {
        let SmsAudio {
            sources,
            handles,
            wav_infos,
            events,
            rng,
            ..
        } = &mut *sms;
        for (source_index, source) in sources.iter_mut().enumerate() {
            let asset = source.asset.clone();
            let (position, viewpoint, curvature) = source_state_at(
                &state,
                &track,
                camera_mode,
                camera_position,
                source.placement,
            );
            let distance = camera_position.distance(position);
            let in_range = match source.placement {
                Placement::Unspatial => true,
                _ => {
                    let limit = asset.activation.distance_m;
                    limit <= 0.0 || distance <= limit
                }
            };
            let active = activation_allows(&asset.activation, viewpoint) && in_range;

            if !active {
                if source.active {
                    source.active = false;
                    inactive_owners.push(source_index);
                    for stream in &mut source.streams {
                        if let Some(entity) = stream.loop_entity.take() {
                            commands.entity(entity).try_despawn();
                        }
                        stream.loop_file = None;
                    }
                }
                continue;
            }

            let mut env = base_env;
            env.distance_sq = distance * distance;
            env.curve_force_n = mass_per_vehicle * base_env.speed_mps.powi(2) * curvature;

            let is_3d = matches!(
                source.placement,
                Placement::Vehicle { .. } | Placement::World { .. }
            ) && asset.activation.external
                && !asset.ignore_3d
                && !asset.stereo;
            let distance_gain = if is_3d {
                inverse_distance_gain(distance, asset.deactivation.distance_m)
            } else {
                1.0
            };
            let external_attenuation = if camera_mode == CameraMode::Cab
                && asset.activation.external
                && matches!(source.placement, Placement::Vehicle { .. })
            {
                EXTERNAL_PASS_THROUGH
            } else {
                1.0
            };
            let base_gain = distance_gain * external_attenuation;

            if !source.active {
                source.active = true;
                for stream_index in 0..source.streams.len() {
                    let stream = &mut source.streams[stream_index];
                    stream.prev.fill(0.0);
                    // Start variable triggers at the current value so crossing
                    // triggers do not fire on the first active frame.
                    for (index, trigger) in stream.def.triggers.iter().enumerate() {
                        if let Some(prev) = stream.prev.get_mut(index) {
                            if let Trigger::Variable { variable, .. } = trigger {
                                *prev = env.value(*variable);
                            }
                        }
                    }
                    stream.random_timer.fill(None);
                    if let Some(entity) = stream.loop_entity.take() {
                        commands.entity(entity).try_despawn();
                    }
                    stream.loop_file = None;
                    let actions: Vec<Vec<Action>> = stream
                        .def
                        .triggers
                        .iter()
                        .filter_map(|trigger| match trigger {
                            Trigger::Initial { actions } => Some(actions.clone()),
                            _ => None,
                        })
                        .collect();
                    for list in actions {
                        for action in list {
                            run_action(
                                action,
                                "Initial_Trigger",
                                source_index,
                                &source.label,
                                stream_index,
                                stream,
                                &asset,
                                &env,
                                base_gain,
                                master,
                                is_3d,
                                distance,
                                position,
                                handles,
                                wav_infos,
                                &mut commands,
                                rng,
                            );
                        }
                    }
                }
            }

            // Triggers, then update every active loop with curves.
            for stream_index in 0..source.streams.len() {
                let trigger_count = source.streams[stream_index].def.triggers.len();
                for trigger_index in 0..trigger_count {
                    let enabled = source.streams[stream_index]
                        .enabled
                        .get(trigger_index)
                        .copied()
                        .unwrap_or(true);
                    let fired = {
                        let stream = &mut source.streams[stream_index];
                        let trigger = &stream.def.triggers[trigger_index];
                        let prev = stream.prev.get_mut(trigger_index);
                        let timer = stream.random_timer.get_mut(trigger_index);
                        match (prev, timer) {
                            (Some(prev), Some(timer)) => {
                                trigger_fire(trigger, enabled, prev, timer, &env, events, dt, rng)
                            }
                            _ => None,
                        }
                    };
                    let Some((reason, actions, random_volume)) = fired else {
                        continue;
                    };
                    let stream = &mut source.streams[stream_index];
                    if let Some(volume) = random_volume {
                        stream.volume = volume.max(0.0);
                    }
                    for action in actions {
                        run_action(
                            action,
                            &reason,
                            source_index,
                            &source.label,
                            stream_index,
                            stream,
                            &asset,
                            &env,
                            base_gain,
                            master,
                            is_3d,
                            distance,
                            position,
                            handles,
                            wav_infos,
                            &mut commands,
                            rng,
                        );
                    }
                }

                let stream = &source.streams[stream_index];
                let Some(entity) = stream.loop_entity else {
                    continue;
                };
                let Some(wav_path) = stream.loop_file.as_ref() else {
                    continue;
                };
                let (Some(info), Ok(mut sink)) = (wav_infos.get(wav_path), sinks.get_mut(entity))
                else {
                    continue;
                };
                let base = base_volume(stream, &env, asset.group_volume, base_gain, master);
                let volume = spatial_volume(base, is_3d, distance);
                let speed = playback_speed(stream, info, asset.stereo, &env);
                sink.set_volume(Volume::Linear(volume));
                sink.set_speed(speed);
            }
        }
    }

    // Stop one-shots of sources that became inactive (for example switching
    // from external view into the cab and back).
    if !inactive_owners.is_empty() {
        for (entity, one_shot) in &one_shots {
            if inactive_owners.contains(&one_shot.owner) {
                commands.entity(entity).try_despawn();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_distance_gain_matches_openrails_endpoints() {
        let near = inverse_distance_gain(4.0, 2000.0);
        assert_eq!(near, 1.0);
        let at_ref = inverse_distance_gain(8.0, 2000.0);
        assert!((at_ref - 1.0).abs() < 1e-5);
        let at_max = inverse_distance_gain(2000.0, 3000.0);
        assert!((at_max - 0.025).abs() < 1e-4);
        let mid = inverse_distance_gain(100.0, 2000.0);
        assert!(mid < 1.0 && mid > 0.025);
        // A shorter deactivation distance reaches the floor sooner.
        let short = inverse_distance_gain(100.0, 500.0);
        assert!(short < mid);
        let at_short_max = inverse_distance_gain(500.0, 500.0);
        assert!((at_short_max - 0.025).abs() < 1e-4);
    }

    #[test]
    fn curve_volume_and_frequency_follow_sms_values() {
        let stream = StreamRt::new(SmsStream {
            priority: 0,
            volume: 1.0,
            triggers: Vec::new(),
            volume_curves: vec![sms::Curve {
                variable: Variable::Speed,
                points: vec![(0.0, 0.0), (10.0, 1.0)],
            }],
            frequency_curve: Some(sms::Curve {
                variable: Variable::Speed,
                points: vec![(0.0, 44100.0), (20.0, 88200.0)],
            }),
        });
        let env = SoundEnv {
            speed_mps: 5.0,
            ..default()
        };
        let info = WavInfo {
            sample_rate: 44100,
            channels: 1,
            bits: 16,
            frames: 100,
        };
        assert!((base_volume(&stream, &env, 1.0, 1.0, 1.0) - 0.5).abs() < 1e-6);
        // At 5 m/s the frequency curve gives 55125 Hz: ratio 1.25.
        // A mono WAV in a Stereo() group doubles that ratio.
        let mono_stereo = playback_speed(&stream, &info, true, &env);
        assert!((mono_stereo - 2.5).abs() < 1e-5);
        let mono_normal = playback_speed(&stream, &info, false, &env);
        assert!((mono_normal - 1.25).abs() < 1e-5);
        // A stereo WAV is not doubled in a Stereo() group.
        let stereo_info = WavInfo {
            channels: 2,
            ..info
        };
        let stereo_speed = playback_speed(&stream, &stereo_info, true, &env);
        assert!((stereo_speed - 1.25).abs() < 1e-5);
    }

    #[test]
    fn trigger_crossings_fire_once_and_random_uses_timer() {
        let mut rng = 1u64;
        let trigger = Trigger::Variable {
            variable: Variable::Speed,
            dir: TriggerDir::IncPast,
            threshold: 4.0,
            actions: vec![Action::ReleaseLoopRelease],
        };
        let mut prev = 0.0;
        let mut timer = None;
        let mut env = SoundEnv {
            speed_mps: 3.0,
            ..default()
        };
        assert!(
            trigger_fire(
                &trigger,
                true,
                &mut prev,
                &mut timer,
                &env,
                &[],
                0.1,
                &mut rng
            )
            .is_none()
        );
        env.speed_mps = 5.0;
        assert!(
            trigger_fire(
                &trigger,
                true,
                &mut prev,
                &mut timer,
                &env,
                &[],
                0.1,
                &mut rng
            )
            .is_some()
        );
        env.speed_mps = 6.0;
        assert!(
            trigger_fire(
                &trigger,
                true,
                &mut prev,
                &mut timer,
                &env,
                &[],
                0.1,
                &mut rng
            )
            .is_none()
        );

        let random = Trigger::Random {
            delay_min: 1.0,
            delay_max: 2.0,
            volume_min: 0.4,
            volume_max: 0.8,
            actions: vec![Action::ReleaseLoopRelease],
        };
        let mut prev = 0.0;
        let mut timer = None;
        let mut fired = false;
        for _ in 0..100 {
            if let Some((_, _, volume)) = trigger_fire(
                &random,
                true,
                &mut prev,
                &mut timer,
                &env,
                &[],
                0.1,
                &mut rng,
            ) {
                let volume = volume.unwrap();
                assert!((0.4..=0.8).contains(&volume));
                fired = true;
                break;
            }
        }
        assert!(fired);
    }

    #[test]
    fn case_insensitive_join_and_resolve_work_on_linux() {
        let base = std::env::temp_dir().join(format!("sms-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("Sound")).unwrap();
        fs::write(base.join("Sound/Test.WAV"), b"x").unwrap();
        let found = join_ci(&base, "sound\\test.wav").unwrap();
        assert_eq!(short_name(&found), "Test.WAV");
        assert!(resolve_in_dirs(&[base.join("Sound")], "test.wav").is_some());
        assert!(resolve_in_dirs(&[base.clone()], "../outside.wav").is_none());
        let _ = fs::remove_dir_all(&base);
    }
}
