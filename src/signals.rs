//! Lineside signals and the AWS-style warning.
//!
//! Signals sit between blocks. Each signal protects the block up to the next
//! signal. Its aspect is:
//! - Danger: the player's own train is in that block, or a train ahead is in
//!   that block.
//! - Caution: the next signal is not Green, or a switch in that block is set
//!   to its branch.
//! - Green: otherwise.
//! Signals never stop the train. They only show an aspect and give a cue.
//!
//! AWS (off by default in Settings): when the train passes a Caution or
//! Danger signal, a horn sounds and a sunflower lamp shows on the HUD. Press
//! X to cancel it.

use bevy::{
    audio::{AudioPlayer, PlaybackMode, PlaybackSettings, Volume},
    prelude::*,
};
use std::collections::HashMap;

use crate::{
    audio::AudioBank,
    route::TrackPath,
    settings::{AppState, Settings},
    train::{KeepState, ReloadKeep, Reverser, TrainState},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    Green,
    Caution,
    Danger,
}

impl Aspect {
    pub fn label(self) -> &'static str {
        match self {
            Aspect::Green => "Green",
            Aspect::Caution => "Caution",
            Aspect::Danger => "Danger",
        }
    }

    pub fn colour(self) -> Color {
        match self {
            Aspect::Green => Color::srgb(0.20, 0.92, 0.38),
            Aspect::Caution => Color::srgb(1.0, 0.66, 0.12),
            Aspect::Danger => Color::srgb(1.0, 0.22, 0.18),
        }
    }
}

#[derive(Resource, Default, Debug, Clone)]
pub struct SignalState {
    pub aspects: Vec<Aspect>,
    pub next_index: Option<usize>,
    pub next_aspect: Option<Aspect>,
    pub next_distance_m: f32,
    /// Name, distance, and true when the switch is set to its branch.
    pub next_switch: Option<(String, f32, bool)>,
    pub notice: String,
    /// What the player is told to press when a switch or AWS state changes.
    pub picked: usize,
}

#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct AwsState {
    pub active: bool,
}

#[derive(Component)]
pub struct SignalLamp {
    pub index: usize,
    /// Distance along the track of the signal site this lamp belongs to.
    pub s: f32,
}

#[derive(Resource)]
pub struct SignalMaterials {
    pub green: Handle<StandardMaterial>,
    pub amber: Handle<StandardMaterial>,
    pub danger: Handle<StandardMaterial>,
    pub off: Handle<StandardMaterial>,
}

/// Aspect of every signal for the current train position.
pub fn compute_aspects(
    track: &TrackPath,
    s_front: f32,
    consist_len: f32,
    branches: &[String],
) -> Vec<Aspect> {
    let signals = &track.signals;
    let count = signals.len();
    let mut out = vec![Aspect::Green; count];
    let tail = s_front - consist_len;
    for i in (0..count).rev() {
        let start = signals[i].at_m;
        let end = signals.get(i + 1).map(|s| s.at_m).unwrap_or(track.length);
        if end <= start {
            out[i] = Aspect::Green;
            continue;
        }
        let own = s_front > start + 5.0 && tail < end;
        let ahead = track
            .trains_ahead
            .iter()
            .any(|t| t.at_m + t.length_m > start && t.at_m < end);
        let branch = track.switches.iter().any(|sw| {
            sw.at_m > start && sw.at_m < end && branches.iter().any(|name| *name == sw.name)
        });
        let next_not_green = out.get(i + 1).is_some_and(|a| *a != Aspect::Green);
        out[i] = if own || ahead {
            Aspect::Danger
        } else if next_not_green || branch {
            Aspect::Caution
        } else {
            Aspect::Green
        };
    }
    out
}

/// Signal the train is running towards, and its distance in metres.
pub fn next_signal(track: &TrackPath, s_front: f32, forward: bool) -> Option<(usize, f32)> {
    if forward {
        track
            .signals
            .iter()
            .enumerate()
            .find(|(_, s)| s.at_m > s_front + 1.0)
            .map(|(i, s)| (i, s.at_m - s_front))
    } else {
        track
            .signals
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| s.at_m < s_front - 1.0)
            .map(|(i, s)| (i, s_front - s.at_m))
    }
}

/// Switch ahead of the train (wraps to the first switch after the last one).
pub fn next_switch(track: &TrackPath, s_front: f32, forward: bool) -> Option<(usize, f32)> {
    if track.switches.is_empty() {
        return None;
    }
    let found = if forward {
        track
            .switches
            .iter()
            .enumerate()
            .find(|(_, sw)| sw.at_m > s_front + 2.0)
            .or_else(|| track.switches.iter().enumerate().next())
    } else {
        track
            .switches
            .iter()
            .enumerate()
            .rev()
            .find(|(_, sw)| sw.at_m < s_front - 2.0)
            .or_else(|| track.switches.iter().enumerate().next_back())
    };
    found.map(|(i, sw)| (i, (sw.at_m - s_front).abs()))
}

fn cue(commands: &mut Commands, sound: Handle<AudioSource>, volume: f32) {
    commands.spawn((
        AudioPlayer(sound),
        PlaybackSettings {
            mode: PlaybackMode::Despawn,
            volume: Volume::Linear(volume),
            ..default()
        },
    ));
}

/// Update aspects, the HUD signal state, cues, AWS and the switch picker key.
#[allow(clippy::too_many_arguments)]
pub fn update_signals(
    track: Res<TrackPath>,
    state: Res<TrainState>,
    mut settings: ResMut<Settings>,
    mut signal_state: ResMut<SignalState>,
    mut aws: ResMut<AwsState>,
    bank: Option<Res<AudioBank>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    mut reload: ResMut<ReloadKeep>,
    mut next_state: ResMut<NextState<AppState>>,
    mut previous: Local<Option<(f32, Vec<Aspect>, Option<(usize, Aspect)>)>>,
) {
    let forward = state.reverser == Reverser::Forward;
    let branches = &settings.branch_switches;
    let aspects = compute_aspects(&track, state.s_front, state.consist_length, branches);
    let next = next_signal(&track, state.s_front, forward);
    let next_aspect = next.and_then(|(i, _)| aspects.get(i).copied());
    signal_state.aspects = aspects.clone();
    signal_state.next_index = next.map(|(i, _)| i);
    signal_state.next_aspect = next_aspect;
    signal_state.next_distance_m = next.map(|(_, d)| d).unwrap_or(0.0);
    signal_state.next_switch = next_switch(&track, state.s_front, forward).map(|(i, dist)| {
        let sw = &track.switches[i];
        let branch = settings.branch_switches.iter().any(|name| *name == sw.name);
        (sw.name.clone(), dist, branch)
    });

    if let Some(prev) = previous.as_ref() {
        let (prev_s, _prev_aspects, prev_next) = prev;
        let jump = (state.s_front - *prev_s).abs();
        if jump > 100.0 {
            // Restart or resume: drop the warning state without a cue.
            aws.active = false;
            signal_state.notice.clear();
        } else {
            // Passed signal: cue and AWS when the aspect is not Green.
            let low = state.s_front.min(*prev_s);
            let high = state.s_front.max(*prev_s);
            for (i, sig) in track.signals.iter().enumerate() {
                let passed = low < sig.at_m && sig.at_m <= high;
                if !passed {
                    continue;
                }
                let aspect = aspects.get(i).copied().unwrap_or(Aspect::Green);
                if aspect != Aspect::Green {
                    info!(
                        "Passed signal {} at {:.0} m: {}",
                        i + 1,
                        sig.at_m,
                        aspect.label()
                    );
                    if let Some(bank) = bank.as_ref() {
                        cue(&mut commands, bank.aws.clone(), 0.85);
                    }
                    if settings.aws_enabled {
                        aws.active = true;
                        info!("AWS warning: sunflower on, press X to cancel");
                        crate::content::info(
                            "Audio",
                            format!(
                                "AWS warning tone played at signal {} ({})",
                                i + 1,
                                aspect.label()
                            ),
                        );
                    }
                }
            }
            // Next signal aspect changed: bell cue.
            if let (Some((now_i, _)), Some(now_aspect)) = (next, next_aspect) {
                let changed = match prev_next {
                    Some((old_i, old_aspect)) => *old_i != now_i || *old_aspect != now_aspect,
                    None => true,
                };
                if changed {
                    if let Some(bank) = bank.as_ref() {
                        cue(&mut commands, bank.horn.clone(), 0.25);
                    }
                }
            }
        }
    }
    previous.replace((
        state.s_front,
        aspects,
        next.map(|(i, _)| (i, next_aspect.unwrap_or(Aspect::Green))),
    ));

    // AWS cancel.
    if keys.just_pressed(KeyCode::KeyX) && aws.active {
        aws.active = false;
        info!("AWS cancelled");
    }
    if !settings.aws_enabled {
        aws.active = false;
    }

    // Switch picker: G sets the next switch to Normal or Branch and saves.
    // When the switch is still ahead of the train the path ahead is rebuilt
    // straight away and the train keeps its place, speed and controls. When
    // the train is on or past the switch, the current path is kept and the
    // new position takes effect at the next switch.
    if keys.just_pressed(KeyCode::KeyG) {
        if let Some((index, _dist)) = next_switch(&track, state.s_front, forward) {
            let sw = &track.switches[index];
            let position = settings
                .branch_switches
                .iter()
                .position(|name| *name == sw.name);
            let now_branch = position.is_none();
            if let Some(pos) = position {
                settings.branch_switches.remove(pos);
            } else {
                settings.branch_switches.push(sw.name.clone());
            }
            settings.save();
            let label = if now_branch {
                sw.branch_label.as_str()
            } else {
                "Normal"
            };
            let ahead_m = if forward {
                sw.at_m - state.s_front
            } else {
                state.s_front - sw.at_m
            };
            signal_state.picked = index;
            if ahead_m > 25.0 {
                reload.0 = Some(KeepState {
                    s_front: state.s_front,
                    speed_mps: state.speed_mps,
                    throttle: state.throttle,
                    brake: state.brake,
                    reverser: state.reverser,
                });
                signal_state.notice = format!(
                    "Switch '{}' set to {} - path ahead rebuilt now (in {:.0} m)",
                    sw.name, label, ahead_m
                );
                info!("Live switch change: {}", signal_state.notice);
                next_state.set(AppState::Restarting);
            } else {
                signal_state.notice = format!(
                    "Switch '{}' set to {} - train is on or past it: takes effect at the next switch",
                    sw.name, label
                );
                info!("Live switch change deferred: {}", signal_state.notice);
            }
        }
    }
}

/// Colour the lamp on each signal post to match the current aspect.
pub fn update_signal_lamps(
    signal_state: Res<SignalState>,
    track: Option<Res<TrackPath>>,
    materials: Option<Res<SignalMaterials>>,
    mut lamps: Query<(&SignalLamp, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    let Some(mats) = materials else {
        return;
    };
    for (lamp, mut material) in &mut lamps {
        // Streamed route lamps carry their track distance; find the nearest
        // signal site so the lamp follows the same aspect as the HUD logic.
        let mut index = lamp.index;
        if let Some(track) = track.as_ref() {
            if let Some((found, site)) = track.signals.iter().enumerate().min_by(|a, b| {
                (a.1.at_m - lamp.s)
                    .abs()
                    .total_cmp(&(b.1.at_m - lamp.s).abs())
            }) {
                if (site.at_m - lamp.s).abs() < 8.0 {
                    index = found;
                }
            }
        }
        let aspect = signal_state
            .aspects
            .get(index)
            .copied()
            .unwrap_or(Aspect::Green);
        material.0 = match aspect {
            Aspect::Green => mats.green.clone(),
            Aspect::Caution => mats.amber.clone(),
            Aspect::Danger => mats.danger.clone(),
        };
    }
}

/// Scale the signal lamp glow with the night factor from the shared
/// environment visuals: dimmer in daylight, full glow at night. Open World
/// sets that night factor from the solar position and the time override.
pub fn update_signal_glow(
    visuals: Option<Res<crate::environment::EnvironmentVisuals>>,
    mats: Option<Res<SignalMaterials>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut last: Local<Option<f32>>,
) {
    let Some(mats) = mats else {
        return;
    };
    let night = visuals
        .as_ref()
        .map(|v| v.night)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let glow = 0.35 + 0.65 * night;
    if last.is_some_and(|l| (l - glow).abs() < 0.002) {
        return;
    }
    *last = Some(glow);
    for (handle, colour, base) in [
        (&mats.green, [0.15, 0.95, 0.35], 5.0_f32),
        (&mats.amber, [1.0, 0.62, 0.10], 5.0),
        (&mats.danger, [1.0, 0.15, 0.12], 5.5),
    ] {
        if let Some(mut m) = materials.get_mut(handle) {
            let lin = Color::srgb(colour[0], colour[1], colour[2]).to_linear();
            m.emissive = LinearRgba::new(
                lin.red * base * glow,
                lin.green * base * glow,
                lin.blue * base * glow,
                1.0,
            );
        }
    }
}

/// Spawn a signal post and head for every signal in the route.
/// Returns the lamp materials so the lamp colour can change with the aspect.
pub fn signal_materials(materials: &mut Assets<StandardMaterial>) -> SignalMaterials {
    let mat = |materials: &mut Assets<StandardMaterial>, colour: Color, emissive: f32| {
        materials.add(StandardMaterial {
            base_color: colour,
            emissive: if emissive > 0.0 {
                LinearRgba::new(
                    colour.to_linear().red * emissive,
                    colour.to_linear().green * emissive,
                    colour.to_linear().blue * emissive,
                    1.0,
                )
            } else {
                LinearRgba::BLACK
            },
            perceptual_roughness: 0.7,
            ..default()
        })
    };
    let green = mat(materials, Color::srgb(0.15, 0.95, 0.35), 5.0);
    let amber = mat(materials, Color::srgb(1.0, 0.62, 0.10), 5.0);
    let danger = mat(materials, Color::srgb(1.0, 0.15, 0.12), 5.5);
    let off = mat(materials, Color::srgb(0.05, 0.05, 0.05), 0.0);
    SignalMaterials {
        green,
        amber,
        danger,
        off,
    }
}

/// Spawn a signal post and head for every signal in the route.
/// Returns the lamp materials so the lamp colour can change with the aspect.
pub fn spawn_signal_posts(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    track: &TrackPath,
) -> SignalMaterials {
    let mats = signal_materials(materials);
    let (green, amber, danger, off) = (
        mats.green.clone(),
        mats.amber.clone(),
        mats.danger.clone(),
        mats.off.clone(),
    );
    let post = materials.add(StandardMaterial {
        base_color: Color::srgb(0.42, 0.44, 0.46),
        metallic: 0.3,
        perceptual_roughness: 0.6,
        ..default()
    });
    let head = materials.add(StandardMaterial {
        base_color: Color::srgb(0.04, 0.04, 0.045),
        perceptual_roughness: 0.8,
        ..default()
    });
    let post_mesh = meshes.add(Cylinder::new(0.085, 4.4));
    let head_mesh = meshes.add(Cuboid::new(0.56, 1.25, 0.22));
    let lamp_mesh = meshes.add(Sphere::new(0.15).mesh().uv(10, 6));
    for (index, signal) in track.signals.iter().enumerate() {
        let sample = track.sample(signal.at_m);
        // Stand the post outside the loading gauge of the line it controls.
        let offset = crate::openworld::clearance::clearance_half_width() + 0.5;
        let base = sample.position + sample.right() * offset;
        commands
            .spawn((
                Transform::from_translation(base + Vec3::Y * 2.2)
                    .with_rotation(Quat::from_rotation_y(sample.heading)),
                Visibility::default(),
            ))
            .with_children(|parent| {
                parent.spawn((
                    Mesh3d(post_mesh.clone()),
                    MeshMaterial3d(post.clone()),
                    Transform::default(),
                ));
                parent.spawn((
                    Mesh3d(head_mesh.clone()),
                    MeshMaterial3d(head.clone()),
                    Transform::from_xyz(0.0, 1.85, 0.0),
                ));
                parent.spawn((
                    Mesh3d(lamp_mesh.clone()),
                    MeshMaterial3d(off.clone()),
                    SignalLamp {
                        index,
                        s: signal.at_m,
                    },
                    Transform::from_xyz(0.0, 1.60, -0.16),
                ));
            });
    }
    mats
}

/// Pick the branch state for every switch name; true is Branch.
pub fn branch_map(track: &TrackPath, branches: &[String]) -> HashMap<String, bool> {
    track
        .switches
        .iter()
        .map(|sw| {
            (
                sw.name.clone(),
                branches.iter().any(|name| *name == sw.name),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{AheadTrain, RouteSwitch, SignalSite, TrackPath};

    fn test_track() -> TrackPath {
        let mut track = TrackPath::from_parts_profile(
            "Signals".to_string(),
            "test".to_string(),
            vec![("line".to_string(), 2000.0, 0.0, 0.0)],
            100.0,
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        track.signals = vec![
            SignalSite {
                name: "S1".to_string(),
                at_m: 300.0,
            },
            SignalSite {
                name: "S2".to_string(),
                at_m: 800.0,
            },
            SignalSite {
                name: "S3".to_string(),
                at_m: 1300.0,
            },
        ];
        track
    }

    #[test]
    fn green_until_a_train_ahead_or_own_train_changes_it() {
        let mut track = test_track();
        // Train at the start, line clear: all green.
        assert_eq!(
            compute_aspects(&track, 0.0, 40.0, &[]),
            vec![Aspect::Green, Aspect::Green, Aspect::Green]
        );
        // Own train passes S1 and sits in the block after it: S1 Danger.
        let own = compute_aspects(&track, 400.0, 40.0, &[]);
        assert_eq!(own[0], Aspect::Danger);
        assert_eq!(own[1], Aspect::Green);
        // A train ahead in the block between S2 and S3: S2 Danger, S1 Caution.
        track.trains_ahead = vec![AheadTrain {
            at_m: 1000.0,
            length_m: 60.0,
        }];
        let ahead = compute_aspects(&track, 0.0, 40.0, &[]);
        assert_eq!(ahead, vec![Aspect::Caution, Aspect::Danger, Aspect::Green]);
        // Switch set to branch inside the last block makes S2 Caution.
        track.trains_ahead.clear();
        track.switches = vec![RouteSwitch {
            name: "J1".to_string(),
            at_m: 1000.0,
            branch_label: "Loop".to_string(),
            rejoin_m: 0.0,
        }];
        let switched = compute_aspects(&track, 0.0, 40.0, &["J1".to_string()]);
        assert_eq!(
            switched,
            vec![Aspect::Caution, Aspect::Caution, Aspect::Green]
        );
    }

    #[test]
    fn next_signal_and_switch_work_in_both_directions() {
        let track = test_track();
        assert_eq!(next_signal(&track, 100.0, true), Some((0, 200.0)));
        assert_eq!(next_signal(&track, 100.0, false), None);
        assert_eq!(next_signal(&track, 900.0, false), Some((1, 100.0)));
        assert_eq!(next_signal(&track, 1400.0, true), None);
        assert_eq!(
            compute_aspects(&track, 1900.0, 40.0, &[])[2],
            Aspect::Danger
        );
    }
}
