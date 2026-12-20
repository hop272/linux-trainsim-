use super::ace::*;
use super::png::*;
use super::*;

/// Load a route texture for a shape image name such as `brick.ace`.
/// Looks in the route's `textures` folder (any case), the route folder and
/// any sub-folder, for the same stem with `.ace`, `.dds`, `.png` or `.ppm`
/// (in that order). PPM still needs the CC0 marker. An existing file that
/// cannot be read gives a reason.
pub fn load_route_texture(
    folder: &Path,
    texture_name: &str,
) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    load_route_texture_in(std::slice::from_ref(&folder.to_path_buf()), texture_name)
}

fn texture_stem(texture_name: &str) -> String {
    Path::new(texture_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| {
            texture_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(texture_name)
                .to_ascii_lowercase()
        })
}

/// Search for a texture in several roots (for trains: the train folder and
/// the route folder). Same rules as `load_route_texture`.
pub fn load_route_texture_in(
    roots: &[PathBuf],
    texture_name: &str,
) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    let stem = texture_stem(texture_name);
    let marker = roots
        .iter()
        .any(|root| root.join("textures/CC0.txt").is_file() || root.join("CC0.txt").is_file());
    for ext in ["ace", "dds", "png", "bmp", "tga", "ppm"] {
        let wanted = format!("{stem}.{ext}");
        for root in roots {
            let mut candidates: Vec<PathBuf> = Vec::new();
            for sub in ["textures", "Textures", "TEXTURES", ""] {
                let dir = if sub.is_empty() {
                    root.clone()
                } else {
                    root.join(sub)
                };
                let direct = dir.join(&wanted);
                if direct.is_file() {
                    candidates.push(direct);
                }
            }
            if let Some(found) = find_file_ci(root, &wanted, 0) {
                if !candidates.contains(&found) {
                    candidates.push(found);
                }
            }
            // Shared textures in <base>/GLOBAL/Textures.
            let mut ancestor = root.parent();
            for _ in 0..4 {
                if let Some(dir) = ancestor {
                    for sub in ["GLOBAL/Textures", "Global/Textures", "global/textures"] {
                        let candidate = dir.join(sub).join(&wanted);
                        if candidate.is_file() && !candidates.contains(&candidate) {
                            candidates.push(candidate);
                        }
                    }
                    ancestor = dir.parent();
                }
            }
            for path in candidates {
                if ext == "ppm" && !marker {
                    return Err("PPM texture is only used in a CC0-marked folder".to_string());
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    return Err(format!("cannot read {wanted}"));
                };
                let result = match ext {
                    "ppm" => parse_ppm(&bytes)
                        .map(Ok)
                        .unwrap_or_else(|| Err("PPM file is not valid P6".to_string())),
                    "dds" => parse_dds(&bytes),
                    "png" => parse_png(&bytes),
                    "bmp" => parse_bmp(&bytes),
                    "tga" => parse_tga(&bytes),
                    _ => parse_ace(&bytes),
                };
                match result {
                    Ok(image) => return Ok(Some(image)),
                    Err(reason) => return Err(format!("{wanted}: {reason}")),
                }
            }
        }
    }
    Ok(None)
}

/// Look for a CC0-marked PPM texture for a shape image name such as
/// `brick.ace`: `textures/brick.ppm`, or `brick.ppm` beside a `CC0.txt`
/// marker in the route folder.
pub fn load_cc0_texture(folder: &Path, texture_name: &str) -> Option<(u32, u32, Vec<u8>)> {
    let marker = folder.join("textures/CC0.txt").is_file() || folder.join("CC0.txt").is_file();
    if !marker {
        return None;
    }
    let stem = Path::new(texture_name)
        .file_stem()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    let wanted = format!("{stem}.ppm");
    for dir in [folder.join("textures"), folder.to_path_buf()] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase() == wanted)
            {
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Some(image) = parse_ppm(&bytes) {
                        return Some(image);
                    }
                }
            }
        }
    }
    None
}
