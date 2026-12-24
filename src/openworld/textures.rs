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
    let sw = w as usize;
    let sh = h as usize;
    let row_bytes = sw * 4;
    if w >= 2 && h >= 2 && w % 2 == 0 && h % 2 == 0 {
        for y in 0..nh as usize {
            let r0 = (y * 2) * row_bytes;
            let r1 = r0 + row_bytes;
            let dst_row = y * nw as usize * 4;
            for x in 0..nw as usize {
                let c0 = x * 8;
                let c1 = c0 + 4;
                let p00 = r0 + c0;
                let p10 = r0 + c1;
                let p01 = r1 + c0;
                let p11 = r1 + c1;
                let dst = dst_row + x * 4;
                out[dst] = ((src[p00] as u32
                    + src[p10] as u32
                    + src[p01] as u32
                    + src[p11] as u32
                    + 2)
                    >> 2) as u8;
                out[dst + 1] = ((src[p00 + 1] as u32
                    + src[p10 + 1] as u32
                    + src[p01 + 1] as u32
                    + src[p11 + 1] as u32
                    + 2)
                    >> 2) as u8;
                out[dst + 2] = ((src[p00 + 2] as u32
                    + src[p10 + 2] as u32
                    + src[p01 + 2] as u32
                    + src[p11 + 2] as u32
                    + 2)
                    >> 2) as u8;
                out[dst + 3] = ((src[p00 + 3] as u32
                    + src[p10 + 3] as u32
                    + src[p01 + 3] as u32
                    + src[p11 + 3] as u32
                    + 2)
                    >> 2) as u8;
            }
        }
        return (out, nw, nh);
    }
    let at = |x: u32, y: u32, c: usize| -> u32 {
        let x = x.min(sw as u32 - 1) as usize;
        let y = y.min(sh as u32 - 1) as usize;
        src[(y * sw + x) * 4 + c] as u32
    };
    for y in 0..nh {
        for x in 0..nw {
            let (x0, y0) = (x * 2, y * 2);
            let dst = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                let sum =
                    at(x0, y0, c) + at(x0 + 1, y0, c) + at(x0, y0 + 1, c) + at(x0 + 1, y0 + 1, c);
                out[dst + c] = ((sum + 2) >> 2) as u8;
            }
        }
    }
    (out, nw, nh)
}

/// Append a full mip chain to RGBA8 pixel data.
pub fn build_mip_chain(top: &[u8], w: u32, h: u32) -> (Vec<u8>, u32) {
    // Upper bound for full square/rectangular mip chain is ~4/3 of level 0.
    let mut data = Vec::with_capacity(top.len() + top.len() / 2 + 16);
    data.extend_from_slice(top);
    let (mut cw, mut ch) = (w, h);
    let mut levels = 1;
    let mut prev_start = 0usize;
    let mut prev_len = top.len();
    while cw > 1 || ch > 1 {
        let (next, nw, nh) = downsample_rgba(&data[prev_start..prev_start + prev_len], cw, ch);
        prev_start = data.len();
        prev_len = next.len();
        data.extend_from_slice(&next);
        cw = nw;
        ch = nh;
        levels += 1;
    }
    (data, levels)
}

/// Spread the colour of opaque pixels into the transparent pixels beside
/// them. A leaf or grass card has arbitrary colour under its transparent
/// area; bilinear filtering mixes that colour into the leaf edge and with
/// alpha masking the edge reads as a white or grey fringe. Bleeding the
/// nearest leaf colour outward removes the fringe with or without mipmaps.
pub fn bleed_transparent_rgb(data: &mut [u8], w: u32, h: u32, passes: usize) {
    let n = (w * h) as usize;
    if data.len() != n * 4 {
        return;
    }
    let mut filled: Vec<bool> = (0..n).map(|i| data[i * 4 + 3] >= 32).collect();
    let mut sum = [0u64; 3];
    let mut count = 0u64;
    for i in 0..n {
        if filled[i] {
            let p = i * 4;
            sum[0] += data[p] as u64;
            sum[1] += data[p + 1] as u64;
            sum[2] += data[p + 2] as u64;
            count += 1;
        }
    }
    let mean = [
        (sum[0] / count.max(1)) as u8,
        (sum[1] / count.max(1)) as u8,
        (sum[2] / count.max(1)) as u8,
    ];
    let wi = w as i32;
    let hi = h as i32;
    // Reuse ping-pong buffers across passes instead of cloning each pass.
    let mut prev = data.to_vec();
    let mut next_filled = filled.clone();
    for _ in 0..passes {
        prev.copy_from_slice(data);
        next_filled.copy_from_slice(&filled);
        let mut changed = false;
        for y in 0..hi {
            for x in 0..wi {
                let i = (y * wi + x) as usize;
                if filled[i] {
                    continue;
                }
                let (mut r, mut g, mut b, mut c) = (0u32, 0u32, 0u32, 0u32);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= wi || ny >= hi {
                        continue;
                    }
                    let j = (ny * wi + nx) as usize;
                    if filled[j] {
                        let p = j * 4;
                        r += prev[p] as u32;
                        g += prev[p + 1] as u32;
                        b += prev[p + 2] as u32;
                        c += 1;
                    }
                }
                if c > 0 {
                    let p = i * 4;
                    data[p] = (r / c) as u8;
                    data[p + 1] = (g / c) as u8;
                    data[p + 2] = (b / c) as u8;
                    next_filled[i] = true;
                    changed = true;
                }
            }
        }
        std::mem::swap(&mut filled, &mut next_filled);
        if !changed {
            break;
        }
    }
    for i in 0..n {
        let p = i * 4;
        if data[p + 3] < 32 && !filled[i] {
            data[p] = mean[0];
            data[p + 1] = mean[1];
            data[p + 2] = mean[2];
        }
    }
}

/// Finish mip chains for textures that do not already have mips built by
/// their loader (the three PNG foliage cards) and bleed transparent edges
/// once. JPEG textures already build their mip chains on Bevy's background
/// asset-loader threads in `JpegLoader`, avoiding a main-thread hitch.
pub fn finish_ow_texture_mips(
    textures: Res<OwTextures>,
    mut images: ResMut<Assets<Image>>,
    mut cards_done: Local<u8>,
    mut all_done: Local<bool>,
) {
    if *all_done {
        return;
    }
    let build_mips = std::env::var_os("OW_NO_MIPS").is_none();
    let cards = [
        &textures.foliage_broad,
        &textures.foliage_conifer,
        &textures.grass_card,
    ];
    // Bleed and mip at most one PNG card per frame so startup never stalls.
    if *cards_done != 0b111 {
        for (bit, handle) in cards.iter().enumerate() {
            let mask = 1u8 << bit;
            if (*cards_done & mask) != 0 {
                continue;
            }
            if let Some(mut image) = images.get_mut(*handle) {
                let (w, h) = (image.width(), image.height());
                let needs_mip = build_mips && image.texture_descriptor.mip_level_count == 1 && w >= 2 && h >= 2;
                let ready = image
                    .data
                    .as_deref()
                    .is_some_and(|d| d.len() == (w * h * 4) as usize);
                if ready {
                    if let Some(data) = image.data.as_deref_mut() {
                        bleed_transparent_rgb(data, w, h, 4);
                    }
                    if needs_mip {
                        if let Some(data) = image.data.as_deref() {
                            let (chain, levels) = build_mip_chain(data, w, h);
                            image.data = Some(chain);
                            image.texture_descriptor.mip_level_count = levels;
                            if let ImageSampler::Descriptor(d) = &mut image.sampler {
                                d.mipmap_filter = ImageFilterMode::Linear;
                            }
                        }
                    }
                    *cards_done |= mask;
                    return;
                }
            }
        }
        return;
    }
    if !build_mips {
        *all_done = true;
        return;
    }
    // Check whether any non-card texture still needs mips (e.g. if a loader
    // skipped them). Normally all 57 JPEGs already arrive with full mips.
    let mut pending = false;
    for handle in &textures.all {
        let Some(image) = images.get(handle) else {
            pending = true;
            continue;
        };
        if image.texture_descriptor.mip_level_count != 1 {
            continue;
        }
        let (w, h) = (image.width(), image.height());
        if w < 2 || h < 2 {
            continue;
        }
        if let Some(mut image) = images.get_mut(handle) {
            if let Some(data) = image.data.as_deref() {
                if data.len() == (w * h * 4) as usize {
                    let (chain, levels) = build_mip_chain(data, w, h);
                    image.data = Some(chain);
                    image.texture_descriptor.mip_level_count = levels;
                    if let ImageSampler::Descriptor(d) = &mut image.sampler {
                        d.mipmap_filter = ImageFilterMode::Linear;
                    }
                }
            }
        }
    }
    if !pending {
        *all_done = true;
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
    fn bleed_fills_transparent_pixels_and_keeps_alpha() {
        // 4x1 strip: two opaque green pixels, two transparent white ones.
        let mut data = vec![
            40, 160, 40, 255, 40, 160, 40, 255, 255, 255, 255, 0, 255, 255, 255, 0,
        ];
        bleed_transparent_rgb(&mut data, 4, 1, 4);
        for i in 0..4 {
            assert!(data[i * 4 + 1] > data[i * 4], "pixel {i} is green");
            assert_eq!(data[i * 4 + 3], if i < 2 { 255 } else { 0 });
        }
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
        let raw = rgba.into_raw();
        let format = if settings.is_srgb {
            TextureFormat::Rgba8UnormSrgb
        } else {
            TextureFormat::Rgba8Unorm
        };
        let build_mips = std::env::var_os("OW_NO_MIPS").is_none() && w >= 2 && h >= 2;
        let mut image = Image::new(
            Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            raw,
            format,
            settings.asset_usage,
        );
        if build_mips {
            if let Some(top) = image.data.as_deref() {
                let (chain, levels) = build_mip_chain(top, w, h);
                image.data = Some(chain);
                image.texture_descriptor.mip_level_count = levels;
            }
        }
        image.sampler = settings.sampler.clone();
        Ok(image)
    }

    fn extensions(&self) -> &[&str] {
        &["jpg", "jpeg"]
    }
}
