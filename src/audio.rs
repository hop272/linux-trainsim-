//! Sound: diesel engine, brake squeal, horn, rail joints and wind.
//!
//! Ready-made 44.1 kHz, 16-bit mono WAV files live in `assets/sounds/` and are
//! loaded at session start. If a file is missing or unreadable, the same sound
//! is generated in code instead, so the game never runs without that sound.
//! Every sound is CC0. Looping sounds follow throttle, speed and brake; the
//! horn, AWS warning and rail clacks are short effects played at the loco.

use bevy::{
    audio::{
        AudioPlayer, AudioSink, AudioSinkPlayback, AudioSource, PlaybackSettings, SpatialListener,
        Volume,
    },
    prelude::*,
};
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{
    camera::MainCamera,
    route::TrackPath,
    settings::{Paused, SessionEntity, Settings},
    train::TrainState,
    trains::TrainKind,
};

const SAMPLE_RATE: u32 = 44_100;

/// File name for each sound, in the same order as [`generate_sounds`].
const SOUND_FILES: [&str; 8] = [
    "idle.wav",
    "load.wav",
    "wind.wav",
    "squeal.wav",
    "horn.wav",
    "aws.wav",
    "clack.wav",
    "hum.wav",
];

#[derive(Resource, Debug, Clone)]
pub struct AudioBank {
    pub idle: Handle<AudioSource>,
    pub load: Handle<AudioSource>,
    pub wind: Handle<AudioSource>,
    pub squeal: Handle<AudioSource>,
    pub horn: Handle<AudioSource>,
    /// AWS warning tone played when the train passes a Caution or Danger signal.
    pub aws: Handle<AudioSource>,
    pub clack: Handle<AudioSource>,
    /// Electric traction hum (overhead line), used instead of diesel sound.
    pub hum: Handle<AudioSource>,
}

#[derive(Component, Clone, Copy, Debug)]
pub enum LoopKind {
    EngineIdle,
    EngineLoad,
    Wind,
    BrakeSqueal,
    ElectricHum,
}

#[derive(Resource, Debug, Default)]
pub struct ClackTracker {
    last_s: f32,
    initialized: bool,
}

// --- Ready-made files -------------------------------------------------------

fn candidate_sound_paths(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push = |path: PathBuf| {
        if !out.contains(&path) {
            out.push(path);
        }
    };
    if let Ok(cwd) = std::env::current_dir() {
        push(cwd.join("assets/sounds").join(name));
        push(cwd.join("../assets/sounds").join(name));
        push(cwd.join("../../assets/sounds").join(name));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent();
        for _ in 0..4 {
            if let Some(parent) = dir {
                push(parent.join("assets/sounds").join(name));
                dir = parent.parent();
            }
        }
    }
    push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("assets/sounds")
            .join(name),
    );
    out
}

/// Check that bytes are a playable RIFF/WAVE file with a non-empty data chunk.
fn wav_is_playable(bytes: &[u8]) -> bool {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return false;
    }
    let mut pos = 12usize;
    let mut has_fmt = false;
    let mut data_len = 0usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let start = pos + 8;
        if start.saturating_add(len) > bytes.len() {
            return false;
        }
        if id == b"fmt " && len >= 16 {
            has_fmt = true;
        } else if id == b"data" {
            data_len = len;
        }
        pos = start + len + (len & 1);
    }
    has_fmt && data_len > 0
}

/// Read one ready-made WAV file. Returns `None` when the file is missing or
/// cannot be used, so the caller can use the generated fallback.
fn load_sound_file(name: &str) -> Option<Vec<u8>> {
    for path in candidate_sound_paths(name) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if wav_is_playable(&bytes) {
            return Some(bytes);
        }
    }
    None
}

/// Check one explicit folder for a sound file. Used by the loader and by the
/// missing-resource tests.
fn load_sound_from_folder(folder: &Path, name: &str) -> Result<Vec<u8>, String> {
    let path = folder.join(name);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !wav_is_playable(&bytes) {
        return Err(format!("{}: not a playable WAV file", path.display()));
    }
    Ok(bytes)
}

/// Load all eight sounds from one folder. A missing or unreadable WAV logs a
/// warning naming its path and uses the generated fallback for that sound.
/// Returns the sources and how many came from files.
pub fn load_sounds_from_folder(folder: &Path) -> ([AudioSource; 8], usize) {
    let generated = generate_sounds();
    let mut out: Vec<AudioSource> = Vec::with_capacity(8);
    let mut from_files = 0usize;
    for (index, source) in generated.into_iter().enumerate() {
        match load_sound_from_folder(folder, SOUND_FILES[index]) {
            Ok(bytes) => {
                from_files += 1;
                out.push(source_from_bytes(bytes));
            }
            Err(reason) => {
                crate::content::missing_resource(
                    "Audio",
                    folder.join(SOUND_FILES[index]),
                    &format!("sound {reason}; using generated fallback sound"),
                );
                out.push(source);
            }
        }
    }
    let sources: [AudioSource; 8] = out
        .try_into()
        .unwrap_or_else(|_| unreachable!("there are eight sounds"));
    (sources, from_files)
}

fn source_from_bytes(bytes: Vec<u8>) -> AudioSource {
    AudioSource {
        bytes: Arc::from(bytes),
    }
}

/// Load all eight sounds: ready-made files first, generated fallback second.
/// Returns the sources and how many came from files.
pub fn load_sounds() -> ([AudioSource; 8], usize) {
    let generated = generate_sounds();
    let mut out: Vec<AudioSource> = Vec::with_capacity(8);
    let mut from_files = 0usize;
    for (index, source) in generated.into_iter().enumerate() {
        match load_sound_file(SOUND_FILES[index]) {
            Some(bytes) => {
                from_files += 1;
                out.push(source_from_bytes(bytes));
            }
            None => {
                let path = candidate_sound_paths(SOUND_FILES[index])
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| PathBuf::from(SOUND_FILES[index]));
                crate::content::missing_resource(
                    "Audio",
                    path,
                    &format!(
                        "ready-made sound {} missing or unreadable; using generated fallback sound",
                        SOUND_FILES[index]
                    ),
                );
                out.push(source);
            }
        }
    }
    let sources: [AudioSource; 8] = out
        .try_into()
        .unwrap_or_else(|_| unreachable!("there are eight sounds"));
    (sources, from_files)
}

// --- Generated fallback -----------------------------------------------------

fn lcg(state: &mut u64) -> f32 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 40) as u32) as f32 / ((1_u32 << 24) as f32) * 2.0 - 1.0
}

fn wav(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32_767.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Generate a sound in code. The sample function receives the time in seconds
/// and a deterministic random source. Peak is normalised to 0.80.
fn generate(seconds: f32, mut sample: impl FnMut(f32, &mut u64) -> f32) -> AudioSource {
    let count = (seconds * SAMPLE_RATE as f32) as usize;
    let mut rng = 0x5EED_1234_ABCD_0001_u64;
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let t = index as f32 / SAMPLE_RATE as f32;
        samples.push(sample(t, &mut rng));
    }
    // Remove DC and scale to 0.8 peak so the fallback matches the files.
    let mean = samples.iter().sum::<f32>() / samples.len().max(1) as f32;
    for value in &mut samples {
        *value -= mean;
    }
    let peak = samples
        .iter()
        .fold(0.0_f32, |top, value| top.max(value.abs()));
    if peak > 1e-6 {
        let gain = 0.80 / peak;
        for value in &mut samples {
            *value *= gain;
        }
    }
    source_from_bytes(wav(&samples))
}

/// Like [`generate`], but circularly crossfades the tail into the head so a
/// looping sound has no click at the loop point.
fn generate_loop(
    seconds: f32,
    xfade: f32,
    mut sample: impl FnMut(f32, &mut u64) -> f32,
) -> AudioSource {
    let length = (seconds * SAMPLE_RATE as f32) as usize;
    let fade = (xfade * SAMPLE_RATE as f32) as usize;
    let count = length + fade;
    let mut rng = 0x5EED_1234_ABCD_0001_u64;
    let mut raw = Vec::with_capacity(count);
    for index in 0..count {
        let t = index as f32 / SAMPLE_RATE as f32;
        raw.push(sample(t, &mut rng));
    }
    let mut samples = raw[..length].to_vec();
    for i in 0..fade.min(length) {
        let a = i as f32 / fade as f32;
        samples[i] = raw[i] * a + raw[length + i] * (1.0 - a);
    }
    let mean = samples.iter().sum::<f32>() / samples.len().max(1) as f32;
    for value in &mut samples {
        *value -= mean;
    }
    let peak = samples
        .iter()
        .fold(0.0_f32, |top, value| top.max(value.abs()));
    if peak > 1e-6 {
        let gain = 0.80 / peak;
        for value in &mut samples {
            *value *= gain;
        }
    }
    source_from_bytes(wav(&samples))
}

/// Choose a frequency that completes a whole number of cycles in `seconds`.
fn cyclic(freq: f32, seconds: f32) -> f32 {
    (freq * seconds).round().max(1.0) / seconds
}

fn one_pole(x: f32, state: &mut f32, cutoff: f32) -> f32 {
    let a = 1.0 - (-TAU * cutoff / SAMPLE_RATE as f32).exp();
    *state += a * (x - *state);
    *state
}

pub fn generate_sounds() -> [AudioSource; 8] {
    // All loop frequencies complete a whole number of cycles per loop.
    let idle = generate_loop(3.0, 0.18, |t, rng| {
        let f0 = cyclic(28.0, 3.0);
        let phase = TAU * f0 * t + 0.10 * (TAU * 6.0 * t).sin();
        let mut value = 0.0;
        for n in 1..=8 {
            let a = 1.0 / (n as f32).powf(1.15);
            value += a * (phase * n as f32 + n as f32 * 0.7).sin();
        }
        let mut lp = 0.0;
        let noise = one_pole(lcg(rng), &mut lp, 380.0);
        let pulse = (0.5 + 0.5 * (TAU * f0 * t + 0.6).sin()).powi(3);
        value = 0.36 * value * (0.8 + 0.2 * (TAU * 6.0 * t).sin());
        value + 0.50 * noise * (0.30 + 0.70 * pulse) + 0.03 * (TAU * 132.0 * t).sin()
    });
    let load = generate_loop(3.0, 0.18, |t, rng| {
        let f0 = cyclic(44.0, 3.0);
        let phase = TAU * f0 * t + 0.14 * (TAU * 9.0 * t).sin();
        let mut value = 0.0;
        for n in 1..=10 {
            let a = 1.0 / (n as f32).powf(0.95);
            value += a * (phase * n as f32 + n as f32 * 0.9).sin();
        }
        let mut lp = 0.0;
        let noise = one_pole(lcg(rng), &mut lp, 900.0);
        let pulse = (0.5 + 0.5 * (TAU * f0 * t + 0.4).sin()).powi(2);
        let turbo = 0.06 * (TAU * cyclic(860.0, 3.0) * t + 0.8 * (TAU * 18.0 * t).sin()).sin();
        value = 0.33 * value;
        0.75 * (value + 0.55 * noise * (0.5 + 0.5 * pulse) + turbo).tanh()
    });
    let wind = generate_loop(4.0, 0.25, |t, rng| {
        let mut lp1 = 0.0;
        let mut lp2 = 0.0;
        let n = lcg(rng);
        let low = one_pole(n, &mut lp1, 700.0);
        let band = one_pole(n, &mut lp2, 2600.0) - low;
        let gust = 0.56 + 0.24 * (TAU * 0.25 * t).sin() + 0.14 * (TAU * 0.75 * t + 1.2).sin();
        0.9 * low * gust + 0.22 * band * (0.4 + 0.6 * gust)
    });
    let squeal = generate_loop(2.0, 0.20, |t, rng| {
        let mut lp = 0.0;
        let noise = lcg(rng);
        let scrape = one_pole(noise, &mut lp, 4800.0) - one_pole(noise, &mut lp, 1500.0);
        let flutter = 1.0 + 0.05 * (TAU * 7.5 * t).sin();
        let tones = 0.34 * (TAU * 2050.0 * t + 0.35 * (TAU * 11.0 * t).sin()).sin()
            + 0.24 * (TAU * 2390.0 * t + 0.3 * (TAU * 11.0 * t).sin() + 1.1).sin()
            + 0.13 * (TAU * 2980.0 * t + 2.3).sin();
        tones * flutter + 0.12 * scrape
    });
    let horn = generate(1.8, |t, _| {
        let attack = (t / 0.055).clamp(0.0, 1.0);
        let release = ((1.8 - t) / 0.28).clamp(0.0, 1.0);
        let envelope = attack * attack * (3.0 - 2.0 * attack) * release * release;
        let mut value = 0.0;
        for (i, f) in [233.08_f32, 311.13, 369.99, 415.30, 466.16]
            .iter()
            .enumerate()
        {
            let local = (t - i as f32 * 0.006).max(0.0);
            let phase = TAU * f * local + i as f32 * 0.6;
            value += 0.55
                * ((phase).sin()
                    + 0.62 * (2.0 * phase + 0.3).sin()
                    + 0.44 * (3.0 * phase + 0.6).sin()
                    + 0.30 * (4.0 * phase).sin()
                    + 0.18 * (5.0 * phase).sin());
        }
        envelope * (value * 0.26).tanh()
    });
    let aws = generate(1.0, |t, _| {
        let mut value = 0.0;
        for start in [0.0_f32, 0.5] {
            let u = t - start;
            if u >= 0.0 && u < 0.32 {
                let envelope = ((u / 0.32) * std::f32::consts::PI).sin().powf(0.55);
                let tone = |f: f32| {
                    (TAU * f * u).sin()
                        + 0.38 * (TAU * 2.0 * f * u).sin()
                        + 0.18 * (TAU * 3.0 * f * u).sin()
                        + 0.08 * (TAU * 4.0 * f * u).sin()
                };
                value += envelope * (0.50 * tone(760.0) + 0.46 * tone(960.0));
            }
        }
        value
    });
    let clack = generate(0.55, |t, rng| {
        let mut value = 0.0;
        for (start, gain, pitch) in [(0.0_f32, 1.0_f32, 1.0_f32), (0.112, 0.86, 0.94)] {
            let u = t - start;
            if u >= 0.0 {
                let thump = (-u * 26.0).exp()
                    * (0.8 * (TAU * 62.0 * pitch * u).sin()
                        + 0.46 * (TAU * 94.0 * pitch * u).sin());
                let ring = (-u * 24.0).exp()
                    * (0.2 * (TAU * 425.0 * pitch * u).sin()
                        + 0.14 * (TAU * 785.0 * pitch * u + 0.7).sin());
                let bang = (-u * 55.0).exp() * 0.5 * lcg(rng);
                value += gain * (thump + ring + bang);
            }
        }
        value
    });
    let hum = generate_loop(3.0, 0.18, |t, rng| {
        let mut lp = 0.0;
        let noise = one_pole(lcg(rng), &mut lp, 2200.0);
        let slow = 0.5 + 0.5 * (TAU * 1.5 * t).sin();
        let mut value = 0.0;
        for (n, a) in [
            (1, 1.0_f32),
            (2, 0.52),
            (3, 0.34),
            (4, 0.22),
            (5, 0.15),
            (6, 0.12),
        ] {
            value += a * (TAU * cyclic(100.0 * n as f32, 3.0) * t + n as f32 * 0.5).sin();
        }
        let inverter = 0.11 * (TAU * cyclic(1170.0, 3.0) * t + 0.7 * (TAU * 31.0 * t).sin()).sin();
        0.34 * value + inverter + 0.10 * noise * (0.65 + 0.35 * slow)
    });
    [idle, load, wind, squeal, horn, aws, clack, hum]
}

// --- Setup and update -------------------------------------------------------

pub fn setup_audio(
    mut commands: Commands,
    mut sources: ResMut<Assets<AudioSource>>,
    settings: Res<Settings>,
    state: Res<TrainState>,
    track: Res<TrackPath>,
    folder: Res<crate::world::RouteFolder>,
) {
    let ([idle, load, wind, squeal, horn, aws, clack, hum], from_files) = load_sounds();
    let bank = AudioBank {
        idle: sources.add(idle),
        load: sources.add(load),
        wind: sources.add(wind),
        squeal: sources.add(squeal),
        horn: sources.add(horn),
        aws: sources.add(aws),
        clack: sources.add(clack),
        hum: sources.add(hum),
    };

    // One positional listener at the camera and one moving source at the loco.
    commands.spawn((
        SessionEntity,
        SpatialListener::new(6.0),
        Transform::default(),
    ));

    let loops = [
        (LoopKind::EngineIdle, bank.idle.clone()),
        (LoopKind::EngineLoad, bank.load.clone()),
        (LoopKind::Wind, bank.wind.clone()),
        (LoopKind::BrakeSqueal, bank.squeal.clone()),
        (LoopKind::ElectricHum, bank.hum.clone()),
    ];
    for (kind, handle) in loops {
        commands.spawn((
            SessionEntity,
            kind,
            AudioPlayer(handle),
            PlaybackSettings {
                mode: bevy::audio::PlaybackMode::Loop,
                volume: Volume::Linear(0.0),
                ..default()
            },
        ));
    }

    let sms_audio = crate::sound_engine::setup_sms_audio(
        &mut commands,
        &mut sources,
        &state,
        &track,
        folder.0.as_deref(),
        &settings,
    );

    let generated = 8 - from_files;
    info!(
        "Audio ready: 8 fallback sounds ({from_files} ready-made WAV files, {generated} generated), master volume {:.0}%",
        settings.master_volume * 100.0
    );
    crate::content::info(
        "Audio",
        format!(
            "8 sounds ({from_files} ready-made WAV files from assets/sounds, {generated} generated fallback): engine idle/load, wind, brake squeal, five-chime horn, AWS, rail clack, electric hum; master volume {:.0}%; sound device is opened by Bevy audio (ALSA/PipeWire)",
            settings.master_volume * 100.0
        ),
    );
    commands.insert_resource(bank);
    commands.insert_resource(ClackTracker::default());
    commands.insert_resource(sms_audio);
}

/// Follow throttle, brake and speed with the loops, and play horn and rail
/// joints at the locomotive when asked.
#[allow(clippy::too_many_arguments)]
pub fn update_audio(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<TrainState>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    paused: Res<Paused>,
    bank: Option<Res<AudioBank>>,
    sms: Option<Res<crate::sound_engine::SmsAudio>>,
    mut tracker: ResMut<ClackTracker>,
    mut loops: Query<(&LoopKind, &mut AudioSink)>,
    mut cameras: Query<&GlobalTransform, (With<MainCamera>, Without<LoopKind>)>,
    mut listeners: Query<
        &mut Transform,
        (
            With<SpatialListener>,
            Without<MainCamera>,
            Without<LoopKind>,
        ),
    >,
) {
    let Some(bank) = bank else {
        return;
    };
    let sms_train_active = sms.as_ref().is_some_and(|sms| sms.train_sms_active);
    let master = if paused.0 {
        0.0
    } else {
        settings.master_volume.clamp(0.0, 1.0)
    };

    // Put the listener at the camera.
    if let Ok(camera) = cameras.single_mut() {
        if let Ok(mut listener) = listeners.single_mut() {
            *listener = camera.compute_transform();
        }
    }

    let kmh = state.speed_kmh();
    let speed = (kmh / 145.0).clamp(0.0, 1.0);
    let throttle = state.throttle_fraction();
    let brake = state.brake_fraction();
    // Engine note rises a little with throttle and road speed; the idle and
    // load layers crossfade instead of stacking at full volume.
    let engine_speed = (0.84 + 0.24 * throttle + 0.20 * speed).clamp(0.75, 1.35);
    let electric = state.train.kind == TrainKind::Electric;
    let idle_volume = (0.46 * (1.0 - 0.72 * throttle) + 0.10 * (1.0 - speed))
        * (1.0 - 0.25 * throttle)
        * (if electric { 0.0 } else { 1.0 });
    let load_volume =
        (0.10 + 0.62 * throttle + 0.20 * speed).min(0.88) * (if electric { 0.0 } else { 1.0 });
    let hum_volume = (0.12 + 0.34 * throttle + 0.22 * speed).min(0.72);
    let hum_speed = (0.78 + 0.55 * throttle + 0.38 * speed).clamp(0.7, 1.7);
    // Wind is a gentle bed that grows with speed.
    let wind_volume = 0.035 + 0.28 * speed.powf(1.35);
    let wind_speed = 0.82 + 0.42 * speed;
    // Brake squeal only when the brakes are well applied and wheels still turn.
    let squeal_gate = ((brake - 0.25) / 0.75).clamp(0.0, 1.0)
        * (kmh / 6.0).clamp(0.0, 1.0)
        * (1.0 - (kmh / 38.0).clamp(0.0, 1.0)).powf(0.7);
    let squeal_volume = 0.52 * squeal_gate;
    let squeal_speed = 0.88 + 0.28 * brake + 0.10 * (1.0 - (kmh / 38.0).clamp(0.0, 1.0));

    for (kind, mut sink) in &mut loops {
        let (volume, pitch) = if sms_train_active {
            (0.0, 1.0)
        } else {
            match kind {
                LoopKind::EngineIdle => (idle_volume, engine_speed),
                LoopKind::EngineLoad => (load_volume * (0.70 + 0.30 * engine_speed), engine_speed),
                LoopKind::Wind => (wind_volume, wind_speed),
                LoopKind::BrakeSqueal => (squeal_volume, squeal_speed),
                LoopKind::ElectricHum => (if electric { hum_volume } else { 0.0 }, hum_speed),
            }
        };
        sink.set_volume(Volume::Linear((volume * master).clamp(0.0, 1.0)));
        sink.set_speed(pitch.clamp(0.5, 2.2));
    }

    let loco_pos = track
        .sample((state.s_front - state.loco_center_offset).max(0.0))
        .position
        + Vec3::Y * 1.5;

    // Horn on Space: the ready-made five-chime recording, spatial at the loco.
    if keys.just_pressed(KeyCode::Space) && master > 0.01 && !sms_train_active {
        commands.spawn((
            SessionEntity,
            AudioPlayer(bank.horn.clone()),
            PlaybackSettings {
                mode: bevy::audio::PlaybackMode::Despawn,
                volume: Volume::Linear((0.95 * master).clamp(0.0, 1.0)),
                spatial: true,
                ..default()
            },
            Transform::from_translation(loco_pos + Vec3::Y * 2.2),
        ));
    }

    // Rail joints every 18 m. The clack file is a double hit (two bogies).
    let s = state.s_front;
    if !tracker.initialized || (s - tracker.last_s).abs() > 40.0 {
        tracker.last_s = s;
        tracker.initialized = true;
    }
    let joint = 18.0_f32;
    if (s - tracker.last_s).abs() < 5.0
        && ((s / joint).floor() - (tracker.last_s / joint).floor()).abs() >= 1.0
    {
        let level = (0.26 + 0.64 * (kmh / 105.0).min(1.0)) * master;
        if level > 0.02 && kmh > 1.5 && !paused.0 && !sms_train_active {
            commands.spawn((
                SessionEntity,
                AudioPlayer(bank.clack.clone()),
                PlaybackSettings {
                    mode: bevy::audio::PlaybackMode::Despawn,
                    volume: Volume::Linear(level.clamp(0.0, 1.0)),
                    speed: (0.86 + 0.30 * (kmh / 140.0).min(1.0)).clamp(0.7, 1.3),
                    spatial: true,
                    ..default()
                },
                Transform::from_translation(loco_pos - Vec3::Y * 0.9),
            ));
        }
    }
    tracker.last_s = s;
    let _ = time;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_info(bytes: &[u8]) -> (u32, u16, u16, usize) {
        assert!(wav_is_playable(bytes));
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
        let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        (rate, channels, bits, data_len)
    }

    #[test]
    fn generated_wavs_are_valid_and_not_silent() {
        let sounds = generate_sounds();
        for sound in &sounds {
            let bytes: &[u8] = &sound.bytes;
            assert!(bytes.len() > 44);
            let (rate, channels, bits, data_len) = wav_info(bytes);
            assert_eq!(rate, SAMPLE_RATE);
            assert_eq!(channels, 1);
            assert_eq!(bits, 16);
            assert_eq!(data_len, bytes.len() - 44);
            let peak = bytes[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(peak > 1000, "sound is too quiet: peak {peak}");
            assert!(peak < 32000, "sound clips: peak {peak}");
        }
    }

    #[test]
    fn ready_made_sound_files_exist_and_are_valid() {
        for name in SOUND_FILES {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("assets/sounds")
                .join(name);
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let (rate, channels, bits, data_len) = wav_info(&bytes);
            assert_eq!(rate, SAMPLE_RATE, "{name}");
            assert_eq!(channels, 1, "{name}");
            assert_eq!(bits, 16, "{name}");
            assert!(data_len > SAMPLE_RATE as usize / 5, "{name} is too short");
            let peak = bytes[44..44 + data_len]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!((18_000..=28_000).contains(&peak), "{name}: peak {peak}");
        }
    }

    #[test]
    fn missing_sound_folder_warns_and_uses_generated_fallback() {
        let dir = std::env::temp_dir().join(format!("lts_audio_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (sounds, from_files) = load_sounds_from_folder(&dir);
        assert_eq!(sounds.len(), 8);
        assert_eq!(from_files, 0);
        let missing = dir.join("horn.wav");
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&missing.display().to_string())
                    && line.contains("generated fallback sound")
            }),
            "missing sound warning: {lines:?}"
        );
        let generated = generate_sounds();
        assert!(wav_is_playable(&generated[4].bytes));
    }

    #[test]
    fn present_sound_folder_still_loads_files() {
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/sounds");
        let (sounds, from_files) = load_sounds_from_folder(&folder);
        assert_eq!(sounds.len(), 8);
        assert_eq!(from_files, 8);
    }

    #[test]
    fn missing_file_falls_back_to_generated_sound() {
        assert!(load_sound_file("no-such-sound-file.wav").is_none());
        let (sounds, from_files) = load_sounds();
        assert_eq!(sounds.len(), 8);
        assert_eq!(from_files, 8, "ready-made files should be picked up");
        let generated = generate_sounds();
        assert!(wav_is_playable(&generated[4].bytes));
        assert!(generated[4].bytes.len() > 100_000);
    }
}
