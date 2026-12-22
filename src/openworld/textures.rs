//! Curated PBR texture set for the Open World photoreal renderer.
//!
//! Each set is a 512 px VasTexture (CC0) albedo, normal and roughness map
//! under `assets/openworld/textures/`. The files hold only the top level; the
//! mip chain is built once in `finish_ow_texture_mips` and the sampler uses
//! anisotropy so the ground and ballast stay sharp at a grazing angle from
//! the cab.

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, RenderAssetUsages};
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor,
};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use std::collections::HashMap;

/// Every committed PBR set (name = file prefix).
pub const OW_TEXTURE_SETS: [&str; 19] = [
    "grass", "meadow", "forest", "soil", "dirt", "ballast", "gravel", "rock", "asphalt",
    "concrete", "slate", "rooftile", "brick", "stone", "render", "metal", "rust", "wood", "bark",
];

/// Albedo, normal and roughness handles of one texture set.
#[derive(Clone, Debug)]
pub struct TexSet {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
    pub rough: Handle<Image>,
}

/// All Open World texture handles. Loaded once per app run.
#[derive(Resource, Default, Clone)]
pub struct OwTextures {
    pub sets: HashMap<&'static str, TexSet>,
    /// Alpha cards cut from the VasTexture foliage and grass photos.
    pub foliage_broad: Handle<Image>,
    pub foliage_conifer: Handle<Image>,
    pub grass_card: Handle<Image>,
    /// Our own tileable ripple normal map for water and glass.
    pub water_normal: Handle<Image>,
    /// Every texture that needs a mip chain and anisotropic sampling.
    pub all: Vec<Handle<Image>>,
}

impl OwTextures {
    pub fn load(asset_server: &AssetServer, water_normal: Handle<Image>) -> Self {
        let mut out = OwTextures::default();
        let mut all = Vec::new();
        for name in OW_TEXTURE_SETS {
            let albedo = load_tex(
                asset_server,
                &format!("openworld/textures/{name}_albedo.jpg"),
                true,
            );
            let normal = load_tex(
                asset_server,
                &format!("openworld/textures/{name}_normal.jpg"),
                false,
            );
            let rough = load_tex(
                asset_server,
                &format!("openworld/textures/{name}_rough.jpg"),
                false,
            );
            all.extend([albedo.clone(), normal.clone(), rough.clone()]);
            out.sets.insert(
                name,
                TexSet {
                    albedo,
                    normal,
                    rough,
                },
            );
        }
        out.foliage_broad = load_tex(asset_server, "openworld/textures/foliage_broad.png", true);
        out.foliage_conifer =
            load_tex(asset_server, "openworld/textures/foliage_conifer.png", true);
        out.grass_card = load_tex(asset_server, "openworld/textures/grass_card.png", true);
        all.extend([
            out.foliage_broad.clone(),
            out.foliage_conifer.clone(),
            out.grass_card.clone(),
        ]);
        out.all = all;
        out.water_normal = water_normal;
        out
    }

    pub fn set(&self, name: &str) -> Option<&TexSet> {
        self.sets.get(name)
    }
}

/// Anisotropic, repeat-wrapped linear sampler for world textures.
pub fn ow_sampler(repeat: bool) -> ImageSamplerDescriptor {
    let mut sampler = ImageSamplerDescriptor::linear();
    sampler.address_mode_u = if repeat {
        ImageAddressMode::Repeat
    } else {
        ImageAddressMode::ClampToEdge
    };
    sampler.address_mode_v = sampler.address_mode_u;
    sampler.address_mode_w = sampler.address_mode_u;
    sampler.mag_filter = ImageFilterMode::Linear;
    sampler.min_filter = ImageFilterMode::Linear;
    sampler.mipmap_filter = ImageFilterMode::Linear;
    sampler.anisotropy_clamp = std::env::var("OW_ANISO")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(16)
        .clamp(1, 16);
    sampler
}

fn load_tex(asset_server: &AssetServer, path: &str, srgb: bool) -> Handle<Image> {
    let clamp = path.contains("foliage") || path.contains("grass_card");
    let asset_path: bevy::asset::AssetPath<'static> = path.to_string().into();
    let settings = move |s: &mut ImageLoaderSettings| {
        s.is_srgb = srgb;
        s.asset_usage = RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD;
        s.sampler = ImageSampler::Descriptor(ow_sampler(!clamp));
    };
    asset_server
        .load_builder()
        .with_settings::<ImageLoaderSettings>(settings)
        .load(asset_path)
}

/// Number of mip levels for a square power-of-two texture.
pub fn mip_levels_for(size: u32) -> u32 {
    let mut levels = 1;
    let mut s = size;
    while s > 1 {
        s /= 2;
        levels += 1;
    }
    levels
}

/// Box-filter downsample of one RGBA8 level. Rows are tightly packed.
pub fn downsample_rgba(src: &[u8], w: u32, h: u32) -> (Vec<u8>, u32, u32) {
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    let at = |x: u32, y: u32, c: usize| -> u32 {
        let x = x.min(w - 1);
        let y = y.min(h - 1);
        src[((y * w + x) * 4) as usize + c] as u32
    };
    for y in 0..nh {
        for x in 0..nw {
            let (x0, y0) = (x * 2, y * 2);
            for c in 0..4 {
                let sum =
                    at(x0, y0, c) + at(x0 + 1, y0, c) + at(x0, y0 + 1, c) + at(x0 + 1, y0 + 1, c);
                out[((y * nw + x) * 4) as usize + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    (out, nw, nh)
}

/// Append a full mip chain to RGBA8 pixel data.
pub fn build_mip_chain(top: &[u8], w: u32, h: u32) -> (Vec<u8>, u32) {
    let mut data = top.to_vec();
    let (mut cw, mut ch) = (w, h);
    let mut levels = 1;
    let mut level = top.to_vec();
    while cw > 1 || ch > 1 {
        let (next, nw, nh) = downsample_rgba(&level, cw, ch);
        data.extend_from_slice(&next);
        level = next;
        cw = nw;
        ch = nh;
        levels += 1;
    }
    (data, levels)
}

/// Build the mip chain in place for every Open World texture once its JPEG or
/// PNG has loaded. Bevy re-uploads the asset when it changes.
pub fn finish_ow_texture_mips(textures: Res<OwTextures>, mut images: ResMut<Assets<Image>>) {
    if std::env::var_os("OW_NO_MIPS").is_some() {
        return;
    }
    for handle in &textures.all {
        let Some(mut image) = images.get_mut(handle) else {
            continue;
        };
        if image.texture_descriptor.mip_level_count != 1 {
            continue;
        }
        let (w, h) = (image.width(), image.height());
        if w < 2 || h < 2 {
            continue;
        }
        let Some(data) = image.data.as_deref() else {
            continue;
        };
        if data.len() != (w * h * 4) as usize {
            continue;
        }
        let (chain, levels) = build_mip_chain(data, w, h);
        image.data = Some(chain);
        image.texture_descriptor.mip_level_count = levels;
        if let ImageSampler::Descriptor(d) = &mut image.sampler {
            d.mipmap_filter = ImageFilterMode::Linear;
            d.anisotropy_clamp = 16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_chain_halves_to_one_pixel() {
        for size in [2u32, 8, 64, 512] {
            let top = vec![200u8; (size * size * 4) as usize];
            let (data, levels) = build_mip_chain(&top, size, size);
            assert_eq!(levels, mip_levels_for(size));
            let expected: u32 = (1..=levels)
                .map(|l| {
                    let s = (size >> (l - 1)).max(1);
                    s * s * 4
                })
                .sum();
            assert_eq!(data.len() as u32, expected);
            assert!(
                data.iter().all(|&b| b == 200),
                "box filter keeps flat colour"
            );
        }
    }

    #[test]
    fn every_committed_texture_file_exists() {
        let dir = crate::openworld::asset_file("openworld/textures").expect("texture folder");
        for name in OW_TEXTURE_SETS {
            for map in ["albedo", "normal", "rough"] {
                let path = dir.join(format!("{name}_{map}.jpg"));
                assert!(path.is_file(), "missing {}", path.display());
            }
        }
        for card in ["foliage_broad.png", "foliage_conifer.png", "grass_card.png"] {
            assert!(dir.join(card).is_file(), "missing {card}");
        }
        assert_eq!(OW_TEXTURE_SETS.len(), 19);
    }

    #[test]
    fn sampler_is_anisotropic_and_linear() {
        let s = ow_sampler(true);
        assert_eq!(s.anisotropy_clamp, 16);
        assert_eq!(s.address_mode_u, ImageAddressMode::Repeat);
        let c = ow_sampler(false);
        assert_eq!(c.address_mode_u, ImageAddressMode::ClampToEdge);
    }
}

/// JPEG image loader for the VasTexture set. Bevy's own image loader has no
/// JPEG support (no `jpg` feature in 0.20), so the Open World textures use
/// this small loader and the same `ImageLoaderSettings` as the PNG cards.
#[derive(Default, TypePath)]
pub struct JpegLoader;

impl AssetLoader for JpegLoader {
    type Asset = Image;
    type Settings = ImageLoaderSettings;
    type Error = std::io::Error;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        settings: &ImageLoaderSettings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Image, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        let rgba = decoded.to_rgba8();
        let (w, h) = rgba.dimensions();
        let format = if settings.is_srgb {
            TextureFormat::Rgba8UnormSrgb
        } else {
            TextureFormat::Rgba8Unorm
        };
        let mut image = Image::new(
            Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            rgba.into_raw(),
            format,
            settings.asset_usage,
        );
        image.sampler = settings.sampler.clone();
        Ok(image)
    }

    fn extensions(&self) -> &[&str] {
        &["jpg", "jpeg"]
    }
}
