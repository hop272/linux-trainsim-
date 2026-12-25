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

fn texture_extension(texture_name: &str) -> String {
    Path::new(texture_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Files directly in `dir` whose lower-case name equals `wanted` (lower-case).
fn direct_file_ci(dir: &Path, wanted: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase() == wanted)
        })
        .collect();
    out.sort();
    out.into_iter().next()
}

/// Load a texture for a shape image name from several roots (the shape's
/// folder first, then common train and route folders).
///
/// Search order follows OpenRails: files in the same folder come first,
/// then the `Textures` folders and `GLOBAL/Textures`. Recursive searches are
/// only done inside the first root, so a train never picks up a different
/// trainset's texture with the same name. If one candidate exists but cannot
/// be decoded, the next candidate (often a `.dds` beside a broken `.ace`) is
/// still tried.
pub fn load_route_texture_in(
    roots: &[PathBuf],
    texture_name: &str,
) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    let stem = texture_stem(texture_name);
    let original_ext = texture_extension(texture_name);
    let marker = roots
        .iter()
        .any(|root| root.join("textures/CC0.txt").is_file() || root.join("CC0.txt").is_file());
    // Try the extension named by the shape first, then the others.
    let mut extensions = vec!["ace", "dds", "png", "bmp", "tga", "ppm"];
    if let Some(pos) = extensions.iter().position(|e| *e == original_ext) {
        let preferred = extensions.remove(pos);
        extensions.insert(0, preferred);
    }

    let mut last_error: Option<String> = None;
    for ext in extensions {
        let wanted = format!("{stem}.{ext}");
        // 1. Direct files: the root itself, its textures sub-folders and the
        // shared GLOBAL/Textures folders above it.
        let mut direct: Vec<PathBuf> = Vec::new();
        for root in roots {
            for sub in ["", "textures", "Textures", "TEXTURES"] {
                let dir = if sub.is_empty() {
                    root.clone()
                } else {
                    root.join(sub)
                };
                if let Some(found) = direct_file_ci(&dir, &wanted) {
                    if !direct.contains(&found) {
                        direct.push(found);
                    }
                }
            }
            let mut ancestor = root.parent();
            for _ in 0..4 {
                if let Some(dir) = ancestor {
                    for sub in ["GLOBAL/Textures", "Global/Textures", "global/textures"] {
                        let candidate = dir.join(sub);
                        if let Some(found) = direct_file_ci(&candidate, &wanted) {
                            if !direct.contains(&found) {
                                direct.push(found);
                            }
                        }
                    }
                    ancestor = dir.parent();
                }
            }
        }
        // 2. If there is no direct hit, search the shape's own folder, then
        // its textures sub-folders, with limited depth. Do not scan sibling
        // trainsets, because they often carry different textures with the
        // same name.
        if direct.is_empty() {
            for root in roots.iter().take(1) {
                for sub in ["textures", "Textures", "TEXTURES", ""] {
                    let dir = if sub.is_empty() {
                        root.clone()
                    } else {
                        root.join(sub)
                    };
                    if let Some(found) = find_file_ci(&dir, &wanted, 0) {
                        if !direct.contains(&found) {
                            direct.push(found);
                        }
                    }
                }
            }
        }
        for path in direct {
            if ext == "ppm" && !marker {
                last_error = Some("PPM texture is only used in a CC0-marked folder".to_string());
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                last_error = Some(format!("cannot read {wanted}"));
                continue;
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
                Err(reason) => {
                    last_error = Some(format!("{wanted}: {reason}"));
                }
            }
        }
    }
    match last_error {
        Some(reason) => {
            crate::content::missing_resource(
                "Textures",
                roots
                    .first()
                    .map(|root| root.join(texture_name))
                    .unwrap_or_else(|| PathBuf::from(texture_name)),
                &format!(
                    "texture {texture_name} could not be decoded ({reason}); caller uses a placeholder pattern or skips it"
                ),
            );
            Err(reason)
        }
        None => {
            crate::content::missing_resource(
                "Textures",
                roots
                    .first()
                    .map(|root| root.join(texture_name))
                    .unwrap_or_else(|| PathBuf::from(texture_name)),
                &format!(
                    "texture {texture_name} not found; caller uses a placeholder pattern or skips it"
                ),
            );
            Ok(None)
        }
    }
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
        if let Some(path) = direct_file_ci(&dir, &wanted) {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Some(image) = parse_ppm(&bytes) {
                    return Some(image);
                }
            }
        }
    }
    None
}
