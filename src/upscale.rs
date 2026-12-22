//! FSR 1 spatial upscaling (EASU + RCAS) and the render-scale camera rig.
//!
//! The 3D camera draws the railway into an off-screen image at a lower
//! resolution. A 2D camera then draws that image full screen with the FSR
//! shader. The HUD is drawn on the 2D camera, so text stays at native window
//! resolution. The FSR switch and the quality presets choose the render
//! scale; when FSR is off the off-screen image is native size and the shader
//! is a plain blit (plus RCAS sharpening when it is on).
//!
//! Resolution maths used here:
//! - `Quality::fsr_render_scale()` is the reduction factor `s` (2.0 = half
//!   resolution in each axis). The upscale ratio is also `s = 1 / fraction`.
//! - The EASU shader maps output pixel centre `ip + 0.5` with
//!   `((ip + 0.5) / output) * input - 0.5`, so the ratio it uses is exactly
//!   `output / input` even when the integer internal size rounds.
//! - Textures need `-log2(output / input)` mip bias (negative) so the reduced
//!   render target does not sample blurrier mips than the output needs.
//! - RCAS sharpening is a 0..1 lobe amount (`sharpness` in the uniform), not
//!   AMD's inverted sharpness value. The setting is on by default.

use bevy::{
    anti_alias::taa::TemporalAntiAliasing,
    asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path},
    camera::{CameraOutputMode, ClearColorConfig, ImageRenderTarget, RenderTarget},
    image::ImageSampler,
    prelude::*,
    render::{camera::MipBias, render_resource::*},
    sprite_render::{Material2d, Material2dPlugin, MeshMaterial2d},
    ui::IsDefaultUiCamera,
    window::PrimaryWindow,
};

use crate::{
    settings::{SessionEntity, Settings},
    world::MainCamera,
};

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct FsrParams {
    pub input_width: f32,
    pub input_height: f32,
    pub output_width: f32,
    pub output_height: f32,
    /// RCAS lobe amount, 0.0 (off) to 1.0 (AMD maximum sharpening).
    pub sharpness: f32,
    /// 1.0 when EASU upscaling is needed, 0.0 at native resolution.
    pub enabled: f32,
    pub _pad0: f32,
    pub _pad1: f32,
}

#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct FsrMaterial {
    #[uniform(0)]
    pub params: FsrParams,
    #[texture(1)]
    #[sampler(2)]
    pub source: Handle<Image>,
}

impl Material2d for FsrMaterial {
    fn fragment_shader() -> bevy::shader::ShaderRef {
        bevy::shader::ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("shaders/fsr.wesl")).with_source("embedded"),
        )
    }
}

#[derive(Component)]
pub struct UpscaleQuad;

#[derive(Component)]
pub struct UpscaleCamera;

#[derive(Resource)]
pub struct UpscaleState {
    pub source: Handle<Image>,
    pub material: Handle<FsrMaterial>,
    pub quad: Entity,
    pub camera: Entity,
    pub output: (u32, u32),
    pub fsr: bool,
    pub scale: f32,
}

pub struct UpscalePlugin;

impl Plugin for UpscalePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/fsr.wesl");
        app.init_resource::<TaaCameraPose>();
        app.add_plugins(Material2dPlugin::<FsrMaterial>::default());
    }
}

fn target_size(settings: &Settings, window: &Window) -> ((u32, u32), bool, f32) {
    let w = window.physical_width().max(1);
    let h = window.physical_height().max(1);
    let scale = if settings.fsr {
        settings.quality.fsr_render_scale()
    } else {
        1.0
    };
    ((w, h), settings.fsr, scale)
}

pub fn internal_size(output: (u32, u32), fsr: bool, scale: f32) -> (u32, u32) {
    let s = if fsr { scale.max(1.0) } else { 1.0 };
    (
        ((output.0 as f32 / s).round() as u32).max(1),
        ((output.1 as f32 / s).round() as u32).max(1),
    )
}

/// The upscale ratio `output / internal` per axis. This is the ratio the
/// EASU shader uses, and it equals `1 / renderFraction = scale`.
pub fn upscale_ratio(output: (u32, u32), internal: (u32, u32)) -> (f32, f32) {
    (
        output.0 as f32 / internal.0.max(1) as f32,
        output.1 as f32 / internal.1.max(1) as f32,
    )
}

/// Negative mip bias for a reduced render target: `-log2(output / internal)`.
/// Zero at native resolution so textures sample the same mips as before.
pub fn mip_bias_for_output(output: (u32, u32), internal: (u32, u32)) -> f32 {
    let (rx, ry) = upscale_ratio(output, internal);
    if rx <= 1.0 && ry <= 1.0 {
        return 0.0;
    }
    -0.5 * (rx.log2() + ry.log2())
}

/// True when EASU must run. Native resolution is a pass-through: EASU is the
/// identity there, so it must not filter the image.
pub fn needs_easu(fsr: bool, internal: (u32, u32), output: (u32, u32)) -> bool {
    fsr && (output.0 > internal.0 || output.1 > internal.1)
}

/// RCAS lobe amount from the player setting. 0.0 means no sharpening.
pub fn rcas_amount(settings: &Settings) -> f32 {
    if settings.sharpen {
        settings.sharpen_amount.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Update the RCAS amount in an existing uniform from the settings. Returns
/// true when the value changed, so a sharpen change applies while driving
/// without rebuilding the session.
pub fn sync_sharpen_params(params: &mut FsrParams, settings: &Settings) -> bool {
    let wanted = rcas_amount(settings);
    if (params.sharpness - wanted).abs() < 1e-6 {
        return false;
    }
    params.sharpness = wanted;
    true
}

/// Uniform values for one output/internal pair and the player settings.
pub fn params_for(
    output: (u32, u32),
    internal: (u32, u32),
    fsr: bool,
    settings: &Settings,
) -> FsrParams {
    FsrParams {
        input_width: internal.0 as f32,
        input_height: internal.1 as f32,
        output_width: output.0 as f32,
        output_height: output.1 as f32,
        sharpness: rcas_amount(settings),
        enabled: if needs_easu(fsr, internal, output) {
            1.0
        } else {
            0.0
        },
        _pad0: 0.0,
        _pad1: 0.0,
    }
}

/// Bevy 0.20 temporal AA jitter: 8-sample Halton (2, 3) sequence minus 0.5,
/// in internal-pixel units. `TemporalAntiAliasing` makes Bevy apply exactly
/// these offsets through `TemporalJitter`; this copy documents the sequence
/// and is checked by the unit test below.
pub const TAA_JITTER_8: [Vec2; 8] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(0.0, -0.166_666_66),
    Vec2::new(-0.25, 0.166_666_69),
    Vec2::new(0.25, -0.388_888_9),
    Vec2::new(-0.375, -0.055_555_552),
    Vec2::new(0.125, 0.277_777_8),
    Vec2::new(-0.125, -0.277_777_8),
    Vec2::new(0.375, 0.055_555_582),
];

/// Last camera pose seen by the TAA history reset check.
#[derive(Resource, Default)]
pub struct TaaCameraPose {
    last: Option<(Vec3, Vec3)>,
}

/// A camera cut: a large jump or a large turn between two frames. TAA history
/// is invalid after a cut and must be reset, or the old view smears into the
/// new one.
pub fn camera_cut(prev_pos: Vec3, pos: Vec3, prev_forward: Vec3, forward: Vec3) -> bool {
    prev_pos.distance(pos) > 8.0 || prev_forward.dot(forward) < 0.85
}

fn make_target_image(w: u32, h: u32) -> Image {
    let mut image = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0u8; (w as usize) * (h as usize) * 4],
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    // The colour target needs render-attachment + texture-binding usage.
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    image.sampler = ImageSampler::linear();
    image
}

/// Put the 3D view on an off-screen image and add the FSR 2D camera and quad.
/// Runs after `world::setup_world` when the driving state starts.
pub fn setup_upscale(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut fsr_materials: ResMut<Assets<FsrMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
    settings: Res<Settings>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<(Entity, &mut Camera, &mut RenderTarget), With<MainCamera>>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let (output, fsr, scale) = target_size(&settings, window);
    let internal = internal_size(output, fsr, scale);
    let source = images.add(make_target_image(internal.0, internal.1));
    let material = fsr_materials.add(FsrMaterial {
        params: params_for(output, internal, fsr, &settings),
        source: source.clone(),
    });
    let bias = if fsr {
        mip_bias_for_output(output, internal)
    } else {
        0.0
    };

    for (entity, mut camera, mut target) in &mut cameras {
        camera.order = 0;
        *target = RenderTarget::Image(ImageRenderTarget {
            handle: source.clone(),
            scale_factor: 1.0,
        });
        camera.clear_color = ClearColorConfig::Default;
        camera.output_mode = CameraOutputMode::default();
        // Textures sample with a negative mip bias for the reduced render
        // target, so they stay as sharp as the output resolution allows.
        commands.entity(entity).insert(MipBias(bias));
    }
    commands.insert_resource(TaaCameraPose::default());

    let camera = commands
        .spawn((
            UpscaleCamera,
            Camera2d,
            Camera {
                order: 1,
                clear_color: ClearColorConfig::None,
                ..default()
            },
            IsDefaultUiCamera,
            SessionEntity,
        ))
        .id();
    let quad = commands
        .spawn((
            UpscaleQuad,
            Mesh2d(meshes.add(Rectangle::new(1.0, 1.0))),
            MeshMaterial2d(material.clone()),
            Transform::from_scale(Vec3::new(output.0 as f32, output.1 as f32, 1.0)),
            SessionEntity,
        ))
        .id();
    commands.insert_resource(UpscaleState {
        source,
        material,
        quad,
        camera,
        output,
        fsr,
        scale,
    });
    let (rx, ry) = upscale_ratio(output, internal);
    info!(
        "FSR: {} (render scale {:.2}x, upscale ratio {:.3}/{:.3}, mip bias {:.3}, RCAS {:.2}, internal {}x{}, output {}x{})",
        if needs_easu(fsr, internal, output) {
            "FSR 1 EASU+RCAS on"
        } else if rcas_amount(&settings) > 0.0 {
            "FSR off, native RCAS on"
        } else {
            "off (native pass-through)"
        },
        if fsr { scale } else { 1.0 },
        rx,
        ry,
        bias,
        rcas_amount(&settings),
        internal.0,
        internal.1,
        output.0,
        output.1
    );
}

/// Follow window resizes and change the off-screen size without rebuilding the
/// session. The render scale and FSR switch are fixed for one session.
pub(crate) fn update_upscale_target(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut state: Option<ResMut<UpscaleState>>,
    settings: Option<Res<Settings>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<FsrMaterial>>,
    mut quads: Query<&mut Transform, With<UpscaleQuad>>,
    mut cameras: Query<&mut MipBias, With<MainCamera>>,
    mut pose: ResMut<TaaCameraPose>,
    main_cameras: Query<&GlobalTransform, With<MainCamera>>,
    mut taa: Query<&mut TemporalAntiAliasing>,
) {
    // Reset TAA history on camera cuts (view keys, cab/chase switch, free
    // camera jump). Bevy's TAA uses motion vectors and a colour clamp for
    // smooth motion, but a cut has no valid history and would ghost.
    if let Ok(transform) = main_cameras.single() {
        let position = transform.translation();
        let forward = transform.forward().as_vec3();
        let cut = pose
            .last
            .is_some_and(|(p, f)| camera_cut(p, position, f, forward));
        pose.last = Some((position, forward));
        if cut {
            for mut taa_settings in &mut taa {
                taa_settings.reset = true;
            }
        }
    }

    let (Some(state), Ok(window), Some(settings)) =
        (state.as_deref_mut(), windows.single(), settings)
    else {
        return;
    };
    let output = (
        window.physical_width().max(1),
        window.physical_height().max(1),
    );
    // A sharpening change applies at once, even when the target size stays
    // the same.
    if let Some(mut material) = materials.get_mut(&state.material) {
        sync_sharpen_params(&mut material.params, &settings);
    }
    if output == state.output {
        return;
    }
    state.output = output;
    let internal = internal_size(output, state.fsr, state.scale);
    if let Some(mut image) = images.get_mut(&state.source) {
        *image = make_target_image(internal.0, internal.1);
    }
    if let Some(mut material) = materials.get_mut(&state.material) {
        material.params = params_for(output, internal, state.fsr, &settings);
    }
    if let Ok(mut transform) = quads.get_mut(state.quad) {
        transform.scale = Vec3::new(output.0 as f32, output.1 as f32, 1.0);
    }
    let bias = if state.fsr {
        mip_bias_for_output(output, internal)
    } else {
        0.0
    };
    for mut camera_bias in &mut cameras {
        camera_bias.0 = bias;
    }
    let _ = state.camera;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Quality, SHARPEN_AMOUNT_DEFAULT};

    #[test]
    fn internal_size_matches_fsr_scale() {
        assert_eq!(internal_size((1920, 1080), true, 1.5), (1280, 720));
        assert_eq!(internal_size((1920, 1080), true, 2.0), (960, 540));
        assert_eq!(internal_size((1920, 1080), false, 2.0), (1920, 1080));
    }

    #[test]
    fn upscale_ratio_is_one_over_render_fraction() {
        for quality in [Quality::Low, Quality::Medium, Quality::High] {
            let scale = quality.fsr_render_scale();
            let fraction = quality.render_fraction();
            assert!((1.0 / fraction - scale).abs() < 1e-6);
            let output = (1920, 1080);
            let internal = internal_size(output, true, scale);
            let (rx, ry) = upscale_ratio(output, internal);
            assert!((rx - scale).abs() < 0.002, "x ratio {rx} vs {scale}");
            assert!((ry - scale).abs() < 0.002, "y ratio {ry} vs {scale}");
            // The shader uses the actual integer ratio, so the sample
            // positions must be built from output / internal.
            assert!(needs_easu(true, internal, output));
        }
    }

    #[test]
    fn mip_bias_is_negative_log2_of_upscale_ratio() {
        assert_eq!(mip_bias_for_output((1920, 1080), (1920, 1080)), 0.0);
        assert!((mip_bias_for_output((1920, 1080), (960, 540)) + 1.0).abs() < 1e-5);
        assert!((mip_bias_for_output((1920, 1080), (1280, 720)) + 1.5_f32.log2()).abs() < 1e-5);
        let medium = mip_bias_for_output((1920, 1080), internal_size((1920, 1080), true, 1.7));
        assert!((medium + 1.7_f32.log2()).abs() < 0.002);
        assert!(medium < 0.0);
    }

    #[test]
    fn native_scale_is_a_clean_pass_through() {
        let output = (1920, 1080);
        let internal = internal_size(output, false, 1.7);
        assert_eq!(internal, output);
        assert!(!needs_easu(false, internal, output));
        assert!(
            !needs_easu(true, internal, output),
            "scale 1 must not run EASU"
        );
        assert_eq!(mip_bias_for_output(output, internal), 0.0);

        // FSR off and sharpening off: straight copy, no EASU, no RCAS.
        let mut settings = Settings::default();
        settings.fsr = false;
        settings.sharpen = false;
        let params = params_for(output, internal, false, &settings);
        assert_eq!(params.enabled, 0.0);
        assert_eq!(params.sharpness, 0.0);
        assert_eq!(params.input_width, params.output_width);
        assert_eq!(params.input_height, params.output_height);

        // Native resolution with sharpening on keeps RCAS, but never EASU.
        settings.sharpen = true;
        settings.sharpen_amount = 0.4;
        let params = params_for(output, internal, false, &settings);
        assert_eq!(params.enabled, 0.0);
        assert!((params.sharpness - 0.4).abs() < 1e-6);
    }

    #[test]
    fn sharpness_setting_bounds_and_off_switch() {
        let mut settings = Settings::default();
        assert!(settings.sharpen);
        assert!(settings.sharpen_amount > 0.0);
        settings.sharpen_amount = -2.0;
        settings.sanitize();
        assert_eq!(settings.sharpen_amount, 0.0);
        settings.sharpen_amount = 5.0;
        settings.sanitize();
        assert_eq!(settings.sharpen_amount, 1.0);
        settings.sharpen_amount = f32::NAN;
        settings.sanitize();
        assert!((settings.sharpen_amount - crate::settings::SHARPEN_AMOUNT_DEFAULT).abs() < 1e-6);

        settings.sharpen = false;
        assert_eq!(rcas_amount(&settings), 0.0);
        settings.sharpen = true;
        settings.sharpen_amount = 0.65;
        assert!((rcas_amount(&settings) - 0.65).abs() < 1e-6);
    }

    #[test]
    fn sharpen_change_updates_material_params_live() {
        let mut settings = Settings::default();
        let mut params = params_for((1280, 720), (1280, 720), false, &settings);
        assert!((params.sharpness - SHARPEN_AMOUNT_DEFAULT).abs() < 1e-6);
        // A new strength changes the uniform without a new session.
        settings.sharpen_amount = 0.25;
        assert!(sync_sharpen_params(&mut params, &settings));
        assert!((params.sharpness - 0.25).abs() < 1e-6);
        assert!(!sync_sharpen_params(&mut params, &settings));
        // Switching sharpening off sets RCAS to zero.
        settings.sharpen = false;
        assert!(sync_sharpen_params(&mut params, &settings));
        assert_eq!(params.sharpness, 0.0);
    }

    #[test]
    fn taa_jitter_is_eight_sample_halton() {
        let mut unique = 0;
        let mut mean = Vec2::ZERO;
        for (i, p) in TAA_JITTER_8.iter().enumerate() {
            assert!(
                p.x.abs() <= 0.5 && p.y.abs() <= 0.5,
                "jitter {i} out of range"
            );
            assert!(TAA_JITTER_8[i + 1..].iter().all(|q| q.distance(*p) > 1e-4));
            unique += 1;
            mean += *p;
        }
        assert_eq!(unique, 8);
        // Bevy clamps the first sample to the pixel centre; the x offsets
        // still sum to zero and every value stays inside +/-0.5 texels.
        assert!(mean.x.abs() < 1e-4);
        // Halton (2, 3) minus 0.5: first steps are exact.
        assert_eq!(TAA_JITTER_8[0], Vec2::new(0.0, 0.0));
        assert!((TAA_JITTER_8[1].y + 1.0 / 6.0).abs() < 1e-5);
        assert!((TAA_JITTER_8[2].x + 0.25).abs() < 1e-6);
    }

    #[test]
    fn camera_cut_detects_jumps_but_not_smooth_motion() {
        let pos = Vec3::new(10.0, 2.0, 3.0);
        let fwd = Vec3::Z;
        assert!(!camera_cut(pos, pos + Vec3::X * 0.5, fwd, fwd));
        assert!(camera_cut(pos, pos + Vec3::X * 30.0, fwd, fwd));
        assert!(camera_cut(pos, pos, fwd, -fwd));
    }
}
