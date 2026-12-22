//! Graphics realism: procedural PBR textures, sky, exhaust smoke and headlights.
//!
//! All textures are generated in code (CC0, no downloads): ballast, rail,
//! sleeper, grass and gravel each get a base-colour map and a normal map,
//! plus a gradient sky with clouds and a sun glow. Texture size, smoke and
//! light shadows follow the graphics quality setting.

use bevy::{
    asset::RenderAssetUsages,
    light::NotShadowCaster,
    math::Affine2,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

use crate::{
    route::TrackPath,
    settings::{Quality, SessionEntity, Settings},
    texture_util::{aniso_for, mip_image},
    train::TrainState,
};

// --- Small noise helpers ----------------------------------------------------

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add((y as u32).wrapping_mul(0x85EB_CA6B))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE35));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65_535.0
}

/// Smooth periodic value noise in `0..1`.
fn noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let x = u * period as f32;
    let y = v * period as f32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x.floor();
    let fy = y - y.floor();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let wrap = |n: i32| n.rem_euclid(period);
    let a = hash(wrap(x0), wrap(y0), seed);
    let b = hash(wrap(x0 + 1), wrap(y0), seed);
    let c = hash(wrap(x0), wrap(y0 + 1), seed);
    let d = hash(wrap(x0 + 1), wrap(y0 + 1), seed);
    (a + (b - a) * sx) * (1.0 - sy) + (c + (d - c) * sx) * sy
}

fn fbm(u: f32, v: f32, base: i32, seed: u32, octaves: u32) -> f32 {
    let mut total = 0.0;
    let mut amplitude = 1.0;
    let mut norm = 0.0;
    let mut period = base;
    for o in 0..octaves {
        total += noise(u, v, period, seed + o * 17) * amplitude;
        norm += amplitude;
        amplitude *= 0.5;
        period *= 2;
    }
    total / norm
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

// --- Procedural textures ----------------------------------------------------

pub struct Textures {
    pub ballast: (Handle<Image>, Handle<Image>),
    pub rail: (Handle<Image>, Handle<Image>),
    pub sleeper: (Handle<Image>, Handle<Image>),
    pub grass: (Handle<Image>, Handle<Image>),
    pub gravel: (Handle<Image>, Handle<Image>),
    pub concrete: (Handle<Image>, Handle<Image>),
    pub water: (Handle<Image>, Handle<Image>),
    pub sky: Handle<Image>,
}

/// Quality preset anisotropy used for all generated PBR maps.
pub fn quality_aniso(quality: Quality) -> u16 {
    aniso_for(quality)
}

fn image(size: u32, pixels: Vec<u8>, srgb: bool) -> Image {
    Image::new(
        Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        if srgb {
            TextureFormat::Rgba8UnormSrgb
        } else {
            TextureFormat::Rgba8Unorm
        },
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Make a base-colour map and a normal map from a function that returns
/// `(r, g, b, height)` for texture coordinates `u, v` in `0..1`.
/// Both maps get a full mip chain and an anisotropic repeat sampler.
fn surface_with_aniso(
    images: &mut Assets<Image>,
    size: u32,
    strength: f32,
    aniso: u16,
    sample: impl Fn(f32, f32) -> (f32, f32, f32, f32),
) -> (Handle<Image>, Handle<Image>) {
    let n = size as usize;
    let mut colour = Vec::with_capacity(n * n * 4);
    let mut height = vec![0.0_f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let u = x as f32 / n as f32;
            let v = y as f32 / n as f32;
            let (r, g, b, h) = sample(u, v);
            colour.extend_from_slice(&[
                (r.clamp(0.0, 1.0) * 255.0) as u8,
                (g.clamp(0.0, 1.0) * 255.0) as u8,
                (b.clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ]);
            height[y * n + x] = h;
        }
    }
    let mut normal = Vec::with_capacity(n * n * 4);
    let at = |x: usize, y: usize| height[(y % n) * n + (x % n)];
    for y in 0..n {
        for x in 0..n {
            let dx = (at(x + n - 1, y) - at(x + 1, y)) * strength;
            let dy = (at(x, y + n - 1) - at(x, y + 1)) * strength;
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let (nx, ny, nz) = (dx / len, dy / len, 1.0 / len);
            normal.extend_from_slice(&[
                ((nx * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8,
                ((ny * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8,
                ((nz * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ]);
        }
    }
    // Surface maps must repeat across large terrain and track meshes.
    let colour = mip_image(size, size, colour, true, aniso, true);
    let normal = mip_image(size, size, normal, false, aniso, true);
    (images.add(colour), images.add(normal))
}

fn sky_image(images: &mut Assets<Image>, quality: Quality) -> Handle<Image> {
    let (w, h) = match quality {
        Quality::Low => (512_u32, 256_u32),
        _ => (1024_u32, 512_u32),
    };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    let zenith = [0.10, 0.27, 0.68];
    let middle = [0.34, 0.56, 0.86];
    let horizon = [0.74, 0.82, 0.88];
    let haze = [0.90, 0.90, 0.86];
    let ground = [0.32, 0.37, 0.32];
    for y in 0..h {
        let v = y as f32 / (h - 1) as f32; // 0 top, 1 bottom
        for x in 0..w {
            let u = x as f32 / w as f32;
            let mut c = if v < 0.42 {
                mix(zenith, middle, (v / 0.42).powf(0.85))
            } else if v < 0.55 {
                mix(middle, horizon, ((v - 0.42) / 0.13).powf(0.8))
            } else if v < 0.60 {
                // Low horizon haze band: bright, warm and soft.
                mix(horizon, haze, ((v - 0.55) / 0.05).clamp(0.0, 1.0))
            } else {
                mix(haze, ground, ((v - 0.60) / 0.40).clamp(0.0, 1.0))
            };
            // Two cloud decks: high streaky cloud and lower cumulus, both
            // broken up with fbm so the sky is not a flat gradient.
            let band = ((v - 0.10) / 0.36).clamp(0.0, 1.0);
            let band = band * band * (3.0 - 2.0 * band);
            let high = fbm(u, v * 2.2, 6, 7, 5);
            let high = ((high - 0.48) * 3.0).clamp(0.0, 1.0) * band;
            let low = fbm(u * 1.3 + 0.2, v * 3.4, 10, 23, 4);
            let low_band = ((v - 0.30) / 0.22).clamp(0.0, 1.0);
            let low = ((low - 0.52) * 3.6).clamp(0.0, 1.0) * low_band * (1.0 - low_band * 0.5);
            let shade = 0.86 + 0.14 * high;
            c = mix(c, [0.96 * shade, 0.96 * shade, 0.97 * shade], high * 0.65);
            c = mix(c, [0.98, 0.97, 0.95], low * 0.55);
            // Haze at the horizon softens both cloud and blue.
            let haze_t = (1.0 - ((v - 0.56).abs() / 0.16).min(1.0)).powf(2.0);
            c = mix(c, haze, haze_t * 0.35);
            // Sun glow at roughly 28% from the left, just above the horizon.
            let du = (u - 0.28).min(1.0 - (u - 0.28).abs());
            let dv = v - 0.36;
            let d = (du * du * 6.0 + dv * dv).sqrt();
            let glow = (1.0 - (d / 0.16).min(1.0)).powf(3.0);
            c = mix(c, [1.0, 0.97, 0.86], glow * 0.9);
            pixels.extend_from_slice(&[
                (c[0].clamp(0.0, 1.0) * 255.0) as u8,
                (c[1].clamp(0.0, 1.0) * 255.0) as u8,
                (c[2].clamp(0.0, 1.0) * 255.0) as u8,
                255,
            ]);
        }
    }
    let image = mip_image(w, h, pixels, true, 1, false);
    images.add(image)
}

pub fn make_textures(images: &mut Assets<Image>, quality: Quality) -> Textures {
    let size = match quality {
        Quality::Low => 64,
        Quality::Medium => 128,
        Quality::High => 256,
    };
    let aniso = aniso_for(quality);
    let surf = |images: &mut Assets<Image>,
                strength,
                sample: &dyn Fn(f32, f32) -> (f32, f32, f32, f32)| {
        surface_with_aniso(images, size, strength, aniso, sample)
    };
    let ballast = surf(images, 3.4, &|u, v| {
        let coarse = noise(u, v, 14, 11);
        let fine = noise(u, v, 46, 12);
        let stone = (coarse * 0.65 + fine * 0.35 - 0.5) * 2.4 + 0.5;
        let t = stone.clamp(0.0, 1.0);
        let base = mix([0.30, 0.27, 0.23], [0.66, 0.61, 0.54], t);
        let grain = hash((u * size as f32) as i32, (v * size as f32) as i32, 13);
        let shade = 0.86 + 0.28 * grain;
        (base[0] * shade, base[1] * shade, base[2] * shade, stone)
    });
    let rail = surf(images, 2.2, &|u, v| {
        let streak = noise(u, v, 4, 21) * 0.6 + noise(u * 0.25, v, 28, 22) * 0.4;
        let rust = mix([0.34, 0.22, 0.15], [0.52, 0.32, 0.20], streak);
        let steel = [0.62, 0.63, 0.66];
        let c = mix(rust, steel, ((streak - 0.35) * 2.2).clamp(0.0, 1.0));
        (c[0], c[1], c[2], streak)
    });
    let sleeper = surf(images, 2.0, &|u, v| {
        let grain = noise(u * 0.4, v, 28, 31) * 0.65 + noise(u, v, 92, 32) * 0.35;
        let c = mix([0.16, 0.10, 0.055], [0.38, 0.25, 0.14], grain);
        (c[0], c[1], c[2], grain)
    });
    let grass = surf(images, 2.6, &|u, v| {
        let patch = fbm(u, v, 4, 41, 3);
        let blades = noise(u, v, 64, 42) * 0.55 + noise(u, v, 24, 43) * 0.45;
        let base = mix(
            [0.12, 0.24, 0.06],
            [0.34, 0.44, 0.14],
            patch.clamp(0.0, 1.0),
        );
        let dry = ((patch - 0.62) * 3.0).clamp(0.0, 1.0);
        let base = mix(base, [0.48, 0.43, 0.20], dry * 0.5);
        let shade = 0.72 + 0.55 * blades;
        (base[0] * shade, base[1] * shade, base[2] * shade, blades)
    });
    let gravel = surface_with_aniso(images, size, 3.0, aniso, |u, v| {
        let coarse = noise(u, v, 18, 51);
        let fine = noise(u, v, 52, 52);
        let t = (coarse * 0.6 + fine * 0.4).clamp(0.0, 1.0);
        let c = mix([0.34, 0.29, 0.22], [0.66, 0.57, 0.45], t);
        (c[0], c[1], c[2], t)
    });
    let concrete = surface_with_aniso(images, size, 1.6, aniso, |u, v| {
        // Aged platform concrete: faint panel joints, stains and fine grain.
        let stain = fbm(u, v, 5, 61, 4);
        let grain = noise(u, v, 48, 62);
        let seam_u = if (u * 4.0).fract() < 0.025 { 0.72 } else { 1.0 };
        let seam_v = if (v * 4.0).fract() < 0.025 { 0.72 } else { 1.0 };
        let base = mix([0.42, 0.41, 0.39], [0.66, 0.65, 0.62], stain);
        let shade = (0.86 + 0.24 * grain) * seam_u * seam_v;
        (
            base[0] * shade,
            base[1] * shade,
            base[2] * shade,
            stain * 0.6 + grain * 0.4,
        )
    });
    let water = surface_with_aniso(images, size.max(128), 2.8, aniso, |u, v| {
        // Ripple height field: two crossing wave trains and small chop.
        let w1 = noise(u, v, 10, 71) * 0.55 + noise(u, v, 23, 72) * 0.30;
        let w2 = noise(u * 2.0, v * 0.5, 17, 73) * 0.15;
        let h = (w1 + w2).clamp(0.0, 1.0);
        (0.08 + 0.05 * h, 0.16 + 0.06 * h, 0.20 + 0.08 * h, h)
    });
    let sky = sky_image(images, quality);
    Textures {
        ballast,
        rail,
        sleeper,
        grass,
        gravel,
        concrete,
        water,
        sky,
    }
}

pub fn material(
    materials: &mut Assets<StandardMaterial>,
    maps: &(Handle<Image>, Handle<Image>),
    tint: Color,
    metallic: f32,
    roughness: f32,
    uv: f32,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: tint,
        base_color_texture: Some(maps.0.clone()),
        normal_map_texture: Some(maps.1.clone()),
        metallic,
        perceptual_roughness: roughness,
        uv_transform: Affine2::from_scale(Vec2::splat(uv)),
        ..default()
    })
}

pub fn sky_material(
    materials: &mut Assets<StandardMaterial>,
    sky: Handle<Image>,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::WHITE,
        base_color_texture: Some(sky),
        unlit: true,
        cull_mode: None,
        fog_enabled: false,
        ..default()
    })
}

// --- Exhaust smoke and headlights -------------------------------------------

/// Cap of pooled smoke puffs per exhaust emitter (one emitter per powered
/// diesel locomotive). Oldest puffs are reused when the cap is reached.
const MAX_EXHAUST_PUFFS_PER_LOCO: usize = 32;

#[derive(Component)]
pub struct SmokePuff {
    velocity: Vec3,
    age: f32,
    life: f32,
    base_scale: f32,
}

/// Marks a pooled puff and which emitter/slot owns it.
#[derive(Component)]
struct ExhaustPool {
    emitter: usize,
    #[allow(dead_code)]
    slot: usize,
}

struct ExhaustEmitter {
    car_index: usize,
    local_offset: Vec3,
    accumulator: f32,
    next_slot: usize,
    seed: u32,
}

#[derive(Component)]
pub struct Headlight {
    side: f32,
}

#[derive(Resource)]
pub struct EffectAssets {
    puff_mesh: Handle<Mesh>,
    puff_material: Handle<StandardMaterial>,
    emitters: Vec<ExhaustEmitter>,
    pools: Vec<Vec<Entity>>,
}

pub fn setup_effects(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    settings: Res<Settings>,
    state: Res<TrainState>,
) {
    let puff_mesh = meshes.add(Sphere::new(0.42).mesh().uv(10, 6));
    let puff_material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.52, 0.53, 0.56, 0.42),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });

    // One fixed, reused puff pool per powered diesel locomotive. Electric
    // locomotives, unpowered cars and vehicles without a trusted stack
    // position get no pool at all. Low quality keeps exhaust off.
    let mut emitters = Vec::new();
    let mut pools = Vec::new();
    if settings.quality != Quality::Low {
        for car_index in 0..state.train.vehicles.len() {
            let Some(stack) = state.train.exhaust_stack_offset(car_index) else {
                continue;
            };
            let emitter_index = emitters.len();
            emitters.push(ExhaustEmitter {
                car_index,
                local_offset: Vec3::from_array(stack),
                accumulator: 0.0,
                next_slot: 0,
                seed: 0x9E37_79B1_u32.wrapping_mul(car_index as u32 + 1),
            });
            let mut pool = Vec::with_capacity(MAX_EXHAUST_PUFFS_PER_LOCO);
            for slot in 0..MAX_EXHAUST_PUFFS_PER_LOCO {
                let entity = commands
                    .spawn((
                        SessionEntity,
                        SmokePuff {
                            velocity: Vec3::ZERO,
                            age: 0.0,
                            life: 0.0,
                            base_scale: 0.0,
                        },
                        ExhaustPool {
                            emitter: emitter_index,
                            slot,
                        },
                        Mesh3d(puff_mesh.clone()),
                        MeshMaterial3d(puff_material.clone()),
                        Transform::from_translation(Vec3::ZERO),
                        Visibility::Hidden,
                        NotShadowCaster,
                    ))
                    .id();
                pool.push(entity);
            }
            pools.push(pool);
        }
    }
    commands.insert_resource(EffectAssets {
        puff_mesh,
        puff_material,
        emitters,
        pools,
    });

    // Two headlights at the front of the train. They are off at midday and
    // come on with the night factor in `update_effects`.
    let shadow = settings.quality == Quality::High;
    for side in [-1.0_f32, 1.0] {
        commands.spawn((
            SessionEntity,
            Headlight { side },
            SpotLight {
                color: Color::srgb(1.0, 0.93, 0.80),
                intensity: 0.0,
                range: 115.0,
                radius: 0.22,
                inner_angle: 0.08,
                outer_angle: 0.42,
                shadow_maps_enabled: shadow,
                ..default()
            },
            Transform::from_xyz(0.0, 3.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
            Visibility::default(),
        ));
    }
}

/// Move the headlights with the locomotive and emit diesel exhaust smoke
/// from each powered locomotive's own stack.
pub fn update_effects(
    time: Res<Time>,
    state: Res<TrainState>,
    track: Res<TrackPath>,
    settings: Res<Settings>,
    assets: Option<ResMut<EffectAssets>>,
    visuals: Option<Res<crate::environment::EnvironmentVisuals>>,
    mut headlights: Query<(&Headlight, &mut Transform, &mut SpotLight), Without<SmokePuff>>,
    mut puffs: Query<(&mut SmokePuff, &mut Transform, &mut Visibility), Without<Headlight>>,
) {
    let Some(mut assets) = assets else {
        return;
    };
    let dt = time.delta_secs().min(0.1);
    let front = track.sample((state.s_front - 0.3).max(0.0));
    let forward = Vec3::new(front.heading.sin(), 0.0, front.heading.cos());
    let right = front.right();
    let night = visuals.as_ref().map(|v| v.night).unwrap_or(0.0);
    // White marker lamps show faintly in daylight; the main beam switches
    // on at dusk and brightens to full night power.
    let beam = ((night - 0.08) / 0.55).clamp(0.0, 1.0);
    let beam = beam * beam * (3.0 - 2.0 * beam);
    let power = match settings.quality {
        Quality::Low => 4_000_000.0,
        Quality::Medium => 5_600_000.0,
        Quality::High => 7_000_000.0,
    };
    for (light, mut transform, mut spot) in &mut headlights {
        let eye = front.position + right * light.side * 0.95 + Vec3::Y * 2.98;
        *transform = Transform::from_translation(eye)
            .looking_to((forward * 26.0 - Vec3::Y * 1.6).normalize(), Vec3::Y);
        spot.intensity = power * beam + 900.0 * (1.0 - beam);
        spot.range = if settings.quality == Quality::Low {
            80.0
        } else {
            120.0
        };
        spot.outer_angle = if settings.quality == Quality::Low {
            0.38
        } else {
            0.46
        };
    }

    // Pooled puffs drift up and back, spread and shrink away. Dead slots
    // stay hidden until their emitter reuses them.
    for (mut puff, mut transform, mut visibility) in &mut puffs {
        if puff.life <= 0.0 {
            *visibility = Visibility::Hidden;
            continue;
        }
        puff.age += dt;
        if puff.age >= puff.life {
            puff.life = 0.0;
            puff.age = 0.0;
            *visibility = Visibility::Hidden;
            continue;
        }
        let t = (puff.age / puff.life).clamp(0.0, 1.0);
        puff.velocity *= 1.0 - 0.35 * dt;
        puff.velocity.y += 0.55 * dt;
        transform.translation += puff.velocity * dt;
        let grow = 1.0 + t * 4.0;
        let fade = (1.0 - t).max(0.0).sqrt();
        transform.scale = Vec3::splat((puff.base_scale * grow * fade).max(0.01));
        *visibility = Visibility::Visible;
    }

    // Exhaust smoke: thick at High, light at Medium, off at Low. Rate and
    // size scale with throttle/load and speed, roughly as OpenRails does.
    if settings.quality == Quality::Low {
        return;
    }
    if assets.emitters.is_empty() {
        return;
    }
    let load = state.throttle_fraction();
    let speed = state.speed_mps;
    let speed_abs = speed.abs();
    let speed_frac = (speed_abs / 25.0).clamp(0.0, 1.0);
    let base_rate = match settings.quality {
        Quality::High => 12.0,
        Quality::Medium => 3.6,
        Quality::Low => 0.0,
    };
    let rate = base_rate * (0.45 + 0.90 * load) * (0.85 + 0.35 * speed_frac);
    let life_base = 1.9 + 1.4 * load;
    let scale_base = 0.55 + 0.55 * load;
    let rise_speed = 1.5 + 1.7 * load;
    use crate::physics::REFERENCE_HEIGHT_M;
    let EffectAssets {
        emitters, pools, ..
    } = &mut *assets;
    for (emitter_index, emitter) in emitters.iter_mut().enumerate() {
        emitter.accumulator = (emitter.accumulator + dt * rate).min(4.0);
        let count = emitter.accumulator.floor() as usize;
        if count == 0 {
            continue;
        }
        emitter.accumulator -= count as f32;
        let Some(pool) = pools.get(emitter_index) else {
            continue;
        };
        if pool.is_empty() {
            continue;
        }
        // Stack world position follows the locomotive body every frame, so
        // it stays on its own roof through curves, grades and body roll.
        let (origin, rotation, forward) = match state
            .runtime
            .cars
            .get(emitter.car_index)
            .and_then(|car| car.frame.as_ref())
        {
            Some(frame) => {
                let origin = frame.position - frame.up * REFERENCE_HEIGHT_M;
                let forward = frame.forward.normalize_or_zero();
                (origin, frame.body_rotation(), forward)
            }
            None => {
                let center_offset = state.train.vehicle_center_offset(emitter.car_index);
                let s = (state.s_front - center_offset).clamp(0.0, track.length);
                let sample = track.sample(s);
                let forward = Vec3::new(sample.heading.sin(), 0.0, sample.heading.cos());
                (sample.position, Quat::from_rotation_y(sample.heading), forward)
            }
        };
        let stack_position = origin + rotation * emitter.local_offset;
        let loco_velocity = forward * speed;
        for _ in 0..count {
            let slot = emitter.next_slot % pool.len();
            emitter.next_slot = (emitter.next_slot + 1) % pool.len();
            let r1 = hash(slot as i32, emitter.car_index as i32, emitter.seed) - 0.5;
            let r2 = hash(emitter.next_slot as i32, slot as i32, emitter.seed ^ 0xA53C_9E17) - 0.5;
            let lateral = rotation * Vec3::new(r1 * 0.55, 0.0, 0.0);
            let velocity = loco_velocity * 0.35
                + Vec3::Y * rise_speed * (0.85 + 0.35 * r2)
                - forward * (0.25 + speed_abs * 0.06)
                + lateral;
            let life = life_base * (0.85 + 0.30 * r2);
            let base_scale = scale_base * (0.85 + 0.30 * r1);
            if let Ok((mut puff, mut transform, mut visibility)) = puffs.get_mut(pool[slot]) {
                puff.velocity = velocity;
                puff.age = 0.0;
                puff.life = life.max(0.1);
                puff.base_scale = base_scale.max(0.05);
                transform.translation = stack_position;
                transform.scale = Vec3::splat(puff.base_scale);
                *visibility = Visibility::Visible;
            }
        }
    }
}

/// Wet-weather look: rails glisten, ballast and sleepers darken and lose a
/// little roughness while rain wets them. Reverts when the weather clears.
pub fn update_track_weather(
    visuals: Option<Res<crate::environment::EnvironmentVisuals>>,
    track: Option<Res<crate::world::TrackMaterials>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let wet = visuals
        .as_ref()
        .map(|v| v.wet)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let Some(track) = track else {
        return;
    };
    let dry = 1.0 - wet;
    let set = |materials: &mut Assets<StandardMaterial>,
               handle: &Handle<StandardMaterial>,
               colour: Color,
               metallic: f32,
               roughness: f32| {
        if let Some(mut mat) = materials.get_mut(handle) {
            mat.base_color = colour;
            mat.metallic = metallic;
            mat.perceptual_roughness = roughness;
        }
    };
    // Ballast: dark damp grey-brown, smoother sheen when soaked.
    set(
        &mut materials,
        &track.ballast,
        Color::srgb(
            0.88 * (dry + 0.62 * wet),
            0.86 * (dry + 0.64 * wet),
            0.82 * (dry + 0.68 * wet),
        ),
        0.0,
        0.93 - 0.30 * wet,
    );
    // Rail web and sides: rusty steel that turns dark and reflective in rain.
    set(
        &mut materials,
        &track.rail,
        Color::srgb(dry + 0.52 * wet, dry + 0.56 * wet, dry + 0.64 * wet),
        0.82 + 0.12 * wet,
        0.34 - 0.24 * wet,
    );
    // Running head: polished steel, mirror-bright when wet for SSR highlights.
    set(
        &mut materials,
        &track.rail_head,
        Color::srgb(0.86 - 0.10 * wet, 0.88 - 0.06 * wet, 0.92 + 0.04 * wet),
        0.97,
        0.16 - 0.11 * wet,
    );
    set(
        &mut materials,
        &track.sleeper,
        Color::srgb(dry + 0.48 * wet, dry + 0.50 * wet, dry + 0.54 * wet),
        0.0,
        0.86 - 0.26 * wet,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_periodic_and_bounded() {
        for k in 0..20 {
            let a = noise(k as f32 / 20.0, 0.3, 8, 1);
            let b = noise((k as f32 + 20.0) / 20.0, 0.3, 8, 1);
            assert!((a - b).abs() < 1e-4);
            assert!((0.0..=1.0).contains(&a));
        }
        let f = fbm(0.37, 0.81, 6, 4, 4);
        assert!((0.0..=1.0).contains(&f));
    }
}
