//! Sound: diesel engine, brake squeal, horn, rail joints and wind.
//!
//! Every sound is generated in code as 16-bit mono WAV data at start-up, so
//! the repository needs no binary audio files and every sound is CC0.
//! Looping sounds follow throttle, speed and brake. The horn and rail clacks
//! are positional (3D) sounds played at the locomotive.

use bevy::{
    audio::{
        AudioPlayer, AudioSink, AudioSinkPlayback, AudioSource, PlaybackSettings, SpatialListener,
        Volume,
    },
    prelude::*,
};
use std::f32::consts::TAU;
use std::sync::Arc;

use crate::{
    camera::MainCamera,
    route::TrackPath,
    settings::{Paused, SessionEntity, Settings},
    train::TrainState,
    trains::TrainKind,
};

const SAMPLE_RATE: u32 = 22_050;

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

// --- Sound generation -------------------------------------------------------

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

fn generate(seconds: f32, mut sample: impl FnMut(f32, &mut u64) -> f32) -> AudioSource {
    let count = (seconds * SAMPLE_RATE as f32) as usize;
    let mut rng = 0x5EED_1234_ABCD_0001_u64;
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let t = index as f32 / SAMPLE_RATE as f32;
        samples.push(sample(t, &mut rng) * 0.85);
    }
    AudioSource {
        bytes: Arc::from(wav(&samples)),
    }
}

pub fn generate_sounds() -> [AudioSource; 8] {
    // All loop frequencies complete a whole number of cycles per loop.
    let idle = generate(2.0, |t, rng| {
        // Slow, lumpy diesel idle with a light mechanical rattle.
        0.34 * (TAU * 30.0 * t).sin()
            + 0.26 * (TAU * 60.0 * t + 0.3 * (TAU * 6.0 * t).sin()).sin()
            + 0.12 * (TAU * 90.0 * t + 1.3 * (TAU * 6.0 * t).sin()).sin()
            + 0.05 * (TAU * 180.0 * t).sin()
            + 0.035 * lcg(rng) * (0.6 + 0.4 * (TAU * 12.0 * t).sin())
    });
    let load = generate(2.0, |t, rng| {
        // Harder, faster-working diesel under load: more harmonics and roar.
        0.30 * (TAU * 48.0 * t).sin()
            + 0.24 * (TAU * 96.0 * t + 0.5 * (TAU * 16.0 * t).sin()).sin()
            + 0.18 * (TAU * 144.0 * t).sin()
            + 0.12 * (TAU * 192.0 * t + 0.8 * (TAU * 16.0 * t).sin()).sin()
            + 0.08 * (TAU * 240.0 * t + 0.4 * (TAU * 32.0 * t).sin()).sin()
            + 0.05 * lcg(rng) * (0.7 + 0.3 * (TAU * 8.0 * t).sin())
    });
    let wind = generate(3.0, |t, rng| {
        // Rolling air noise: many steady partials with a slow swell.
        let mut value = 0.0;
        for k in 1..=36 {
            let freq = k as f32 * 37.0;
            let phase = k as f32 * 2.399;
            value += (TAU * freq * t + phase).sin() / (k as f32).sqrt();
        }
        0.09 * value * (0.65 + 0.35 * (TAU * t / 3.0).sin()) + 0.02 * lcg(rng)
    });
    let squeal = generate(1.0, |t, rng| {
        // Brake block squeal: two close high tones with a little flutter.
        0.30 * (TAU * 2100.0 * t + 0.5 * (TAU * 9.0 * t).sin()).sin()
            + 0.22 * (TAU * 2330.0 * t + 0.4 * (TAU * 11.0 * t).sin()).sin()
            + 0.08 * (TAU * 4200.0 * t).sin()
            + 0.02 * lcg(rng)
    });
    let horn = generate(1.2, |t, _| {
        // Two-tone British diesel horn.
        let envelope = ((t / 1.2).clamp(0.0, 1.0) * std::f32::consts::PI)
            .sin()
            .powf(0.35);
        let tone = |f: f32| {
            (TAU * f * t).sin() + 0.4 * (TAU * 2.0 * f * t).sin() + 0.2 * (TAU * 3.0 * f * t).sin()
        };
        envelope * (0.33 * tone(311.0) + 0.30 * tone(370.0))
    });
    let aws = generate(1.0, |t, _| {
        // British AWS warning tone: a rapid two-tone horn repeated twice.
        let mut value = 0.0;
        for start in [0.0_f32, 0.5] {
            let u = t - start;
            if u >= 0.0 && u < 0.32 {
                let envelope = ((u / 0.32) * std::f32::consts::PI).sin().powf(0.5);
                let tone = |f: f32| {
                    (TAU * f * u).sin()
                        + 0.35 * (TAU * 2.0 * f * u).sin()
                        + 0.15 * (TAU * 3.0 * f * u).sin()
                };
                value += envelope * (0.34 * tone(760.0) + 0.30 * tone(960.0));
            }
        }
        value
    });
    let clack = generate(0.26, |t, rng| {
        // Wheel over a rail joint: two low thumps and a short metallic rattle.
        let mut value = 0.0;
        for start in [0.0_f32, 0.095] {
            let u = t - start;
            if u >= 0.0 && u < 0.13 {
                value += (-u * 34.0).exp()
                    * (0.55 * (TAU * 68.0 * u).sin() + 0.30 * (TAU * 130.0 * u).sin())
                    + (-u * 60.0).exp() * 0.18 * lcg(rng);
            }
        }
        value
    });
    let hum = generate(2.0, |t, rng| {
        // Electric traction hum: low transformer drone with a rising inverter
        // whine and a little air noise.
        0.34 * (TAU * 100.0 * t).sin()
            + 0.22 * (TAU * 200.0 * t + 0.4 * (TAU * 5.0 * t).sin()).sin()
            + 0.14 * (TAU * 300.0 * t).sin()
            + 0.10 * (TAU * 600.0 * t + 0.8 * (TAU * 10.0 * t).sin()).sin()
            + 0.06 * (TAU * 1200.0 * t).sin()
            + 0.02 * lcg(rng)
    });
    [idle, load, wind, squeal, horn, aws, clack, hum]
}

// --- Setup and update -------------------------------------------------------

pub fn setup_audio(
    mut commands: Commands,
    mut sources: ResMut<Assets<AudioSource>>,
    settings: Res<Settings>,
) {
    let [idle, load, wind, squeal, horn, aws, clack, hum] = generate_sounds();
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

    info!(
        "Audio ready: 8 generated sounds, master volume {:.0}%",
        settings.master_volume * 100.0
    );
    crate::content::info(
        "Audio",
        format!(
            "8 generated sounds (engine idle/load, wind, squeal, horn, AWS, rail clack, electric hum); master volume {:.0}%; sound device is opened by Bevy audio (ALSA/PipeWire)",
            settings.master_volume * 100.0
        ),
    );
    commands.insert_resource(bank);
    commands.insert_resource(ClackTracker::default());
}

/// Follow throttle, brake and speed with the loops, and play horn and rail
/// joints at the locomotive when asked.
pub fn update_audio(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<TrainState>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    paused: Res<Paused>,
    bank: Option<Res<AudioBank>>,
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
    let throttle = state.throttle_fraction();
    let brake = state.brake_fraction();
    // Engine note rises with throttle and with road speed.
    let engine_speed =
        0.85 + 0.55 * throttle + 0.35 * (kmh / 145.0).min(1.0) + 0.15 * state.reverser.sign().abs();
    let electric = state.train.kind == TrainKind::Electric;
    let idle_volume = 0.42 * (1.0 - 0.55 * throttle) + 0.12 * (1.0 - (kmh / 40.0).min(1.0));
    let load_volume = 0.20 + 0.55 * throttle + 0.18 * (kmh / 120.0).min(1.0);
    let hum_volume = 0.12 + 0.30 * throttle + 0.22 * (kmh / 200.0).min(1.0);
    let hum_speed = 0.75 + 0.7 * throttle + 0.45 * (kmh / 200.0).min(1.0);
    // Wind is the background ambience: always a light bed, rising with speed.
    let wind_volume = 0.05 + 0.28 * (kmh / 140.0).min(1.0).powf(1.4);
    let squeal_amount = (brake - 0.15).max(0.0)
        * (1.0 - (kmh / 42.0).clamp(0.0, 1.0))
        * (kmh / 4.0).clamp(0.0, 1.0);
    let squeal_volume = 0.55 * squeal_amount;

    for (kind, mut sink) in &mut loops {
        let (volume, speed) = match kind {
            LoopKind::EngineIdle => (if electric { 0.0 } else { idle_volume }, engine_speed),
            LoopKind::EngineLoad => (if electric { 0.0 } else { load_volume }, engine_speed),
            LoopKind::Wind => (wind_volume, 0.8 + 0.5 * (kmh / 140.0).min(1.0)),
            LoopKind::BrakeSqueal => (squeal_volume, 0.85 + 0.3 * brake),
            LoopKind::ElectricHum => (if electric { hum_volume } else { 0.0 }, hum_speed),
        };
        sink.set_volume(Volume::Linear((volume * master).clamp(0.0, 1.0)));
        sink.set_speed(speed.clamp(0.5, 2.2));
    }

    let loco_pos = track
        .sample((state.s_front - state.loco_center_offset).max(0.0))
        .position
        + Vec3::Y * 1.5;

    // Horn on Space.
    if keys.just_pressed(KeyCode::Space) && master > 0.0 {
        commands.spawn((
            SessionEntity,
            AudioPlayer(bank.horn.clone()),
            PlaybackSettings {
                mode: bevy::audio::PlaybackMode::Despawn,
                volume: Volume::Linear(0.9 * master),
                spatial: true,
                ..default()
            },
            Transform::from_translation(loco_pos + Vec3::Y * 2.2),
        ));
    }

    // Rail joints every 18 m (a typical jointed rail length).
    let s = state.s_front;
    if !tracker.initialized {
        tracker.last_s = s;
        tracker.initialized = true;
    }
    let joint = 18.0_f32;
    if (s - tracker.last_s).abs() < 5.0
        && ((s / joint).floor() - (tracker.last_s / joint).floor()).abs() >= 1.0
    {
        let level = (0.25 + 0.65 * (kmh / 100.0).min(1.0)) * master;
        if level > 0.02 && kmh > 1.0 {
            commands.spawn((
                SessionEntity,
                AudioPlayer(bank.clack.clone()),
                PlaybackSettings {
                    mode: bevy::audio::PlaybackMode::Despawn,
                    volume: Volume::Linear(level),
                    speed: 0.85 + 0.3 * (kmh / 140.0).min(1.0),
                    spatial: true,
                    ..default()
                },
                Transform::from_translation(loco_pos),
            ));
        }
    }
    tracker.last_s = s;
    let _ = time;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_wavs_are_valid_and_not_silent() {
        let sounds = generate_sounds();
        for sound in &sounds {
            let bytes: &[u8] = &sound.bytes;
            assert!(bytes.len() > 44);
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WAVE");
            assert_eq!(&bytes[36..40], b"data");
            let data_len =
                u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
            assert_eq!(data_len, bytes.len() - 44);
            // At least some samples must be clearly non-zero.
            let peak = bytes[44..]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
                .max()
                .unwrap_or(0);
            assert!(peak > 1000, "sound is too quiet: peak {peak}");
        }
    }
}
