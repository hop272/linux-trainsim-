use super::*;
use bevy::prelude::Vec3;
use std::collections::HashMap;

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

/// Read each TrackShape's `MainRoute` from the route and global tsection.dat
/// files. OpenRails uses this to pick the default switch route at a junction.
fn track_shape_main_routes(folder: &Path) -> HashMap<usize, usize> {
    let mut out = HashMap::new();
    for path in section_files(folder) {
        let Ok(nodes) = parse_file(&path) else {
            continue;
        };
        let mut shapes = Vec::new();
        for node in &nodes {
            node.collect("TrackShape", &mut shapes);
        }
        for shape in shapes {
            let Some(id) = shape.args.iter().find_map(|a| a.parse::<usize>().ok()) else {
                continue;
            };
            if let Some(route) = shape
                .child("MainRoute")
                .and_then(|n| n.numbers().first().copied())
                .filter(|v| v.is_finite() && *v >= 0.0)
            {
                out.insert(id, route as usize);
            }
        }
    }
    out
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

/// Build exact path pieces from the planned `.tdb` rows and the TrackSection
/// geometry `(index, length_m, curvature, grade_percent)`. Returns the
/// pieces in the local route frame and the real-world origin.
fn build_exact_pieces(
    rows: &[crate::openrails::topology::TdbRow],
    reversals: &[bool],
    sections: &[(usize, f32, f32, f32)],
) -> Option<(Vec<crate::route::ExactPiece>, [f64; 2])> {
    let mut by_index: HashMap<usize, (usize, f32, f32, f32)> = HashMap::new();
    for section in sections {
        by_index.insert(section.0, *section);
    }
    // Travel start in real world f64 first, so subtracting the origin keeps
    // centimetre precision instead of f32's 2 m steps at 26 million metres.
    let mut raw: Vec<(f64, f64, f32, f32, f32, f32, f32, usize)> = Vec::with_capacity(rows.len());
    for (k, row) in rows.iter().enumerate() {
        let Some(section) = by_index.get(&row.section) else {
            return None;
        };
        let length = section.1;
        if !length.is_finite() || length <= 0.0 {
            return None;
        }
        let reversed = reversals.get(k).copied().unwrap_or(false);
        let forward_curvature = section.2;
        let (x, y, z, heading, curvature, grade_percent) = if !reversed {
            // `.tdb` rows store the pin at the start of the piece. Pitch AX is
            // positive downhill in the raw world frame: dy/du = -AX.
            (
                row.x,
                row.y,
                row.z,
                row.ay,
                forward_curvature,
                -row.ax * 100.0,
            )
        } else {
            // Walk the same arc from its far end, facing the other way.
            let (end_x, end_z) = arc_end_f64(row.x, row.z, row.ay, forward_curvature, length);
            let end_heading = row.ay + forward_curvature * length + std::f32::consts::PI;
            (
                end_x,
                row.y - row.ax * length,
                end_z,
                end_heading,
                -forward_curvature,
                row.ax * 100.0,
            )
        };
        raw.push((
            x,
            z,
            y,
            heading,
            curvature,
            grade_percent,
            length,
            row.section,
        ));
    }
    if raw.is_empty() {
        return None;
    }
    let origin = [raw[0].0, raw[0].1];
    let mut pieces = Vec::with_capacity(raw.len());
    // `.tdb` rows store each section start independently, and rounding in
    // the file leaves gaps of a few millimetres to centimetres between rows.
    // OpenRails starts every section from its own row start; following those
    // raw starts makes the train jump at every joint. Chain each piece from
    // the exact end of the previous piece instead, in double precision, so
    // the path is continuous like the rail it represents. The row headings
    // and TrackSection shapes still come from the route data.
    let mut chain_x = raw[0].0;
    let mut chain_z = raw[0].1;
    for (_row_x, _row_z, y, heading, curvature, grade_percent, length, section) in raw {
        let (end_x, end_z) = arc_end_f64(chain_x, chain_z, heading, curvature, length);
        pieces.push(crate::route::ExactPiece {
            name: format!("Section {section}"),
            length,
            curvature,
            grade_percent,
            start_x: chain_x - origin[0],
            start_y: y as f64,
            start_z: chain_z - origin[1],
            heading,
            cant_m: 0.0,
        });
        chain_x = end_x;
        chain_z = end_z;
    }
    // Guard against unreadable geometry: every piece must be finite.
    if pieces.iter().any(|p| {
        !p.length.is_finite()
            || !p.curvature.is_finite()
            || !p.start_x.is_finite()
            || !p.start_y.is_finite()
            || !p.start_z.is_finite()
    }) {
        return None;
    }
    Some((pieces, origin))
}

/// Horizontal end point of an exact constant-curvature piece in world f64.
fn arc_end_f64(x: f64, z: f64, heading: f32, curvature: f32, length: f32) -> (f64, f64) {
    let yaw = heading as f64;
    let curvature = curvature as f64;
    let length = length as f64;
    if curvature.abs() < 1e-7 {
        (x + yaw.sin() * length, z + yaw.cos() * length)
    } else {
        let forward_x = yaw.sin();
        let forward_z = yaw.cos();
        let left_x = yaw.cos();
        let left_z = -yaw.sin();
        let turn = curvature * length;
        let along = turn.sin() / curvature;
        let sideways = (1.0 - turn.cos()) / curvature;
        (
            x + forward_x * along + left_x * sideways,
            z + forward_z * along + left_z * sideways,
        )
    }
}

/// Load an OpenRails route folder as a track for driving.
pub fn load_route_track(folder: &Path) -> Result<TrackPath, String> {
    load_route_track_with(folder, &[])
}

/// Like `load_route_track`, with the OpenRails junctions in `branches` set to
/// their branch pin. The track nodes and pins come from the `.tdb` graph.
/// Read OpenRails `.tdb` SpeedPostItem records and turn the limit/resume
/// signs into route speed limits. Sign positions come from their real world
/// `TrItemRData` coordinates, matched to the baked track; this works for
/// any routed path through the `.tdb` graph. Sign facing angle gives the
/// travel direction, like OpenRails `Signals.AddSpeed`.
pub(super) fn parse_speed_posts(
    text: &str,
    track: &TrackPath,
    default_limit_kmh: f32,
) -> Vec<crate::route::SpeedLimit> {
    let nodes = parse_text(text);
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let mut items = Vec::new();
    root.collect("SpeedPostItem", &mut items);
    let mut out = Vec::new();
    for item in items {
        let Some(data) = item.child("SpeedpostTrItemData") else {
            continue;
        };
        let Some(flags) = data.args.first().and_then(|a| a.parse::<u32>().ok()) else {
            continue;
        };
        // Flags bit 0 warning, bit 1 limit, both = resume; neither = milepost.
        let is_warning = flags & 1 != 0;
        let is_limit = flags & 2 != 0;
        let is_resume = is_warning && is_limit;
        if flags & 3 == 0 || (is_warning && !is_limit) {
            continue;
        }
        let nums = data.numbers();
        let angle = nums.last().copied().unwrap_or(0.0);
        let limit_kmh = if is_resume {
            default_limit_kmh
        } else {
            let Some(value) = data.args.get(1).and_then(|a| a.parse::<f32>().ok()) else {
                continue;
            };
            if !value.is_finite() || value <= 0.0 {
                continue;
            }
            let is_mph = flags & (1 << 8) != 0;
            if is_mph { value * 1.609_344 } else { value }
        };
        let Some(pos) = item.child("TrItemRData") else {
            continue;
        };
        let r = pos.numbers();
        if r.len() < 5 {
            continue;
        }
        let world_x = r[3] as f64 * 2048.0 + r[0] as f64;
        let world_z = r[4] as f64 * 2048.0 + r[2] as f64;
        let local = Vec3::new(
            (world_x - track.world_origin[0] as f64) as f32,
            0.0,
            (world_z - track.world_origin[1] as f64) as f32,
        );
        let at_m = track.nearest_s(local);
        if at_m <= 1.0 || at_m >= track.length - 1.0 {
            continue;
        }
        // Facing angle: same test as OpenRails Signals.AddSpeed. A sign that
        // faces along the forward line applies to reverse travel and vice versa.
        let heading = track.sample(at_m).heading;
        let mut delta = heading - (std::f32::consts::FRAC_PI_2 - angle);
        while delta > std::f32::consts::PI {
            delta -= std::f32::consts::TAU;
        }
        while delta < -std::f32::consts::PI {
            delta += std::f32::consts::TAU;
        }
        let direction = if delta.abs() < std::f32::consts::FRAC_PI_2 {
            -1
        } else {
            1
        };
        let label = if is_resume {
            "Resume".to_string()
        } else if flags & (1 << 8) != 0 {
            format!(
                "Speed post {:.0} mph",
                data.args
                    .get(1)
                    .and_then(|a| a.parse::<f32>().ok())
                    .unwrap_or(0.0)
            )
        } else {
            format!("Speed post {:.0} km/h", limit_kmh)
        };
        out.push(crate::route::SpeedLimit {
            at_m,
            limit_kmh,
            label,
            direction,
            resume: is_resume,
        });
    }
    out
}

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
    let mut plan_rows: Vec<crate::openrails::topology::TdbRow> = Vec::new();
    if let Some(tdb_path) = tdb.as_deref() {
        let main_routes = track_shape_main_routes(folder);
        match crate::openrails::topology::tdb_plan_with_main_routes(
            tdb_path,
            branches,
            &main_routes,
        ) {
            Ok(plan) => {
                order = plan.sections;
                reversals = plan.reversals;
                planned_order = plan.linked && !order.is_empty();
                junction_count = plan.junctions;
                world_anchor = plan.anchor;
                plan_rows = plan.rows;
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
    // Line speed limit from the .trk file, in km/h. OpenRails `SpeedLimit`
    // is stored in m/s; older/sample routes use `MaxLineSpeed` in km/h.
    let trk_speed_mps = root
        .find("SpeedLimit")
        .and_then(|n| n.first_arg())
        .and_then(|a| {
            a.trim()
                .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '_')
                .parse::<f32>()
                .ok()
        })
        .filter(|v| v.is_finite() && *v > 0.0);
    let max_line_kmh = if let Some(mps) = trk_speed_mps {
        mps * 3.6
    } else {
        node_quantity(&root, "MaxLineSpeed", quantity_kmh)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(crate::route::DEFAULT_LIMIT_KMH)
    };
    // Route electric supply data from the .trk file.
    let electrified_flag = root
        .find("Electrified")
        .and_then(|n| n.first_arg())
        .and_then(|a| a.parse::<f32>().ok())
        .unwrap_or(0.0);
    let max_line_voltage = root
        .find("MaxLineVoltage")
        .and_then(|n| n.first_arg())
        .and_then(|a| {
            a.trim()
                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                .parse::<f32>()
                .ok()
        })
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(0.0);
    let electrified = electrified_flag > 0.0 || max_line_voltage > 0.0;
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
    // Build the driven path from the same geometry the track renderer draws:
    // each planned `.tdb` row gives the exact shape-path start and heading,
    // and its TrackSection gives the exact straight or circular arc. This is
    // what OpenRails Traveller does, so curves and switches keep the wheels
    // on the drawn rails instead of cutting a chord between row starts.
    let exact = if planned_order && plan_rows.len() == ordered.len() {
        // Pass the raw sections: `ordered` has the legacy reversal sign
        // already applied, and `build_exact_pieces` applies it once from
        // `reversals` for both the start point and the curvature.
        build_exact_pieces(&plan_rows, &reversals, &sections)
    } else {
        None
    };
    if let Some((exact_pieces, origin)) = exact {
        let mut s = 0.0_f32;
        for piece in &exact_pieces {
            track
                .world_path
                .push(([piece.start_x as f32, piece.start_z as f32], s));
            s += piece.length;
        }
        if exact_pieces.len() > 1 {
            let p0 = [
                (origin[0] + exact_pieces[0].start_x) as f32,
                (origin[1] + exact_pieces[0].start_z) as f32,
            ];
            let p1 = [
                (origin[0] + exact_pieces[1].start_x) as f32,
                (origin[1] + exact_pieces[1].start_z) as f32,
            ];
            track.world_anchor = Some((p0, p1));
        }
        track.bake_exact_path(&exact_pieces, origin);
    }
    // Speed posts from the .tdb give the real per-direction speed limits.
    let speedposts = tdb
        .as_deref()
        .and_then(|path| read_text(path).ok())
        .map(|text| parse_speed_posts(&text, &track, max_line_kmh))
        .unwrap_or_default();
    let post_count = speedposts.len();
    let forward_posts = speedposts
        .iter()
        .filter(|p| !p.resume && p.direction == 1)
        .count();
    let reverse_posts = speedposts
        .iter()
        .filter(|p| !p.resume && p.direction == -1)
        .count();
    let mut next_forward: Vec<_> = speedposts
        .iter()
        .filter(|p| !p.resume && p.direction == 1 && p.at_m > 1017.0)
        .collect();
    next_forward.sort_by(|a, b| a.at_m.total_cmp(&b.at_m));
    let next_text: Vec<String> = next_forward
        .iter()
        .take(4)
        .map(|p| format!("{:.0} m {:.0} km/h ({})", p.at_m, p.limit_kmh, p.label))
        .collect();
    track.set_openrails_speed_limits(max_line_kmh, speedposts, electrified, max_line_voltage);
    bevy::log::info!(
        "OpenRails route {}: line limit {:.1} km/h, {} speed post(s) ({} forward, {} reverse; next forward: {}), electrified {} ({} V)",
        info.name,
        max_line_kmh,
        post_count,
        forward_posts,
        reverse_posts,
        next_text.join("; "),
        electrified,
        max_line_voltage
    );
    bevy::log::info!(
        "OpenRails route {}: {} sections, {:.0} m, {junction_count} junction(s)",
        info.name,
        ordered.len(),
        total_m
    );
    Ok(track)
}

#[cfg(test)]
mod smooth_path_tests {
    use super::*;

    fn row(section: usize, x: f64, y: f32, z: f64, ay: f32) -> crate::openrails::topology::TdbRow {
        crate::openrails::topology::TdbRow {
            section,
            shape: 0,
            uid: 0,
            tile_x: 0,
            tile_z: 0,
            x,
            y,
            z,
            ax: 0.0,
            ay,
            az: 0.0,
        }
    }

    #[test]
    fn exact_pieces_are_chained_so_tdb_row_gaps_do_not_jump() {
        // Two 20 m straight rows. The second row start is stored 15 mm short
        // and with a small heading step, like real `.tdb` rows.
        let rows = vec![
            row(7, 1000.0, 10.0, 1000.0, 0.0),
            row(7, 1000.0, 10.0, 1019.985, 0.02),
        ];
        let sections = vec![(7usize, 20.0_f32, 0.0_f32, 0.0_f32)];
        let (pieces, origin) =
            build_exact_pieces(&rows, &[false, false], &sections).expect("pieces");
        assert_eq!(pieces.len(), 2);
        // Second piece starts exactly at the first piece's computed end,
        // not at the raw row start (which was 15 mm short).
        assert!((pieces[1].start_z - (pieces[0].start_z + 20.0)).abs() < 1e-9);
        assert!((pieces[1].start_y - pieces[0].start_y).abs() < 1e-9);

        let ron = "(name: \"x\", description: \"\", speed_limit_kmh: 100.0, segments: [\
            (name: \"a\", length_m: 20.0, curve: Straight, grade_percent: 0.0),\
            (name: \"b\", length_m: 20.0, curve: Straight, grade_percent: 0.0)])";
        let mut track = TrackPath::from_ron(ron).unwrap();
        track.bake_exact_path(&pieces, origin);
        let before = track.sample(19.999).position;
        let after = track.sample(20.001).position;
        let gap = before.distance(after);
        assert!(gap < 0.01, "joint gap {gap} m");
        assert!((track.sample(19.0).position.z - 19.0).abs() < 0.01);
    }
}
