//! Cab view interior: desk, window frames, moving throttle and brake handles,
//! speedometer needle, and a small signal / AWS lamp panel.
//!
//! All parts are simple light meshes (boxes, cylinders, small spheres) that
//! ride with the locomotive. They are only visible in Cab view.

use bevy::prelude::*;

use crate::{
    camera::{CameraMode, CameraRig},
    route::TrackPath,
    settings::{SessionEntity, Settings},
    signals::{Aspect, AwsState, SignalState},
    train::{MAX_BRAKE, MAX_THROTTLE, TrainState},
};

#[derive(Component)]
pub struct CabRoot;

/// Warm interior lamp that comes on at night so the desk and levers are lit.
#[derive(Component)]
pub struct CabLamp;

#[derive(Resource)]
pub struct CabScene {
    root: Entity,
    throttle: Entity,
    brake: Entity,
    needle: Entity,
    throttle_bar: Entity,
    brake_bar: Entity,
    signal_lamps: [Entity; 3],
    aws_lamp: Entity,
    green: Handle<StandardMaterial>,
    amber: Handle<StandardMaterial>,
    danger: Handle<StandardMaterial>,
    off: Handle<StandardMaterial>,
    aws_on: Handle<StandardMaterial>,
}

fn mat(
    materials: &mut Assets<StandardMaterial>,
    colour: Color,
    emissive: f32,
    roughness: f32,
) -> Handle<StandardMaterial> {
    let linear = colour.to_linear();
    materials.add(StandardMaterial {
        base_color: colour,
        emissive: if emissive > 0.0 {
            LinearRgba::new(
                linear.red * emissive,
                linear.green * emissive,
                linear.blue * emissive,
                1.0,
            )
        } else {
            LinearRgba::BLACK
        },
        perceptual_roughness: roughness,
        ..default()
    })
}

/// Build the cab interior for the session. Hidden until Cab view is picked.
pub fn setup_cab(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let desk_mat = mat(&mut materials, Color::srgb(0.16, 0.18, 0.20), 0.0, 0.75);
    let panel_mat = mat(&mut materials, Color::srgb(0.07, 0.08, 0.09), 0.0, 0.6);
    let frame_mat = mat(&mut materials, Color::srgb(0.10, 0.11, 0.12), 0.0, 0.9);
    let lever_mat = mat(&mut materials, Color::srgb(0.75, 0.22, 0.16), 0.0, 0.45);
    let knob_mat = mat(&mut materials, Color::srgb(0.05, 0.05, 0.05), 0.0, 0.5);
    let face_mat = mat(&mut materials, Color::srgb(0.92, 0.91, 0.84), 0.45, 0.5);
    let tick_mat = mat(&mut materials, Color::srgb(0.96, 0.96, 0.92), 0.9, 0.5);
    let needle_mat = mat(&mut materials, Color::srgb(0.90, 0.10, 0.08), 1.1, 0.4);
    let throttle_bar_mat = mat(&mut materials, Color::srgb(1.0, 0.66, 0.12), 1.6, 0.5);
    let brake_bar_mat = mat(&mut materials, Color::srgb(1.0, 0.24, 0.18), 1.6, 0.5);
    let bar_back_mat = mat(&mut materials, Color::srgb(0.04, 0.04, 0.045), 0.0, 0.8);
    let green = mat(&mut materials, Color::srgb(0.2, 0.92, 0.38), 4.0, 0.5);
    let amber = mat(&mut materials, Color::srgb(1.0, 0.66, 0.12), 4.0, 0.5);
    let danger = mat(&mut materials, Color::srgb(1.0, 0.22, 0.18), 4.4, 0.5);
    let off = mat(&mut materials, Color::srgb(0.06, 0.06, 0.06), 0.0, 0.7);
    let aws_on = mat(&mut materials, Color::srgb(1.0, 0.85, 0.10), 5.0, 0.4);

    let box_mesh =
        |meshes: &mut Assets<Mesh>, x: f32, y: f32, z: f32| meshes.add(Cuboid::new(x, y, z));
    let desk = box_mesh(&mut meshes, 2.7, 0.10, 0.95);
    let binnacle = box_mesh(&mut meshes, 1.9, 0.36, 0.22);
    let top_bar = box_mesh(&mut meshes, 2.5, 0.14, 0.12);
    let pillar = box_mesh(&mut meshes, 0.14, 1.2, 0.12);
    let side = box_mesh(&mut meshes, 0.07, 1.5, 2.3);
    let handle = box_mesh(&mut meshes, 0.065, 0.34, 0.065);
    let knob = meshes.add(Sphere::new(0.055).mesh().uv(10, 6));
    let needle = box_mesh(&mut meshes, 0.030, 0.20, 0.014);
    let face = meshes.add(Cylinder::new(0.23, 0.03));
    let tick = box_mesh(&mut meshes, 0.022, 0.05, 0.014);
    let bar_back = box_mesh(&mut meshes, 0.13, 0.36, 0.02);
    let bar_fill = box_mesh(&mut meshes, 0.09, 0.32, 0.02);
    let lamp = meshes.add(Sphere::new(0.055).mesh().uv(10, 6));
    let aws_ball = meshes.add(Sphere::new(0.075).mesh().uv(10, 6));

    let mut throttle = Entity::PLACEHOLDER;
    let mut brake = Entity::PLACEHOLDER;
    let mut needle_pivot = Entity::PLACEHOLDER;
    let mut throttle_bar = Entity::PLACEHOLDER;
    let mut brake_bar = Entity::PLACEHOLDER;
    let mut lamps = [Entity::PLACEHOLDER; 3];
    let mut aws_lamp = Entity::PLACEHOLDER;

    let root = commands
        .spawn((
            SessionEntity,
            CabRoot,
            Transform::default(),
            Visibility::Hidden,
        ))
        .id();

    commands.entity(root).with_children(|cab| {
        // Night cab light above the desk. Its intensity is driven by the
        // time of day in `update_cab_light`.
        cab.spawn((
            CabLamp,
            PointLight {
                color: Color::srgb(1.0, 0.82, 0.60),
                intensity: 0.0,
                range: 8.0,
                radius: 0.12,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(0.0, 0.30, 1.05),
        ));
        // Desk top and instrument binnacle in front of the driver's eye.
        cab.spawn((
            Mesh3d(desk.clone()),
            MeshMaterial3d(desk_mat.clone()),
            Transform::from_xyz(0.0, -0.62, 1.02),
        ));
        cab.spawn((
            Mesh3d(binnacle.clone()),
            MeshMaterial3d(panel_mat.clone()),
            Transform::from_xyz(0.0, -0.40, 1.42),
        ));
        // Window frame: top bar and two pillars around the windscreen.
        cab.spawn((
            Mesh3d(top_bar.clone()),
            MeshMaterial3d(frame_mat.clone()),
            Transform::from_xyz(0.0, 0.44, 1.88),
        ));
        for x in [-1.08, 1.08] {
            cab.spawn((
                Mesh3d(pillar.clone()),
                MeshMaterial3d(frame_mat.clone()),
                Transform::from_xyz(x, 0.0, 1.88),
            ));
        }
        for x in [-1.22, 1.22] {
            cab.spawn((
                Mesh3d(side.clone()),
                MeshMaterial3d(frame_mat.clone()),
                Transform::from_xyz(x, -0.2, 0.85),
            ));
        }

        // Throttle handle, left of centre.
        throttle = cab
            .spawn((
                Transform::from_xyz(-0.48, -0.56, 0.98),
                Visibility::default(),
            ))
            .with_children(|pivot| {
                pivot.spawn((
                    Mesh3d(handle.clone()),
                    MeshMaterial3d(lever_mat.clone()),
                    Transform::from_xyz(0.0, 0.17, 0.0),
                ));
                pivot.spawn((
                    Mesh3d(knob.clone()),
                    MeshMaterial3d(knob_mat.clone()),
                    Transform::from_xyz(0.0, 0.35, 0.0),
                ));
            })
            .id();
        // Brake handle, right of centre.
        brake = cab
            .spawn((
                Transform::from_xyz(0.48, -0.56, 0.98),
                Visibility::default(),
            ))
            .with_children(|pivot| {
                pivot.spawn((
                    Mesh3d(handle.clone()),
                    MeshMaterial3d(lever_mat.clone()),
                    Transform::from_xyz(0.0, 0.17, 0.0),
                ));
                pivot.spawn((
                    Mesh3d(knob.clone()),
                    MeshMaterial3d(knob_mat.clone()),
                    Transform::from_xyz(0.0, 0.35, 0.0),
                ));
            })
            .id();

        // Large, lit speedometer face with tick marks and needle.
        let centre = Vec3::new(-0.72, -0.10, 0.0);
        cab.spawn((
            Mesh3d(face.clone()),
            MeshMaterial3d(face_mat.clone()),
            Transform::from_xyz(centre.x, centre.y, 1.535)
                .with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        ));
        for step in 0..=8 {
            let angle = 2.1 - 4.2 * step as f32 / 8.0;
            let radius = 0.205;
            let x = centre.x - angle.sin() * radius;
            let y = centre.y + angle.cos() * radius;
            cab.spawn((
                Mesh3d(tick.clone()),
                MeshMaterial3d(tick_mat.clone()),
                Transform::from_xyz(x, y, 1.554).with_rotation(Quat::from_rotation_z(angle)),
            ));
        }
        needle_pivot = cab
            .spawn((
                Transform::from_xyz(centre.x, centre.y, 1.562),
                Visibility::default(),
            ))
            .with_children(|pivot| {
                pivot.spawn((
                    Mesh3d(needle.clone()),
                    MeshMaterial3d(needle_mat.clone()),
                    Transform::from_xyz(0.0, 0.09, 0.0),
                ));
            })
            .id();

        // Throttle bar (amber) and brake bar (red) on the binnacle, left and
        // right of the speedometer. Both are lit so they read at night.
        for (x, material, slot) in [
            (-0.28, throttle_bar_mat.clone(), &mut throttle_bar),
            (0.34, brake_bar_mat.clone(), &mut brake_bar),
        ] {
            cab.spawn((
                Mesh3d(bar_back.clone()),
                MeshMaterial3d(bar_back_mat.clone()),
                Transform::from_xyz(x, -0.21, 1.538),
            ));
            *slot = cab
                .spawn((Transform::from_xyz(x, -0.37, 1.552), Visibility::default()))
                .with_children(|pivot| {
                    pivot.spawn((
                        Mesh3d(bar_fill.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::from_xyz(0.0, 0.16, 0.0),
                    ));
                })
                .id();
        }

        // Signal panel: green, caution, danger lamps.
        for (index, x) in [-0.18, 0.02, 0.22].into_iter().enumerate() {
            lamps[index] = cab
                .spawn((
                    Mesh3d(lamp.clone()),
                    MeshMaterial3d(off.clone()),
                    Transform::from_xyz(x, -0.16, 1.545),
                ))
                .id();
        }
        // AWS sunflower lamp.
        aws_lamp = cab
            .spawn((
                Mesh3d(aws_ball.clone()),
                MeshMaterial3d(off.clone()),
                Transform::from_xyz(0.62, -0.16, 1.545),
            ))
            .id();
    });

    commands.insert_resource(CabScene {
        root,
        throttle,
        brake,
        needle: needle_pivot,
        throttle_bar,
        brake_bar,
        signal_lamps: lamps,
        aws_lamp,
        green,
        amber,
        danger,
        off,
        aws_on,
    });
}

/// Light the cab interior at night. A soft warm point light also lets the
/// desk, throttle and brake handles catch light in Cab view and spill a
/// little onto the nose of the locomotive.
pub fn update_cab_light(
    settings: Res<Settings>,
    visuals: Option<Res<crate::environment::EnvironmentVisuals>>,
    mut lamps: Query<&mut PointLight, With<CabLamp>>,
) {
    let night = visuals
        .as_ref()
        .map(|v| v.night)
        .unwrap_or_else(|| crate::environment::night_factor(settings.time_of_day));
    let glow = ((night - 0.12) / 0.55).clamp(0.0, 1.0);
    let glow = glow * glow * (3.0 - 2.0 * glow);
    for mut light in &mut lamps {
        light.intensity = 65.0 * glow;
        light.range = 7.5;
    }
}

/// Transform of the cab interior fixed to the leading locomotive body.
/// It follows the loco pose only, never the driver's look direction.
pub fn cab_root_transform(track: &TrackPath, state: &TrainState) -> Transform {
    let (center, rotation) = crate::camera::loco_pose(track, state);
    Transform::from_translation(center + Vec3::Y * crate::camera::CAB_EYE_HEIGHT)
        .with_rotation(rotation)
}

/// Move the cab root with the locomotive and show it only in Cab view.
#[allow(clippy::too_many_arguments)]
pub fn update_cab(
    track: Res<TrackPath>,
    state: Res<TrainState>,
    rig: Res<CameraRig>,
    openrails_cab: Option<Res<crate::cabview::OpenRailsCab>>,
    scene: Option<Res<CabScene>>,
    mut roots: Query<(&mut Transform, &mut Visibility), With<CabRoot>>,
) {
    let Some(scene) = scene else {
        return;
    };
    let Ok((mut transform, mut visibility)) = roots.get_mut(scene.root) else {
        return;
    };
    *transform = cab_root_transform(&track, &state);
    let real_cab = openrails_cab.as_ref().is_some_and(|c| c.real_cab());
    *visibility = if rig.mode == CameraMode::Cab && !real_cab {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };
}

/// Animate the levers, the speedometer needle and the lamp colours.
pub fn update_cab_controls(
    state: Res<TrainState>,
    signals: Res<SignalState>,
    aws: Res<AwsState>,
    scene: Option<Res<CabScene>>,
    mut transforms: Query<&mut Transform>,
    mut lamp_materials: Query<&mut MeshMaterial3d<StandardMaterial>>,
) {
    let Some(scene) = scene else {
        return;
    };
    let throttle_fraction = state.throttle as f32 / MAX_THROTTLE as f32;
    if let Ok(mut transform) = transforms.get_mut(scene.throttle) {
        transform.rotation = Quat::from_rotation_x(-0.65 + 0.9 * throttle_fraction);
    }
    let brake_fraction = state.brake as f32 / MAX_BRAKE as f32;
    if let Ok(mut transform) = transforms.get_mut(scene.brake) {
        transform.rotation = Quat::from_rotation_x(-0.65 + 0.9 * brake_fraction);
    }
    let speed_fraction = (state.speed_kmh() / 200.0).clamp(0.0, 1.0);
    if let Ok(mut transform) = transforms.get_mut(scene.needle) {
        transform.rotation = Quat::from_rotation_z(2.1 - 4.2 * speed_fraction);
    }
    if let Ok(mut transform) = transforms.get_mut(scene.throttle_bar) {
        transform.scale = Vec3::new(1.0, throttle_fraction.max(0.04), 1.0);
    }
    if let Ok(mut transform) = transforms.get_mut(scene.brake_bar) {
        transform.scale = Vec3::new(1.0, brake_fraction.max(0.04), 1.0);
    }
    let aspect = signals.next_aspect;
    for (index, aspect_kind) in [Aspect::Green, Aspect::Caution, Aspect::Danger]
        .into_iter()
        .enumerate()
    {
        let material = if aspect == Some(aspect_kind) {
            match aspect_kind {
                Aspect::Green => scene.green.clone(),
                Aspect::Caution => scene.amber.clone(),
                Aspect::Danger => scene.danger.clone(),
            }
        } else {
            scene.off.clone()
        };
        if let Ok(mut slot) = lamp_materials.get_mut(scene.signal_lamps[index]) {
            slot.0 = material;
        }
    }
    if let Ok(mut slot) = lamp_materials.get_mut(scene.aws_lamp) {
        slot.0 = if aws.active {
            scene.aws_on.clone()
        } else {
            scene.off.clone()
        };
    }
}
