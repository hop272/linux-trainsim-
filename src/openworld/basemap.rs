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
    /// Lat/lon bounds per polygon or border ring (min lon, min lat, max lon,
    /// max lat) so the painter can cull off-screen shapes before projecting.
    pub land_bounds: Vec<[f32; 4]>,
    pub lake_bounds: Vec<[f32; 4]>,
    pub border_bounds: Vec<[f32; 4]>,
}

fn ring_bounds(ring: &Ring) -> [f32; 4] {
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for p in ring {
        b[0] = b[0].min(p.0);
        b[1] = b[1].min(p.1);
        b[2] = b[2].max(p.0);
        b[3] = b[3].max(p.1);
    }
    if !b[0].is_finite() { [0.0; 4] } else { b }
}

fn polygon_bounds(poly: &[Ring]) -> [f32; 4] {
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for ring in poly {
        let r = ring_bounds(ring);
        if r[2] < r[0] {
            continue;
        }
        b[0] = b[0].min(r[0]);
        b[1] = b[1].min(r[1]);
        b[2] = b[2].max(r[2]);
        b[3] = b[3].max(r[3]);
    }
    if !b[0].is_finite() { [0.0; 4] } else { b }
}

impl Basemap {
    /// Bytes allocated by the loaded basemap rings and bounds.
    pub fn memory_bytes(&self) -> usize {
        fn ring_bytes(r: &Ring) -> usize {
            r.capacity() * std::mem::size_of::<(f32, f32)>()
        }
        fn polys_bytes(p: &Vec<Vec<Ring>>) -> usize {
            let mut bytes = p.capacity() * std::mem::size_of::<Vec<Ring>>();
            for poly in p {
                bytes += poly.capacity() * std::mem::size_of::<Ring>();
                for ring in poly {
                    bytes += ring_bytes(ring);
                }
            }
            bytes
        }
        let mut bytes = polys_bytes(&self.land) + polys_bytes(&self.lakes);
        bytes += self.borders.capacity() * std::mem::size_of::<Ring>();
        for ring in &self.borders {
            bytes += ring_bytes(ring);
        }
        bytes += self.land_bounds.capacity() * std::mem::size_of::<[f32; 4]>();
        bytes += self.lake_bounds.capacity() * std::mem::size_of::<[f32; 4]>();
        bytes += self.border_bounds.capacity() * std::mem::size_of::<[f32; 4]>();
        bytes
    }

    /// Bounds of a shape for view culling: visible lon/lat box intersects it.
    pub fn bounds_visible(b: [f32; 4], west: f32, south: f32, east: f32, north: f32) -> bool {
        !(b[2] < west || b[0] > east || b[3] < south || b[1] > north)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u32(&mut self) -> Result<u32, String> {
        let end = self
            .pos
            .checked_add(4)
            .ok_or_else(|| "basemap offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("basemap ends early".to_string());
        }
        let v = u32::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos = end;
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
        let land_bounds = land.iter().map(|p| polygon_bounds(p)).collect();
        let lake_bounds = lakes.iter().map(|p| polygon_bounds(p)).collect();
        let border_bounds = borders.iter().map(ring_bounds).collect();
        Ok(Self {
            land,
            lakes,
            borders,
            land_bounds,
            lake_bounds,
            border_bounds,
        })
    }

    /// Load a basemap from one file path. Missing or unreadable files log a
    /// warning naming the path and return None; the map uses its other data.
    pub fn load_from_path(path: &std::path::Path) -> Option<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                crate::content::missing_resource(
                    "Map",
                    path,
                    &format!(
                        "cannot read basemap ({error}); basemap outline disabled, OpenStreetMap and NWR data still load"
                    ),
                );
                return None;
            }
        };
        match Self::parse(&bytes) {
            Ok(map) => {
                if crate::openworld::builder::proof_sheets() {
                    bevy::log::info!(
                        "OW_PROOF_SHEETS mesh n=basemap kind=basemap_map source=\"Natural Earth 1:50m\" layer=\"land+lakes+borders\" origin=\"{}\" chunk=map size_m=NA y_min=NA y_max=NA dem_centre=NA dem_c1=NA dem_c2=NA dem_c3=NA hidden=false",
                        path.display()
                    );
                }
                Some(map)
            }
            Err(error) => {
                crate::content::missing_resource(
                    "Map",
                    path,
                    &format!(
                        "cannot parse basemap ({error}); basemap outline disabled, OpenStreetMap and NWR data still load"
                    ),
                );
                None
            }
        }
    }

    pub fn load() -> Option<Self> {
        let Some(path) = asset_file("openworld/basemap.bin") else {
            crate::content::missing_resource(
                "Map",
                "assets/openworld/basemap.bin",
                "basemap outline disabled; OpenStreetMap and NWR data still load",
            );
            return None;
        };
        // Cache the basemap bytes in the map cache folder keyed by the asset
        // length and modified time. A stale cache entry never matches, and
        // the shared cache prune keeps the folder under its size cap.
        let key = std::fs::metadata(&path)
            .ok()
            .and_then(|m| {
                let modified = m
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis();
                Some(format!("basemap-{}-{}", m.len(), modified))
            })
            .unwrap_or_else(|| "basemap".to_string());
        if let Some(bytes) = crate::openworld::fetch::cache_read_bytes("basemap", &key) {
            match Self::parse(&bytes) {
                Ok(map) => {
                    crate::openworld::map::map_timing(&format!(
                        "basemap from disk cache ({} bytes)",
                        bytes.len()
                    ));
                    return Some(map);
                }
                Err(_) => { /* bad cache file: read the asset again */ }
            }
        }
        crate::openworld::map::map_timing("basemap read from asset");
        let bytes = std::fs::read(&path).ok()?;
        if let Ok(map) = Self::parse(&bytes) {
            crate::openworld::fetch::cache_write_bytes("basemap", &key, &bytes);
            return Some(map);
        }
        // Only report once, through load_from_path, when the asset is bad.
        Self::load_from_path(&path)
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
    fn missing_and_truncated_basemap_warn_without_panicking() {
        let dir = std::env::temp_dir().join(format!("lts_basemap_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("absent-basemap.bin");
        assert!(Basemap::load_from_path(&missing).is_none());
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&missing.display().to_string())
                    && line.contains("basemap outline disabled")
            }),
            "missing basemap warning: {lines:?}"
        );
        let truncated = dir.join("truncated-basemap.bin");
        std::fs::write(&truncated, b"LTBM1\x01\x00").unwrap();
        assert!(Basemap::load_from_path(&truncated).is_none());
        assert!(Basemap::parse(b"LTBM1\x01\x00").is_err());
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&truncated.display().to_string())
                    && line.contains("basemap outline disabled")
            }),
            "truncated basemap warning: {lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn present_basemap_file_still_loads() {
        let dir = std::env::temp_dir().join(format!("lts_basemap_present_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = b"LTBM1".to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        let path = dir.join("basemap.bin");
        std::fs::write(&path, &bytes).unwrap();
        let map = Basemap::load_from_path(&path).expect("present basemap loads");
        assert!(map.land.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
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
