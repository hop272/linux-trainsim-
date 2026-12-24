use super::build_a::{build_class66, build_power_car, build_shunter};
use super::build_b::{build_dmu_car, build_mk3, build_pendolino, build_wagon};
use super::*;
use crate::texture_util::mip_image;
use bevy::math::Affine2;

/// Material handles shared by all parts of one code-built vehicle.
#[derive(Clone)]
pub(super) struct VehicleColors {
    pub body: Handle<StandardMaterial>,
    pub stripe: Handle<StandardMaterial>,
    pub accent: Handle<StandardMaterial>,
    pub band: Handle<StandardMaterial>,
    pub roof: Handle<StandardMaterial>,
    pub dark: Handle<StandardMaterial>,
    pub underframe: Handle<StandardMaterial>,
    pub steel: Handle<StandardMaterial>,
    pub wheel: Handle<StandardMaterial>,
    pub rubber: Handle<StandardMaterial>,
    pub glass: Handle<StandardMaterial>,
    pub coal: Handle<StandardMaterial>,
    pub lamp: Handle<StandardMaterial>,
    pub tail: Handle<StandardMaterial>,
    pub white: Handle<StandardMaterial>,
}

fn paint(
    materials: &mut Assets<StandardMaterial>,
    color: Color,
    albedo: &Handle<Image>,
    roughness_map: &Handle<Image>,
    metallic: f32,
    roughness: f32,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: color,
        base_color_texture: Some(albedo.clone()),
        metallic_roughness_texture: Some(roughness_map.clone()),
        uv_transform: Affine2::from_scale(Vec2::new(1.0, 2.0)),
        metallic,
        perceptual_roughness: roughness,
        reflectance: 0.55,
        clearcoat: 1.0,
        clearcoat_perceptual_roughness: 0.055,
        cull_mode: None,
        ..default()
    })
}

fn paint_hash(x: usize, y: usize, seed: u32) -> f32 {
    let mut value =
        seed ^ (x as u32).wrapping_mul(0x9E37_79B9) ^ (y as u32).wrapping_mul(0x85EB_CA6B);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7FEB_352D);
    value ^= value >> 15;
    (value & 0xffff) as f32 / 65535.0
}

fn paint_noise(x: usize, y: usize, cell: usize, seed: u32) -> f32 {
    let grid = 256 / cell;
    let gx = x / cell;
    let gy = y / cell;
    let tx = (x % cell) as f32 / cell as f32;
    let ty = (y % cell) as f32 / cell as f32;
    let tx = tx * tx * (3.0 - 2.0 * tx);
    let ty = ty * ty * (3.0 - 2.0 * ty);
    let at = |dx: usize, dy: usize| paint_hash((gx + dx) % grid, (gy + dy) % grid, seed);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * tx;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * tx;
    top + (bottom - top) * ty
}

fn paint_images() -> (Image, Image) {
    let n = 256usize;
    let mut albedo = Vec::with_capacity(n * n * 4);
    let mut roughness = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let broad = paint_noise(x, y, 32, 0xA53C_9E17);
            let fine = paint_noise(x, y, 4, 0x27D4_EB2F);
            let edge = (1.0 - (x.min(n - x) as f32 / 28.0)).clamp(0.0, 1.0);
            let seam = if y % 64 < 2 { 1.0 } else { 0.0 };
            let pigment = (0.985 + (broad - 0.5) * 0.035 + (fine - 0.5) * 0.012
                - edge * (0.025 + broad * 0.018)
                - seam * 0.035)
                .clamp(0.0, 1.0);
            let rough =
                (0.78 + (broad - 0.5) * 0.18 + (fine - 0.5) * 0.08 + seam * 0.08).clamp(0.0, 1.0);
            let shade = (pigment * 255.0) as u8;
            albedo.extend_from_slice(&[shade, shade, shade, 255]);
            // Green = perceptual roughness multiplier, Blue = metallic multiplier.
            // Keep blue at 255 so each material keeps its intended metallic sheen.
            roughness.extend_from_slice(&[255, (rough * 255.0) as u8, 255, 255]);
        }
    }
    (
        mip_image(n as u32, n as u32, albedo, true, 8, true),
        mip_image(n as u32, n as u32, roughness, false, 8, true),
    )
}

fn plain(
    materials: &mut Assets<StandardMaterial>,
    color: Color,
    metallic: f32,
    roughness: f32,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: color,
        metallic,
        perceptual_roughness: roughness,
        reflectance: 0.45,
        cull_mode: None,
        ..default()
    })
}

/// Small procedural dirt and rust map for frames, fuel tanks and equipment.
fn grime_image() -> Image {
    let n = 96usize;
    let mut pixels = Vec::with_capacity(n * n * 4);
    let mut seed = 0x8B3A_71C9_u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 0xffff) as f32 / 65535.0
    };
    let mut field = vec![0.0_f32; n * n];
    for cell in field.iter_mut() {
        *cell = rnd();
    }
    let at = |x: usize, y: usize| field[(y % n) * n + (x % n)];
    for y in 0..n {
        for x in 0..n {
            let soft = (at(x, y) + at(x + n / 3, y + n / 5) + at(x + n / 2, y + n / 2)) / 3.0;
            let streak = at(x / 3, y / 9);
            let rust = ((soft - 0.55) * 2.6).clamp(0.0, 1.0) * (0.55 + 0.45 * streak);
            let base = 0.50 + 0.34 * soft;
            let r = base + rust * 0.22;
            let g = base * 0.98 + rust * 0.07;
            let b = base * 0.95 - rust * 0.03;
            pixels.extend_from_slice(&[
                (r.clamp(0.0, 1.0) * 255.0) as u8,
                (g.clamp(0.0, 1.0) * 255.0) as u8,
                (b.clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ]);
        }
    }
    mip_image(n as u32, n as u32, pixels, true, 8, true)
}

/// Procedural paint and grime textures shared across every livery in a consist.
#[derive(Clone)]
pub(super) struct SharedTrainTextures {
    albedo: Handle<Image>,
    roughness: Handle<Image>,
    grime: Handle<Image>,
}

impl SharedTrainTextures {
    pub(super) fn new(images: &mut Assets<Image>) -> Self {
        let (albedo, roughness) = paint_images();
        Self {
            albedo: images.add(albedo),
            roughness: images.add(roughness),
            grime: images.add(grime_image()),
        }
    }
}

impl VehicleColors {
    pub(super) fn new(
        materials: &mut Assets<StandardMaterial>,
        shared: &SharedTrainTextures,
        livery: Livery,
    ) -> Self {
        let (body_c, stripe_c, accent_c, band_c) = livery_colors(livery);
        let albedo = &shared.albedo;
        let roughness_map = &shared.roughness;
        // Painted metal with a glossy clear coat.
        let body = paint(materials, body_c, albedo, roughness_map, 0.22, 0.30);
        let stripe = paint(materials, stripe_c, albedo, roughness_map, 0.18, 0.34);
        let accent = paint(materials, accent_c, albedo, roughness_map, 0.10, 0.40);
        let band = paint(materials, band_c, albedo, roughness_map, 0.20, 0.32);
        let roof = plain(materials, Color::srgb(0.135, 0.145, 0.155), 0.32, 0.58);
        let dark = plain(materials, Color::srgb(0.035, 0.038, 0.042), 0.25, 0.68);
        let underframe = materials.add(StandardMaterial {
            base_color: Color::srgb(0.34, 0.31, 0.28),
            base_color_texture: Some(shared.grime.clone()),
            uv_transform: Affine2::from_scale(Vec2::splat(2.5)),
            metallic: 0.18,
            perceptual_roughness: 0.86,
            reflectance: 0.28,
            ..default()
        });
        // Steel is kept lightly metallic so it reads bright in daylight.
        let steel = plain(materials, Color::srgb(0.46, 0.48, 0.50), 0.55, 0.32);
        // Wheel tread: dark steel with a little shine on the running surface.
        let wheel = plain(materials, Color::srgb(0.095, 0.098, 0.105), 0.62, 0.40);
        let rubber = plain(materials, Color::srgb(0.024, 0.025, 0.028), 0.0, 0.94);
        // Glazing: dark blue-grey glass with a smooth reflective coat.
        let glass = materials.add(StandardMaterial {
            base_color: Color::srgb(0.030, 0.048, 0.072),
            metallic: 0.28,
            perceptual_roughness: 0.075,
            reflectance: 0.82,
            clearcoat: 1.0,
            clearcoat_perceptual_roughness: 0.035,
            cull_mode: None,
            ..default()
        });
        let coal = plain(materials, Color::srgb(0.035, 0.035, 0.04), 0.05, 0.95);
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
        let white = paint(
            materials,
            Color::srgb(0.90, 0.90, 0.87),
            albedo,
            roughness_map,
            0.05,
            0.38,
        );
        Self {
            body,
            stripe,
            accent,
            band,
            roof,
            dark,
            underframe,
            steel,
            wheel,
            rubber,
            glass,
            coal,
            lamp,
            tail,
            white,
        }
    }
}

fn build_canonical(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    vehicle: &crate::trains::VehicleSpec,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    match (vehicle.livery, vehicle.kind) {
        (Livery::Gbrf, VehicleKind::Loco) => build_class66(p, meshes, colors, l, dir, car_index),
        (Livery::BrGreen, VehicleKind::Loco) => build_shunter(p, meshes, colors, l, dir, car_index),
        (Livery::Intercity, VehicleKind::PowerCar) => {
            build_power_car(p, meshes, colors, l, dir, car_index)
        }
        (Livery::Intercity, VehicleKind::Coach) => build_mk3(p, meshes, colors, l, dir, car_index),
        (Livery::Pendolino, VehicleKind::Loco | VehicleKind::Coach | VehicleKind::DmuCar) => {
            build_pendolino(
                p,
                meshes,
                colors,
                l,
                &vehicle.label,
                vehicle.kind,
                dir,
                car_index,
            )
        }
        (_, VehicleKind::DmuCar) => build_dmu_car(p, meshes, colors, l, dir, car_index),
        (_, VehicleKind::Wagon) => build_wagon(p, meshes, colors, l, dir, car_index),
        (_, VehicleKind::PowerCar) => build_power_car(p, meshes, colors, l, dir, car_index),
        (_, VehicleKind::Coach) => build_mk3(p, meshes, colors, l, dir, car_index),
        (_, VehicleKind::Loco) => build_shunter(p, meshes, colors, l, dir, car_index),
    }
}

/// Build the code parts of one vehicle. A vehicle whose cab faces the rear
/// is built in the same forward frame and then turned around, so every
/// builder has one canonical orientation with the cab at +Z.
pub(super) fn build_vehicle_body(
    p: &mut ChildSpawnerCommands,
    meshes: &mut Assets<Mesh>,
    colors: &VehicleColors,
    vehicle: &crate::trains::VehicleSpec,
    l: f32,
    dir: f32,
    car_index: usize,
) {
    if dir < 0.0 {
        parts::rotated_group(p, Quat::from_rotation_y(std::f32::consts::PI), |c| {
            build_canonical(c, meshes, colors, vehicle, l, dir, car_index);
        });
    } else {
        build_canonical(p, meshes, colors, vehicle, l, dir, car_index);
    }
}
