//! OpenRails cab view driven by the content's `.cvf`, `CABVIEW` textures and
//! optional `CABVIEW3D` shape.
//!
//! The 2D path draws the cab background ACE and each CVF control in Bevy UI
//! on top of the 3D world, laid out with the same height-fit and control
//! formulas as OpenRails. The 3D path places the content's cab shape and
//! puts the camera at `ORTS3DCabHeadPos`. Missing cab files leave the old
//! built-in fallback cab in place and show a notice on screen.

use bevy::{
    asset::RenderAssetUsages,
    image::ImageSampler,
    input::mouse::MouseButton,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    ui::{UiTransform, widget::NodeImageMode},
    window::PrimaryWindow,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use crate::{
    camera::CameraMode,
    camera::CameraRig,
    openrails::cvf::{self, CabControl, CabDefinition, ControlKind},
    openrails::shapes::{self, ShapeData},
    route::TrackPath,
    settings::SessionEntity,
    texture_util::mip_image,
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState, Vehicle},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CabStatus {
    Loaded2D,
    Loaded3D,
    Missing,
}

#[derive(Component)]
pub(crate) enum CabUiPart {
    Root,
    Background,
    Digital(usize),
    Sprite(usize),
    Dial(usize),
    Gauge(usize),
    Warning,
}

#[derive(Component)]
pub(crate) struct Cab3DRoot;

#[derive(Resource)]
pub struct OpenRailsCab {
    status: CabStatus,
    pub title: String,
    pub reason: String,
    is_3d: bool,
    def: CabDefinition,
    pub eye_local: Vec3,
    pub base_yaw: f32,
    pub base_pitch: f32,
    pub yaw_limit: f32,
    pub pitch_limit: f32,
    bg_size: (u32, u32),
    tex_dims: HashMap<usize, (u32, u32)>,
    root_ui: Entity,
    warning: Entity,
    cab3d: Option<Entity>,
    elapsed_s: f32,
    last_speed_mps: f32,
    accel_mps2: f32,
}

impl OpenRailsCab {
    pub fn real_cab(&self) -> bool {
        self.status != CabStatus::Missing
    }

    pub fn is_3d_cab(&self) -> bool {
        self.is_3d
    }
}

fn ui_image(width: u32, height: u32, pixels: Vec<u8>) -> Image {
    let mut image = Image::new(
        Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    image.sampler = ImageSampler::linear();
    image
}

fn find_dir_ci(parent: &Path, name: &str) -> Option<PathBuf> {
    let direct = parent.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            return Some(path);
        }
    }
    None
}

fn find_file_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            return Some(path);
        }
    }
    None
}

/// Find a file named by an `.eng` or CVF block under `folder/<subdir>` or
/// `folder`, with case-insensitive fallback for content authored on Windows.
fn resolve_cab_file(folder: &Path, subdir: &str, rel: &str) -> Option<PathBuf> {
    let norm = rel.trim().trim_matches('"').replace('\\', "/");
    if norm.is_empty() {
        return None;
    }
    let name = Path::new(&norm).file_name()?.to_str()?;
    let dir = find_dir_ci(folder, subdir).unwrap_or_else(|| folder.join(subdir));
    // Direct path under the cab folder, then with .. collapsed by the OS.
    let direct = dir.join(&norm);
    if direct.is_file() {
        return Some(direct);
    }
    if let Some(found) = find_file_ci(&dir, name) {
        return Some(found);
    }
    let under_folder = folder.join(&norm);
    if under_folder.is_file() {
        return Some(under_folder);
    }
    if let Some(found) = find_file_ci(folder, name) {
        return Some(found);
    }
    None
}

fn load_texture(
    roots: &[PathBuf],
    file: &str,
    images: &mut Assets<Image>,
    cache: &mut HashMap<String, Option<(Handle<Image>, u32, u32)>>,
) -> Option<(Handle<Image>, u32, u32)> {
    let key = file.to_ascii_lowercase();
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let loaded = match shapes::load_route_texture_in(roots, file) {
        Ok(Some((w, h, pixels))) => {
            let handle = images.add(ui_image(w, h, pixels));
            Some((handle, w, h))
        }
        _ => None,
    };
    cache.insert(key, loaded.clone());
    loaded
}

#[derive(Debug, Clone, Copy)]
struct CabLayout {
    cab_w: f32,
    cab_h: f32,
    xr: f32,
    yr: f32,
    off_x: f32,
    off_y: f32,
    ex_x: f32,
    ex_y: f32,
}

/// Fit the CVF background (normally 640x480 = 4:3) into the window with the
/// same excess-height crop OpenRails uses (`AdjustCabHeight`).
fn cab_layout(window_w: f32, window_h: f32, ratio: f32) -> CabLayout {
    let ratio = if ratio.is_finite() && ratio > 0.1 {
        ratio
    } else {
        0.75
    };
    let current = window_h / window_w.max(1.0);
    let mut cab_w = window_w;
    let mut cab_h = window_h;
    let mut off_x = 0.0;
    let mut off_y = 0.0;
    let mut ex_x = 0.0;
    let mut ex_y = 0.0;
    if current < ratio {
        let exceeds = (ratio * window_w - window_h).round().max(0.0);
        cab_h = window_h + exceeds;
        off_y = -exceeds / 2.0;
        ex_y = exceeds;
    } else if current > ratio {
        let exceeds = (window_h / ratio - window_w).round().max(0.0);
        cab_w = window_w + exceeds;
        off_x = exceeds / 2.0;
        ex_x = exceeds;
    }
    CabLayout {
        cab_w,
        cab_h,
        xr: cab_w / 640.0,
        yr: cab_h / 480.0,
        off_x,
        off_y,
        ex_x,
        ex_y,
    }
}

fn color_srgba(c: [u8; 4]) -> Color {
    Color::srgba(
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        c[3] as f32 / 255.0,
    )
}

fn traction_fraction(state: &TrainState) -> f32 {
    if state.reverser == Reverser::Neutral {
        return 0.0;
    }
    let speed = state.speed_mps.abs();
    let power_limit = if speed > 1.0 {
        (state.power_w / speed).min(state.max_traction_n)
    } else {
        state.max_traction_n
    };
    let motor = (power_limit / state.max_traction_n.max(1.0)).clamp(0.0, 1.0);
    state.throttle_fraction() * motor
}

fn spawn_warning(commands: &mut Commands, title: &str, reason: &str) -> Entity {
    let root = commands
        .spawn((
            SessionEntity,
            CabUiPart::Warning,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(86.0),
                left: Val::Percent(17.0),
                right: Val::Percent(17.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(4.0),
                padding: UiRect::axes(Val::Px(16.0), Val::Px(10.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.12, 0.035, 0.03, 0.90)),
            ZIndex(60),
        ))
        .id();
    let line1 = commands
        .spawn((
            Text::new(format!("CAB VIEW FILES MISSING - {title}")),
            TextFont::from_font_size(18.0),
            TextColor(Color::srgb(1.0, 0.84, 0.45)),
            TextLayout::justify(Justify::Center),
        ))
        .id();
    let line2 = commands
        .spawn((
            Text::new(format!(
                "{reason} - showing the built-in fallback cab. Cab view still works from the keyboard."
            )),
            TextFont::from_font_size(13.0),
            TextColor(Color::srgb(0.96, 0.92, 0.86)),
            TextLayout::justify(Justify::Center),
        ))
        .id();
    commands.entity(root).add_child(line1);
    commands.entity(root).add_child(line2);
    root
}

fn spawn_2d_background(commands: &mut Commands, parent: Entity, handle: Handle<Image>) -> Entity {
    let bg = commands
        .spawn((
            SessionEntity,
            CabUiPart::Background,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Px(1280.0),
                height: Val::Px(960.0),
                ..default()
            },
            ImageNode {
                image: handle,
                image_mode: NodeImageMode::Stretch,
                ..default()
            },
        ))
        .id();
    commands.entity(parent).add_child(bg);
    bg
}

fn build_mesh(shape: &ShapeData, positions: &[[f32; 3]], indices: &[u32]) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.to_vec());
    let normals: Vec<[f32; 3]> = if shape.normals.len() == positions.len() {
        shape.normals.clone()
    } else {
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

/// Load a `CABVIEW3D` shape and spawn its mesh parts under one root entity.
#[allow(clippy::too_many_arguments)]
fn load_3d_cab(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    folder: &Path,
    shape_rel: &str,
) -> Result<(Entity, PathBuf, PathBuf), String> {
    let shape_path = resolve_cab_file(folder, "CABVIEW3D", shape_rel)
        .ok_or_else(|| format!("3D cab shape {shape_rel} not found in CABVIEW3D"))?;
    let shape_dir = shape_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| folder.to_path_buf());
    let mut roots = vec![shape_dir.clone()];
    if let Some(cabview_dir) = find_dir_ci(folder, "CABVIEW") {
        if cabview_dir != shape_dir {
            roots.push(cabview_dir);
        }
    }
    roots.push(folder.to_path_buf());
    if let Some(parent) = folder.parent() {
        roots.push(parent.to_path_buf());
    }
    let shape_file = shape_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "3D cab shape has no file name".to_string())?;
    let shape =
        shapes::load_shape_in(&roots, shape_file).map_err(|e| format!("{shape_file}: {e}"))?;
    let groups = shapes::material_groups(&shape);
    if groups.is_empty() {
        return Err(format!("{shape_file}: no material groups"));
    }
    let root = commands
        .spawn((
            SessionEntity,
            Cab3DRoot,
            Transform::default(),
            Visibility::Hidden,
        ))
        .id();
    let mut parts: Vec<(Handle<Mesh>, Handle<StandardMaterial>)> = Vec::new();
    for (material_index, indices) in groups {
        let mesh_handle = meshes.add(build_mesh(&shape, &shape.positions, &indices));
        let material = if let Some(texture) = shape.images.get(material_index) {
            match shapes::load_route_texture_in(&roots, texture) {
                Ok(Some((w, h, pixels))) => {
                    let texels = (w as usize).saturating_mul(h as usize).max(1);
                    let clear = pixels.chunks_exact(4).filter(|p| p[3] < 16).count();
                    let has_alpha = clear * 200 > texels;
                    let handle = images.add(mip_image(w, h, pixels, true, 4, false));
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        base_color_texture: Some(handle),
                        emissive: LinearRgba::rgb(0.10, 0.10, 0.10),
                        perceptual_roughness: 0.65,
                        metallic: 0.0,
                        cull_mode: None,
                        alpha_mode: if has_alpha {
                            AlphaMode::Mask(0.4)
                        } else {
                            AlphaMode::Opaque
                        },
                        ..default()
                    })
                }
                _ => materials.add(StandardMaterial {
                    base_color: Color::srgb(0.18, 0.19, 0.21),
                    perceptual_roughness: 0.8,
                    cull_mode: None,
                    ..default()
                }),
            }
        } else {
            materials.add(StandardMaterial {
                base_color: Color::srgb(0.18, 0.19, 0.21),
                perceptual_roughness: 0.8,
                cull_mode: None,
                ..default()
            })
        };
        parts.push((mesh_handle, material));
    }
    commands.entity(root).with_children(|parent| {
        for (mesh, material) in parts {
            parent.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default()));
        }
    });
    Ok((root, shape_dir, shape_path))
}

/// Build the OpenRails cab UI and camera data for the leading vehicle.
pub fn setup_cab_view(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    state: Res<TrainState>,
    mut rig: ResMut<CameraRig>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let win_w = windows
        .single()
        .map(|w| w.width().max(1.0))
        .unwrap_or(1280.0);
    let win_h = windows
        .single()
        .map(|w| w.height().max(1.0))
        .unwrap_or(720.0);
    let vehicle = state.train.vehicles.first();
    let cab_spec = vehicle.and_then(|v| v.cab.clone());
    let train_title = vehicle
        .map(|v| v.label.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| state.train.name.clone());

    // The UI root holds the background and all CVF controls. It is hidden
    // until Cab view is active.
    let root_ui = commands
        .spawn((
            SessionEntity,
            CabUiPart::Root,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                display: Display::None,
                ..default()
            },
            ZIndex(-5),
        ))
        .id();

    let mut status = CabStatus::Missing;
    let mut reason = "The leading vehicle .eng file has no CabView or ORTS3DCab block".to_string();
    let mut is_3d = false;
    let mut def = CabDefinition::default();
    let mut eye_local = Vec3::ZERO;
    let mut base_yaw = 0.0_f32;
    let mut base_pitch = 0.0_f32;
    let mut yaw_limit = 2.6_f32;
    let mut pitch_limit = 1.0_f32;
    let mut bg_size = (0_u32, 0_u32);
    let mut title = format!("{train_title} cab");
    let mut cab3d_entity: Option<Entity> = None;
    let mut tex_dims: HashMap<usize, (u32, u32)> = HashMap::new();
    let mut cab_warning_path = PathBuf::from("CABVIEW");

    if let Some(spec) = cab_spec.as_ref() {
        let folder = spec
            .folder
            .clone()
            .or_else(|| vehicle.and_then(|v| v.shape_folder.clone()))
            .unwrap_or_else(|| PathBuf::from("."));
        cab_warning_path = folder.join("CABVIEW");
        let mut cab_roots = Vec::new();
        if let Some(dir) = find_dir_ci(&folder, "CABVIEW") {
            cab_roots.push(dir);
        }
        cab_roots.push(folder.clone());
        if let Some(parent) = folder.parent() {
            cab_roots.push(parent.to_path_buf());
        }

        // Try the 3D cab first when the content names one.
        if let (Some(shape_rel), Some(head_pos)) = (spec.shape_3d.as_deref(), spec.head_pos) {
            match load_3d_cab(
                &mut commands,
                &mut meshes,
                &mut materials,
                &mut images,
                &folder,
                shape_rel,
            ) {
                Ok((root3d, shape_dir, shape_path)) => {
                    cab3d_entity = Some(root3d);
                    is_3d = true;
                    eye_local = Vec3::from_array(head_pos);
                    if let Some(start) = spec.start_direction {
                        base_pitch = -start[0].to_radians();
                        base_yaw = start[1].to_radians();
                    }
                    if let Some(limit) = spec.rotation_limit {
                        pitch_limit = limit[0].to_radians().abs().max(0.30);
                        yaw_limit = limit[1].to_radians().abs().max(0.30);
                    }
                    // Same-stem CVF beside the shape, or the engine CabView.
                    let stem = shape_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    let same_stem = format!("{stem}.cvf");
                    let cvf_path = find_file_ci(&shape_dir, &same_stem)
                        .or_else(|| {
                            spec.cabview
                                .as_deref()
                                .and_then(|rel| resolve_cab_file(&folder, "CABVIEW", rel))
                        })
                        .or_else(|| resolve_cab_file(&shape_dir, "CABVIEW", &same_stem));
                    if let Some(cvf_path) = cvf_path {
                        match cvf::load(&cvf_path) {
                            Ok(loaded) => {
                                title = format!(
                                    "{train_title} 3D cab ({})",
                                    cvf_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("cvf")
                                );
                                def = loaded;
                            }
                            Err(e) => {
                                warn!("CABVIEW 3D cab CVF {} failed: {e}", cvf_path.display());
                            }
                        }
                    }
                    status = CabStatus::Loaded3D;
                    reason.clear();
                    spawn_controls(
                        &mut commands,
                        &mut images,
                        root_ui,
                        &def,
                        &cab_roots,
                        &mut HashMap::new(),
                        &mut tex_dims,
                        (win_h / 480.0).max(0.4),
                    );
                    info!(
                        "CABVIEW loaded 3D cab: shape {} eye {:?}, {} CVF controls",
                        shape_path.display(),
                        eye_local,
                        def.controls.len()
                    );
                }
                Err(e) => {
                    crate::content::missing_resource(
                        "Trains",
                        &cab_warning_path,
                        &format!(
                            "3D cab for {train_title} unavailable ({e}); using the 2D cab view or the built-in fallback cab"
                        ),
                    );
                }
            }
        }

        // 2D cab path, or the fallback when no usable 3D cab was loaded.
        if status != CabStatus::Loaded3D {
            if let Some(rel) = spec.cabview.as_deref() {
                let cvf_path = resolve_cab_file(&folder, "CABVIEW", rel);
                match cvf_path {
                    None => {
                        reason = format!(
                            "CabView ( {rel} ) was not found in {}",
                            folder.join("CABVIEW").display()
                        );
                    }
                    Some(cvf_path) => match cvf::load(&cvf_path) {
                        Ok(loaded) => {
                            let view0 = loaded.views.first().cloned().unwrap_or_default();
                            let view_dir = cvf_path
                                .parent()
                                .map(Path::to_path_buf)
                                .unwrap_or_else(|| folder.to_path_buf());
                            let roots = vec![
                                view_dir.clone(),
                                folder.clone(),
                                folder
                                    .parent()
                                    .map(Path::to_path_buf)
                                    .unwrap_or_else(|| folder.clone()),
                            ];
                            let mut cache: HashMap<String, Option<(Handle<Image>, u32, u32)>> =
                                HashMap::new();
                            match load_texture(&roots, &view0.file, &mut images, &mut cache) {
                                Some((handle, w, h)) => {
                                    bg_size = (w, h);
                                    def = loaded;
                                    eye_local = Vec3::from_array(view0.position);
                                    base_yaw = view0.direction[1].to_radians();
                                    base_pitch = -view0.direction[0].to_radians();
                                    pan_limits(&mut yaw_limit, &mut pitch_limit);
                                    let cvf_name = cvf_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("cvf");
                                    title = format!("{train_title} cab ({cvf_name})");

                                    spawn_2d_background(&mut commands, root_ui, handle);
                                    let ratio = bg_size.1 as f32 / bg_size.0.max(1) as f32;
                                    let ui_scale =
                                        (cab_layout(win_w, win_h, ratio).cab_h / 480.0).max(0.4);
                                    spawn_controls(
                                        &mut commands,
                                        &mut images,
                                        root_ui,
                                        &def,
                                        &roots,
                                        &mut cache,
                                        &mut tex_dims,
                                        ui_scale,
                                    );
                                    status = CabStatus::Loaded2D;
                                    reason.clear();
                                    info!(
                                        "CABVIEW loaded 2D cab: {} ({}x{}), eye {:?} dir {:?}, {} controls",
                                        cvf_path.display(),
                                        bg_size.0,
                                        bg_size.1,
                                        eye_local,
                                        view0.direction,
                                        def.controls.len()
                                    );
                                }
                                None => {
                                    reason = format!(
                                        "Cab background {} was not found or could not be decoded (looked in {})",
                                        view0.file,
                                        view_dir.display()
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            reason = format!(
                                "Cab view file {} could not be read: {e}",
                                cvf_path.display()
                            );
                        }
                    },
                }
            } else {
                reason = format!(
                    "No CabView entry in the .eng file, and no usable ORTS3DCab shape in {}",
                    folder.display()
                );
            }
        }
    }

    let warning = spawn_warning(&mut commands, &title, &reason);
    if status == CabStatus::Missing {
        crate::content::missing_resource(
            "Trains",
            &cab_warning_path,
            &format!(
                "cab view for {train_title} unavailable ({reason}); using the built-in fallback cab with keyboard controls"
            ),
        );
    }

    if status != CabStatus::Missing {
        rig.cab_yaw = base_yaw;
        rig.cab_pitch = base_pitch;
    }

    commands.insert_resource(OpenRailsCab {
        status,
        title,
        reason,
        is_3d,
        def,
        eye_local,
        base_yaw,
        base_pitch,
        yaw_limit,
        pitch_limit,
        bg_size,
        tex_dims,
        root_ui,
        warning,
        cab3d: cab3d_entity,
        elapsed_s: 0.0,
        last_speed_mps: state.speed_mps,
        accel_mps2: 0.0,
    });
}

fn pan_limits(yaw_limit: &mut f32, pitch_limit: &mut f32) {
    *yaw_limit = 1.4;
    *pitch_limit = 0.75;
}

#[allow(clippy::too_many_arguments)]
fn spawn_controls(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    root_ui: Entity,
    def: &CabDefinition,
    roots: &[PathBuf],
    cache: &mut HashMap<String, Option<(Handle<Image>, u32, u32)>>,
    tex_dims: &mut HashMap<usize, (u32, u32)>,
    cab_scale: f32,
) {
    for (index, control) in def.controls.iter().enumerate() {
        match control.kind {
            ControlKind::Digital => {
                let color = color_srgba(control.positive_color);
                let justify = match control.justification {
                    1 => Justify::Center,
                    2 => Justify::Left,
                    _ => Justify::Right,
                };
                let font_px = (cab_scale * control.font_size).max(4.0);
                let entity = commands
                    .spawn((
                        SessionEntity,
                        CabUiPart::Digital(index),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(control.x),
                            top: Val::Px(control.y),
                            width: Val::Px(control.w),
                            height: Val::Px(control.h),
                            ..default()
                        },
                        Text::new("0"),
                        TextFont::from_font_size(font_px),
                        TextColor(color),
                        TextLayout::justify(justify),
                        ZIndex(1),
                    ))
                    .id();
                commands.entity(root_ui).add_child(entity);
            }
            ControlKind::Gauge => {
                let entity = commands
                    .spawn((
                        SessionEntity,
                        CabUiPart::Gauge(index),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(control.x),
                            top: Val::Px(control.y),
                            width: Val::Px(control.w),
                            height: Val::Px(control.h),
                            ..default()
                        },
                        BackgroundColor(color_srgba(control.positive_color)),
                        ZIndex(1),
                    ))
                    .id();
                commands.entity(root_ui).add_child(entity);
            }
            ControlKind::Dial => {
                let Some(graphic) = control.graphic.as_deref() else {
                    continue;
                };
                let Some((handle, w, h)) = load_texture(roots, graphic, images, cache) else {
                    warn!("CABVIEW dial graphic {graphic} missing; control skipped");
                    continue;
                };
                tex_dims.insert(index, (w, h));
                let entity = commands
                    .spawn((
                        SessionEntity,
                        CabUiPart::Dial(index),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(control.x),
                            top: Val::Px(control.y),
                            width: Val::Px(w as f32 * 0.3),
                            height: Val::Px(h as f32 * 0.3),
                            ..default()
                        },
                        ImageNode {
                            image: handle,
                            image_mode: NodeImageMode::Stretch,
                            ..default()
                        },
                        UiTransform::IDENTITY,
                        ZIndex(1),
                    ))
                    .id();
                commands.entity(root_ui).add_child(entity);
            }
            ControlKind::Discrete | ControlKind::MultiStateDisplay => {
                let Some(graphic) = control.graphic.as_deref() else {
                    continue;
                };
                let Some((handle, w, h)) = load_texture(roots, graphic, images, cache) else {
                    warn!("CABVIEW control graphic {graphic} missing; control skipped");
                    continue;
                };
                tex_dims.insert(index, (w, h));
                let fw = w as f32 / control.frames_x.max(1) as f32;
                let fh = h as f32 / control.frames_y.max(1) as f32;
                let entity = commands
                    .spawn((
                        SessionEntity,
                        CabUiPart::Sprite(index),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(control.x),
                            top: Val::Px(control.y),
                            width: Val::Px(control.w.min(fw)),
                            height: Val::Px(control.h.min(fh)),
                            ..default()
                        },
                        ImageNode {
                            image: handle,
                            rect: Some(Rect::new(0.0, 0.0, fw, fh)),
                            image_mode: NodeImageMode::Stretch,
                            ..default()
                        },
                        ZIndex(1),
                    ))
                    .id();
                commands.entity(root_ui).add_child(entity);
            }
            _ => {}
        }
    }
}

fn px(v: f32) -> Val {
    Val::Px(v)
}

/// Per-frame update: camera data, UI layout, gauge values and click handling.
#[allow(clippy::too_many_arguments)]
pub fn update_cab_view(
    time: Res<Time>,
    windows: Query<&Window, With<PrimaryWindow>>,
    track: Res<TrackPath>,
    mut state: ResMut<TrainState>,
    settings: Res<crate::settings::Settings>,
    mut rig: ResMut<CameraRig>,
    cab: Option<ResMut<OpenRailsCab>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut parts: Query<(
        &CabUiPart,
        &mut Node,
        Option<&mut Text>,
        Option<&mut TextColor>,
        Option<&mut ImageNode>,
        Option<&mut UiTransform>,
        Option<&mut BackgroundColor>,
    )>,
    mut part_text_fonts: Query<(&CabUiPart, &mut TextFont)>,
    mut cab3d_roots: Query<&mut Transform, With<Cab3DRoot>>,
    mut cab3d_vis: Query<&mut Visibility, (With<Cab3DRoot>, Without<Vehicle>)>,
    mut vehicle_vis: Query<(&Vehicle, &mut Visibility), Without<Cab3DRoot>>,
) {
    let Some(mut cab) = cab else {
        return;
    };
    let dt = time.delta_secs().clamp(0.0, 0.1);
    cab.elapsed_s += dt;
    if dt > 0.0 {
        let raw = (state.speed_mps - cab.last_speed_mps) / dt;
        let alpha = 1.0 - (-dt * 4.0).exp();
        cab.accel_mps2 += (raw - cab.accel_mps2) * alpha;
        cab.last_speed_mps = state.speed_mps;
    }
    let cab_active = rig.mode == CameraMode::Cab;
    let real = cab.real_cab();
    let Ok(window) = windows.single() else {
        return;
    };
    let w = window.width().max(1.0);
    let h = window.height().max(1.0);

    // Sync the 3D cab root with the leading locomotive.
    if let Some(root3d) = cab.cab3d {
        if let Ok(mut transform) = cab3d_roots.get_mut(root3d) {
            let sample = track.sample((state.s_front - state.loco_center_offset).max(0.0));
            transform.translation = sample.position;
            transform.rotation = Quat::from_rotation_y(sample.heading);
        }
        if let Ok(mut visibility) = cab3d_vis.get_mut(root3d) {
            *visibility = if cab_active && real && cab.is_3d {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
        }
    }

    // The leading loco's exterior would block the inside view; hide it only
    // while a real cab view is shown.
    let show = cab_active && real;
    for (vehicle, mut visibility) in &mut vehicle_vis {
        let is_leading = (vehicle.center_offset - state.loco_center_offset).abs() < 0.05;
        *visibility = if show && is_leading {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
    }

    // Window layout and panning.
    // Ratio is height / width (a 640x480 CVF is 0.75), matching cab_layout.
    let ratio = if cab.bg_size.0 > 0 {
        cab.bg_size.1 as f32 / cab.bg_size.0 as f32
    } else {
        h / w
    };
    let (mut lay, yaw_off, pitch_off) = if cab.is_3d {
        (
            CabLayout {
                cab_w: w,
                cab_h: h,
                xr: w / 640.0,
                yr: h / 480.0,
                off_x: 0.0,
                off_y: 0.0,
                ex_x: 0.0,
                ex_y: 0.0,
            },
            rig.cab_yaw - cab.base_yaw,
            rig.cab_pitch - cab.base_pitch,
        )
    } else {
        let mut lay = cab_layout(w, h, ratio);
        let yaw_off = rig.cab_yaw - cab.base_yaw;
        let pitch_off = rig.cab_pitch - cab.base_pitch;
        // Looking up reveals the top of the cab artwork, looking right moves
        // the view toward the right side, within the cropped overflow.
        if lay.ex_y > 0.0 {
            lay.off_y = (lay.off_y + pitch_off * lay.cab_h * 0.65).clamp(-lay.ex_y, 0.0);
        }
        if lay.ex_x > 0.0 {
            lay.off_x = (lay.off_x - yaw_off * lay.cab_w * 0.65).clamp(0.0, lay.ex_x);
        }
        (lay, yaw_off, pitch_off)
    };
    let _ = (yaw_off, pitch_off);
    if cab.is_3d {
        // 3D controls overlay is placed in a 640x480 virtual screen.
        lay.off_x = 0.0;
        lay.off_y = 0.0;
    }

    // Click handling on the main controls and on the drawn handle displays.
    if show
        && (mouse.just_pressed(MouseButton::Left) || mouse.just_pressed(MouseButton::Right))
        && window.cursor_position().is_some()
    {
        let cursor = window.cursor_position().unwrap();
        let vx = (cursor.x - lay.off_x) / lay.xr.max(1e-4);
        let vy = (cursor.y - lay.off_y) / lay.yr.max(1e-4);
        let mut hit: Option<usize> = None;
        for (i, control) in cab.def.controls.iter().enumerate() {
            if vx >= control.x
                && vx <= control.x + control.w.max(4.0)
                && vy >= control.y
                && vy <= control.y + control.h.max(4.0)
                && clickable_control(control)
            {
                hit = Some(i);
            }
        }
        if let Some(i) = hit {
            let control = &cab.def.controls[i];
            let left = mouse.just_pressed(MouseButton::Left);
            match control.type_name.as_str() {
                "THROTTLE" | "CPH_DISPLAY" | "CP_HANDLE" | "THROTTLE_DISPLAY" => {
                    if left {
                        state.throttle = (state.throttle + 1).min(MAX_THROTTLE);
                    } else {
                        state.throttle = (state.throttle - 1).max(0);
                    }
                }
                "TRAIN_BRAKE" | "ENGINE_BRAKE" | "BRAKEMAN_BRAKE" | "BRAKE_PIPE" | "BRAKE_CYL"
                | "EQ_RES" | "MAIN_RES" | "DYNAMIC_BRAKE" => {
                    if left {
                        state.brake = (state.brake + 1).min(MAX_BRAKE);
                    } else {
                        state.brake = (state.brake - 1).max(0);
                    }
                }
                "DIRECTION" | "DIRECTION_DISPLAY" => {
                    if left {
                        state.reverser = state.reverser.next();
                    } else {
                        state.reverser = match state.reverser {
                            Reverser::Forward => Reverser::Reverse,
                            Reverser::Neutral => Reverser::Forward,
                            Reverser::Reverse => Reverser::Neutral,
                        };
                    }
                }
                _ => {}
            }
        }
    }

    let throttle_fraction = state.throttle_fraction();
    let brake_fraction = state.brake_fraction();
    let traction = traction_fraction(&state);
    let cab_h = if cab.is_3d { h } else { lay.cab_h };
    let font_scale = (cab_h / 480.0).max(0.4);

    for (part, mut node, text, text_color, image_node, ui_transform, background) in &mut parts {
        match *part {
            CabUiPart::Root => {
                node.display = if show { Display::Flex } else { Display::None };
            }
            CabUiPart::Warning => {
                node.display = if cab_active && !real {
                    Display::Flex
                } else {
                    Display::None
                };
            }
            _ if !show => continue,
            CabUiPart::Background => {
                node.left = px(lay.off_x);
                node.top = px(lay.off_y);
                node.width = px(lay.cab_w);
                node.height = px(lay.cab_h);
                node.display = if cab.is_3d {
                    Display::None
                } else {
                    Display::Flex
                };
                let _ = &image_node;
            }
            CabUiPart::Digital(i) => {
                let Some(control) = cab.def.controls.get(i) else {
                    continue;
                };
                let value = cvf::value_for_control(
                    control,
                    state.speed_mps,
                    throttle_fraction,
                    brake_fraction,
                    state.reverser,
                    cab.accel_mps2,
                    cab.elapsed_s,
                    traction,
                    settings.speed_unit,
                );
                let (text_value, color) = cvf::format_digital(control, value);
                if let Some(mut text) = text {
                    if text.0 != text_value {
                        text.0 = text_value;
                    }
                }
                if let Some(mut color_slot) = text_color {
                    color_slot.0 = color_srgba(color);
                }
                node.left = px(control.x * lay.xr + lay.off_x);
                node.top = px(control.y * lay.yr + lay.off_y);
                node.width = px(control.w.max(1.0) * lay.xr);
                node.height = px(control.h.max(1.0) * lay.yr);
            }
            CabUiPart::Gauge(i) => {
                let Some(control) = cab.def.controls.get(i) else {
                    continue;
                };
                let value = cvf::value_for_control(
                    control,
                    state.speed_mps,
                    throttle_fraction,
                    brake_fraction,
                    state.reverser,
                    cab.accel_mps2,
                    cab.elapsed_s,
                    traction,
                    settings.speed_unit,
                );
                let min = control.min;
                let max = control.max;
                let span = (max - min).abs().max(1e-6);
                let fraction = ((value - min) / span).clamp(0.0, 1.0);
                let mut color = if value < 0.0 && control.negative_color[3] != 0 {
                    control.negative_color
                } else {
                    control.positive_color
                };
                if color[3] == 0 {
                    color = [255, 255, 255, 255];
                }
                if let Some(mut bg) = background {
                    bg.0 = color_srgba(color);
                }
                let (left, top, width, height) = gauge_rect(control, lay, fraction);
                node.left = px(left);
                node.top = px(top);
                node.width = px(width.max(0.0));
                node.height = px(height.max(0.0));
                node.display = if width > 0.25 && height > 0.25 {
                    Display::Flex
                } else {
                    Display::None
                };
            }
            CabUiPart::Sprite(i) => {
                let Some(control) = cab.def.controls.get(i) else {
                    continue;
                };
                let Some((tex_w, tex_h)) = cab.tex_dims.get(&i).copied() else {
                    continue;
                };
                let value = cvf::value_for_control(
                    control,
                    state.speed_mps,
                    throttle_fraction,
                    brake_fraction,
                    state.reverser,
                    cab.accel_mps2,
                    cab.elapsed_s,
                    traction,
                    settings.speed_unit,
                );
                let frame = cvf::frame_index(control, value, cab.elapsed_s);
                let frames_x = control.frames_x.max(1);
                let frames_y = control.frames_y.max(1);
                let fw = tex_w as f32 / frames_x as f32;
                let fh = tex_h as f32 / frames_y as f32;
                node.left = px(control.x * lay.xr + lay.off_x);
                node.top = px(control.y * lay.yr + lay.off_y);
                node.width = px(control.w.min(fw).max(1.0) * lay.xr);
                node.height = px(control.h.min(fh).max(1.0) * lay.yr);
                if frame == usize::MAX {
                    node.display = Display::None;
                } else {
                    node.display = Display::Flex;
                    let col = (frame % frames_x as usize) as f32;
                    let row = ((frame / frames_x as usize).min(frames_y as usize - 1)) as f32;
                    if let Some(mut image) = image_node {
                        image.rect = Some(Rect::new(
                            col * fw,
                            row * fh,
                            (col + 1.0) * fw,
                            (row + 1.0) * fh,
                        ));
                    }
                }
            }
            CabUiPart::Dial(i) => {
                let Some(control) = cab.def.controls.get(i) else {
                    continue;
                };
                let Some((tex_w, tex_h)) = cab.tex_dims.get(&i).copied() else {
                    continue;
                };
                let value = cvf::value_for_control(
                    control,
                    state.speed_mps,
                    throttle_fraction,
                    brake_fraction,
                    state.reverser,
                    cab.accel_mps2,
                    cab.elapsed_s,
                    traction,
                    settings.speed_unit,
                );
                let span = (control.max - control.min).abs().max(1e-6);
                let fraction = ((value - control.min) / span).clamp(0.0, 1.0);
                let angle = cvf::dial_angle_degrees(control, fraction);
                let tex_w = tex_w as f32;
                let tex_h = tex_h as f32;
                // OpenRails: Scale = min(1, Height / texture height); origin is
                // (texture width / 2, Pivot / Scale) in texture pixels.
                let scale = (control.h / tex_h.max(1.0)).min(1.0);
                let node_w = tex_w * scale * lay.xr;
                let node_h = tex_h * scale * lay.yr;
                let pivot_x = control.x * lay.xr + lay.off_x + (tex_w / 2.0) * scale * lay.xr;
                let pivot_y = control.y * lay.yr + lay.off_y + control.pivot * lay.yr;
                // Rotate around the pivot, not the node centre.
                let d = node_h / 2.0 - control.pivot * lay.yr;
                let a = angle.to_radians();
                let center_x = pivot_x - d * a.sin();
                let center_y = pivot_y + d * a.cos();
                node.left = px(center_x - node_w / 2.0);
                node.top = px(center_y - node_h / 2.0);
                node.width = px(node_w);
                node.height = px(node_h);
                if let Some(mut transform) = ui_transform {
                    transform.rotation = Rot2::radians(a);
                }
            }
        }
    }

    // Keep digital readout font size proportional to the cab height on resize.
    if show {
        for (part, mut font) in &mut part_text_fonts {
            if let CabUiPart::Digital(i) = *part {
                if let Some(control) = cab.def.controls.get(i) {
                    font.font_size = FontSize::Px((control.font_size * font_scale).max(4.0));
                }
            }
        }
    }
}

fn gauge_rect(control: &CabControl, lay: CabLayout, fraction: f32) -> (f32, f32, f32, f32) {
    let width = control.w.max(1.0) * lay.xr;
    let height = control.h.max(1.0) * lay.yr;
    let x = control.x * lay.xr + lay.off_x;
    let y = control.y * lay.yr + lay.off_y;
    if control.orientation == 1 {
        // Vertical gauge: fill from the bottom up.
        let fill_h = height * fraction;
        return (x, y + height - fill_h, width, fill_h);
    }
    if control.min < 0.0 && control.max > control.min {
        let zero = width * (-control.min) / (control.max - control.min);
        let pos = width * fraction;
        let left = zero.min(pos);
        let w = (pos - zero).abs();
        return (x + left, y, w, height);
    }
    (x, y, width * fraction, height)
}

fn clickable_control(control: &CabControl) -> bool {
    matches!(
        control.type_name.as_str(),
        "THROTTLE"
            | "CPH_DISPLAY"
            | "CP_HANDLE"
            | "THROTTLE_DISPLAY"
            | "TRAIN_BRAKE"
            | "ENGINE_BRAKE"
            | "BRAKEMAN_BRAKE"
            | "BRAKE_PIPE"
            | "BRAKE_CYL"
            | "EQ_RES"
            | "MAIN_RES"
            | "DYNAMIC_BRAKE"
            | "DIRECTION"
            | "DIRECTION_DISPLAY"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_crops_height_for_wide_window() {
        let l = cab_layout(1280.0, 720.0, 0.75);
        assert_eq!((l.cab_w, l.cab_h), (1280.0, 960.0));
        assert_eq!(l.off_y, -120.0);
        assert_eq!((l.xr, l.yr), (2.0, 2.0));
        // CVF speedometer box at y=393 maps to 393*2 - 120 = 666.
        assert!((393.0 * l.yr + l.off_y - 666.0).abs() < 0.001);
    }

    #[test]
    fn layout_crops_width_for_tall_window() {
        let l = cab_layout(600.0, 600.0, 0.75);
        assert_eq!(l.off_x, 100.0);
        assert_eq!((l.cab_w, l.cab_h), (800.0, 600.0));
        assert_eq!(l.off_y, 0.0);
    }

    #[test]
    fn gauge_rect_grows_each_side_from_zero() {
        let lay = cab_layout(1280.0, 720.0, 0.75);
        let mut control = CabControl::default();
        control.x = 299.0;
        control.y = 373.0;
        control.w = 48.0;
        control.h = 3.0;
        control.min = -1200.0;
        control.max = 1800.0;
        // 900 A is 70 % of the -1200..1800 range; zero at 40 %.
        let (x, _, w, _) = gauge_rect(&control, lay, 0.7);
        assert!((x - (299.0 * 2.0 + 48.0 * 2.0 * 0.4)).abs() < 0.01);
        assert!((w - 48.0 * 2.0 * 0.3).abs() < 0.01);
    }
}
