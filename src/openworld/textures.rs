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
            for c in 0..3 {
                sum[c] += data[i * 4 + c] as u64;
            }
            count += 1;
        }
    }
    let mean = [
        (sum[0] / count.max(1)) as u8,
        (sum[1] / count.max(1)) as u8,
        (sum[2] / count.max(1)) as u8,
    ];
    for _ in 0..passes {
        let prev = data.to_vec();
        let prev_filled = filled.clone();
        let mut next = prev_filled.clone();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if prev_filled[i] {
                    continue;
                }
                let (mut r, mut g, mut b, mut c) = (0u32, 0u32, 0u32, 0u32);
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let j = (ny as u32 * w + nx as u32) as usize;
                    if prev_filled[j] {
                        r += prev[j * 4] as u32;
                        g += prev[j * 4 + 1] as u32;
                        b += prev[j * 4 + 2] as u32;
                        c += 1;
                    }
                }
                if c > 0 {
                    data[i * 4] = (r / c) as u8;
                    data[i * 4 + 1] = (g / c) as u8;
                    data[i * 4 + 2] = (b / c) as u8;
                    next[i] = true;
                }
            }
        }
        filled = next;
    }
    for i in 0..n {
        if data[i * 4 + 3] < 32 && !filled[i] {
            data[i * 4] = mean[0];
            data[i * 4 + 1] = mean[1];
            data[i * 4 + 2] = mean[2];
        }
    }
}

/// Close the tiny gaps between leaf pixels on a foliage card. A card cut from
/// a leaf photo has many one- or two-pixel holes; at a distance the mip chain
/// averages them into sparse alpha, so the bright ground or sky shows through
/// the crown as white speckles. Growing the opaque mask by a pixel or two
/// keeps the leaf clusters and branch gaps while making the card read as one
/// dense crown.
pub fn thicken_alpha_card(data: &mut [u8], w: u32, h: u32, passes: usize) {
    let n = (w * h) as usize;
    if data.len() != n * 4 {
        return;
    }
    let mut filled: Vec<bool> = (0..n).map(|i| data[i * 4 + 3] >= 96).collect();
    for _ in 0..passes {
        let prev = data.to_vec();
        let prev_filled = filled.clone();
        let mut added = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if prev_filled[i] {
                    continue;
                }
                let (mut r, mut g, mut b, mut c) = (0u32, 0u32, 0u32, 0u32);
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let j = (ny as u32 * w + nx as u32) as usize;
                    if prev_filled[j] {
                        r += prev[j * 4] as u32;
                        g += prev[j * 4 + 1] as u32;
                        b += prev[j * 4 + 2] as u32;
                        c += 1;
                    }
                }
                // Three or more leaf neighbours means the pixel sits inside a
                // leaf cluster rather than on a clean card corner.
                if c >= 3 {
                    data[i * 4] = (r / c) as u8;
                    data[i * 4 + 1] = (g / c) as u8;
                    data[i * 4 + 2] = (b / c) as u8;
                    data[i * 4 + 3] = 255;
                    added.push(i);
                }
            }
        }
        for i in added {
            filled[i] = true;
        }
    }
}

/// Build the mip chain in place for every Open World texture once its JPEG or
/// PNG has loaded. Bevy re-uploads the asset when it changes.
pub fn finish_ow_texture_mips(
    textures: Res<OwTextures>,
    mut images: ResMut<Assets<Image>>,
    state: Option<Res<State<crate::settings::AppState>>>,
    mut bled: Local<bool>,
    mut trim_next: Local<bool>,
) {
    // The extraction that takes the CPU image data runs after Update, so trim
    // the allocator on the following frame once the buffers are really free.
    if *trim_next {
        *trim_next = false;
        super::memory::trim_heap();
    }
    // Keep the CPU copy until driving starts. The mip pass during loading can
    // then modify and upload the images exactly as before, and the extra
    // extract-and-drop step does not add to the loading screen's first frame.
    let playing = state.is_some_and(|s| *s.get() == crate::settings::AppState::Playing);
    // Leaf and grass cards always get their colour bled once, with or
    // without mips. The flag stops a second pass in later frames: touching
    // the image again would mark it changed and re-upload it every frame.
    if !*bled {
        let cards = [
            &textures.foliage_broad,
            &textures.foliage_conifer,
            &textures.grass_card,
        ];
        let mut ready = 0;
        for (idx, handle) in cards.iter().enumerate() {
            if let Some(mut image) = images.get_mut(*handle) {
                let (w, h) = (image.width(), image.height());
                if let Some(data) = image.data.as_deref_mut() {
                    if data.len() == (w * h * 4) as usize {
                        bleed_transparent_rgb(data, w, h, 4);
                        // Foliage crowns get denser; grass tufts stay wispy.
                        if idx < 2 {
                            thicken_alpha_card(data, w, h, 2);
                        }
                        ready += 1;
                    }
                }
            }
        }
        if ready == 3 {
            *bled = true;
        }
    }
    if std::env::var_os("OW_NO_MIPS").is_some() {
        return;
    }
    if !*bled {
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
    if playing {
        // The mip chain is complete and loading is over: let the renderer take
        // the CPU pixel buffer with the GPU upload. The material only reads the
        // GPU copy, so keeping 120 MiB of RGBA8 data in the main world buys
        // nothing once driving starts.
        let mut released = false;
        for handle in &textures.all {
            let Some(mut image) = images.get_mut(handle) else {
                continue;
            };
            if image.data.is_some()
                && image.texture_descriptor.mip_level_count > 1
                && image.asset_usage != RenderAssetUsages::RENDER_WORLD
            {
                image.asset_usage = RenderAssetUsages::RENDER_WORLD;
                released = true;
            }
        }
        if released {
            *trim_next = true;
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
    fn thicken_alpha_card_closes_a_one_pixel_gap() {
        // 3x3 card: four opaque leaf pixels around an empty centre.
        let mut data = vec![0u8; 3 * 3 * 4];
        for i in [1usize, 3, 5, 7] {
            data[i * 4..i * 4 + 4].copy_from_slice(&[40, 150, 40, 255]);
        }
        thicken_alpha_card(&mut data, 3, 3, 1);
        assert_eq!(data[4 * 4 + 3], 255, "centre gap becomes leaf");
        assert!(data[4 * 4 + 1] > data[4 * 4], "centre takes leaf green");
        assert_eq!(data[0 * 4 + 3], 0, "corner stays open");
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
