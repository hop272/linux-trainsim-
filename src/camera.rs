//! Camera views: driver's cab, chase, side, overhead, trackside and a free camera.
//!
//! The player changes view with the number keys (as in Open Rails):
//! 1 cab, 2 chase, 3 side, 4 overhead, 5 trackside, 6 free.
//! `C` toggles between cab and chase. `B` snaps the chase camera back behind
//! the train. Hold the right mouse button to look around in the cab or to
//! orbit the train in chase and free views. The mouse wheel zooms.

use bevy::{
    input::mouse::{MouseMotion, MouseWheel},
    prelude::*,
};

use crate::{
    route::TrackPath,
    settings::Settings,
    train::{CONSIST_LENGTH_M, TrainState},
};

/// Default look speed in radians per pixel of mouse movement.
pub const BASE_MOUSE_SENSITIVITY: f32 = 0.0026;

#[derive(Resource, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraMode {
    Cab,
    #[default]
    Chase,
    Side,
    Overhead,
    Trackside,
    Free,
}

impl CameraMode {
    pub fn toggled(self) -> Self {
        match self {
            CameraMode::Cab => CameraMode::Chase,
            _ => CameraMode::Cab,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CameraMode::Cab => "Cab view",
            CameraMode::Chase => "Chase cam",
            CameraMode::Side => "Side view",
            CameraMode::Overhead => "Overhead",
            CameraMode::Trackside => "Trackside",
            CameraMode::Free => "Free cam",
        }
    }
}

pub use crate::world::MainCamera;

/// Where the player is looking. All angles are in radians.
#[derive(Resource, Debug, Clone)]
pub struct CameraRig {
    pub mode: CameraMode,
    /// Orbit around the train in chase view. Zero yaw is directly behind.
    pub chase_yaw: f32,
    pub chase_pitch: f32,
    pub chase_distance: f32,
    /// Driver's head angle in cab view. Zero looks straight down the track.
    pub cab_yaw: f32,
    pub cab_pitch: f32,
    /// Free camera position and look angles. `None` until first used.
    pub free_pos: Option<Vec3>,
    pub free_yaw: f32,
    pub free_pitch: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: CameraMode::Chase,
            chase_yaw: 0.0,
            chase_pitch: 0.30,
            chase_distance: 27.0,
            cab_yaw: 0.0,
            cab_pitch: -0.02,
            free_pos: None,
            free_yaw: 0.0,
            free_pitch: 0.0,
        }
    }
}

impl CameraRig {
    /// Select a view. Entering a view starts it from a useful default.
    pub fn set_mode(&mut self, mode: CameraMode, track: &TrackPath, state: &TrainState) {
        self.mode = mode;
        match mode {
            CameraMode::Chase => self.snap_behind(),
            CameraMode::Cab => {
                self.cab_yaw = 0.0;
                self.cab_pitch = -0.02;
            }
            CameraMode::Free => {
                let (eye, target) = free_start(track, state);
                let (yaw, pitch) = look_angles(eye, target);
                self.free_pos = Some(eye);
                self.free_yaw = yaw;
                self.free_pitch = pitch;
            }
            CameraMode::Side | CameraMode::Overhead | CameraMode::Trackside => {}
        }
    }

    /// Put the chase camera straight behind the train at the default distance.
    pub fn snap_behind(&mut self) {
        self.chase_yaw = 0.0;
        self.chase_pitch = 0.30;
        self.chase_distance = 27.0;
    }

    /// Jump to the next fixed trackside spot.
    pub fn cycle_trackside(&mut self, track: &TrackPath, state: &TrainState) {
        let current = TRACKSIDE_SPOT.load(std::sync::atomic::Ordering::Relaxed);
        let next = (current + 1) % trackside_anchors(track, state).len();
        TRACKSIDE_SPOT.store(next, std::sync::atomic::Ordering::Relaxed);
    }
}

static TRACKSIDE_SPOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn trackside_anchors(track: &TrackPath, state: &TrainState) -> [f32; 3] {
    let near = (state.s_front + 70.0).min(track.length - 15.0);
    let middle = (track.length * 0.45).clamp(60.0, track.length - 15.0);
    let far = (track.length * 0.80).clamp(60.0, track.length - 15.0);
    [near.max(20.0), middle, far]
}

fn trackside_pose(track: &TrackPath, state: &TrainState, spot: usize) -> (Vec3, Vec3) {
    let anchors = trackside_anchors(track, state);
    let s = anchors[spot % anchors.len()];
    let sample = track.sample(s);
    // Left-hand side of the track, raised on the bank. A side view keeps the
    // whole train in frame as it passes.
    let target = train_center(track, state) + Vec3::Y * 2.2;
    let lateral = match spot % 3 {
        0 => -13.0,
        1 => 15.0,
        _ => -18.0,
    };
    let eye = sample.position + sample.right() * -lateral + Vec3::Y * 5.2;
    (eye, target)
}

fn free_start(track: &TrackPath, state: &TrainState) -> (Vec3, Vec3) {
    let sample = track.sample((state.s_front + 40.0).min(track.length));
    let eye = sample.position - sample.right() * 16.0 + Vec3::Y * 9.0;
    (eye, train_center(track, state) + Vec3::Y * 2.0)
}

fn train_center(track: &TrackPath, state: &TrainState) -> Vec3 {
    track
        .sample((state.s_front - CONSIST_LENGTH_M * 0.45).max(0.0))
        .position
}

/// Unit look direction from yaw (zero looks along +Z) and pitch.
fn direction_from_angles(yaw: f32, pitch: f32) -> Vec3 {
    let horizontal = pitch.cos();
    Vec3::new(yaw.sin() * horizontal, -pitch.sin(), yaw.cos() * horizontal)
}

fn look_angles(from: Vec3, to: Vec3) -> (f32, f32) {
    let delta = to - from;
    let horizontal = Vec2::new(delta.x, delta.z).length();
    let yaw = delta.x.atan2(delta.z);
    let pitch = -delta.y.atan2(horizontal);
    (yaw, pitch)
}

/// Eye position, look-at target and field of view for the selected camera.
pub fn camera_pose(rig: &CameraRig, state: &TrainState, track: &TrackPath) -> (Vec3, Vec3, f32) {
    let front = state.s_front;
    let loco_center = track.sample((front - 6.0).max(0.0));
    let forward = Vec3::new(loco_center.heading.sin(), 0.0, loco_center.heading.cos());
    let right = loco_center.right();
    let center = train_center(track, state);

    match rig.mode {
        CameraMode::Chase => {
            let target = center + Vec3::Y * 2.2;
            let cp = rig.chase_pitch.cos();
            let offset = (-forward * rig.chase_yaw.cos() * cp
                + right * rig.chase_yaw.sin() * cp
                + Vec3::Y * rig.chase_pitch.sin())
                * rig.chase_distance;
            // Never let the camera sink below the ground behind the train.
            let mut eye = target + offset;
            let eye_s = (front - CONSIST_LENGTH_M - 14.0).max(0.3);
            let ground = track.sample(eye_s).position.y + 1.2;
            if eye.y < ground {
                eye.y = ground;
            }
            (eye, target + forward * 5.0, 52.0_f32.to_radians())
        }
        CameraMode::Cab => {
            let eye_sample = track.sample((front - 0.30).max(0.0));
            let eye = eye_sample.position + Vec3::Y * 2.92;
            let cab_forward = Vec3::new(eye_sample.heading.sin(), 0.0, eye_sample.heading.cos());
            let cab_right = eye_sample.right();
            // Positive cab yaw looks left; positive cab pitch looks up.
            let dir = cab_forward * rig.cab_yaw.cos() * rig.cab_pitch.cos()
                - cab_right * rig.cab_yaw.sin() * rig.cab_pitch.cos()
                + Vec3::Y * rig.cab_pitch.sin();
            (eye, eye + dir * 30.0, 68.0_f32.to_radians())
        }
        CameraMode::Side => {
            let target = center + Vec3::Y * 2.2;
            let eye = center + right * 13.0 + forward * 2.0 + Vec3::Y * 3.8;
            (eye, target, 55.0_f32.to_radians())
        }
        CameraMode::Overhead => {
            let target = center + forward * 2.0;
            let eye = center - forward * 6.0 + Vec3::Y * 40.0;
            (eye, target, 50.0_f32.to_radians())
        }
        CameraMode::Trackside => {
            let spot = TRACKSIDE_SPOT.load(std::sync::atomic::Ordering::Relaxed);
            let (eye, target) = trackside_pose(track, state, spot);
            (eye, target, 48.0_f32.to_radians())
        }
        CameraMode::Free => {
            let (default_eye, _) = free_start(track, state);
            let eye = rig.free_pos.unwrap_or(default_eye);
            let dir = direction_from_angles(rig.free_yaw, rig.free_pitch);
            (eye, eye + dir * 20.0, 60.0_f32.to_radians())
        }
    }
}

/// Handle camera keys and mouse look.
pub fn camera_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    mut rig: ResMut<CameraRig>,
    settings: Res<Settings>,
) {
    let sens = BASE_MOUSE_SENSITIVITY * settings.mouse_sensitivity.clamp(0.2, 4.0);

    // Number keys select fixed views, as in Open Rails.
    let selected = if keys.just_pressed(KeyCode::Digit1) || keys.just_pressed(KeyCode::Numpad1) {
        Some(CameraMode::Cab)
    } else if keys.just_pressed(KeyCode::Digit2) || keys.just_pressed(KeyCode::Numpad2) {
        Some(CameraMode::Chase)
    } else if keys.just_pressed(KeyCode::Digit3) || keys.just_pressed(KeyCode::Numpad3) {
        Some(CameraMode::Side)
    } else if keys.just_pressed(KeyCode::Digit4) || keys.just_pressed(KeyCode::Numpad4) {
        Some(CameraMode::Overhead)
    } else if keys.just_pressed(KeyCode::Digit5) || keys.just_pressed(KeyCode::Numpad5) {
        Some(CameraMode::Trackside)
    } else if keys.just_pressed(KeyCode::Digit6) || keys.just_pressed(KeyCode::Numpad6) {
        Some(CameraMode::Free)
    } else {
        None
    };
    if let Some(mode) = selected {
        rig.set_mode(mode, &track, &state);
    }
    if keys.just_pressed(KeyCode::KeyC) {
        let next = rig.mode.toggled();
        rig.set_mode(next, &track, &state);
    }
    if keys.just_pressed(KeyCode::KeyB) {
        rig.mode = CameraMode::Chase;
        rig.snap_behind();
    }
    if keys.just_pressed(KeyCode::KeyT) && rig.mode == CameraMode::Trackside {
        rig.cycle_trackside(&track, &state);
    }

    let mut delta = Vec2::ZERO;
    for event in motion.read() {
        delta += event.delta;
    }
    let mut scroll = 0.0_f32;
    for event in wheel.read() {
        scroll += match event.unit {
            bevy::input::mouse::MouseScrollUnit::Line => event.y,
            bevy::input::mouse::MouseScrollUnit::Pixel => event.y / 40.0,
        };
    }

    let looking = mouse_buttons.pressed(MouseButton::Right);
    match rig.mode {
        CameraMode::Cab => {
            if looking {
                // Moving the mouse right turns the driver's head right.
                rig.cab_yaw = (rig.cab_yaw - delta.x * sens).clamp(-2.6, 2.6);
                rig.cab_pitch = (rig.cab_pitch - delta.y * sens).clamp(-1.0, 1.0);
            }
        }
        CameraMode::Chase => {
            if looking {
                rig.chase_yaw -= delta.x * sens;
                rig.chase_pitch = (rig.chase_pitch + delta.y * sens).clamp(-0.10, 1.35);
            }
            if scroll != 0.0 {
                rig.chase_distance = (rig.chase_distance * (1.0 - scroll * 0.10)).clamp(7.0, 95.0);
            }
        }
        CameraMode::Free => {
            let (default_eye, _) = free_start(&track, &state);
            let mut eye = rig.free_pos.unwrap_or(default_eye);
            if looking {
                rig.free_yaw -= delta.x * sens;
                rig.free_pitch = (rig.free_pitch + delta.y * sens).clamp(-1.45, 1.45);
            }
            let dir = direction_from_angles(rig.free_yaw, rig.free_pitch);
            if scroll != 0.0 {
                eye += dir * scroll * 4.0;
            }
            // Q and E move the free camera down and up.
            if keys.pressed(KeyCode::KeyE) {
                eye.y += 18.0 * 0.016;
            }
            if keys.pressed(KeyCode::KeyQ) {
                eye.y -= 18.0 * 0.016;
            }
            rig.free_pos = Some(eye);
        }
        CameraMode::Side | CameraMode::Overhead | CameraMode::Trackside => {}
    }
}

pub fn update_camera(
    track: Res<TrackPath>,
    state: Res<TrainState>,
    rig: Res<CameraRig>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
) {
    let Ok((mut transform, mut projection)) = cameras.single_mut() else {
        return;
    };
    let (eye, target, fov) = camera_pose(&rig, &state, &track);
    *transform = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    if let Projection::Perspective(perspective) = &mut *projection {
        perspective.fov = fov;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_direction_round_trips_through_angles() {
        let from = Vec3::new(2.0, 5.0, -4.0);
        let to = Vec3::new(-7.0, 1.0, 9.0);
        let (yaw, pitch) = look_angles(from, to);
        let dir = direction_from_angles(yaw, pitch);
        let expected = (to - from).normalize();
        assert!(
            dir.distance(expected) < 1e-4,
            "dir {dir:?}, expected {expected:?}"
        );
    }

    #[test]
    fn camera_labels_and_toggle() {
        assert_eq!(CameraMode::Cab.toggled(), CameraMode::Chase);
        assert_eq!(CameraMode::Chase.toggled(), CameraMode::Cab);
        assert_eq!(CameraMode::Side.toggled(), CameraMode::Cab);
        assert_eq!(CameraMode::Trackside.label(), "Trackside");
    }
}
