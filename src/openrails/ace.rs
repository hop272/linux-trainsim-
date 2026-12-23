// --- CC0 PPM textures -------------------------------------------------------

/// Read a binary PPM (P6) image into RGBA8 pixels and its width and height.
pub fn parse_ppm(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut pos = 0usize;
    let mut tokens: Vec<String> = Vec::new();
    while tokens.len() < 4 && pos < bytes.len() {
        // Skip white space and comments.
        while pos < bytes.len() && (bytes[pos].is_ascii_whitespace() || bytes[pos] == b'#') {
            if bytes[pos] == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            } else {
                pos += 1;
            }
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            break;
        }
        tokens.push(String::from_utf8_lossy(&bytes[start..pos]).into_owned());
    }
    if tokens.len() < 4 || tokens[0] != "P6" || tokens[3] != "255" {
        return None;
    }
    let width: u32 = tokens[1].parse().ok()?;
    let height: u32 = tokens[2].parse().ok()?;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    // One white space character separates the header from the raw pixels.
    pos += 1;
    let count = (width as usize) * (height as usize);
    if bytes.len() < pos + count * 3 {
        return None;
    }
    let mut pixels = Vec::with_capacity(count * 4);
    for i in 0..count {
        let base = pos + i * 3;
        pixels.extend_from_slice(&[bytes[base], bytes[base + 1], bytes[base + 2], 255]);
    }
    Some((width, height, pixels))
}

// --- DDS and ACE textures ---------------------------------------------------

fn rgb565(value: u16) -> [u8; 3] {
    let r = ((value >> 11) & 0x1F) as u32;
    let g = ((value >> 5) & 0x3F) as u32;
    let b = (value & 0x1F) as u32;
    [
        ((r << 3) | (r >> 2)) as u8,
        ((g << 2) | (g >> 4)) as u8,
        ((b << 3) | (b >> 2)) as u8,
    ]
}

/// Colour palette (4 colours) of a DXT colour block. With `opaque`, colour 3
/// is the second colour instead of transparent black (DXT3 / DXT5).
fn dxt_palette(block: &[u8], opaque: bool) -> ([[u8; 3]; 4], [bool; 4]) {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let a = rgb565(c0);
    let b = rgb565(c1);
    let mix = |x: [u8; 3], y: [u8; 3], t: u32| -> [u8; 3] {
        [
            ((x[0] as u32 * (4 - t) + y[0] as u32 * t + 2) / 4) as u8,
            ((x[1] as u32 * (4 - t) + y[1] as u32 * t + 2) / 4) as u8,
            ((x[2] as u32 * (4 - t) + y[2] as u32 * t + 2) / 4) as u8,
        ]
    };
    let mut palette = [[0u8; 3]; 4];
    let mut alpha = [true; 4];
    palette[0] = a;
    palette[1] = b;
    if opaque || c0 > c1 {
        palette[2] = mix(a, b, 1);
        palette[3] = mix(a, b, 3);
    } else {
        palette[2] = mix(a, b, 1);
        palette[3] = [0, 0, 0];
        alpha[3] = false;
    }
    (palette, alpha)
}

fn write_dxt_block(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    bx: usize,
    by: usize,
    palette: &[[u8; 3]; 4],
    alpha: &[bool; 4],
    block_alpha: Option<[u8; 16]>,
    colour_bits: u32,
) {
    for row in 0..4 {
        for col in 0..4 {
            let index = (colour_bits >> (2 * (row * 4 + col))) & 3;
            let x = bx * 4 + col;
            let y = by * 4 + row;
            if x >= width || y >= height {
                continue;
            }
            let at = (y * width + x) * 4;
            let c = palette[index as usize];
            let a = match &block_alpha {
                Some(values) => values[row * 4 + col],
                None if alpha[index as usize] => 255,
                None => 0,
            };
            pixels[at] = c[0];
            pixels[at + 1] = c[1];
            pixels[at + 2] = c[2];
            pixels[at + 3] = a;
        }
    }
}

fn decode_dxt(data: &[u8], width: u32, height: u32, kind: u32) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let block_bytes = match kind {
        1 => 8,
        3 | 5 => 16,
        _ => return None,
    };
    let blocks_x = w.div_ceil(4);
    let blocks_y = h.div_ceil(4);
    if data.len() < blocks_x * blocks_y * block_bytes {
        return None;
    }
    let mut pixels = vec![0u8; w * h * 4];
    let mut offset = 0usize;
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[offset..offset + block_bytes];
            offset += block_bytes;
            let (alpha_bytes, colour) = match kind {
                1 => (None, block),
                3 => {
                    // DXT3: 64 bits of explicit 4-bit alpha, then the colour block.
                    let mut values = [0u8; 16];
                    for i in 0..16 {
                        let nibble = if i % 2 == 0 {
                            block[i / 2] & 0x0F
                        } else {
                            block[i / 2] >> 4
                        };
                        values[i] = nibble * 17;
                    }
                    (Some(values), &block[8..16])
                }
                _ => {
                    // DXT5: 2 alpha endpoints, 16 3-bit alpha indexes, colour block.
                    let a0 = block[0] as u32;
                    let a1 = block[1] as u32;
                    let mut table = [0u32; 8];
                    table[0] = a0;
                    table[1] = a1;
                    if a0 > a1 {
                        for i in 1..=6 {
                            table[i + 1] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
                        }
                    } else {
                        for i in 1..=4 {
                            table[i + 1] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
                        }
                        table[6] = 0;
                        table[7] = 255;
                    }
                    let mut bits = 0u64;
                    for i in 0..6 {
                        bits |= (block[2 + i] as u64) << (8 * i);
                    }
                    let mut values = [0u8; 16];
                    for i in 0..16 {
                        values[i] = table[((bits >> (3 * i)) & 7) as usize] as u8;
                    }
                    (Some(values), &block[8..16])
                }
            };
            let (palette, alpha) = dxt_palette(colour, kind != 1);
            let colour_bits = if kind == 1 {
                u32::from_le_bytes([block[4], block[5], block[6], block[7]])
            } else {
                u32::from_le_bytes([colour[4], colour[5], colour[6], colour[7]])
            };
            write_dxt_block(
                &mut pixels,
                w,
                h,
                bx,
                by,
                &palette,
                &alpha,
                alpha_bytes,
                colour_bits,
            );
        }
    }
    Some(pixels)
}

/// Read a simple DDS file: DXT1, DXT3 or DXT5 (one mip level), or 32-bit
/// uncompressed BGRA/RGBA with 8-bit channel masks.
pub fn parse_dds(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err("not a DDS file".to_string());
    }
    let u32_at = |offset: usize| -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    let height = u32_at(12);
    let width = u32_at(16);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("size {width}x{height} is out of range"));
    }
    let fourcc = &bytes[84..88];
    let data = &bytes[128..];
    match fourcc {
        b"DXT1" => decode_dxt(data, width, height, 1)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT1 data is too short".to_string()),
        b"DXT3" => decode_dxt(data, width, height, 3)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT3 data is too short".to_string()),
        b"DXT5" => decode_dxt(data, width, height, 5)
            .map(|pixels| (width, height, pixels))
            .ok_or_else(|| "DXT5 data is too short".to_string()),
        _ => {
            let bit_count = u32_at(88);
            let masks = [u32_at(92), u32_at(96), u32_at(100), u32_at(104)];
            if bit_count != 32 || fourcc != b"\0\0\0\0" {
                return Err(format!(
                    "pixel format {:?} / {bit_count}-bit is not supported (DXT1, DXT3, DXT5 or 32-bit BGRA only)",
                    String::from_utf8_lossy(fourcc)
                ));
            }
            let shift = |mask: u32| -> Result<(u32, u32), String> {
                if mask == 0 {
                    return Ok((0, 0));
                }
                let low = mask.trailing_zeros();
                let bits = (mask >> low).count_ones();
                if bits == 0 || bits > 8 || (mask >> low) != ((1u32 << bits) - 1) {
                    return Err("channel mask is not a simple 8-bit field".to_string());
                }
                Ok((low, bits))
            };
            let fields = [
                shift(masks[0])?,
                shift(masks[1])?,
                shift(masks[2])?,
                shift(masks[3])?,
            ];
            let count = (width * height) as usize;
            if data.len() < count * 4 {
                return Err("pixel data is too short".to_string());
            }
            let mut pixels = Vec::with_capacity(count * 4);
            for i in 0..count {
                let texel = u32::from_le_bytes([
                    data[i * 4],
                    data[i * 4 + 1],
                    data[i * 4 + 2],
                    data[i * 4 + 3],
                ]);
                let mut out = [255u8; 4];
                for (channel, (low, bits)) in fields.iter().enumerate() {
                    if *bits == 8 {
                        out[channel] = ((texel >> low) & 0xFF) as u8;
                    } else if *bits == 2 || *bits == 1 {
                        // MSSSTS/DDS luminance+alpha style: treat as grey + alpha.
                        out[channel] = if channel == 3 { 255 } else { 220 };
                    }
                }
                pixels.extend_from_slice(&out);
            }
            Ok((width, height, pixels))
        }
    }
}

/// Decode one 16-bit colour format used by ACE raw textures.
fn decode_16bit(data: &[u8], width: u32, height: u32, format: u32) -> Result<Vec<u8>, String> {
    let count = (width as usize) * (height as usize);
    if data.len() < count * 2 {
        return Err(format!(
            "ACE 16-bit pixel data is too short ({}, need {})",
            data.len(),
            count * 2
        ));
    }
    let mut pixels = Vec::with_capacity(count * 4);
    for i in 0..count {
        let value = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
        let (r, g, b, a) = match format {
            // Bgr565: bits 0-4 B, 5-10 G, 11-15 R.
            0x0E => {
                let r = ((value >> 11) & 0x1F) as u32;
                let g = ((value >> 5) & 0x3F) as u32;
                let b = (value & 0x1F) as u32;
                (
                    ((r << 3) | (r >> 2)) as u8,
                    ((g << 2) | (g >> 4)) as u8,
                    ((b << 3) | (b >> 2)) as u8,
                    255,
                )
            }
            // Bgra5551: bits 0-4 B, 5-9 G, 10-14 R, 15 A.
            0x10 => {
                let r = ((value >> 10) & 0x1F) as u32;
                let g = ((value >> 5) & 0x1F) as u32;
                let b = (value & 0x1F) as u32;
                (
                    ((r << 3) | (r >> 2)) as u8,
                    ((g << 3) | (g >> 2)) as u8,
                    ((b << 3) | (b >> 2)) as u8,
                    if value & 0x8000 != 0 { 255 } else { 0 },
                )
            }
            // Bgra4444: 4 bits each, B in the low nibble.
            0x11 => {
                let b = ((value & 0x0F) as u8) * 17;
                let g = (((value >> 4) & 0x0F) as u8) * 17;
                let r = (((value >> 8) & 0x0F) as u8) * 17;
                let a = (((value >> 12) & 0x0F) as u8) * 17;
                (r, g, b, a)
            }
            _ => {
                return Err(format!(
                    "ACE 16-bit surface format 0x{format:02X} is not supported"
                ));
            }
        };
        pixels.extend_from_slice(&[r, g, b, a]);
    }
    Ok(pixels)
}

/// Read an ACE texture following the Open Rails `AceFile.cs` layout:
/// - `SIMISA@F` compressed wrapper or `SIMISA@@` plain wrapper (a raw body
///   without a wrapper is accepted too),
/// - header signature 1, options, width, height, surface format, channel
///   count, 128 bytes of extra data, then one 9-byte entry per channel,
/// - `RawData` (0x10): a table of 32-bit mip offsets, then each mip with its
///   own 32-bit length. Surface formats: BGR565 (0x0E), BGRA5551 (0x10),
///   BGRA4444 (0x11), DXT1 (0x12), DXT3 (0x14), DXT5 (0x16).
/// - Structured channel data (RawData off): scanline offset tables, then rows
///   of Red/Green/Blue/Alpha/Mask channels, 1 or 8 bits each.
/// Only the full-size image is decoded.
pub fn parse_ace(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let owned;
    let body: &[u8] = if bytes.starts_with(b"SIMISA@F") || bytes.starts_with(b"SIMISA@@") {
        owned = crate::openrails::simisa::decompress_simisa(bytes)?;
        &owned
    } else {
        bytes
    };
    if body.len() < 152 {
        return Err("file is too short for an ACE header".to_string());
    }
    let u32_at = |offset: usize| -> Result<u32, String> {
        if offset + 4 > body.len() {
            return Err(format!(
                "ACE header field at byte {offset} is past the end of the file"
            ));
        }
        Ok(u32::from_le_bytes([
            body[offset],
            body[offset + 1],
            body[offset + 2],
            body[offset + 3],
        ]))
    };
    if u32_at(0)? != 1 {
        return Err(format!(
            "ACE header version {} is not supported",
            u32_at(0)?
        ));
    }
    let options = u32_at(4)?;
    let width = u32_at(8)?;
    let height = u32_at(12)?;
    let format = u32_at(16)?;
    let channel_count = u32_at(20)? as usize;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("size {width}x{height} is out of range"));
    }
    if channel_count > 64 {
        return Err(format!("ACE channel count {channel_count} is not valid"));
    }
    let raw_data = options & 0x10 != 0;
    let mipmaps = options & 0x01 != 0;
    if mipmaps && (width != height || !width.is_power_of_two()) {
        return Err(format!(
            "ACE with mipmaps must be square power-of-two, got {width}x{height}"
        ));
    }
    let image_count = if mipmaps {
        1 + width.trailing_zeros()
    } else {
        1
    };

    // 128 bytes of miscellaneous data follow the 24-byte header.
    let mut pos = 152usize;
    struct AceChannel {
        size: u8,
        kind: u8,
    }
    let mut channels: Vec<AceChannel> = Vec::with_capacity(channel_count);
    for _ in 0..channel_count {
        // OpenRails `AceFile.cs` reads each channel as two 64-bit values:
        // size (1 or 8 bits) then type (2 mask, 3/4/5 RGB, 6 alpha).
        if pos + 16 > body.len() {
            return Err("ACE channel table is too short".to_string());
        }
        let size_u64 = u64::from_le_bytes([
            body[pos],
            body[pos + 1],
            body[pos + 2],
            body[pos + 3],
            body[pos + 4],
            body[pos + 5],
            body[pos + 6],
            body[pos + 7],
        ]);
        let kind_u64 = u64::from_le_bytes([
            body[pos + 8],
            body[pos + 9],
            body[pos + 10],
            body[pos + 11],
            body[pos + 12],
            body[pos + 13],
            body[pos + 14],
            body[pos + 15],
        ]);
        pos += 16;
        if size_u64 != 1 && size_u64 != 8 {
            return Err(format!("ACE channel size {size_u64} bits is not supported"));
        }
        if !(2..=6).contains(&kind_u64) {
            return Err(format!("ACE channel type {kind_u64} is not known"));
        }
        channels.push(AceChannel {
            size: size_u64 as u8,
            kind: kind_u64 as u8,
        });
    }

    if raw_data {
        // Table of 32-bit offsets to each mip level.
        let table = image_count as usize * 4;
        if pos + table + 4 > body.len() {
            return Err("ACE mip table is too short".to_string());
        }
        pos += table;
        if width < 4 || height < 4 {
            return Err(format!(
                "ACE raw image {width}x{height} is smaller than 4 pixels"
            ));
        }
        let len = u32_at(pos)? as usize;
        pos += 4;
        if len == 0 || pos + len > body.len() {
            return Err(format!(
                "ACE raw mip payload of {len} bytes is past the end of the file"
            ));
        }
        let data = &body[pos..pos + len];
        return match format {
            0x0E | 0x10 | 0x11 => {
                decode_16bit(data, width, height, format).map(|p| (width, height, p))
            }
            0x12 => decode_dxt(data, width, height, 1)
                .map(|pixels| (width, height, pixels))
                .ok_or_else(|| "ACE DXT1 data is too short".to_string()),
            0x14 => decode_dxt(data, width, height, 3)
                .map(|pixels| (width, height, pixels))
                .ok_or_else(|| "ACE DXT3 data is too short".to_string()),
            0x16 => decode_dxt(data, width, height, 5)
                .map(|pixels| (width, height, pixels))
                .ok_or_else(|| "ACE DXT5 data is too short".to_string()),
            other => Err(format!("ACE surface format 0x{other:02X} is not supported")),
        };
    }

    // Structured data: a table of 32-bit offsets to each scanline of each mip.
    let mut skip = 0usize;
    for image in 0..image_count {
        skip += 4 * (height as usize >> image);
    }
    if pos + skip > body.len() {
        return Err("ACE scanline offset table is too short".to_string());
    }
    pos += skip;
    let w = width as usize;
    let h = height as usize;
    let mut pixels = vec![0u8; w * h * 4];
    let mut buffers: Vec<Option<Vec<u8>>> = vec![None; 8];
    for y in 0..h {
        for channel in &channels {
            if channel.size == 1 {
                let byte_count = w.div_ceil(8);
                if pos + byte_count > body.len() {
                    return Err("ACE structured channel data is too short".to_string());
                }
                let row = &body[pos..pos + byte_count];
                pos += byte_count;
                let values: Vec<u8> = (0..w)
                    .map(|x| {
                        if (row[x / 8] >> (7 - (x % 8))) & 1 == 1 {
                            255
                        } else {
                            0
                        }
                    })
                    .collect();
                buffers[channel.kind as usize] = Some(values);
            } else {
                if pos + w > body.len() {
                    return Err("ACE structured channel data is too short".to_string());
                }
                buffers[channel.kind as usize] = Some(body[pos..pos + w].to_vec());
                pos += w;
            }
        }
        for x in 0..w {
            let r = buffers[3].as_ref().map(|b| b[x]).unwrap_or(0);
            let g = buffers[4].as_ref().map(|b| b[x]).unwrap_or(0);
            let b = buffers[5].as_ref().map(|b| b[x]).unwrap_or(0);
            let a = buffers[6]
                .as_ref()
                .map(|b| b[x])
                .or_else(|| buffers[2].as_ref().map(|b| b[x]))
                .unwrap_or(255);
            let at = (y * w + x) * 4;
            pixels[at] = r;
            pixels[at + 1] = g;
            pixels[at + 2] = b;
            pixels[at + 3] = a;
        }
    }
    Ok((width, height, pixels))
}

/// Read an uncompressed Windows BMP (24-bit or 32-bit, bottom-up or
/// top-down) into RGBA8 pixels.
pub fn parse_bmp(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return Err("file is not a BMP".to_string());
    }
    let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    let dib = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
    if dib < 40 || bytes.len() < 14 + dib {
        return Err("BMP header is too short".to_string());
    }
    let width = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let height = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    let bpp = u16::from_le_bytes([bytes[28], bytes[29]]) as usize;
    let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);
    if width <= 0 || height == 0 || width > 8192 || height.abs() > 8192 {
        return Err("BMP size is not valid".to_string());
    }
    if compression != 0 || (bpp != 24 && bpp != 32) {
        return Err(format!("BMP format is not supported (bpp {bpp})"));
    }
    let w = width as usize;
    let h = height.unsigned_abs() as usize;
    let top_down = height < 0;
    let step = bpp / 8;
    let row = (w * step + 3) & !3;
    if offset + row * h > bytes.len() {
        return Err("BMP pixel data is too short".to_string());
    }
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y };
        let src = offset + src_y * row;
        for x in 0..w {
            let at = (y * w + x) * 4;
            pixels[at] = bytes[src + x * step + 2];
            pixels[at + 1] = bytes[src + x * step + 1];
            pixels[at + 2] = bytes[src + x * step];
            pixels[at + 3] = if step == 4 {
                bytes[src + x * step + 3]
            } else {
                255
            };
        }
    }
    Ok((w as u32, h as u32, pixels))
}

/// Read an uncompressed Truevision TGA (24-bit, 32-bit or 16-bit true
/// colour) into RGBA8 pixels.
pub fn parse_tga(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 18 {
        return Err("TGA header is too short".to_string());
    }
    let id_len = bytes[0] as usize;
    let map_type = bytes[1];
    let image_type = bytes[2];
    if map_type != 0 || (image_type != 2 && image_type != 3) {
        return Err("TGA format is not supported".to_string());
    }
    let w = u16::from_le_bytes([bytes[12], bytes[13]]) as usize;
    let h = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
    let bpp = bytes[16] as usize;
    let desc = bytes[17];
    if w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || !(image_type == 3 && bpp == 8)
            && !(image_type == 2 && (bpp == 16 || bpp == 24 || bpp == 32))
    {
        return Err(format!(
            "TGA size or depth is not supported ({w}x{h}, {bpp} bpp)"
        ));
    }
    let step = bpp / 8;
    let start = 18 + id_len;
    if start + w * h * step > bytes.len() {
        return Err("TGA pixel data is too short".to_string());
    }
    let top_down = desc & 0x20 != 0;
    let right_left = desc & 0x10 != 0;
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src_x = if right_left { w - 1 - x } else { x };
            let src_y = if top_down { y } else { h - 1 - y };
            let p = start + (src_y * w + src_x) * step;
            let at = (y * w + x) * 4;
            let (r, g, b, a) = if bpp == 8 {
                let v = bytes[p];
                (v, v, v, 255)
            } else if bpp == 16 {
                let v = u16::from_le_bytes([bytes[p], bytes[p + 1]]);
                let r = ((v >> 10) & 0x1F) as u8 * 255 / 31;
                let g = ((v >> 5) & 0x1F) as u8 * 255 / 31;
                let b = (v & 0x1F) as u8 * 255 / 31;
                (r, g, b, 255)
            } else {
                (
                    bytes[p + 2],
                    bytes[p + 1],
                    bytes[p],
                    if step == 4 { bytes[p + 3] } else { 255 },
                )
            };
            pixels[at] = r;
            pixels[at + 1] = g;
            pixels[at + 2] = b;
            pixels[at + 3] = a;
        }
    }
    Ok((w as u32, h as u32, pixels))
}
