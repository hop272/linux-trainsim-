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

use crate::{route::TrackPath, settings::Settings, train::TrainState};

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

    /// Short name used in the save file.
    pub fn key(self) -> &'static str {
        match self {
            CameraMode::Cab => "Cab",
            CameraMode::Chase => "Chase",
            CameraMode::Side => "Side",
            CameraMode::Overhead => "Overhead",
            CameraMode::Trackside => "Trackside",
            CameraMode::Free => "Free",
        }
    }

    /// Read a camera name from the save file. Unknown names give None.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "Cab" => Some(CameraMode::Cab),
            "Chase" => Some(CameraMode::Chase),
            "Side" => Some(CameraMode::Side),
            "Overhead" => Some(CameraMode::Overhead),
            "Trackside" => Some(CameraMode::Trackside),
            "Free" => Some(CameraMode::Free),
            _ => None,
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
    /// Cab look angles are kept so switching away and back does not jump;
    /// the OpenRails cab setup seeds them from the CVF eye direction.
    pub fn set_mode(&mut self, mode: CameraMode, track: &TrackPath, state: &TrainState) {
        self.mode = mode;
        match mode {
            CameraMode::Chase => self.snap_behind(),
            CameraMode::Cab => {}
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

/// Point on the track at the centre of the leading engine.
fn front_engine_s(state: &TrainState) -> f32 {
    (state.s_front - state.loco_center_offset).max(0.0)
}

fn train_center(track: &TrackPath, state: &TrainState) -> Vec3 {
    lead_pose(track, state).0
}

/// Centre and horizontal forward/right axes of the leading locomotive.
/// Follows the fitted car frame when physics has placed the train, so the
/// camera uses the same smooth body pose as the locomotive instead of the
/// raw track heading (which can step by a few milliradians at a `.tdb`
/// section joint).
fn lead_pose(track: &TrackPath, state: &TrainState) -> (Vec3, Vec3, Vec3) {
    if let Some(frame) = state
        .runtime
        .cars
        .first()
        .and_then(|car| car.frame.as_ref())
    {
        let flat = Vec3::new(frame.forward.x, 0.0, frame.forward.z);
        if flat.length_squared() > 1e-8 {
            let forward = flat.normalize();
            return (
                frame.position,
                forward,
                Vec3::new(-forward.z, 0.0, forward.x),
            );
        }
    }
    let sample = track.sample(front_engine_s(state));
    (
        sample.position,
        Vec3::new(sample.heading.sin(), 0.0, sample.heading.cos()),
        sample.right(),
    )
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

/// World-axis boxes (min, max) that a camera eye must stay out of: the
/// buildings, walls, gantries, bridges and tree crowns of the Open World
/// chunks near the train. Open Rails sessions never fill it, so the list is
/// empty there and the camera is unchanged.
#[derive(Resource, Default)]
pub struct EyeBlockers {
    boxes: Vec<(Vec3, Vec3)>,
    sig: (usize, usize),
}

impl EyeBlockers {
    pub fn signature(&self) -> (usize, usize) {
        self.sig
    }

    pub fn set(&mut self, boxes: Vec<(Vec3, Vec3)>, sig: (usize, usize)) {
        self.sig = sig;
        self.boxes = boxes;
    }

    /// True when the point is inside a blocker box or closer than 0.3 m to
    /// one.
    pub fn blocked(&self, p: Vec3) -> bool {
        const M: f32 = 0.3;
        self.boxes.iter().any(|(mn, mx)| {
            p.x >= mn.x - M
                && p.x <= mx.x + M
                && p.y >= mn.y - M
                && p.y <= mx.y + M
                && p.z >= mn.z - M
                && p.z <= mx.z + M
        })
    }

    /// True when the straight line from `a` to `b` passes through a blocker.
    fn line_blocked(&self, a: Vec3, b: Vec3) -> bool {
        let d = b - a;
        let len = d.length();
        if len < 1e-3 {
            return self.blocked(b);
        }
        let dir = d / len;
        let mut s = 0.25;
        while s < len {
            if self.blocked(a + dir * s) {
                return true;
            }
            s += 0.25;
        }
        self.blocked(b)
    }

    /// Move a blocked eye until it is clear. First try sliding toward the
    /// look-at target: if the view from that first clear point to the target
    /// is open (a camera inside a canopy or beside a wall slides out into the
    /// open, the target stays in view), use it. Otherwise lift straight up
    /// until the eye is clear: the sky above a blocker is always open, so a
    /// lineside eye behind trees or roofs rises over them and keeps its view
    /// down at the target. A clear eye comes back unchanged.
    pub fn clear_eye(&self, eye: Vec3, target: Vec3) -> Vec3 {
        if !self.blocked(eye) {
            return eye;
        }
        let d = target - eye;
        let len = d.length();
        if len > 1e-3 {
            let dir = d / len;
            let mut s = 0.25;
            while s < len {
                let p = eye + dir * s;
                if !self.blocked(p) {
                    if !self.line_blocked(p, target) {
                        return p;
                    }
                    break;
                }
                s += 0.25;
            }
        }
        let mut up = 0.5;
        while up < 80.0 {
            let p = eye + Vec3::Y * up;
            if !self.blocked(p) {
                return p;
            }
            up += 0.5;
        }
        eye
    }
}

/// Eye position, look-at target and field of view for the selected camera.
pub fn camera_pose(rig: &CameraRig, state: &TrainState, track: &TrackPath) -> (Vec3, Vec3, f32) {
    camera_pose_with_cab(rig, state, track, None)
}

/// Camera pose with the OpenRails cab eye point and start direction when the
/// content provided a real cab.
pub fn camera_pose_with_cab(
    rig: &CameraRig,
    state: &TrainState,
    track: &TrackPath,
    openrails_cab: Option<&crate::cabview::OpenRailsCab>,
) -> (Vec3, Vec3, f32) {
    let (center, forward, right) = lead_pose(track, state);

    match rig.mode {
        CameraMode::Chase => {
            let target = center + Vec3::Y * 2.2;
            let cp = rig.chase_pitch.cos();
            let offset = (-forward * rig.chase_yaw.cos() * cp
                + right * rig.chase_yaw.sin() * cp
                + Vec3::Y * rig.chase_pitch.sin())
                * rig.chase_distance;
            // Never let the camera sink below the ground under the camera.
            let mut eye = target + offset;
            let eye_s = track.nearest_s(eye);
            let ground = track.sample(eye_s).position.y + 1.2;
            if eye.y < ground {
                eye.y = ground;
            }
            (eye, target, 52.0_f32.to_radians())
        }
        CameraMode::Cab => {
            if let Some(cab) = openrails_cab.filter(|c| c.real_cab()) {
                // The leading locomotive root is at the centre of the loco.
                let root_rot = Quat::from_rotation_y(forward.x.atan2(forward.z));
                let eye = center + root_rot * cab.eye_local;
                let forward = root_rot * Vec3::Z;
                // Local +X is the driver's right in the mirrored view.
                let right = root_rot * Vec3::X;
                let dir = forward * rig.cab_yaw.cos() * rig.cab_pitch.cos()
                    + right * rig.cab_yaw.sin() * rig.cab_pitch.cos()
                    + Vec3::Y * rig.cab_pitch.sin();
                let fov = if cab.is_3d_cab() {
                    60.0_f32.to_radians()
                } else {
                    58.0_f32.to_radians()
                };
                return (eye, eye + dir * 30.0, fov);
            }
            let eye = center + Vec3::Y * 2.92;
            // Positive cab yaw looks left; positive cab pitch looks up.
            let dir = forward * rig.cab_yaw.cos() * rig.cab_pitch.cos()
                - right * rig.cab_yaw.sin() * rig.cab_pitch.cos()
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

/// Free camera speeds in metres per second (before the Shift boost).
const FLY_SPEED_MPS: f32 = 40.0;
const STRAFE_SPEED_MPS: f32 = 24.0;
const LIFT_SPEED_MPS: f32 = 18.0;
const BOOST: f32 = 4.0;

/// Free camera pose at distance `s` along the route: beside the track on the
/// left, raised, looking along the line in the chosen direction.
fn free_pose_at(track: &TrackPath, s: f32, forward: bool) -> (Vec3, f32, f32) {
    let sample = track.sample(s.clamp(0.0, track.length));
    let eye = sample.position - sample.right() * 14.0 + Vec3::Y * 9.0;
    let yaw = if forward {
        sample.heading
    } else {
        sample.heading + std::f32::consts::PI
    };
    (eye, yaw, -0.16)
}

/// Distance along the route to jump to for the next station.
fn next_station_jump_s(track: &TrackPath, from_s: f32) -> f32 {
    // Offset past the pose point, so pressing the key again moves on.
    match track.next_station(from_s + 45.0) {
        Some(station) => (station.at_m - 35.0).clamp(0.0, track.length),
        None => (from_s + 400.0).min(track.length),
    }
}

/// Distance along the route to jump to for the next speed limit sign.
fn next_sign_jump_s(track: &TrackPath, from_s: f32) -> f32 {
    match track.next_limit_sign(from_s + 45.0) {
        Some(limit) => (limit.at_m - 40.0).clamp(0.0, track.length),
        None => (from_s + 400.0).min(track.length),
    }
}

/// Handle camera keys and mouse look. `sensitivity` is the user setting.
#[allow(clippy::too_many_arguments)]
pub fn camera_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut motion: MessageReader<MouseMotion>,
    mut wheel: MessageReader<MouseWheel>,
    time: Res<Time>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
    mut rig: ResMut<CameraRig>,
    settings: Res<Settings>,
    openrails_cab: Option<Res<crate::cabview::OpenRailsCab>>,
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
    // The main camera mirrors clip X to give the OpenRails view, so screen
    // right is the negative of the raw camera's right axis.
    let look_x = -delta.x;
    match rig.mode {
        CameraMode::Cab => {
            if looking {
                // Moving the mouse right turns the driver's head right.
                let yaw = rig.cab_yaw - look_x * sens;
                let pitch = rig.cab_pitch - delta.y * sens;
                if let Some(cab) = openrails_cab.as_ref().filter(|c| c.real_cab()) {
                    rig.cab_yaw =
                        yaw.clamp(cab.base_yaw - cab.yaw_limit, cab.base_yaw + cab.yaw_limit);
                    rig.cab_pitch = pitch.clamp(
                        cab.base_pitch - cab.pitch_limit,
                        cab.base_pitch + cab.pitch_limit,
                    );
                } else {
                    rig.cab_yaw = yaw.clamp(-2.6, 2.6);
                    rig.cab_pitch = pitch.clamp(-1.0, 1.0);
                }
            }
        }
        CameraMode::Chase => {
            if looking {
                rig.chase_yaw -= look_x * sens;
                rig.chase_pitch = (rig.chase_pitch + delta.y * sens).clamp(-0.10, 1.35);
            }
            if scroll != 0.0 {
                rig.chase_distance = (rig.chase_distance * (1.0 - scroll * 0.10)).clamp(7.0, 95.0);
            }
        }
        CameraMode::Free => {
            let dt = time.delta_secs().clamp(0.0, 0.1);
            let (default_eye, _) = free_start(&track, &state);
            let mut eye = rig.free_pos.unwrap_or(default_eye);
            if looking {
                rig.free_yaw -= look_x * sens;
                rig.free_pitch = (rig.free_pitch + delta.y * sens).clamp(-1.45, 1.45);
            }
            let boost = if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
                BOOST
            } else {
                1.0
            };
            // I / K fly along the track line, keeping the current side offset
            // and height, and look along the line.
            let flying_forward = keys.pressed(KeyCode::KeyI);
            let flying_back = keys.pressed(KeyCode::KeyK);
            if flying_forward || flying_back {
                let s_now = track.nearest_s(eye);
                let sample_now = track.sample(s_now);
                let height = (eye.y - sample_now.position.y).clamp(3.0, 250.0);
                let lateral = (eye - sample_now.position)
                    .dot(sample_now.right())
                    .clamp(-60.0, 60.0);
                let sign = if flying_forward { 1.0 } else { -1.0 };
                let s_next = (s_now + sign * FLY_SPEED_MPS * boost * dt).clamp(0.0, track.length);
                let next = track.sample(s_next);
                eye = next.position + next.right() * lateral + Vec3::Y * height;
                rig.free_yaw = if sign > 0.0 {
                    next.heading
                } else {
                    next.heading + std::f32::consts::PI
                };
                rig.free_pitch = -0.14;
            } else {
                // Mouse wheel moves along the view direction.
                let dir = direction_from_angles(rig.free_yaw, rig.free_pitch);
                if scroll != 0.0 {
                    eye += dir * scroll * 9.0 * boost;
                }
                // Q / E move down and up. J / L strafe left and right.
                if keys.pressed(KeyCode::KeyE) {
                    eye.y += LIFT_SPEED_MPS * boost * dt;
                }
                if keys.pressed(KeyCode::KeyQ) {
                    eye.y -= LIFT_SPEED_MPS * boost * dt;
                }
                // Raw camera right; the mirrored view puts screen right on
                // its negative.
                let right = Vec3::new(rig.free_yaw.cos(), 0.0, -rig.free_yaw.sin());
                if keys.pressed(KeyCode::KeyL) {
                    eye += right * STRAFE_SPEED_MPS * boost * dt;
                }
                if keys.pressed(KeyCode::KeyJ) {
                    eye -= right * STRAFE_SPEED_MPS * boost * dt;
                }
            }
            // N jumps to the next station, M to the next speed limit sign.
            if keys.just_pressed(KeyCode::KeyN) {
                let s = next_station_jump_s(&track, track.nearest_s(eye));
                let (pose, yaw, pitch) = free_pose_at(&track, s, true);
                eye = pose;
                rig.free_yaw = yaw;
                rig.free_pitch = pitch;
            }
            if keys.just_pressed(KeyCode::KeyM) {
                let s = next_sign_jump_s(&track, track.nearest_s(eye));
                let (pose, yaw, pitch) = free_pose_at(&track, s, true);
                eye = pose;
                rig.free_yaw = yaw;
                rig.free_pitch = pitch;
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
    openrails_cab: Option<Res<crate::cabview::OpenRailsCab>>,
    blockers: Option<Res<EyeBlockers>>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<MainCamera>>,
) {
    let Ok((mut transform, mut projection)) = cameras.single_mut() else {
        return;
    };
    let (eye, target, fov) = camera_pose_with_cab(&rig, &state, &track, openrails_cab.as_deref());
    // Never leave the eye inside a building, gantry, bridge or tree: the
    // chase and lineside cameras move toward the target or rise until clear.
    let raw_eye = eye;
    let n_boxes = blockers.as_ref().map(|b| b.boxes.len()).unwrap_or(0);
    let eye = match blockers.as_deref() {
        Some(b) if !b.boxes.is_empty() => b.clear_eye(eye, target),
        _ => eye,
    };
    if std::env::var_os("OW_CAM_DEBUG").is_some() && raw_eye != eye {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 40 == 0 {
            bevy::log::info!(
                "OW cam debug: {:?} -> {:?} (target {:?}, {} boxes)",
                raw_eye,
                eye,
                target,
                n_boxes
            );
        }
    }
    *transform = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    match &mut *projection {
        Projection::Perspective(perspective) => perspective.fov = fov,
        Projection::Custom(custom) => {
            if let Some(perspective) = custom.get_mut::<crate::world::OpenRailsProjection>() {
                perspective.inner.fov = fov;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eye_clear_moves_out_of_a_blocker_box() {
        let mut b = EyeBlockers::default();
        b.set(
            vec![(Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 6.0, 4.0))],
            (1, 1),
        );
        // Eye inside the box: it moves toward the target until it leaves it.
        let eye = Vec3::new(2.0, 3.0, 2.0);
        let target = Vec3::new(2.0, 2.0, 30.0);
        assert!(b.blocked(eye));
        let p = b.clear_eye(eye, target);
        assert!(!b.blocked(p));
        assert!(p.z > 4.3 && p.z < 5.0, "p = {p:?}");
        // Eye in the open stays put.
        let open = Vec3::new(20.0, 3.0, 20.0);
        assert_eq!(b.clear_eye(open, target), open);
        // The line to the target is blocked too: the eye rises above the box.
        let eye = Vec3::new(2.0, 5.5, 2.0);
        let target = Vec3::new(2.0, 5.5, 3.0);
        let p = b.clear_eye(eye, target);
        assert!(!b.blocked(p));
        assert!(p.y > 6.3 && p.y < 7.5, "p = {p:?}");
        // A clear gap toward the target, then another blocker on the view
        // line: the eye rises instead of sliding down to the ground.
        let mut c = EyeBlockers::default();
        c.set(
            vec![
                (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 6.0, 4.0)),
                (Vec3::new(0.0, 0.0, 18.0), Vec3::new(4.0, 6.0, 22.0)),
            ],
            (2, 2),
        );
        let eye = Vec3::new(2.0, 3.0, 2.0);
        let target = Vec3::new(2.0, 3.0, 20.0);
        let p = c.clear_eye(eye, target);
        assert!(!c.blocked(p));
        assert!(p.y > 6.3 && p.y < 7.5, "p = {p:?}");
    }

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
    fn free_camera_jumps_to_stations_and_signs() {
        let track = TrackPath::load_default().unwrap();
        // From the start, the next station jump lands just before Cedar Vale.
        let s = next_station_jump_s(&track, 0.0);
        assert!((s - (95.0 - 35.0)).abs() < 0.01);
        // After the last station it wraps to the first one.
        let wrapped = next_station_jump_s(&track, 4490.0);
        assert!((wrapped - 60.0).abs() < 0.01);
        // From 300 m the next sign is the 60 km/h zone at 1600 m.
        let sign_s = next_sign_jump_s(&track, 300.0);
        assert!((sign_s - (1600.0 - 40.0)).abs() < 0.01);
        assert!(next_sign_jump_s(&track, sign_s) > sign_s);
        let (eye, _, _) = free_pose_at(&track, 500.0, true);
        assert!((track.nearest_s(eye) - 500.0).abs() < 8.0);
        assert!(eye.y > track.sample(500.0).position.y + 5.0);
    }

    #[test]
    fn chase_camera_centres_on_front_engine() {
        let track = TrackPath::load_default().unwrap();
        let catalog = crate::trains::TrainCatalog::builtin();
        let spec = catalog
            .trains
            .iter()
            .max_by(|a, b| {
                a.spec
                    .consist_length_m()
                    .total_cmp(&b.spec.consist_length_m())
            })
            .unwrap()
            .spec
            .clone();
        assert!(spec.consist_length_m() > 60.0);
        let state = TrainState::new(track.length, spec);
        let expected = track
            .sample((state.s_front - state.loco_center_offset).max(0.0))
            .position;
        assert!(train_center(&track, &state).distance(expected) < 0.05);
        let rig = CameraRig::default();
        let (eye, target, _) = camera_pose(&rig, &state, &track);
        assert!(target.distance(expected + Vec3::Y * 2.2) < 0.05);
        // The eye is behind the target by the chase distance, not behind the
        // whole consist.
        assert!(eye.distance(target) < rig.chase_distance + 2.0);
    }

    #[test]
    fn camera_labels_and_toggle() {
        assert_eq!(CameraMode::Cab.toggled(), CameraMode::Chase);
        assert_eq!(CameraMode::Chase.toggled(), CameraMode::Cab);
        assert_eq!(CameraMode::Side.toggled(), CameraMode::Cab);
        assert_eq!(CameraMode::Trackside.label(), "Trackside");
    }
}
