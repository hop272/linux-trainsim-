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
    let mesh = terrain_mesh(&grid, 100.0, 100.0, 4);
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
