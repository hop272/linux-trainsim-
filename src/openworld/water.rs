//! Open World water and glass material.
//!
//! The first version shades water in the fragment stage: two scrolling ripple
//! normals perturb the surface, Fresnel mixes a deep-water colour with a sky
//! reflection, and the sun adds a sharp glint. The ray-traced reflection and
//! refraction pass (see `rt.rs`) feeds the same material through the
//! `reflection_map` texture when it is available; when it is not, the shader
//! falls back to the analytic sky reflection below.

use bevy::asset::Asset;
use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, ShaderType, TextureDimension, TextureFormat,
};
use bevy::shader::ShaderRef;

pub type OwWaterMaterial = ExtendedMaterial<StandardMaterial, OwWaterExt>;

/// Water or glass shading parameters.
///
/// `params.x` = ripple tiling per metre, `params.y` = ripple speed,
/// `params.z` = ripple strength, `params.w` = minimum reflectance (F0).
/// `look.x` = clarity (0 dark mirror, 1 clear), `look.y` = ray-traced
/// reflection/refraction on (0/1), `look.z` = sun glow strength,
/// `look.w` = micro roughness for the sky reflection blur.
/// `rt.x` = atlas columns, `rt.y` = atlas rows, `rt.z` = tiles in use,
/// `rt.w` = texel size in the atlas.
/// `tint` is the deep water colour (linear-ish sRGB values), `sky` holds
/// the horizon colour rgb and the zenith blend factor in w.
#[derive(Clone, Copy, Debug, Reflect, ShaderType)]
pub struct WaterParams {
    pub params: Vec4,
    pub look: Vec4,
    pub rt: Vec4,
    pub tint: Vec4,
    pub sky_horizon: Vec4,
    pub sky_zenith: Vec4,
    pub sun_dir: Vec4,
    pub sun_colour: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct OwWaterExt {
    #[uniform(100)]
    pub water: WaterParams,
    #[texture(101)]
    #[sampler(102)]
    pub normal_map: Handle<Image>,
    /// Ray-traced reflection/refraction atlas (Rgba16Float). Holds a 1x1
    /// placeholder when ray tracing is off; `look.y` then selects the
    /// analytic fallback.
    #[texture(103)]
    #[sampler(104)]
    pub reflection_map: Handle<Image>,
    /// Ray-traced refraction atlas: rgb = radiance under the surface,
    /// a = depth / 32 m.
    #[texture(105)]
    #[sampler(106)]
    pub refraction_map: Handle<Image>,
}

impl MaterialExtension for OwWaterExt {
    fn fragment_shader() -> ShaderRef {
        "shaders/ow_water.wesl".into()
    }
}

pub fn default_water_params() -> WaterParams {
    WaterParams {
        // Calm water at rest: long, slow ripples, a gentle slope, F0 ~ 0.02.
        params: Vec4::new(0.22, 0.22, 0.45, 0.02),
        // Clarity, RT on, sun glow, micro roughness.
        look: Vec4::new(0.55, 1.0, 1.1, 0.045),
        // Atlas tile grid (cols, rows, tiles, texel size).
        rt: Vec4::new(16.0, 16.0, 256.0, 1.0 / 1024.0),
        // Deep water colour (linear) and absorption strength in w.
        // A quiet dark teal; the sky reflection carries the surface colour.
        tint: Vec4::new(0.040, 0.110, 0.135, 1.0),
        sky_horizon: Vec4::new(0.62, 0.72, 0.82, 0.5),
        sky_zenith: Vec4::new(0.16, 0.34, 0.66, 1.0),
        sun_dir: Vec4::new(0.0, 1.0, 0.0, 0.0),
        sun_colour: Vec4::new(1.0, 0.95, 0.86, 1.0),
    }
}

pub fn make_water_material(
    normal_map: Handle<Image>,
    reflection_map: Handle<Image>,
    refraction_map: Handle<Image>,
) -> OwWaterMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            // Same two-sided pipeline as glass. A flat water sheet is only
            // seen from above, but the opaque pass then never drops it on
            // a winding or culling rule.
            cull_mode: None,
            double_sided: true,
            ..default()
        },
        extension: OwWaterExt {
            water: default_water_params(),
            normal_map,
            reflection_map,
            refraction_map,
        },
    }
}

/// Glass parameters: a flat, clear pane with a high Fresnel term. The same
/// material samples the ray-traced atlases as water (`tint.w` = 0 turns off
/// water absorption, `params.z` = 0 turns off ripples).
pub fn glass_params() -> WaterParams {
    WaterParams {
        params: Vec4::new(0.30, 0.0, 0.0, 0.045),
        look: Vec4::new(1.0, 1.0, 0.6, 0.04),
        rt: Vec4::new(16.0, 16.0, 256.0, 1.0 / 1024.0),
        tint: Vec4::new(0.03, 0.045, 0.055, 0.0),
        sky_horizon: Vec4::new(0.62, 0.72, 0.82, 0.5),
        sky_zenith: Vec4::new(0.16, 0.34, 0.66, 1.0),
        sun_dir: Vec4::new(0.0, 1.0, 0.0, 0.0),
        sun_colour: Vec4::new(1.0, 0.95, 0.86, 1.0),
    }
}

pub fn make_glass_material(
    normal_map: Handle<Image>,
    reflection_map: Handle<Image>,
    refraction_map: Handle<Image>,
) -> OwWaterMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            cull_mode: None,
            double_sided: true,
            ..default()
        },
        extension: OwWaterExt {
            water: glass_params(),
            normal_map,
            reflection_map,
            refraction_map,
        },
    }
}

pub fn make_water_normal_image() -> Image {
    let n = 256u32;
    let mut data = vec![0u8; (n * n * 4) as usize];
    let tau = std::f32::consts::TAU;
    let h = |x: f32, y: f32| -> f32 {
        let u = x / n as f32 * tau;
        let v = y / n as f32 * tau;
        0.50 * (u * 3.0 + v * 1.0).sin()
            + 0.30 * (u * 1.0 - v * 4.0 + 1.1).sin()
            + 0.22 * (u * 5.0 + v * 2.0 + 0.4).sin()
            + 0.16 * (u * 2.0 + v * 7.0 + 2.3).sin()
            + 0.10 * (u * 9.0 - v * 6.0 + 0.7).sin()
    };
    let strength = 2.2f32;
    for y in 0..n {
        for x in 0..n {
            let dx = h((x + 1) as f32, y as f32) - h(x as f32 - 1.0, y as f32);
            let dy = h(x as f32, (y + 1) as f32) - h(x as f32, y as f32 - 1.0);
            let nx = -dx * strength * 0.25;
            let ny = -dy * strength * 0.25;
            let nz = 1.0f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            let i = ((y * n + x) * 4) as usize;
            data[i] = (((nx / len) * 0.5 + 0.5) * 255.0) as u8;
            data[i + 1] = (((ny / len) * 0.5 + 0.5) * 255.0) as u8;
            data[i + 2] = (((nz / len) * 0.5 + 0.5) * 255.0) as u8;
            data[i + 3] = 255;
        }
    }
    let mut sampler = ImageSamplerDescriptor::linear();
    sampler.address_mode_u = ImageAddressMode::Repeat;
    sampler.address_mode_v = ImageAddressMode::Repeat;
    sampler.address_mode_w = ImageAddressMode::Repeat;
    sampler.mag_filter = ImageFilterMode::Linear;
    sampler.min_filter = ImageFilterMode::Linear;
    sampler.mipmap_filter = ImageFilterMode::Linear;
    sampler.anisotropy_clamp = 8;
    let mut image = Image::new(
        Extent3d {
            width: n,
            height: n,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

/// 1x1 placeholder for the ray-traced atlas (unused while `look.y == 0`).
pub fn placeholder_rt_image() -> Image {
    Image::new(
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        vec![0u8; 4],
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resting_water_defaults_are_calm_and_reflective() {
        let p = default_water_params();
        // Slow, gentle ripples, low micro roughness and a clear Fresnel term:
        // the sky reflection, not a flat tint, gives the surface its colour.
        assert!(p.params.y <= 0.3, "ripple speed {}", p.params.y);
        assert!(p.params.z <= 0.5, "ripple strength {}", p.params.z);
        assert!(p.look.w <= 0.06, "micro roughness {}", p.look.w);
        assert!((p.params.w - 0.02).abs() < 1e-4, "water F0 {}", p.params.w);
        assert!(p.tint.z > p.tint.x, "water body stays blue-green");
    }
}
