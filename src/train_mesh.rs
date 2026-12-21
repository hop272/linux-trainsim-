use super::build_a::{build_loco, build_power_car};
use super::build_b::{build_coach, build_dmu_car, build_wagon};
use super::*;

/// Material handles shared by all parts of one code-built vehicle.
#[derive(Clone)]
pub(super) struct VehicleColors {
    pub body: Handle<StandardMaterial>,
    pub stripe: Handle<StandardMaterial>,
    pub accent: Handle<StandardMaterial>,
    pub roof: Handle<StandardMaterial>,
    pub dark: Handle<StandardMaterial>,
    pub steel: Handle<StandardMaterial>,
    pub wheel: Handle<StandardMaterial>,
    pub glass: Handle<StandardMaterial>,
    pub coal: Handle<StandardMaterial>,
    pub lamp: Handle<StandardMaterial>,
    pub tail: Handle<StandardMaterial>,
}

impl VehicleColors {
    pub(super) fn new(materials: &mut Assets<StandardMaterial>, livery: Livery) -> Self {
        let (body_c, stripe_c, accent_c) = livery_colors(livery);
        let body = mat(materials, body_c, 0.25, 0.42);
        let stripe = mat(materials, stripe_c, 0.15, 0.45);
        let accent = mat(materials, accent_c, 0.05, 0.5);
        let roof = mat(materials, Color::srgb(0.19, 0.20, 0.21), 0.35, 0.55);
        let dark = mat(materials, Color::srgb(0.045, 0.05, 0.055), 0.3, 0.62);
        let steel = mat(materials, Color::srgb(0.35, 0.36, 0.38), 0.75, 0.4);
        let wheel = mat(materials, Color::srgb(0.075, 0.075, 0.08), 0.7, 0.42);
        let glass = mat(materials, Color::srgb(0.02, 0.05, 0.085), 0.6, 0.12);
        let coal = mat(materials, Color::srgb(0.035, 0.035, 0.04), 0.05, 0.95);
        let lamp = materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.95, 0.8),
            emissive: LinearRgba::new(14.0, 12.0, 7.5, 1.0),
            ..default()
        });
        let tail = materials.add(StandardMaterial {
            base_color: Color::srgb(0.9, 0.08, 0.05),
            emissive: LinearRgba::new(8.0, 0.4, 0.25, 1.0),
            ..default()
        });
        Self {
            body,
            stripe,
            accent,
            roof,
            dark,
            steel,
            wheel,
            glass,
            coal,
            lamp,
            tail,
        }
    }
}

/// Build the code parts of one vehicle: pantograph (electric units) and the
/// parts for its kind.
pub(super) fn build_vehicle_body(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    vehicle: &crate::trains::VehicleSpec,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    let dark = colors.dark.clone();
    let steel = colors.steel.clone();
    // Electric units get a roof pantograph so the overhead line hint
    // is visible on the train itself.
    if vehicle.livery == Livery::Pendolino
        && matches!(vehicle.kind, VehicleKind::Loco | VehicleKind::DmuCar)
    {
        let base_y = l - 3.2;
        cub(p, meshes, &dark, [1.1, 0.08, 1.3], [0.0, 4.10, base_y]);
        cub_rot(
            p,
            meshes,
            &steel,
            [0.06, 0.06, 1.5],
            [0.0, 4.45, base_y],
            Quat::from_rotation_x(0.75),
        );
        cub(
            p,
            meshes,
            &steel,
            [1.5, 0.05, 0.12],
            [0.0, 4.95, base_y + 0.5],
        );
    }
    match vehicle.kind {
        VehicleKind::Loco => build_loco(p, meshes, colors, l, dir, car_index),
        VehicleKind::PowerCar => build_power_car(p, meshes, colors, l, dir, car_index),
        VehicleKind::DmuCar => build_dmu_car(p, meshes, colors, l, dir, car_index),
        VehicleKind::Coach => build_coach(p, meshes, colors, l, dir, car_index),
        VehicleKind::Wagon => build_wagon(p, meshes, colors, l, dir, car_index),
    }
}
