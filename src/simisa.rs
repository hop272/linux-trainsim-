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
        let chunk = &data[offset..data.len().min(offset + 65_535)];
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

// --- Raw DEFLATE (RFC 1951) -------------------------------------------------

const MAX_OUTPUT: usize = 64 * 1024 * 1024;

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bits: u32,
    count: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bits: 0,
            count: 0,
        }
    }

    fn need(&mut self, n: u32) -> Result<(), String> {
        while self.count < n {
            if self.pos >= self.data.len() {
                return Err("DEFLATE stream ends early".to_string());
            }
            self.bits |= (self.data[self.pos] as u32) << self.count;
            self.pos += 1;
            self.count += 8;
        }
        Ok(())
    }

    fn read(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let value = self.bits & ((1u32 << n) - 1);
        self.bits >>= n;
        self.count -= n;
        Ok(value)
    }

    fn align(&mut self) {
        let drop = self.count % 8;
        self.bits >>= drop;
        self.count -= drop;
    }

    fn read_byte_aligned(&mut self) -> Result<u8, String> {
        self.align();
        if self.count >= 8 {
            let value = (self.bits & 0xFF) as u8;
            self.bits >>= 8;
            self.count -= 8;
            Ok(value)
        } else if self.pos < self.data.len() {
            let value = self.data[self.pos];
            self.pos += 1;
            Ok(value)
        } else {
            Err("DEFLATE stream ends early".to_string())
        }
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            if length as usize > 15 {
                return Err("DEFLATE code is longer than 15 bits".to_string());
            }
            if length > 0 {
                counts[length as usize] += 1;
            }
        }
        let mut offsets = [0usize; 16];
        let mut total = 0usize;
        for len in 1..16 {
            offsets[len] = total;
            total += counts[len] as usize;
        }
        let mut symbols = vec![0u16; total];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                symbols[offsets[length as usize]] = symbol as u16;
                offsets[length as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=15 {
            code |= reader.read(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("DEFLATE code is not in the Huffman table".to_string())
    }
}

fn fixed_tables() -> Result<(Huffman, Huffman), String> {
    let mut lit = [0u8; 288];
    for (symbol, length) in lit.iter_mut().enumerate() {
        *length = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    let dist = [5u8; 32];
    Ok((Huffman::build(&lit)?, Huffman::build(&dist)?))
}

fn dynamic_tables(reader: &mut BitReader) -> Result<(Huffman, Huffman), String> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let literal_count = reader.read(5)? as usize + 257;
    let distance_count = reader.read(5)? as usize + 1;
    let code_count = reader.read(4)? as usize + 4;
    if literal_count > 286 || distance_count > 30 {
        return Err("DEFLATE dynamic table is too big".to_string());
    }
    let mut code_lengths = [0u8; 19];
    for &index in ORDER.iter().take(code_count) {
        code_lengths[index] = reader.read(3)? as u8;
    }
    let code_table = Huffman::build(&code_lengths)?;
    let total = literal_count + distance_count;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let symbol = code_table.decode(reader)?;
        match symbol {
            0..=15 => lengths.push(symbol as u8),
            16 => {
                let Some(&previous) = lengths.last() else {
                    return Err("DEFLATE repeat with no previous length".to_string());
                };
                let repeat = reader.read(2)? as usize + 3;
                for _ in 0..repeat {
                    lengths.push(previous);
                }
            }
            17 => {
                let repeat = reader.read(3)? as usize + 3;
                for _ in 0..repeat {
                    lengths.push(0);
                }
            }
            18 => {
                let repeat = reader.read(7)? as usize + 11;
                for _ in 0..repeat {
                    lengths.push(0);
                }
            }
            _ => return Err("DEFLATE code length is not valid".to_string()),
        }
    }
    if lengths.len() != total {
        return Err("DEFLATE dynamic table length mismatch".to_string());
    }
    if lengths[256] == 0 {
        return Err("DEFLATE block has no end-of-block code".to_string());
    }
    Ok((
        Huffman::build(&lengths[..literal_count])?,
        Huffman::build(&lengths[literal_count..])?,
    ))
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn inflate_block(
    reader: &mut BitReader,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    loop {
        let symbol = lit.decode(reader)?;
        match symbol {
            0..=255 => {
                if out.len() >= MAX_OUTPUT {
                    return Err("DEFLATE output is too large".to_string());
                }
                out.push(symbol as u8);
            }
            256 => return Ok(()),
            257..=285 => {
                let index = symbol as usize - 257;
                let length =
                    LENGTH_BASE[index] as usize + reader.read(LENGTH_EXTRA[index] as u32)? as usize;
                let dsym = dist.decode(reader)? as usize;
                if dsym >= 30 {
                    return Err("DEFLATE distance code is not valid".to_string());
                }
                let distance =
                    DIST_BASE[dsym] as usize + reader.read(DIST_EXTRA[dsym] as u32)? as usize;
                if distance == 0 || distance > out.len() {
                    return Err(format!(
                        "DEFLATE distance {distance} is past the start of the output"
                    ));
                }
                if out.len() + length > MAX_OUTPUT {
                    return Err("DEFLATE output is too large".to_string());
                }
                for _ in 0..length {
                    let byte = out[out.len() - distance];
                    out.push(byte);
                }
            }
            _ => return Err("DEFLATE literal code is not valid".to_string()),
        }
    }
}

/// Decode raw DEFLATE data (RFC 1951), without a zlib or gzip wrapper.
pub fn inflate_raw(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = BitReader::new(data);
    let mut out = Vec::new();
    loop {
        let last = reader.read(1)? == 1;
        let kind = reader.read(2)?;
        match kind {
            0 => {
                // Stored block: skip to a byte boundary, then length and its complement.
                reader.align();
                let len_lo = reader.read_byte_aligned()? as u16;
                let len_hi = reader.read_byte_aligned()? as u16;
                let nlen_lo = reader.read_byte_aligned()? as u16;
                let nlen_hi = reader.read_byte_aligned()? as u16;
                let len = len_lo | (len_hi << 8);
                let nlen = nlen_lo | (nlen_hi << 8);
                if len != !nlen {
                    return Err("DEFLATE stored block length check failed".to_string());
                }
                if out.len() + len as usize > MAX_OUTPUT {
                    return Err("DEFLATE output is too large".to_string());
                }
                for _ in 0..len {
                    out.push(reader.read_byte_aligned()?);
                }
            }
            1 => {
                let (lit, dist) = fixed_tables()?;
                inflate_block(&mut reader, &lit, &dist, &mut out)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut reader)?;
                inflate_block(&mut reader, &lit, &dist, &mut out)?;
            }
            _ => return Err("DEFLATE block type 3 is not valid".to_string()),
        }
        if last {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_stream_round_trips() {
        let data = b"SIMISA text sample, repeated repeated repeated";
        let stream = zlib_stored(data);
        assert_eq!(inflate_zlib(&stream).unwrap(), data);
        // A large payload spans more than one stored block.
        let big: Vec<u8> = (0..140_000u32).map(|i| (i % 251) as u8).collect();
        let stream = zlib_stored(&big);
        assert_eq!(inflate_zlib(&stream).unwrap(), big);
    }

    #[test]
    fn fixed_huffman_stream_decodes() {
        // zlib stream of "hello hello hello" written as one fixed-Huffman block.
        // Bits are packed LSB first; this stream was built by hand.
        let fixed = zlib_fixed(b"hello hello hello");
        let out = inflate_zlib(&fixed).unwrap();
        assert_eq!(out, b"hello hello hello");
    }

    #[test]
    fn compressed_and_plain_simisa_headers() {
        let body = b"JINX0T1t______\nshape ( )\n";
        let mut compressed = Vec::from(*b"SIMISA@F");
        compressed.extend_from_slice(&(body.len() as u32).to_le_bytes());
        compressed.extend_from_slice(b"@@@@");
        compressed.extend_from_slice(&zlib_stored(body));
        assert!(is_compressed_simisa(&compressed));
        assert_eq!(decompress_simisa(&compressed).unwrap(), body);

        let mut plain = Vec::from(*b"SIMISA@@@@@@@@@@");
        plain.extend_from_slice(body);
        assert_eq!(decompress_simisa(&plain).unwrap(), body);
        assert_eq!(decompress_simisa(b"raw bytes").unwrap(), b"raw bytes");
        assert!(decompress_simisa(b"SIMISA@F\x00\x00").is_err());
    }

    /// Tiny fixed-Huffman DEFLATE encoder for the test above.
    fn zlib_fixed(data: &[u8]) -> Vec<u8> {
        let mut bits: Vec<bool> = Vec::new();
        let push = |bits: &mut Vec<bool>, value: u32, n: u32| {
            for i in 0..n {
                bits.push((value >> i) & 1 == 1);
            }
        };
        push(&mut bits, 1, 1); // last block
        push(&mut bits, 1, 2); // fixed Huffman
        for &byte in data {
            let symbol = byte as u32;
            if symbol <= 143 {
                // 8-bit codes 00110000..10111111, sent MSB first.
                push(&mut bits, reverse(0x30 + symbol, 8), 8);
            } else {
                push(&mut bits, reverse(0x190 + symbol - 144, 9), 9);
            }
        }
        push(&mut bits, reverse(0, 7), 7); // end of block (256)
        while bits.len() % 8 != 0 {
            bits.push(false);
        }
        let mut raw = Vec::new();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, bit) in chunk.iter().enumerate() {
                if *bit {
                    byte |= 1 << i;
                }
            }
            raw.push(byte);
        }
        let mut out = vec![0x78, 0x01];
        out.extend_from_slice(&raw);
        out.extend_from_slice(&adler32(data).to_be_bytes());
        out
    }

    fn reverse(value: u32, bits: u32) -> u32 {
        let mut out = 0;
        for i in 0..bits {
            out = (out << 1) | ((value >> i) & 1);
        }
        out
    }
}
