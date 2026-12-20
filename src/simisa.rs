//! SIMISA container helpers: the header used by MSTS / OpenRails files and a
//! small pure-Rust DEFLATE decoder.
//!
//! The layout follows the Open Rails source (`STFReader.cs`, `SBR.cs`,
//! `AceFile.cs`):
//! - `SIMISA@@` marks an uncompressed file. The first 16 bytes are the
//!   signature and the next 16 bytes are the sub-header (e.g.
//!   `JINX0T1t______` for text or `JINX0T1b______` for binary).
//! - `SIMISA@F` marks a compressed file. The 16-byte header holds the
//!   signature, a 32-bit uncompressed size and `@@@@`; a zlib stream follows.
//!   The decompressed stream starts with the same 16-byte sub-header.
//!
//! Only the container is handled here. Shape, texture and world readers in
//! other modules use these bytes.

/// Decompress a zlib stream (2-byte header + raw DEFLATE data).
pub fn inflate_zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("zlib stream is too short".to_string());
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0F) != 8 {
        return Err(format!("zlib header 0x{cmf:02X}{flg:02X} is not DEFLATE"));
    }
    if (cmf >> 4) > 7 {
        return Err("zlib window size is not valid".to_string());
    }
    if (((cmf as u16) << 8) | flg as u16) % 31 != 0 {
        return Err("zlib header check bits are not valid".to_string());
    }
    inflate_raw(&data[2..])
}

/// Return the body after the SIMISA header, decompressing `SIMISA@F` files.
///
/// For `SIMISA@@` the result starts at byte 16 (the sub-header). For
/// `SIMISA@F` the result is the decompressed stream (sub-header first). Data
/// without a SIMISA header is returned unchanged.
pub fn decompress_simisa(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.starts_with(b"SIMISA@F") {
        if bytes.len() < 18 {
            return Err("SIMISA@F header is too short".to_string());
        }
        return inflate_zlib(&bytes[16..]);
    }
    if bytes.starts_with(b"SIMISA@@") {
        if bytes.len() < 16 {
            return Err("SIMISA@@ header is too short".to_string());
        }
        return Ok(bytes[16..].to_vec());
    }
    Ok(bytes.to_vec())
}

/// True when `data` looks like a compressed SIMISA file.
pub fn is_compressed_simisa(data: &[u8]) -> bool {
    data.starts_with(b"SIMISA@F")
}

/// Build a zlib stream with stored (uncompressed) DEFLATE blocks. Used by
/// tests and fixtures; it is small and needs no compressor library.
pub fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut offset = 0usize;
    loop {
        let chunk = &data[offset..data.len().min(16_384)];
        let last = offset + chunk.len() >= data.len();
        out.push(if last { 1 } else { 0 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
        offset += chunk.len();
        if last {
            break;
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Adler-32 checksum used by zlib.
pub fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}
