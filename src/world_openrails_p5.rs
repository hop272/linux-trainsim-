// Track piece placement from stage-12. Included by world_openrails.rs.

/// Convert a TrackObj `QDirection` quaternion to a Bevy rotation for the
/// raw MSTS world frame used by the game.
///
/// OpenRails builds its world matrix in Z-flipped coordinates and negates
/// the quaternion Z. In our raw frame (Z kept) the matching rotation negates
/// X, Y and Z, so a piece points along the track tangent, keeps its grade
/// pitch and keeps its roll. The pitch sign matters on hills: with the wrong
/// sign one end of every piece lifts off the ground and the rails step at
/// the joins.
pub fn track_piece_rotation(quat: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(-quat[0], -quat[1], -quat[2], quat[3]);
    if q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Spawn the track pieces of one streamed `.w` tile: real TrackObj shape
/// models and procedural DyntrackObj sections. Both use the exact world
/// position and quaternion from the world file, as OpenRails does.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_track_tile(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    track: &TrackPath,
    tracks: &[openrails::TrackItem],
    dyntracks: &[openrails::DynTrackItem],
    folder: &Path,
    shape_cache: &mut HashMap<String, Option<ShapeParts>>,
) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut missing_logged = 0usize;
    for piece in tracks {
        // Subtract the f64 route origin before narrowing to f32, so every
        // piece is drawn at its exact local rail position.
        let pos = [
            (piece.precise[0] - track.world_origin_precise[0]) as f32,
            piece.position[1],
            (piece.precise[1] - track.world_origin_precise[1]) as f32,
        ];
        let q = track_piece_rotation(piece.quat);
        let Some(parts) =
            cached_shape_parts(&piece.shape, folder, shape_cache, meshes, materials, images)
        else {
            missing_logged += 1;
            continue;
        };
        if parts.is_empty() {
            continue;
        }
        let root = commands
            .spawn((
                Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(q),
                Visibility::default(),
                crate::settings::SessionEntity,
            ))
            .id();
        commands.entity(root).with_children(|p| {
            for (mesh, material, part_plant) in &parts {
                if *part_plant {
                    p.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                        NotShadowCaster,
                    ));
                } else {
                    p.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                    ));
                }
            }
        });
        out.push(root);
    }
    // Dynamic track: OpenRails draws the inline TrackSections with the
    // default Kuju track profile (acleantrack1 ballast, acleantrack2 rails).
    let mut dynamic_spawned = 0usize;
    for piece in dyntracks {
        let pos = [
            (piece.precise[0] - track.world_origin_precise[0]) as f32,
            piece.position[1],
            (piece.precise[1] - track.world_origin_precise[1]) as f32,
        ];
        let (rails, ballast) = build_dynamic_track_geometry(&piece.sections, TRACK_GAUGE_M);
        if rails.positions.is_empty() && ballast.positions.is_empty() {
            continue;
        }
        let q = track_piece_rotation(piece.quat);
        let root = commands
            .spawn((
                Transform::from_xyz(pos[0], pos[1], pos[2]).with_rotation(q),
                Visibility::default(),
                crate::settings::SessionEntity,
            ))
            .id();
        let rail_material = shape_material_for_texture(
            materials,
            images,
            folder,
            "Dyntrack",
            "ACleanTrack2.ace",
            0,
        )
        .0;
        let ballast_material = shape_material_for_texture(
            materials,
            images,
            folder,
            "Dyntrack",
            "ACleanTrack1.ace",
            1,
        )
        .0;
        let rail_mesh = !rails.positions.is_empty();
        let ballast_mesh = !ballast.positions.is_empty();
        let rail_handle = rail_mesh.then(|| meshes.add(rails.into_mesh()));
        let ballast_handle = ballast_mesh.then(|| meshes.add(ballast.into_mesh()));
        commands.entity(root).with_children(|p| {
            if let Some(mesh) = ballast_handle {
                p.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(ballast_material),
                    Transform::default(),
                ));
            }
            if let Some(mesh) = rail_handle {
                p.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(rail_material),
                    Transform::default(),
                ));
            }
        });
        out.push(root);
        dynamic_spawned += 1;
    }
    if dynamic_spawned > 0 {
        info!("OpenRails track: {dynamic_spawned} dynamic track piece(s) spawned");
    }
    if missing_logged > 0 {
        info!("OpenRails track: {missing_logged} piece(s) had no usable shape model");
    }
    out
}

/// Standard gauge, as used by OpenRails when the route `.trk` has no gauge.
const TRACK_GAUGE_M: f32 = 1.435;

#[derive(Default)]
struct TrackMeshBuffers {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl TrackMeshBuffers {
    fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

#[derive(Clone, Copy)]
struct ProfileVertex {
    x: f32,
    y: f32,
    normal_x: f32,
    normal_y: f32,
    u: f32,
    v: f32,
}

struct ProfilePolyline {
    vertices: Vec<ProfileVertex>,
    /// Texture coordinate change per metre along the track.
    delta: [f32; 2],
}

/// The default OpenRails dynamic track profile values: rails 200..325 mm
/// above the origin, rail head 150 mm wide outside the gauge, ballast 5 m
/// wide at 200 mm. The profile has three material groups: rail sides, rail
/// tops (same rail texture) and the ballast bed.
struct TrackProfile {
    rail_sides: Vec<ProfilePolyline>,
    rail_tops: Vec<ProfilePolyline>,
    ballast: Vec<ProfilePolyline>,
}

fn default_track_profile(gauge: f32) -> TrackProfile {
    let inner = gauge * 0.5;
    let scale = gauge / 1.435;
    let outer = inner + 0.15 * scale;
    let rail_side_delta = [0.1673372, 0.0];
    let rail_top_delta = [0.0744726, 0.0];
    let ballast_delta = [0.0, 0.2088545];

    let side = |x: f32, nx: f32, y0: f32, v0: f32, y1: f32, v1: f32| ProfilePolyline {
        vertices: vec![
            ProfileVertex {
                x,
                y: y0,
                normal_x: nx,
                normal_y: 0.0,
                u: -0.139362,
                v: v0,
            },
            ProfileVertex {
                x,
                y: y1,
                normal_x: nx,
                normal_y: 0.0,
                u: -0.139363,
                v: v1,
            },
        ],
        delta: rail_side_delta,
    };
    let top_vertex = |x: f32, v: f32| ProfileVertex {
        x,
        y: 0.325,
        normal_x: 0.0,
        normal_y: 1.0,
        u: 0.232067,
        v,
    };
    let top = |x0: f32, x1: f32| ProfilePolyline {
        vertices: vec![top_vertex(x0, 0.126953), top_vertex(x1, 0.224609)],
        delta: rail_top_delta,
    };
    TrackProfile {
        rail_sides: vec![
            side(-outer, -1.0, 0.200, 0.101563, 0.325, 0.003906),
            side(-inner, 1.0, 0.325, 0.003906, 0.200, 0.101563),
            side(inner, -1.0, 0.200, 0.101563, 0.325, 0.003906),
            side(outer, 1.0, 0.325, 0.003906, 0.200, 0.101563),
        ],
        rail_tops: vec![top(-outer, -inner), top(inner, outer)],
        ballast: vec![ProfilePolyline {
            vertices: vec![
                ProfileVertex {
                    x: -2.5 * scale,
                    y: 0.2,
                    normal_x: 0.0,
                    normal_y: 1.0,
                    u: -0.153916,
                    v: -0.280582,
                },
                ProfileVertex {
                    x: 2.5 * scale,
                    y: 0.2,
                    normal_x: 0.0,
                    normal_y: 1.0,
                    u: 0.862105,
                    v: -0.280582,
                },
            ],
            delta: ballast_delta,
        }],
    }
}

/// Number of mesh cross sections for one curved section, matching the
/// default OpenRails profile pitch control (1 degree or 10 m chords, even,
/// at most 250).
fn curve_subdivisions(angle: f32, radius: f32) -> usize {
    let mut sections = (angle.abs().to_degrees() / 1.0) as usize;
    if sections == 0 {
        sections = 2;
    }
    if radius > 0.0 {
        let chord = 2.0 * radius * (0.5 * angle.abs() / sections as f32).sin();
        if chord > 10.0 {
            let chord_angle = 2.0 * (0.5 * 10.0 / radius).asin();
            if chord_angle > 0.0 {
                sections = (angle.abs() / chord_angle) as usize;
            }
        }
    }
    if sections > 250 {
        sections = 250;
    }
    if sections % 2 == 1 {
        sections += 1;
    }
    sections.max(1)
}

/// Append the vertices and triangles of one profile group for one section.
fn add_profile_group(
    buffers: &mut TrackMeshBuffers,
    polylines: &[ProfilePolyline],
    subsections: usize,
    curved: bool,
    angle: f32,
    radius: f32,
    section_origin_x: f32,
    section_origin_z: f32,
    section_heading: f32,
) {
    let stride: usize = polylines.iter().map(|p| p.vertices.len()).sum();
    if stride == 0 {
        return;
    }
    let base_vertex = buffers.positions.len() as u32;
    let sign = if angle < 0.0 { -1.0 } else { 1.0 };
    let center_x = if curved { radius * sign } else { 0.0 };
    let segment = if curved {
        angle / subsections as f32
    } else {
        angle.abs() / subsections as f32
    };
    let cos_h = section_heading.cos();
    let sin_h = section_heading.sin();
    let mut emitted: usize = 0;
    for step in 0..=subsections {
        // OR uses phi = -SegmentLength * Offset in its XNA frame; mapped to
        // raw local coordinates the cross section sits at:
        //   x = C + (x_lat - C) cos(phi), z = (x_lat - C) sin(phi)
        // with the curve bending to +X for a positive angle.
        let phi = if curved { -segment * step as f32 } else { 0.0 };
        let distance = if curved {
            segment.abs() * radius * step as f32
        } else {
            segment * step as f32
        };
        let cos_phi = phi.cos();
        let sin_phi = phi.sin();
        let normal_angle = section_heading - phi;
        let (cos_n, sin_n) = (normal_angle.cos(), normal_angle.sin());
        for polyline in polylines {
            for (j, vertex) in polyline.vertices.iter().enumerate() {
                let local_x = if curved {
                    center_x + (vertex.x - center_x) * cos_phi
                } else {
                    vertex.x
                };
                let local_z = if curved {
                    (vertex.x - center_x) * sin_phi
                } else {
                    distance
                };
                let x = section_origin_x + local_x * cos_h + local_z * sin_h;
                let z = section_origin_z - local_x * sin_h + local_z * cos_h;
                let normal = if vertex.normal_y != 0.0 {
                    [0.0, vertex.normal_y, 0.0]
                } else {
                    [vertex.normal_x * cos_n, 0.0, -vertex.normal_x * sin_n]
                };
                buffers.positions.push([x, vertex.y, z]);
                buffers.normals.push(normal);
                buffers.uvs.push([
                    vertex.u + polyline.delta[0] * distance,
                    vertex.v + polyline.delta[1] * distance,
                ]);
                let current = base_vertex + emitted as u32;
                if step > 0 && j > 0 && emitted >= stride {
                    let up = current - stride as u32;
                    buffers.indices.extend_from_slice(&[
                        current,
                        current - 1,
                        up - 1,
                        current,
                        up,
                        up - 1,
                    ]);
                }
                emitted += 1;
            }
        }
    }
}

/// Build the rail and ballast meshes of one DyntrackObj in the object's
/// local frame: origin at the section start, track running along +Z, Y up.
/// The caller places the root at the object position with its quaternion.
fn build_dynamic_track_geometry(
    sections: &[openrails::DynTrackSection],
    gauge: f32,
) -> (TrackMeshBuffers, TrackMeshBuffers) {
    let profile = default_track_profile(gauge);
    let mut rails = TrackMeshBuffers::default();
    let mut ballast = TrackMeshBuffers::default();
    let mut origin_x = 0.0_f32;
    let mut origin_z = 0.0_f32;
    let mut heading = 0.0_f32;
    for section in sections {
        let curved = section.curved && section.param2 > 0.0 && section.param1 != 0.0;
        let angle = section.param1;
        let radius = section.param2;
        let (subsections, end_local_x, end_local_z, heading_step) = if curved {
            let n = curve_subdivisions(angle, radius);
            let sign = if angle < 0.0 { -1.0 } else { 1.0 };
            let center = radius * sign;
            let end_x = center * (1.0 - angle.cos());
            let end_z = -center * angle.sin();
            (n, end_x, end_z, angle)
        } else {
            let length = angle.abs();
            if length <= 1e-4 {
                continue;
            }
            let subdivisions = 1;
            (subdivisions, 0.0_f32, length, 0.0_f32)
        };
        // Generate the three profile groups as separate vertex blocks so
        // each keeps its own cross-section stride, as in OpenRails.
        add_profile_group(
            &mut rails,
            &profile.rail_sides,
            subsections,
            curved,
            angle,
            radius,
            origin_x,
            origin_z,
            heading,
        );
        add_profile_group(
            &mut rails,
            &profile.rail_tops,
            subsections,
            curved,
            angle,
            radius,
            origin_x,
            origin_z,
            heading,
        );
        add_profile_group(
            &mut ballast,
            &profile.ballast,
            subsections,
            curved,
            angle,
            radius,
            origin_x,
            origin_z,
            heading,
        );
        let cos_h = heading.cos();
        let sin_h = heading.sin();
        origin_x += end_local_x * cos_h + end_local_z * sin_h;
        origin_z += -end_local_x * sin_h + end_local_z * cos_h;
        heading += heading_step;
    }
    (rails, ballast)
}

#[cfg(test)]
mod dyntrack_tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) {
        assert!((a - b).abs() <= eps, "{a} != {b} (eps {eps})");
    }

    #[test]
    fn track_rotation_keeps_grade_pitch() {
        // Yaw about Y plus a small downhill pitch about local X. The rotated
        // local +Z must lean along the ground slope.
        let yaw = 2.0_f32;
        let pitch = -0.1_f32;
        let qy = Quat::from_rotation_y(yaw);
        let qp = Quat::from_rotation_x(pitch);
        let q = qy * qp;
        // Back to MSTS raw quaternion (A,B,C,D) = (-x,-y,-z,w).
        let raw = [-q.x, -q.y, -q.z, q.w];
        let fixed = track_piece_rotation(raw);
        let forward = fixed * Vec3::Z;
        let expected = q * Vec3::Z;
        approx(forward.x, expected.x, 1e-4);
        approx(forward.y, expected.y, 1e-4);
        approx(forward.z, expected.z, 1e-4);
    }

    #[test]
    fn dynamic_track_straight_matches_profile() {
        let sections = [openrails::DynTrackSection {
            curved: false,
            param1: 20.0,
            param2: 0.0,
        }];
        let (rails, ballast) = build_dynamic_track_geometry(&sections, 1.435);
        assert!(!rails.positions.is_empty());
        assert!(!rails.indices.is_empty());
        assert_eq!(rails.indices.len() % 3, 0);
        assert_eq!(ballast.indices.len() % 3, 0);
        let min_z = rails
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::INFINITY, f32::min);
        let max_z = rails
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        approx(min_z, 0.0, 1e-4);
        approx(max_z, 20.0, 1e-4);
        let max_y = rails.positions.iter().map(|p| p[1]).fold(0.0_f32, f32::max);
        approx(max_y, 0.325, 1e-4);
        let min_x = rails
            .positions
            .iter()
            .filter(|p| (p[1] - 0.325).abs() < 1e-4)
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = rails
            .positions
            .iter()
            .filter(|p| (p[1] - 0.325).abs() < 1e-4)
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        // Outer rail edges: gauge/2 + 0.15 on each side.
        approx(min_x, -0.8675, 1e-4);
        approx(max_x, 0.8675, 1e-4);
        let ballast_max_y = ballast
            .positions
            .iter()
            .map(|p| p[1])
            .fold(0.0_f32, f32::max);
        approx(ballast_max_y, 0.2, 1e-4);
    }

    #[test]
    fn dynamic_track_curve_turns_and_ends_on_arc() {
        let angle = 0.2_f32;
        let radius = 100.0_f32;
        let sections = [openrails::DynTrackSection {
            curved: true,
            param1: angle,
            param2: radius,
        }];
        let (rails, _) = build_dynamic_track_geometry(&sections, 1.435);
        let min_z = rails
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::INFINITY, f32::min);
        let max_z = rails
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let max_x = rails
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        approx(min_z, 0.0, 1e-3);
        // Positive angle bends toward +X. The outside rail has radius
        // r + 0.8675, so the furthest rail point in Z is that radius times
        // sin(angle) = 20.039; the inner rail at the end reaches x = r(1-cos a)
        // + 0.8675*(1-cos a) + 0.8675 = 2.843.
        approx(max_z, (radius + 0.8675) * angle.sin(), 0.02);
        assert!(max_x > 2.80 && max_x < 2.90, "max_x {max_x}");
        // Negative angle mirrors the bend toward -X.
        let mirror = [openrails::DynTrackSection {
            curved: true,
            param1: -angle,
            param2: radius,
        }];
        let (rails_m, _) = build_dynamic_track_geometry(&mirror, 1.435);
        let min_x_m = rails_m
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min);
        assert!(min_x_m < -2.80 && min_x_m > -2.90, "min_x {min_x_m}");
    }

    #[test]
    fn dynamic_track_keeps_joining_sections_connected() {
        let sections = [
            openrails::DynTrackSection {
                curved: false,
                param1: 10.0,
                param2: 0.0,
            },
            openrails::DynTrackSection {
                curved: true,
                param1: std::f32::consts::FRAC_PI_2,
                param2: 20.0,
            },
        ];
        let (rails, _) = build_dynamic_track_geometry(&sections, 1.435);
        // After the 10 m straight the quarter circle of radius 20 ends at
        // x = 20, z = 10 + 20. At the end the outside rail lies 0.8675 m
        // further in Z (lateral to the +X heading), so max Z is 30.8675.
        let max_z = rails
            .positions
            .iter()
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        let max_x = rails
            .positions
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        approx(max_z, 10.0 + 20.8675, 0.02);
        approx(max_x, 20.0, 0.02);
    }
}
