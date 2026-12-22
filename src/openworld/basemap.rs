//! Natural Earth 1:50m basemap: land, lakes and country borders.
//!
//! The binary file `assets/openworld/basemap.bin` is built by
//! `tools/openworld/build_basemap.py` from Natural Earth public domain data.
//! It is the only map material shipped with the game.

use bevy::log::warn;

use crate::openworld::asset_file;

pub type Ring = Vec<(f32, f32)>; // (lon, lat)

#[derive(Debug, Clone, Default)]
pub struct Basemap {
    /// Land polygons; each polygon is a list of rings (outer first).
    pub land: Vec<Vec<Ring>>,
    pub lakes: Vec<Vec<Ring>>,
    pub borders: Vec<Ring>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u32(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.data.len() {
            return Err("basemap ends early".to_string());
        }
        let v = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }

    fn ring(&mut self) -> Result<Ring, String> {
        let n = self.u32()? as usize;
        if self.pos + n * 8 > self.data.len() {
            return Err("basemap ring ends early".to_string());
        }
        let mut ring = Vec::with_capacity(n);
        for _ in 0..n {
            let lon = i32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
            let lat = i32::from_le_bytes(self.data[self.pos + 4..self.pos + 8].try_into().unwrap());
            self.pos += 8;
            ring.push((lon as f32 / 100_000.0, lat as f32 / 100_000.0));
        }
        Ok(ring)
    }

    fn polygons(&mut self) -> Result<Vec<Vec<Ring>>, String> {
        let count = self.u32()? as usize;
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let rings = self.u32()? as usize;
            let mut poly = Vec::with_capacity(rings);
            for _ in 0..rings {
                poly.push(self.ring()?);
            }
            out.push(poly);
        }
        Ok(out)
    }
}

impl Basemap {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 5 || &bytes[..5] != b"LTBM1" {
            return Err("not a linux-trainsim basemap file".to_string());
        }
        let mut r = Reader {
            data: bytes,
            pos: 5,
        };
        let land = r.polygons()?;
        let lakes = r.polygons()?;
        let border_count = r.u32()? as usize;
        let mut borders = Vec::with_capacity(border_count);
        for _ in 0..border_count {
            borders.push(r.ring()?);
        }
        Ok(Self {
            land,
            lakes,
            borders,
        })
    }

    pub fn load() -> Option<Self> {
        let path = asset_file("openworld/basemap.bin")?;
        let bytes = std::fs::read(&path).ok()?;
        match Self::parse(&bytes) {
            Ok(map) => Some(map),
            Err(error) => {
                warn!("Could not read {}: {error}", path.display());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_tiny_basemap() {
        let mut bytes = b"LTBM1".to_vec();
        bytes.extend_from_slice(&1u32.to_le_bytes()); // one land polygon
        bytes.extend_from_slice(&1u32.to_le_bytes()); // one ring
        bytes.extend_from_slice(&3u32.to_le_bytes()); // three points
        for (lon, lat) in [(0.0f64, 0.0f64), (1.0, 0.0), (1.0, 1.0)] {
            bytes.extend_from_slice(&((lon * 100_000.0) as i32).to_le_bytes());
            bytes.extend_from_slice(&((lat * 100_000.0) as i32).to_le_bytes());
        }
        bytes.extend_from_slice(&0u32.to_le_bytes()); // no lakes
        bytes.extend_from_slice(&0u32.to_le_bytes()); // no borders
        let map = Basemap::parse(&bytes).unwrap();
        assert_eq!(map.land.len(), 1);
        assert_eq!(map.land[0][0].len(), 3);
        assert!((map.land[0][0][2].0 - 1.0).abs() < 1e-4);
        assert!(Basemap::parse(b"nope").is_err());
    }

    #[test]
    fn shipped_basemap_has_land_and_lakes() {
        let Some(path) = asset_file("openworld/basemap.bin") else {
            return; // asset folder not present in this working directory
        };
        let map = Basemap::parse(&std::fs::read(path).unwrap()).unwrap();
        assert!(map.land.len() > 500, "{} land polygons", map.land.len());
        assert!(!map.lakes.is_empty());
        assert!(!map.borders.is_empty());
    }
}
