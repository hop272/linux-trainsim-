use super::*;

/// One track section: `(index, length_m, curvature_rad_per_m, grade_percent)`.
/// + curvature turns left.
///
/// Reads both layouts:
/// - real MSTS/OpenRails layout, where a section has child blocks:
///   `TrackSection ( 33080 SectionSize ( gauge length ) )` for a straight,
///   `TrackSection ( 33081 SectionCurve ( radius angle_deg ) )` for a curve
///   (length = radius * angle in radians, positive angle turns left), or
/// - the flat sample layout: `TrackSection ( index length curvature grade )`.
pub(super) fn section_from_node(node: &Node) -> Option<(usize, f32, f32, f32)> {
    // The index is the first number in the block head.
    let index = node
        .args
        .iter()
        .find_map(|a| a.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)? as usize;
    if let Some(size) = node.child("SectionSize") {
        let nums = size.numbers();
        // SectionSize ( gauge length ): the length is the last number.
        let length = nums.last().copied().unwrap_or(0.0);
        if length.is_finite() && length > 0.0 {
            return Some((index, length, 0.0, 0.0));
        }
    }
    // Route-specific tsection.dat layout (OpenRails RouteTrackSection), as
    // used by real BNSF / MSTS routes:
    //   TrackSection ( SectionCurve ( flag ) index a b )
    // The flag is 0 for a straight (b == 0, length a) or 1 for a curve
    // (a is the signed angle in radians, b the radius in metres).
    // This must be checked before the older two-number form.
    if let Some(curve) = node.child("SectionCurve") {
        let flag = curve.numbers().first().copied();
        let values = node.numbers();
        if let [index, a, b, ..] = values.as_slice() {
            if index.is_finite() && *index >= 0.0 && a.is_finite() && b.is_finite() {
                let index = *index as usize;
                // The real layout has three numbers and a leading flag inside
                // SectionCurve; the old test layout has only two numbers in
                // SectionCurve ( radius angle ) with no flag.
                let real_layout = curve.numbers().len() <= 1 && values.len() >= 3;
                if real_layout && b.abs() < 1e-6 && *a > 0.0 {
                    if flag.is_none() || flag == Some(0.0) || flag == Some(1.0) {
                        return Some((index, *a, 0.0, 0.0));
                    }
                }
                if real_layout && b.abs() > 1e-6 {
                    let radius = b.abs();
                    let length = a.abs() * radius;
                    if length > 0.0 && radius > 0.0 {
                        let curvature = if *a > 0.0 {
                            1.0 / radius
                        } else {
                            -1.0 / radius
                        };
                        return Some((index, length, curvature, 0.0));
                    }
                }
            }
        }
        // Older two-number curve: SectionCurve ( radius angle_deg ).
        let nums = curve.numbers();
        let (radius, angle) = match nums.as_slice() {
            [radius, angle, ..] => (*radius, *angle),
            [radius] => (*radius, 0.0),
            _ => (0.0, 0.0),
        };
        if radius.is_finite() && angle.is_finite() && radius.abs() > 0.01 && angle.abs() > 1e-6 {
            let length = radius.abs() * angle.abs().to_radians();
            if length > 0.0 {
                let curvature = if angle > 0.0 {
                    1.0 / radius.abs()
                } else {
                    -1.0 / radius.abs()
                };
                return Some((index, length, curvature, 0.0));
            }
        }
    }
    // Flat layout: TrackSection ( index length curvature grade ).
    let values = node.numbers();
    if values.len() >= 4 && values[1] > 0.0 {
        return Some((values[0] as usize, values[1], values[2], values[3]));
    }
    None
}

/// Track section files in the order they should be read: route-specific
/// overlay first (OpenRails/tsection.dat), then the global file next to the
/// routes folder (GLOBAL/tsection.dat), then any tsection*.dat under the
/// route folder. Later files replace sections with the same index.
fn section_files(folder: &Path) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for relative in [
        "OpenRails/tsection.dat",
        "OpenRails/tsection.DAT",
        "tsection.dat",
    ] {
        let path = folder.join(relative);
        if path.is_file() {
            candidates.push(path);
        }
    }
    let mut ancestor = folder.parent();
    for _ in 0..3 {
        if let Some(dir) = ancestor {
            for name in ["GLOBAL/tsection.dat", "global/tsection.dat"] {
                let path = dir.join(name);
                if path.is_file() && !candidates.contains(&path) {
                    candidates.push(path);
                }
            }
            ancestor = dir.parent();
        }
    }
    let mut local = Vec::new();
    files_recursive(folder, "dat", &mut local, 0);
    local.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().contains("tsection"))
            && !candidates.contains(p)
    });
    candidates.extend(local);
    candidates
}

fn read_sections(folder: &Path, tdb: Option<&Path>) -> Result<Vec<(usize, f32, f32, f32)>, String> {
    let mut sections: Vec<(usize, f32, f32, f32)> = Vec::new();
    let mut parsed_any_file = false;
    for path in section_files(folder) {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        parsed_any_file = true;
        let mut found = Vec::new();
        for node in &nodes {
            node.collect("TrackSection", &mut found);
        }
        for node in found {
            if let Some(section) = section_from_node(node) {
                if let Some(existing) = sections.iter_mut().find(|s| s.0 == section.0) {
                    *existing = section;
                } else {
                    sections.push(section);
                }
            }
        }
    }
    if sections.is_empty() {
        // Fall back to TrackSection blocks inside the .tdb.
        if let Some(tdb_path) = tdb {
            if let Ok(nodes) = parse_file(tdb_path) {
                parsed_any_file = true;
                let mut found = Vec::new();
                for node in &nodes {
                    node.collect("TrackSection", &mut found);
                }
                for node in found {
                    if let Some(section) = section_from_node(node) {
                        sections.push(section);
                    }
                }
            }
        }
    }
    if sections.is_empty() {
        return Err(format!(
            "no track sections found in {} ({})",
            folder.display(),
            if parsed_any_file {
                "tsection files were read but had no usable TrackSection blocks"
            } else {
                "no *.tsection.dat file was found"
            }
        ));
    }
    sections.sort_by_key(|s| s.0);
    Ok(sections)
}

/// Order of section indices from the track database, if it has TrackNode blocks.
fn read_tdb_order(tdb: Option<&Path>) -> Vec<usize> {
    let Some(path) = tdb else {
        return Vec::new();
    };
    let Ok(nodes) = parse_file(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut track_nodes = Vec::new();
    for node in &nodes {
        node.collect("TrackNode", &mut track_nodes);
    }
    for track_node in track_nodes {
        if let Some(section) = track_node.child("TrackSection") {
            if let Some(index) = section.numbers().first() {
                out.push(*index as usize);
            }
        }
    }
    // Real .tdb files store section references in TrVectorSection blocks.
    let mut vectors = Vec::new();
    for node in &nodes {
        node.collect("TrVectorSection", &mut vectors);
    }
    for vector in vectors {
        let index = vector
            .child("SectionIdx")
            .and_then(|n| n.numbers().first().copied())
            .or_else(|| vector.numbers().get(1).copied());
        if let Some(index) = index {
            if index >= 0.0 && !out.contains(&(index as usize)) {
                out.push(index as usize);
            }
        }
    }
    out
}

/// Load an OpenRails route folder as a track for driving.
pub fn load_route_track(folder: &Path) -> Result<TrackPath, String> {
    load_route_track_with(folder, &[])
}

/// Like `load_route_track`, with the OpenRails junctions in `branches` set to
/// their branch pin. The track nodes and pins come from the `.tdb` graph.
pub fn load_route_track_with(folder: &Path, branches: &[String]) -> Result<TrackPath, String> {
    let info = route_info(folder)?;
    let trk = find_trk(folder).ok_or_else(|| "no .trk route file".to_string())?;
    let trk_nodes = parse_file(&trk)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: trk_nodes,
    };
    let tdb_name = root
        .find("TrackDB")
        .and_then(|n| n.first_arg())
        .map(|s| s.to_string());
    let tdb = tdb_name
        .as_deref()
        .map(|name| folder.join(name.replace('\\', "/")))
        .filter(|p| p.is_file())
        .or_else(|| files_with_extension(folder, "tdb").into_iter().next());

    let sections = read_sections(folder, tdb.as_deref())?;
    // Plan the running path through the .tdb track node graph (junctions,
    // loops, sidings) instead of taking sections in file order.
    let mut order: Vec<usize> = Vec::new();
    let mut reversals: Vec<bool> = Vec::new();
    let mut planned_order = false;
    let mut junction_count = 0usize;
    let mut world_anchor: Option<([f32; 2], [f32; 2])> = None;
    let mut world_rows: Vec<[f32; 4]> = Vec::new();
    if let Some(tdb_path) = tdb.as_deref() {
        match crate::topology::tdb_plan(tdb_path, branches) {
            Ok(plan) => {
                order = plan.sections;
                reversals = plan.reversals;
                planned_order = plan.linked && !order.is_empty();
                junction_count = plan.junctions;
                world_anchor = plan.anchor;
                world_rows = plan.path;
            }
            Err(error) => {
                bevy::log::warn!(
                    "OpenRails .tdb graph could not be read ({error}); using file order"
                );
            }
        }
    }
    if order.is_empty() {
        order = read_tdb_order(tdb.as_deref());
    }
    let mut ordered: Vec<(usize, f32, f32, f32)> = Vec::with_capacity(sections.len());
    if order.is_empty() {
        // No usable .tdb order: keep the old behaviour and use every section.
        ordered.extend_from_slice(&sections);
    } else {
        // Real routes have their own section list in the .tdb. Sections from
        // tsection.dat that the route does not use must not be added, or the
        // line becomes tens of times too long. The same section index can be
        // used many times along the route, so every placement is kept.
        for (position, index) in order.into_iter().enumerate() {
            if let Some(section) = sections.iter().find(|s| s.0 == index) {
                let mut section = *section;
                if reversals.get(position).copied().unwrap_or(false) {
                    section.2 = -section.2;
                }
                ordered.push(section);
            }
        }
        if ordered.is_empty() {
            ordered.extend_from_slice(&sections);
        } else if !planned_order {
            // The order came from a short section list, not a planned .tdb
            // graph: keep the old behaviour and add the remaining sections.
            for section in &sections {
                if !ordered.iter().any(|s| s.0 == section.0) {
                    ordered.push(*section);
                }
            }
        }
    }
    let total_m: f32 = ordered.iter().map(|s| s.1).sum();

    // Build the track through the RON route format, so the same baking code
    // is used for built-in and OpenRails routes.
    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    // Line speed limit from the .trk file, in km/h (OpenRails MaxLineSpeed).
    let max_line_kmh = node_quantity(&root, "MaxLineSpeed", quantity_kmh)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(crate::route::DEFAULT_LIMIT_KMH);
    let mut ron = format!(
        "(name: \"{}\", description: \"{}\", speed_limit_kmh: {:.1}, segments: [\n",
        escape(&info.name),
        escape(&info.description),
        max_line_kmh
    );
    for (index, length, curvature, grade) in &ordered {
        let curve = if curvature.abs() < 1e-7 {
            "Straight".to_string()
        } else if *curvature > 0.0 {
            format!("Left(radius_m: {:.3})", 1.0 / curvature)
        } else {
            format!("Right(radius_m: {:.3})", 1.0 / -curvature)
        };
        ron.push_str(&format!(
            "    (name: \"Section {index}\", length_m: {length}, curve: {curve}, grade_percent: {grade}),\n"
        ));
    }
    ron.push_str("])");

    let mut track = TrackPath::from_ron(&ron).map_err(|e| format!("OpenRails track: {e}"))?;
    track.world_anchor = world_anchor;
    // Real world start of every planned section, paired with its distance
    // along the baked track, so scenery can follow the line along the route.
    if planned_order && world_rows.len() == ordered.len() {
        let mut s = 0.0_f32;
        let origin = [world_rows[0][0], world_rows[0][1]];
        let mut marks: Vec<(f32, [f32; 2], f32, f32)> = Vec::with_capacity(world_rows.len());
        for (row, section) in world_rows.iter().zip(ordered.iter()) {
            track
                .world_path
                .push(([row[0] - origin[0], row[1] - origin[1]], s));
            marks.push((s, [row[0], row[1]], row[2], row[3]));
            s += section.1;
        }
        // Put the baked track on the real world positions, heights and
        // headings from the .tdb, so terrain, scenery and rails share one
        // frame and the rail height matches the ground everywhere.
        track.apply_real_world(&marks);
    }
    bevy::log::info!(
        "OpenRails route {}: {} sections, {:.0} m, {junction_count} junction(s)",
        info.name,
        ordered.len(),
        total_m
    );
    Ok(track)
}
