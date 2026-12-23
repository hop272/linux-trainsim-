// --- PNG textures -----------------------------------------------------------

fn png_be32(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn png_paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let pa = (p - a as i16).abs();
    let pb = (p - b as i16).abs();
    let pc = (p - c as i16).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Read a PNG image into RGBA8 pixels: 8 or 16 bit greyscale, RGB, palette,
/// greyscale+alpha or RGBA, non-interlaced. Uses the crate DEFLATE decoder.
pub fn parse_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 8 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("not a PNG file".to_string());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut idat: Vec<u8> = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut saw_header = false;
    while pos + 8 <= bytes.len() {
        let len = png_be32(bytes, pos) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let Some(data_end) = data_start.checked_add(len) else {
            return Err("PNG chunk length overflows".to_string());
        };
        if data_end + 4 > bytes.len() {
            return Err("PNG chunk is past the end of the file".to_string());
        }
        let data = &bytes[data_start..data_end];
        match kind {
            b"IHDR" => {
                if len < 13 {
                    return Err("PNG IHDR chunk is too short".to_string());
                }
                width = png_be32(data, 0);
                height = png_be32(data, 4);
                bit_depth = data[8];
                color_type = data[9];
                if data[10] != 0 || data[11] != 0 {
                    return Err("PNG compression or filter method is not valid".to_string());
                }
                interlace = data[12];
                saw_header = true;
            }
            b"PLTE" => {
                for chunk in data.chunks_exact(3) {
                    palette.push([chunk[0], chunk[1], chunk[2]]);
                }
            }
            b"tRNS" => trns = data.to_vec(),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }
    if !saw_header {
        return Err("PNG has no IHDR chunk".to_string());
    }
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!("PNG size {width}x{height} is out of range"));
    }
    if interlace != 0 {
        return Err("interlaced PNG is not supported".to_string());
    }
    if bit_depth != 8 && bit_depth != 16 {
        return Err(format!("PNG bit depth {bit_depth} is not supported"));
    }
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        other => return Err(format!("PNG colour type {other} is not supported")),
    };
    if color_type == 3 && bit_depth != 8 {
        return Err("PNG palette images must be 8-bit".to_string());
    }
    let sample_bytes = (bit_depth / 8) as usize;
    let bpp = channels * sample_bytes;
    let w = width as usize;
    let h = height as usize;
    let row_len = w * bpp;
    let raw = crate::openrails::simisa::inflate_zlib(&idat)?;
    if raw.len() < h * (row_len + 1) {
        return Err(format!(
            "PNG image data is too short ({} bytes, need {})",
            raw.len(),
            h * (row_len + 1)
        ));
    }
    let mut rows: Vec<Vec<u8>> = Vec::with_capacity(h);
    for y in 0..h {
        let base = y * (row_len + 1);
        let filter = raw[base];
        let mut current = raw[base + 1..base + 1 + row_len].to_vec();
        let previous = rows.last().cloned().unwrap_or_else(|| vec![0u8; row_len]);
        for i in 0..row_len {
            let a = if i >= bpp { current[i - bpp] } else { 0 };
            let b = previous[i];
            let c = if i >= bpp { previous[i - bpp] } else { 0 };
            current[i] = match filter {
                0 => current[i],
                1 => current[i].wrapping_add(a),
                2 => current[i].wrapping_add(b),
                3 => current[i].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => current[i].wrapping_add(png_paeth(a, b, c)),
                other => return Err(format!("PNG filter type {other} is not valid")),
            };
        }
        rows.push(current);
    }
    let sample = |row: &[u8], x: usize, channel: usize| -> u8 {
        let offset = (x * channels + channel) * sample_bytes;
        // For 16-bit samples the high byte is the 8-bit value.
        row[offset]
    };
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &rows[y];
        for x in 0..w {
            let (r, g, b, a) = match color_type {
                0 => {
                    let grey = sample(row, x, 0);
                    let alpha = if trns.len() >= 2 && grey == trns[1] && bit_depth == 8 {
                        0
                    } else {
                        255
                    };
                    (grey, grey, grey, alpha)
                }
                2 => {
                    let r = sample(row, x, 0);
                    let g = sample(row, x, 1);
                    let b = sample(row, x, 2);
                    (r, g, b, 255)
                }
                3 => {
                    let index = row[x] as usize;
                    let colour = palette.get(index).copied().unwrap_or([255, 0, 255]);
                    let alpha = trns.get(index).copied().unwrap_or(255);
                    (colour[0], colour[1], colour[2], alpha)
                }
                4 => {
                    let grey = sample(row, x, 0);
                    (grey, grey, grey, sample(row, x, 1))
                }
                _ => (
                    sample(row, x, 0),
                    sample(row, x, 1),
                    sample(row, x, 2),
                    sample(row, x, 3),
                ),
            };
            pixels.extend_from_slice(&[r, g, b, a]);
        }
    }
    Ok((width, height, pixels))
}

/// A quiet 64x64 fallback texture used when a shape texture is missing or
/// cannot be read. It is a soft natural mottling, not a bright check pattern,
/// so a missing texture blends in instead of standing out as a flag.
pub fn placeholder_texture(name: &str) -> (u32, u32, Vec<u8>) {
    let size = 64usize;
    let mut hash = 2_166_136_261u32;
    for byte in name.bytes() {
        hash = hash.wrapping_mul(16_777_619) ^ byte as u32;
    }
    let base = [
        86 + ((hash >> 3) & 0x1F) as u8,
        96 + ((hash >> 9) & 0x1F) as u8,
        78 + ((hash >> 15) & 0x1F) as u8,
    ];
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let wave = (((x * 7 + y * 13) % 17) as i32 - 8) as i32;
            let grain = ((hash >> ((x + y) % 16)) & 7) as i32 - 3;
            let delta = wave + grain;
            let colour = [
                (base[0] as i32 + delta).clamp(0, 255) as u8,
                (base[1] as i32 + delta).clamp(0, 255) as u8,
                (base[2] as i32 + delta / 2).clamp(0, 255) as u8,
            ];
            pixels.extend_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
    }
    (size as u32, size as u32, pixels)
}
