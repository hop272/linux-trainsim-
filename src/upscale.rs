//! FSR 1 spatial upscaling (EASU + RCAS) and the render-scale camera rig.
//!
//! The 3D camera draws the railway into an off-screen image at a lower
//! resolution. A 2D camera then draws that image full screen with the FSR
//! shader. The HUD is drawn on the 2D camera, so text stays at native window
//! resolution. The FSR switch and the quality presets choose the render
//! scale; when FSR is off the off-screen image is native size and the shader
//! is a plain blit.

use bevy::{
    asset::{AssetPath, RenderAssetUsages, embedded_asset, embedded_path},
    camera::{CameraOutputMode, ClearColorConfig, ImageRenderTarget, RenderTarget},
    image::ImageSampler,
    prelude::*,
    render::render_resource::*,
    sprite_render::{Material2d, Material2dPlugin, MeshMaterial2d},
    ui::IsDefaultUiCamera,
    window::PrimaryWindow,
};

use crate::{
    settings::{Quality, SessionEntity, Settings},
    world::MainCamera,
};

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct FsrParams {
    pub input_width: f32,
    pub input_height: f32,
    pub output_width: f32,
    pub output_height: f32,
    pub sharpness: f32,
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
    mut cameras: Query<(&mut Camera, &mut RenderTarget), With<MainCamera>>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let (output, fsr, scale) = target_size(&settings, window);
    let internal = internal_size(output, fsr, scale);
    let source = images.add(make_target_image(internal.0, internal.1));
    let material = fsr_materials.add(FsrMaterial {
        params: FsrParams {
            input_width: internal.0 as f32,
            input_height: internal.1 as f32,
            output_width: output.0 as f32,
            output_height: output.1 as f32,
            sharpness: match settings.quality {
                Quality::Low => 0.15,
                Quality::Medium => 0.20,
                Quality::High => 0.25,
            },
            enabled: if fsr { 1.0 } else { 0.0 },
            _pad0: 0.0,
            _pad1: 0.0,
        },
        source: source.clone(),
    });

    for (mut camera, mut target) in &mut cameras {
        camera.order = 0;
        *target = RenderTarget::Image(ImageRenderTarget {
            handle: source.clone(),
            scale_factor: 1.0,
        });
        camera.clear_color = ClearColorConfig::Default;
        camera.output_mode = CameraOutputMode::default();
    }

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
    info!(
        "FSR: {} (render scale {:.2}x, internal {}x{}, output {}x{})",
        if fsr { "FSR 1 EASU+RCAS on" } else { "off" },
        if fsr { scale } else { 1.0 },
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
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<FsrMaterial>>,
    mut quads: Query<&mut Transform, With<UpscaleQuad>>,
) {
    let (Some(state), Ok(window)) = (state.as_deref_mut(), windows.single()) else {
        return;
    };
    let output = (
        window.physical_width().max(1),
        window.physical_height().max(1),
    );
    if output == state.output {
        return;
    }
    state.output = output;
    let internal = internal_size(output, state.fsr, state.scale);
    if let Some(mut image) = images.get_mut(&state.source) {
        *image = make_target_image(internal.0, internal.1);
    }
    if let Some(mut material) = materials.get_mut(&state.material) {
        material.params.input_width = internal.0 as f32;
        material.params.input_height = internal.1 as f32;
        material.params.output_width = output.0 as f32;
        material.params.output_height = output.1 as f32;
    }
    if let Ok(mut transform) = quads.get_mut(state.quad) {
        transform.scale = Vec3::new(output.0 as f32, output.1 as f32, 1.0);
    }
    let _ = state.camera;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_size_matches_fsr_scale() {
        assert_eq!(internal_size((1920, 1080), true, 1.5), (1280, 720));
        assert_eq!(internal_size((1920, 1080), true, 2.0), (960, 540));
        assert_eq!(internal_size((1920, 1080), false, 2.0), (1920, 1080));
    }
}
