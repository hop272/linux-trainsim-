use super::*;

#[test]
fn terrain_grid_interpolates_and_mesh_uses_heights() {
    let grid = openrails::TerrainGrid {
        width_m: 100.0,
        depth_m: 100.0,
        nx: 2,
        nz: 2,
        heights_m: vec![0.0, 10.0, 20.0, 30.0],
    };
    assert!((grid.height_at(0.0, 0.0) - 0.0).abs() < 1e-4);
    assert!((grid.height_at(1.0, 1.0) - 30.0).abs() < 1e-4);
    assert!((grid.height_at(0.5, 0.5) - 15.0).abs() < 1e-4);
    let mesh = terrain_mesh(&grid, 100.0, 100.0, 4, None);
    let positions = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|a| a.as_float3())
        .expect("positions");
    assert_eq!(positions.len(), 25);
    let max_y = positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    assert!((max_y - 30.0).abs() < 1e-3, "max height {max_y}");
}

#[test]
fn terrain_shelf_is_below_rail_top_and_valley_rises() {
    let near = terrain_offset(100.0, 2.0);
    assert!(near < -0.4 && near > -0.9, "near track ground {near}");
    let far = terrain_offset(100.0, 250.0);
    assert!(
        far > near + 2.0,
        "valley side {far} should rise above shelf {near}"
    );
}

#[test]
fn openrails_projection_mirrors_clip_x_without_touching_depth() {
    use bevy::camera::CameraProjection;
    // The main view is a perspective projection with clip-space X negated.
    // This gives the OpenRails Z-flipped view while world data stays raw MSTS.
    let mirrored = OpenRailsProjection {
        inner: PerspectiveProjection {
            fov: 52.0_f32.to_radians(),
            aspect_ratio: 16.0 / 9.0,
            near: 0.1,
            far: 3500.0,
            ..default()
        },
    };
    let raw = mirrored.inner.get_clip_from_view();
    let clip = mirrored.get_clip_from_view();
    assert!((clip.x_axis.x + raw.x_axis.x).abs() < 1e-6);
    assert!((clip.y_axis.y - raw.y_axis.y).abs() < 1e-6);
    assert!((clip.w_axis.w - raw.w_axis.w).abs() < 1e-6);
    for view in [
        Vec4::new(3.0, 1.5, -12.0, 1.0),
        Vec4::new(-7.0, 0.5, -40.0, 1.0),
    ] {
        let a = raw * view;
        let b = clip * view;
        assert!(((a.x / a.w) + (b.x / b.w)).abs() < 1e-5);
        assert!(((a.y / a.w) - (b.y / b.w)).abs() < 1e-5);
        assert!(((a.z / a.w) - (b.z / b.w)).abs() < 1e-5);
    }
}
