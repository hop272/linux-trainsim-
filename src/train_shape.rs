use super::mesh::VehicleColors;
use super::*;
use crate::shape_parts::animated_bogie_roots;
use crate::texture_util::mip_image;
use std::path::PathBuf;

/// Build a simple tangent-space normal map from the luminance of a colour
/// texture, so rolling stock and containers catch light on ribs and seams.
fn normal_from_rgba(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    if w < 2 || h < 2 || pixels.len() < w * h * 4 {
        return vec![128, 128, 255, 255].repeat(w.max(1) * h.max(1));
    }
    let lum = |x: usize, y: usize| -> f32 {
        let i = (y * w + x) * 4;
        (pixels[i] as f32 * 0.30 + pixels[i + 1] as f32 * 0.59 + pixels[i + 2] as f32 * 0.11)
            / 255.0
    };
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let xl = if x == 0 { w - 1 } else { x - 1 };
            let xr = if x + 1 == w { 0 } else { x + 1 };
            let yu = if y == 0 { h - 1 } else { y - 1 };
            let yd = if y + 1 == h { 0 } else { y + 1 };
            let dx = (lum(xl, y) - lum(xr, y)) * 1.4;
            let dy = (lum(x, yu) - lum(x, yd)) * 1.4;
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let i = (y * w + x) * 4;
            out[i] = ((dx / len * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            out[i + 1] = ((dy / len * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            out[i + 2] = ((1.0 / len * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            out[i + 3] = 255;
        }
    }
    out
}

/// True for the simple container FreightAnim shapes (40/48/53 ft boxes).
fn is_container_shape(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("container") || lower.starts_with("40ft_iso")
}

/// Real container load shapes that exist in the trainset folder, so empty
/// well cars pick real shapes from the route instead of a fixed short list.
fn available_container_shapes(folder: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_shape = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("s"));
            if !is_shape {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_container_shape(name) {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out
}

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
    let mut shape_cache: HashMap<String, Result<Vec<ShapeMeshPart>, String>> = HashMap::new();
    for (index, vehicle) in spec.vehicles.iter().enumerate() {
        let center_offset = spec.vehicle_center_offset(index);
        let physics = spec.vehicle_physics(index);
        // Place the vehicle from the fitted rail frame, like the running
        // train. The root sits on the rail top centre line and the body
        // follows the rail cant, never the ballast bed or the ground.
        let frame = state
            .runtime
            .cars
            .get(index)
            .and_then(|c| c.frame.clone())
            .unwrap_or_else(|| {
                crate::physics::spawn_frame(&physics, &track, state.s_front - center_offset)
            });
        let root = commands
            .spawn((
                Vehicle {
                    center_offset,
                    car_index: index,
                },
                Transform::from_translation(frame.root_origin())
                    .with_rotation(frame.body_rotation()),
                Visibility::default(),
            ))
            .id();

        // The second DMU car, the trailing HST power car and the trailing
        // Pendolino driving car have their cab at the rear end.
        let last = spec.vehicles.len().saturating_sub(1);
        let cab_at_front = match vehicle.kind {
            VehicleKind::DmuCar => index == 0 || spec.kind != crate::trains::TrainKind::Dmu,
            VehicleKind::PowerCar | VehicleKind::Loco => index == 0 || index != last,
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
                // Match each shape bogie matrix to a fitted bogie. Shape +Z is
                // forward, so bogie anchors sorted by Z follow the bogie
                // offsets in `place_car` order.
                let bogie_offsets = physics.bogie_offsets_m();
                let mut roots: Vec<(usize, f32)> = parts
                    .iter()
                    .filter_map(|p| p.bogie_root.map(|r| (r, p.anchor.z)))
                    .collect();
                roots.sort_by(|a, b| a.1.total_cmp(&b.1));
                roots.dedup_by_key(|(r, _)| *r);
                let mut bogie_map: HashMap<usize, usize> = HashMap::new();
                if roots.len() == bogie_offsets.len() {
                    for (rank, (root_matrix, _)) in roots.iter().enumerate() {
                        bogie_map.insert(*root_matrix, rank);
                    }
                } else {
                    for (root_matrix, z) in &roots {
                        let best = bogie_offsets
                            .iter()
                            .enumerate()
                            .min_by(|(_, a), (_, b)| (*a - *z).abs().total_cmp(&(*b - *z).abs()))
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        bogie_map.insert(*root_matrix, best);
                    }
                }
                commands.entity(root).with_children(|p| {
                    for part in parts {
                        if let Some(root_matrix) = part.bogie_root {
                            let bogie = bogie_map.get(&root_matrix).copied().unwrap_or(0);
                            p.spawn((
                                Mesh3d(part.mesh.clone()),
                                MeshMaterial3d(part.material.clone()),
                                Transform::default(),
                                RollingPart {
                                    car_index: index,
                                    bogie,
                                    axle: None,
                                    local_offset: Vec3::ZERO,
                                    base_rot: Quat::IDENTITY,
                                    root_pivot: Some(part.anchor),
                                    rest_rot: part.rest_rot,
                                    group_rot: Quat::IDENTITY,
                                },
                            ));
                        } else {
                            p.spawn((
                                Mesh3d(part.mesh.clone()),
                                MeshMaterial3d(part.material.clone()),
                                Transform::default(),
                            ));
                        }
                    }
                });
                continue;
            }
        }

        let l = vehicle.length_m;
        let dir = if cab_at_front { 1.0_f32 } else { -1.0 };

        let colors = VehicleColors::new(&mut materials, &mut images, vehicle.livery);

        commands.entity(root).with_children(|p| {
            mesh::build_vehicle_body(p, meshes.as_mut(), &colors, vehicle, l, dir, index);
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

/// One rendered mesh of a vehicle shape, with its OpenRails part binding.
pub(super) struct ShapeMeshPart {
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
    /// Bogie root matrix index when this part moves with a bogie.
    pub bogie_root: Option<usize>,
    /// Bogie pivot in the fitted shape frame (relative to the vehicle root).
    pub anchor: Vec3,
    /// Rest orientation of the bogie matrix in the shape frame.
    pub rest_rot: Quat,
}

/// Matrix bindings, fitted anchor points and rest rotations for one shape.
struct PartMap {
    bogie_roots: Vec<Option<usize>>,
    anchors: Vec<[f32; 3]>,
    rest_rots: Vec<Quat>,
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
    parts: &mut Vec<ShapeMeshPart>,
    container_fix: bool,
    part_map: Option<&PartMap>,
) -> Result<(), String> {
    let image_count = shape.images.len().max(1);
    let mut groups: Vec<(usize, Option<usize>, Vec<u32>, Vec3, Quat)> = Vec::new();
    for (tri_index, tri) in shape.indices.chunks_exact(3).enumerate() {
        let material = shape
            .tri_material
            .get(tri_index)
            .and_then(|m| *m)
            .unwrap_or(0);
        let material = if material < image_count { material } else { 0 };
        let matrix = shape.tri_matrix.get(tri_index).copied().unwrap_or(0);
        let bogie_root = part_map.and_then(|pm| pm.bogie_roots.get(matrix).copied().flatten());
        let anchor = bogie_root
            .and_then(|root| part_map.and_then(|pm| pm.anchors.get(root)))
            .map(|a| Vec3::from_array(*a))
            .unwrap_or(Vec3::ZERO);
        let rest_rot = bogie_root
            .and_then(|root| part_map.and_then(|pm| pm.rest_rots.get(root)))
            .copied()
            .unwrap_or(Quat::IDENTITY);
        if let Some((_, _, list, _, _)) = groups
            .iter_mut()
            .find(|(m, b, _, _, _)| *m == material && *b == bogie_root)
        {
            list.extend_from_slice(tri);
        } else {
            groups.push((material, bogie_root, tri.to_vec(), anchor, rest_rot));
        }
    }
    if groups.is_empty() {
        return Err("shape has no material groups".to_string());
    }
    for (material_index, bogie_root, indices, anchor, rest_rot) in groups {
        let mesh = shape_group_mesh(shape, positions, normals, &indices, container_fix);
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
                    let normal_pixels = normal_from_rgba(width, height, &pixels);
                    // Normal maps are stored at half resolution: they keep
                    // the rib and seam relief but use a quarter of the memory.
                    let (nw, nh, np) =
                        crate::texture_util::downsample_half(width, height, &normal_pixels);
                    let handle = images.add(mip_image(width, height, pixels, true, 8, true));
                    let normal_handle = images.add(mip_image(nw, nh, np, false, 8, true));
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        normal_map_texture: Some(normal_handle),
                        perceptual_roughness: 0.62,
                        // No environment map is bound, so metal would turn
                        // black; keep paint and wood fully diffuse.
                        metallic: 0.0,
                        reflectance: 0.45,
                        cull_mode: None,
                        double_sided: false,
                        alpha_mode: if has_alpha_cutout {
                            AlphaMode::Mask(0.42)
                        } else {
                            AlphaMode::Opaque
                        },
                        ..default()
                    })
                }
                Ok(None) => {
                    let texture_path = roots
                        .first()
                        .map(|root| root.join(texture))
                        .unwrap_or_else(|| PathBuf::from(texture));
                    content::missing_resource(
                        "Trains",
                        texture_path,
                        &format!(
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
                        double_sided: false,
                        ..default()
                    })
                }
                Err(reason) => {
                    let texture_path = roots
                        .first()
                        .map(|root| root.join(texture))
                        .unwrap_or_else(|| PathBuf::from(texture));
                    content::missing_resource(
                        "Trains",
                        texture_path,
                        &format!(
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
                        double_sided: false,
                        ..default()
                    })
                }
            }
        } else {
            materials.add(StandardMaterial {
                base_color: Color::srgb(0.55, 0.56, 0.6),
                perceptual_roughness: 0.75,
                cull_mode: None,
                double_sided: false,
                ..default()
            })
        };
        parts.push(ShapeMeshPart {
            mesh: mesh_handle,
            material,
            bogie_root,
            anchor,
            rest_rot,
        });
    }
    Ok(())
}

/// Build one Bevy mesh for the triangles in `indices` (one material group).
/// When `container_fix` is true, the container top faces get new UVs that
/// sample the container's own livery band instead of the atlas door panel
/// (which is plain or white), so the lettering and colour show all round
/// from the chase view above the train.
pub(super) fn shape_group_mesh(
    shape: &ShapeData,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
    container_fix: bool,
) -> Mesh {
    if container_fix {
        // Bounds for mapping roof corners to the livery strip.
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for p in positions {
            let v = Vec3::from_array(*p);
            min = min.min(v);
            max = max.max(v);
        }
        let size = (max - min).max(Vec3::splat(0.01));
        let normal_at = |i: u32| -> Vec3 {
            if normals.len() == positions.len() {
                Vec3::from_array(normals[i as usize]).normalize_or_zero()
            } else {
                Vec3::ZERO
            }
        };
        let mut vpos: Vec<[f32; 3]> = Vec::with_capacity(indices.len());
        let mut vnorm: Vec<[f32; 3]> = Vec::with_capacity(indices.len());
        let mut vuv: Vec<[f32; 2]> = Vec::with_capacity(indices.len());
        let mut vidx: Vec<u32> = Vec::with_capacity(indices.len());
        for tri in indices.chunks_exact(3) {
            let a = Vec3::from_array(positions[tri[0] as usize]);
            let b = Vec3::from_array(positions[tri[1] as usize]);
            let c = Vec3::from_array(positions[tri[2] as usize]);
            let mut tn = (b - a).cross(c - a);
            let mut tn_avg = (normal_at(tri[0]) + normal_at(tri[1]) + normal_at(tri[2])) / 3.0;
            if tn_avg == Vec3::ZERO {
                tn_avg = tn.normalize_or_zero();
            }
            let up = tn_avg.y;
            // Use an outward face normal so every container face is lit.
            let centre = (min + max) * 0.5;
            let face_mid = (a + b + c) / 3.0;
            let mut face_normal = tn.normalize_or_zero();
            if face_normal.dot(face_mid - centre) < 0.0 {
                face_normal = -face_normal;
            }
            if face_normal == Vec3::ZERO {
                face_normal = tn_avg.normalize_or_zero();
            }
            for &i in tri {
                let p = Vec3::from_array(positions[i as usize]);
                let n = [face_normal.x, face_normal.y, face_normal.z];
                let mut uv = shape.uvs.get(i as usize).copied().unwrap_or([0.0, 0.0]);
                if up > 0.55 {
                    // Top face: map along the length (z) and across the width
                    // (x) onto the livery band of the container atlas.
                    let along = ((p.z - min.z) / size.z).clamp(0.0, 1.0);
                    let across = ((p.x - min.x) / size.x).clamp(0.0, 1.0);
                    // Livery band at the top of the container atlas, as
                    // stage-13 mapped it (along runs the same way now that
                    // the camera gives the OpenRails view).
                    uv = [along, 0.805 + across * 0.16];
                } else if up < -0.55 {
                    // Underside: keep dark door/roof colour instead of white.
                    let along = ((p.z - min.z) / size.z).clamp(0.0, 1.0);
                    let across = ((p.x - min.x) / size.x).clamp(0.0, 1.0);
                    uv = [along, 0.41 + across * 0.16];
                }
                vidx.push(vpos.len() as u32);
                vpos.push(positions[i as usize]);
                vnorm.push(n);
                vuv.push(uv);
            }
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vpos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vnorm);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, vuv);
        mesh.insert_indices(Indices::U32(vidx));
        return mesh;
    }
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
    // OpenRails keeps the UV values from the shape file. The camera's
    // mirrored projection supplies the OpenRails view, so no U flip is needed.
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shape.uvs.clone());
    mesh.insert_indices(Indices::U32(indices.to_vec()));
    mesh
}

pub(super) fn image_from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Image {
    mip_image(width, height, pixels, true, 8, true)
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
) -> Result<Vec<ShapeMeshPart>, String> {
    let shape = match shapes::load_shape(folder, shape_name) {
        Ok(shape) if shape.triangle_count() > 0 => shape,
        Ok(_) => {
            let reason = "shape has no triangles".to_string();
            content::missing_resource(
                "Trains",
                folder.join(shape_name),
                &format!("vehicle shape {shape_name}: {reason}; using box fallback"),
            );
            return Err(reason);
        }
        Err(reason) => {
            content::missing_resource(
                "Trains",
                folder.join(shape_name),
                &format!(
                    "vehicle shape {shape_name} in {}: {reason}; using box fallback",
                    folder.display()
                ),
            );
            return Err(reason);
        }
    };

    let mut positions = shape.positions.clone();
    // OpenRails keeps the MSTS X axis for shapes and negates Z; the camera's
    // mirrored projection gives the same displayed view as OpenRails.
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
    let bogie_roots = animated_bogie_roots(&shape.matrix_names, &shape.matrix_parents);
    let anchors: Vec<[f32; 3]> = shape
        .matrix_translations
        .iter()
        .map(|t| {
            [
                (t[0] - fit_centre.x) * fit_scale,
                (t[1] - fit_centre.y) * fit_scale,
                (t[2] - fit_centre.z) * fit_scale,
            ]
        })
        .collect();
    let rest_rots: Vec<Quat> = shape
        .matrix_rotations
        .iter()
        .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
        .collect();
    let part_map = PartMap {
        bogie_roots,
        anchors,
        rest_rots,
    };
    if let Err(reason) = push_shape_parts(
        &shape,
        &positions,
        &normals,
        shape_name,
        &roots,
        materials,
        images,
        meshes,
        &mut parts,
        false,
        Some(&part_map),
    ) {
        content::missing_resource(
            "Trains",
            folder.join(shape_name),
            &format!("vehicle shape {shape_name}: {reason}; using box fallback"),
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
            // Use every real container shape the route trainset has, not a
            // fixed list, so empty well cars carry real route loads.
            let mut candidates = available_container_shapes(folder);
            if candidates.is_empty() {
                for name in [
                    "53ftcontainer1a.s",
                    "53ftcontainer1b.s",
                    "53ftcontainer1c.s",
                    "53ftcontainer1d.s",
                    "48ftcontainer2.s",
                    "40ft_ISO1.s",
                ] {
                    if roots.iter().any(|r| r.join(name).is_file()) {
                        candidates.push(name.to_string());
                    }
                }
            }
            if !candidates.is_empty() {
                let hash = wagon_label
                    .bytes()
                    .fold(0usize, |a, b| a.wrapping_add(b as usize));
                let pick = candidates[(hash + (hash >> 3)) % candidates.len()].clone();
                load_shapes.push(pick);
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
                // Container box loads get the roof livery UV fix; other
                // loads (trailers, machinery) keep their own UVs.
                let container_fix = is_container_shape(&anim_name) && load.triangle_count() <= 60;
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
                    container_fix,
                    None,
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
