use super::mesh::VehicleColors;
use super::*;
use std::path::PathBuf;

pub fn spawn_train(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    track: Res<TrackPath>,
    state: Res<TrainState>,
) {
    let spec = &state.train;
    // Real OpenRails shapes are loaded once per shape and length, then shared
    // by every vehicle that uses the same shape.
    let mut shape_cache: HashMap<
        String,
        Result<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>, String>,
    > = HashMap::new();
    for (index, vehicle) in spec.vehicles.iter().enumerate() {
        let center_offset = spec.vehicle_center_offset(index);
        let sample = track.sample(state.s_front - center_offset);
        let root = commands
            .spawn((
                Vehicle { center_offset },
                Transform::from_translation(sample.position)
                    .with_rotation(Quat::from_rotation_y(sample.heading)),
                Visibility::default(),
            ))
            .id();

        // The second DMU car has its cab at the rear end.
        let cab_at_front = match vehicle.kind {
            VehicleKind::DmuCar => index == 0 || spec.kind != crate::trains::TrainKind::Dmu,
            _ => true,
        };

        // Draw the vehicle's own `.s` shape when the `.eng` / `.wag` names
        // one. A shape that cannot be read falls back to the box below.
        if let (Some(shape_name), Some(folder)) =
            (vehicle.shape.as_deref(), vehicle.shape_folder.as_deref())
        {
            let key = format!(
                "{}|{}|{}|{:.2}",
                folder.display(),
                shape_name.to_ascii_lowercase(),
                vehicle.label.to_ascii_lowercase(),
                vehicle.length_m
            );
            if !shape_cache.contains_key(&key) {
                let built = build_vehicle_shape(
                    folder,
                    shape_name,
                    vehicle.length_m,
                    &vehicle.label,
                    materials.as_mut(),
                    images.as_mut(),
                    meshes.as_mut(),
                );
                shape_cache.insert(key.clone(), built);
            }
            if let Some(Ok(parts)) = shape_cache.get(&key) {
                commands.entity(root).with_children(|p| {
                    for (mesh, material) in parts {
                        p.spawn((
                            Mesh3d(mesh.clone()),
                            MeshMaterial3d(material.clone()),
                            Transform::default(),
                        ));
                    }
                });
                continue;
            }
        }

        let l = vehicle.length_m;
        let dir = if cab_at_front { 1.0_f32 } else { -1.0 };

        let colors = VehicleColors::new(&mut materials, vehicle.livery);

        commands.entity(root).with_children(|p| {
            mesh::build_vehicle_body(p, meshes.as_mut(), &colors, vehicle, l, dir);
        });
    }
}

// --- OpenRails vehicle shapes -----------------------------------------------

/// Scale and centre used to fit a main vehicle shape to `target_len`.
/// Freight animation shapes use the same fit so they stay aligned with the
/// wagon body, because OpenRails places both at the same wagon origin.
fn shape_fit(positions: &[[f32; 3]], target_len: f32) -> (f32, Vec3) {
    if positions.is_empty() {
        return (1.0, Vec3::ZERO);
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for p in positions.iter() {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            continue;
        }
        min = min.min(Vec3::from_array(*p));
        max = max.max(Vec3::from_array(*p));
    }
    if !min.is_finite() || !max.is_finite() {
        return (1.0, Vec3::ZERO);
    }
    let z_extent = (max.z - min.z).max(0.0);
    let scale = if target_len.is_finite() && target_len > 0.5 && (z_extent < 1.0 || z_extent > 80.0)
    {
        target_len / z_extent.max(0.01)
    } else {
        1.0
    };
    let centre = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
    (scale, centre)
}

fn apply_shape_fit(positions: &mut [[f32; 3]], scale: f32, centre: Vec3) {
    for p in positions.iter_mut() {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            *p = [0.0, 0.0, 0.0];
            continue;
        }
        *p = [
            (p[0] - centre.x) * scale,
            (p[1] - centre.y) * scale,
            (p[2] - centre.z) * scale,
        ];
    }
}

/// Move and (when clearly needed) scale shape positions so the model is
/// centred in X/Z with its bottom at y = 0, ready to sit on the rail top.
/// Returns the scale applied.
pub(super) fn fit_shape_positions(positions: &mut [[f32; 3]], target_len: f32) -> f32 {
    let (scale, centre) = shape_fit(positions, target_len);
    apply_shape_fit(positions, scale, centre);
    scale
}

fn decode_wag_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) || (bytes.len() >= 2 && bytes[1] == 0) {
        let start = usize::from(bytes.starts_with(&[0xFF, 0xFE])) * 2;
        let units: Vec<u16> = bytes[start..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes)
            .trim_start_matches('\u{feff}')
            .to_string()
    }
}

/// Legacy MSTS `FreightAnim ( shape.s max min )` shape names from the wagon
/// file named by the consist's `WagonData` label. `_LD` / `_MT` wagons often
/// share one main shape and differ only by this load shape.
fn freight_anim_shapes(folder: &Path, label: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let wanted = format!("{}.wag", label.to_ascii_lowercase());
    let mut wag = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_wag = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wag"));
        if !is_wag {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name == wanted {
            wag = Some(path);
            break;
        }
    }
    let Some(wag) = wag else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(&wag) else {
        return Vec::new();
    };
    let text = decode_wag_text(&bytes);
    let root = crate::openrails::Node {
        name: String::new(),
        args: Vec::new(),
        children: crate::openrails::parse_text(&text),
    };
    let mut found = Vec::new();
    root.collect("FreightAnim", &mut found);
    let mut out: Vec<String> = Vec::new();
    for node in found {
        let Some(arg) = node.first_arg() else {
            continue;
        };
        let name = arg.trim().trim_matches('"').replace('\\', "/");
        if !name.is_empty() && !out.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    }
    out
}

/// Build the mesh and textured material for the triangles of one shape
/// material group. Shared by the main vehicle shape and its freight load.
#[allow(clippy::too_many_arguments)]
fn push_shape_parts(
    shape: &ShapeData,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    shape_name: &str,
    roots: &[PathBuf],
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
    parts: &mut Vec<(Handle<Mesh>, Handle<StandardMaterial>)>,
) -> Result<(), String> {
    let groups = shapes::material_groups(shape);
    if groups.is_empty() {
        return Err("shape has no material groups".to_string());
    }
    for (material_index, indices) in groups {
        let mesh = shape_group_mesh(shape, positions, normals, &indices);
        let mesh_handle = meshes.add(mesh);
        let material = if let Some(texture) = shape.images.get(material_index) {
            // Reject texture references that exist only as another trainset's
            // file: the roots list puts this shape folder first.
            match shapes::load_route_texture_in(roots, texture) {
                Ok(Some((width, height, pixels))) => {
                    // Only cut out pixels when the texture truly has a
                    // transparent background. Some cab/interior textures store
                    // soft shading in alpha but must stay opaque; masking them
                    // would punch holes in the body.
                    let texels = (width as usize).saturating_mul(height as usize).max(1);
                    let clear = pixels.chunks_exact(4).filter(|p| p[3] < 16).count();
                    let has_alpha_cutout = clear * 200 > texels;
                    let image = image_from_rgba(width, height, pixels);
                    let handle = images.add(image);
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.72,
                        metallic: 0.0,
                        cull_mode: None,
                        double_sided: true,
                        alpha_mode: if has_alpha_cutout {
                            AlphaMode::Mask(0.5)
                        } else {
                            AlphaMode::Opaque
                        },
                        ..default()
                    })
                }
                Ok(None) => {
                    content::problem(
                        "Trains",
                        format!(
                            "vehicle shape {shape_name}: texture {texture} not found; using placeholder pattern"
                        ),
                    );
                    let (width, height, pixels) = shapes::placeholder_texture(texture);
                    let handle = images.add(image_from_rgba(width, height, pixels));
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.9,
                        cull_mode: None,
                        double_sided: true,
                        ..default()
                    })
                }
                Err(reason) => {
                    content::problem(
                        "Trains",
                        format!(
                            "vehicle shape {shape_name}: texture {texture} failed ({reason}); using placeholder pattern"
                        ),
                    );
                    let (width, height, pixels) = shapes::placeholder_texture(texture);
                    let handle = images.add(image_from_rgba(width, height, pixels));
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        perceptual_roughness: 0.9,
                        cull_mode: None,
                        double_sided: true,
                        ..default()
                    })
                }
            }
        } else {
            materials.add(StandardMaterial {
                base_color: Color::srgb(0.55, 0.56, 0.6),
                perceptual_roughness: 0.75,
                cull_mode: None,
                double_sided: true,
                ..default()
            })
        };
        parts.push((mesh_handle, material));
    }
    Ok(())
}

/// Build one Bevy mesh for the triangles in `indices` (one material group).
pub(super) fn shape_group_mesh(
    shape: &ShapeData,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.to_vec());
    let normals: Vec<[f32; 3]> = if normals.len() == positions.len() {
        normals.to_vec()
    } else {
        // Average the triangle normals over the vertices that use them.
        let mut sums = vec![Vec3::ZERO; positions.len()];
        for tri in indices.chunks_exact(3) {
            let a = Vec3::from(positions[tri[0] as usize]);
            let b = Vec3::from(positions[tri[1] as usize]);
            let c = Vec3::from(positions[tri[2] as usize]);
            let n = (b - a).cross(c - a);
            for i in tri {
                sums[*i as usize] += n;
            }
        }
        sums.into_iter()
            .map(|n| {
                let n = n.normalize_or_zero();
                if n == Vec3::ZERO {
                    [0.0, 1.0, 0.0]
                } else {
                    [n.x, n.y, n.z]
                }
            })
            .collect()
    };
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shape.uvs.clone());
    mesh.insert_indices(Indices::U32(indices.to_vec()));
    mesh
}

pub(super) fn image_from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Load a vehicle shape and build one mesh and textured material per shape
/// material. Missing or unreadable textures use a visible placeholder pattern
/// so the shape still draws. Logs the result to the content report once.
pub(super) fn build_vehicle_shape(
    folder: &Path,
    shape_name: &str,
    target_len: f32,
    wagon_label: &str,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    meshes: &mut Assets<Mesh>,
) -> Result<Vec<(Handle<Mesh>, Handle<StandardMaterial>)>, String> {
    let shape = match shapes::load_shape(folder, shape_name) {
        Ok(shape) if shape.triangle_count() > 0 => shape,
        Ok(_) => {
            let reason = "shape has no triangles".to_string();
            content::problem(
                "Trains",
                format!("vehicle shape {shape_name}: {reason}; using box fallback"),
            );
            return Err(reason);
        }
        Err(reason) => {
            content::problem(
                "Trains",
                format!(
                    "vehicle shape {shape_name} in {}: {reason}; using box fallback",
                    folder.display()
                ),
            );
            return Err(reason);
        }
    };

    let mut positions = shape.positions.clone();
    let (fit_scale, fit_centre) = shape_fit(&positions, target_len);
    apply_shape_fit(&mut positions, fit_scale, fit_centre);
    let mut normals = shape.normals.clone();
    if normals.len() != positions.len() {
        normals.clear();
    }

    let mut parts = Vec::new();
    // Search the shape folder first, then its trainset and parents (common
    // textures and GLOBAL/Textures). OpenRails stores most train textures
    // beside the shape, while shared wheels/trucks live in GLOBAL/Textures.
    let mut roots = vec![folder.to_path_buf()];
    let mut ancestor = folder.parent();
    for _ in 0..4 {
        if let Some(dir) = ancestor {
            roots.push(dir.to_path_buf());
            ancestor = dir.parent();
        }
    }
    if let Err(reason) = push_shape_parts(
        &shape, &positions, &normals, shape_name, &roots, materials, images, meshes, &mut parts,
    ) {
        content::problem(
            "Trains",
            format!("vehicle shape {shape_name}: {reason}; using box fallback"),
        );
        return Err(reason);
    }
    let main_parts = parts.len();

    // Legacy MSTS FreightAnim load shapes (containers, trailers, wrapped
    // loads). OpenRails draws the load shape at the same wagon origin as the
    // main shape; it is already modelled at the right height and length.
    let mut load_shapes = freight_anim_shapes(folder, wagon_label);
    // Empty intermodal well cars in this route (RTTX/DTTX wagons without a
    // FreightAnim line) still belong to a container train in the game view.
    // Give them a load shape from the same trainset so the BNSF Intermodal
    // train shows real containers with livery instead of bare wells.
    if load_shapes.is_empty() {
        let lower = shape_name.to_ascii_lowercase();
        if lower.starts_with("rttx") || lower.starts_with("dttx") {
            let candidates = [
                "53ftcontainer1a.s",
                "53ftcontainer1b.s",
                "53ftcontainer1c.s",
                "53ftcontainer1d.s",
                "48ftcontainer2.s",
                "40ft_ISO1.s",
            ];
            let hash = wagon_label
                .bytes()
                .fold(0usize, |a, b| a.wrapping_add(b as usize));
            for i in 0..candidates.len() {
                let name = candidates[(hash + i) % candidates.len()];
                if roots.iter().any(|r| r.join(name).is_file()) {
                    load_shapes.push(name.to_string());
                    break;
                }
            }
        }
    }
    for anim_name in load_shapes {
        match shapes::load_shape_in(&roots, &anim_name) {
            Ok(load) if load.triangle_count() > 0 => {
                let mut load_positions = load.positions.clone();
                apply_shape_fit(&mut load_positions, fit_scale, fit_centre);
                let mut load_normals = load.normals.clone();
                if load_normals.len() != load_positions.len() {
                    load_normals.clear();
                }
                match push_shape_parts(
                    &load,
                    &load_positions,
                    &load_normals,
                    shape_name,
                    &roots,
                    materials,
                    images,
                    meshes,
                    &mut parts,
                ) {
                    Ok(()) => content::info(
                        "Trains",
                        format!(
                            "vehicle shape {shape_name}: freight animation {anim_name}: {} triangles, {} image(s)",
                            load.triangle_count(),
                            load.images.len()
                        ),
                    ),
                    Err(reason) => content::problem(
                        "Trains",
                        format!(
                            "vehicle shape {shape_name}: freight animation {anim_name}: {reason}; skipped"
                        ),
                    ),
                }
            }
            Ok(_) => content::problem(
                "Trains",
                format!(
                    "vehicle shape {shape_name}: freight animation {anim_name} has no triangles; skipped"
                ),
            ),
            Err(reason) => content::problem(
                "Trains",
                format!(
                    "vehicle shape {shape_name}: freight animation {anim_name} could not be read ({reason}); skipped"
                ),
            ),
        }
    }

    content::info(
        "Trains",
        format!(
            "vehicle shape {shape_name}: {} points, {} triangles, {} material group(s), {} image(s), {} part(s) including {} freight load part(s)",
            shape.positions.len(),
            shape.triangle_count(),
            main_parts,
            shape.images.len(),
            parts.len(),
            parts.len().saturating_sub(main_parts)
        ),
    );
    Ok(parts)
}
