//! Texture helpers: mip chain generation and anisotropic repeat samplers.
//!
//! Route and procedural textures are plain RGBA8 images. Bevy uploads only
//! the mip levels that are in the image data, so this module builds the
//! box-filtered mip chain in code and sets a linear sampler with anisotropic
//! filtering. This stops ground, ballast and rolling-stock textures from
//! shimmering in the distance.

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

/// Down-sample RGBA8 pixels with a 2x2 box filter.
fn halve(w: u32, h: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let sx = (x * 2 + dx).min(w - 1);
                    let sy = (y * 2 + dy).min(h - 1);
                    let i = ((sy * w + sx) * 4) as usize;
                    if i + 3 < src.len() {
                        for c in 0..4 {
                            sum[c] += src[i + c] as u32;
                        }
                        count += 1;
                    }
                }
            }
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (sum[c] / count.max(1)) as u8;
            }
        }
    }
    (nw, nh, out)
}

/// Down-sample RGBA8 pixels with a 2x2 box filter (one mip step).
pub fn downsample_half(w: u32, h: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    halve(w, h, src)
}

/// Return the RGBA8 mip chain (level 0 first) and the number of levels.
pub fn mip_chain(w: u32, h: u32, pixels: &[u8]) -> (Vec<u8>, u32) {
    let mut data = pixels.to_vec();
    let mut cw = w.max(1);
    let mut ch = h.max(1);
    let mut levels = 1u32;
    loop {
        if cw == 1 && ch == 1 {
            break;
        }
        let (nw, nh, next) = halve(cw, ch, &data[data.len() - (cw * ch * 4) as usize..]);
        data.extend_from_slice(&next);
        cw = nw;
        ch = nh;
        levels += 1;
        if levels >= 16 {
            break;
        }
    }
    (data, levels)
}

/// Build an sRGB or linear RGBA8 image with a full mip chain and an
/// anisotropic sampler. `repeat` selects wrapping (ground/track) or clamping.
pub fn mip_image(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    srgb: bool,
    aniso: u16,
    repeat: bool,
) -> Image {
    let (data, levels) = mip_chain(width, height, &pixels);
    let mut image = Image::new(
        Extent3d {
            width,
            height,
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
    );
    // `Image::new` checks the data against level 0 only. Add the rest of the
    // mip chain after the size check so debug builds do not panic.
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    let mut sampler = ImageSamplerDescriptor::linear();
    if aniso > 1 {
        sampler.set_anisotropic_filter(aniso);
    }
    if repeat {
        sampler.set_address_mode(ImageAddressMode::Repeat);
    } else {
        sampler.set_address_mode(ImageAddressMode::ClampToEdge);
    }
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

/// Anisotropic level for a quality preset (0 = plain bilinear).
pub fn aniso_for(quality: crate::settings::Quality) -> u16 {
    match quality {
        crate::settings::Quality::Low => 1,
        crate::settings::Quality::Medium => 6,
        crate::settings::Quality::High => 16,
    }
}
