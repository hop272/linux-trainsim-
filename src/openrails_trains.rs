use super::*;

// --- Train loading (.eng / .wag) --------------------------------------------

/// One wagon file read from a `.wag` beside an engine.
#[derive(Debug, Clone)]
struct WagonSpec {
    name: String,
    mass_t: f32,
    brake_kn: f32,
    length_m: f32,
    shape: Option<String>,
    shape_folder: PathBuf,
    physics: VehiclePhysicsSpec,
    sound_sms: Vec<String>,
}

/// Every `Sound ("name.sms")` in a vehicle file, in file order.
fn vehicle_sounds(root: &Node) -> Vec<String> {
    let mut nodes = Vec::new();
    root.collect("Sound", &mut nodes);
    let mut out = Vec::new();
    for node in nodes {
        if let Some(arg) = node.first_arg() {
            let name = arg.trim().replace('\\', "/");
            if !name.is_empty()
                && name.to_ascii_lowercase().ends_with(".sms")
                && !out.iter().any(|n: &String| n.eq_ignore_ascii_case(&name))
            {
                out.push(name);
            }
        }
    }
    out
}

/// Numbers in a block, allowing a unit suffix (for example `2.5m`).
fn plain_numbers(node: &Node) -> Vec<f32> {
    node.args
        .iter()
        .filter_map(|a| {
            let text = a.trim();
            let trimmed =
                text.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '/');
            trimmed.parse::<f32>().ok()
        })
        .collect()
}

/// Shape file named by the wagon shape block, preferring the `Wagon` block.
/// Real `.eng` and `.wag` files use `WagonShape ( "x.s" )` (Open Rails
/// `MSTSWagon.cs` token `wagon(wagonshape`). `Shape ( "x.s" )` is accepted
/// too for older and hand-written files.
fn wagon_shape(root: &Node) -> Option<String> {
    let shape = root
        .find("Wagon")
        .and_then(|wagon| wagon.find("WagonShape").or_else(|| wagon.find("Shape")))
        .or_else(|| root.find("WagonShape"))
        .or_else(|| root.find("Shape"))?;
    let arg = shape.first_arg()?.trim().replace('\\', "/");
    if arg.is_empty() { None } else { Some(arg) }
}

/// First diesel exhaust stack from the `.eng` `Effects ( DieselSpecialEffects
/// ( Exhaust1 ( x y z dx dy dz width ) ) )` block. OpenRails negates MSTS Z
/// (`ParticleEmitterData`), so the result uses vehicle-local +Z forward.
fn parse_exhaust_stack(root: &Node) -> Option<[f32; 3]> {
    let effects = root
        .find("DieselSpecialEffects")
        .or_else(|| root.find("SpecialEffects"))?;
    let stack = effects.children.iter().find(|child| {
        child
            .name
            .to_ascii_lowercase()
            .starts_with("exhaust")
    })?;
    let nums: Vec<f32> = stack
        .args
        .iter()
        .filter_map(|arg| leading_number(arg))
        .collect();
    let [x, y, z, ..] = nums.as_slice() else {
        return None;
    };
    if x.is_finite() && y.is_finite() && z.is_finite() {
        Some([*x, *y, -*z])
    } else {
        None
    }
}

/// Length in metres from a `Size ( width height length )` block.
fn wagon_length(root: &Node) -> Option<f32> {
    let size = root
        .find("Wagon")
        .and_then(|wagon| wagon.find("Size"))
        .or_else(|| root.find("Size"))?;
    let nums = plain_numbers(size);
    let length = match nums.as_slice() {
        [_, _, length, ..] => *length,
        [length] => *length,
        _ => return None,
    };
    if length.is_finite() && length > 0.0 {
        Some(length.clamp(4.0, 40.0))
    } else {
        None
    }
}


// --- Per-vehicle physics from .eng / .wag (Job 1) ---------------------------

use crate::physics::{
    self, BearingType, CouplerSpec, TractionCurve, VehiclePhysics, WagonType,
};
use crate::trains::VehiclePhysicsSpec;

/// Parse the leading number of a token, ignoring a unit suffix.
fn leading_number(text: &str) -> Option<f32> {
    let t = text.trim();
    let end = t
        .char_indices()
        .position(|(i, c)| {
            !(c.is_ascii_digit()
                || c == '.'
                || c == '-'
                || c == '+'
                || ((c == 'e' || c == 'E') && i > 0))
        })
        .unwrap_or(t.len());
    t[..end].parse::<f32>().ok()
}

fn distance_m(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let v = leading_number(&t)?;
    if t.ends_with("mm") {
        Some(v / 1000.0)
    } else if t.ends_with("cm") {
        Some(v / 100.0)
    } else if t.ends_with("km") {
        Some(v * 1000.0)
    } else if t.ends_with("ft") {
        Some(v * 0.3048)
    } else if t.ends_with("in") || t.ends_with('"') {
        Some(v * 0.0254)
    } else {
        Some(v)
    }
}

fn force_n(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let v = leading_number(&t)?;
    if t.contains("lbf") || t.ends_with("lb") {
        Some(v * 4.448_221_6)
    } else if t.ends_with("kn") {
        Some(v * 1000.0)
    } else if t.ends_with("mn") {
        Some(v * 1_000_000.0)
    } else {
        Some(v)
    }
}

fn stiffness_npm(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let v = leading_number(&t)?;
    if t.contains("lbf/in") {
        Some(v * 4.448_221_6 / 0.0254)
    } else if t.contains("lbf/ft") {
        Some(v * 4.448_221_6 / 0.3048)
    } else if t.contains("kn/m") {
        Some(v * 1000.0)
    } else if t.contains("n/mm") {
        Some(v * 1000.0)
    } else {
        Some(v)
    }
}

fn speed_mps_value(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let v = leading_number(&t)?;
    if t.contains("mph") {
        Some(v * 0.447_04)
    } else if t.contains("km/h") || t.contains("kmh") || t.contains("kph") {
        Some(v / 3.6)
    } else if t.contains("ft/s") {
        Some(v * 0.3048)
    } else {
        Some(v)
    }
}

fn resistance_nspm(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let v = leading_number(&t)?;
    if t.ends_with("lbf/mph") {
        Some(v * 9.950_388_4)
    } else {
        Some(v)
    }
}

/// OpenRails legacy MSTS `Friction ( C1 E1 V2 C2 E2 )` block, used when
/// the vehicle has no `ORTSDavis_A` and no `ORTSBearingType`.
fn parse_legacy_friction(root: &Node) -> Option<(f32, f32, f32, f32)> {
    let node = root.find("Friction")?;
    let a = &node.args;
    let c1 = resistance_nspm(a.first()?)?;
    let e1 = leading_number(a.get(1)?)?;
    let v2 = speed_mps_value(a.get(2)?)?;
    let c2 = resistance_nspm(a.get(3)?)?;
    let e2 = leading_number(a.get(4)?)?;
    physics::openrails_legacy_friction(c1, e1, v2, c2, e2)
}

fn parse_curtius_kniffler(root: &Node) -> Option<(f32, f32, f32)> {
    let node = root
        .find("ORTSCurtius_Kniffler")
        .or_else(|| root.find("ORTSAdhesion").and_then(|n| n.find("ORTSCurtius_Kniffler")))?;
    let a = node.args.first().and_then(|s| leading_number(s)).filter(|v| *v > 0.0)?;
    let b = node.args.get(1).and_then(|s| leading_number(s)).filter(|v| *v > 0.0).unwrap_or(44.0);
    let c = node.args.get(2).and_then(|s| leading_number(s)).filter(|v| *v > 0.0).unwrap_or(0.161);
    Some((a, b, c))
}

fn first_force(root: &Node, name: &str) -> Option<f32> {
    root.find(name)
        .and_then(|n| n.first_arg())
        .and_then(force_n)
}

fn first_distance(root: &Node, name: &str) -> Option<f32> {
    root.find(name)
        .and_then(|n| n.first_arg())
        .and_then(distance_m)
}

fn first_speed(root: &Node, name: &str) -> Option<f32> {
    root.find(name)
        .and_then(|n| n.first_arg())
        .and_then(speed_mps_value)
}

fn bool_arg(node: &Node) -> bool {
    match node.first_arg().map(|s| s.to_ascii_lowercase()) {
        Some(s) => matches!(s.as_str(), "1" | "true" | "yes" | "on"),
        None => false,
    }
}

/// Find a nested block by a path of block names.
fn nested_node<'a>(root: &'a Node, path: &[&str]) -> Option<&'a Node> {
    let mut cur = root.find(path.first()?)?;
    for name in &path[1..] {
        cur = cur.find(name)?;
    }
    Some(cur)
}

/// Read an OpenRails three-zone coupler block if present.
fn parse_coupler_from_root(root: &Node) -> CouplerSpec {
    let mut c = CouplerSpec::default();
    let Some(coupling) = root.find("Coupling") else {
        return c;
    };
    let spring = coupling.find("Spring").unwrap_or(coupling);
    if let Some(r0) = spring.child("R0").or_else(|| spring.find("R0")) {
        if let Some(v) = r0.args.first().and_then(|s| distance_m(s)) {
            c.r0_x_m = v;
        }
        if let Some(v) = r0.args.get(1).and_then(|s| distance_m(s)) {
            c.r0_diff_m = v;
            c.r0_y_m = v;
        }
    }
    if let Some(n) = spring.find("Stiffness") {
        if let Some(v) = n.args.first().and_then(|s| stiffness_npm(s)) {
            c.simple_stiffness_np_m = v;
        }
    }
    if let Some(n) = spring.find("ORTSSlack") {
        if let Some(v) = n.args.first().and_then(|s| distance_m(s)) {
            c.r0_diff_m = v;
        }
    }
    if let Some(n) = spring.find("CouplingHasRigidConnection") {
        c.rigid = bool_arg(n);
    }
    let mut advanced = false;
    if let Some(n) = spring.find("ORTSTensionStiffness") {
        let v: Vec<f32> = n.args.iter().filter_map(|s| stiffness_npm(s)).collect();
        if let Some(a) = v.first() {
            c.tension_stiffness_1_np_m = *a;
        }
        if let Some(b) = v.get(1) {
            c.tension_stiffness_2_np_m = *b;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSCompressionStiffness") {
        let v: Vec<f32> = n.args.iter().filter_map(|s| stiffness_npm(s)).collect();
        if let Some(a) = v.first() {
            c.compression_stiffness_1_np_m = *a;
        }
        if let Some(b) = v.get(1) {
            c.compression_stiffness_2_np_m = *b;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSTensionR0") {
        if let Some(v) = n.args.first().and_then(|s| distance_m(s)) {
            c.tension_r0_y_m = v;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSCompressionR0") {
        if let Some(v) = n.args.first().and_then(|s| distance_m(s)) {
            c.compression_r0_y_m = v;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSTensionSlack") {
        if let Some(v) = n.args.first().and_then(|s| distance_m(s)) {
            c.tension_slack_a_m = v;
        }
        if let Some(v) = n.args.get(1).and_then(|s| distance_m(s)) {
            c.tension_slack_b_m = v;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSCompressionSlack") {
        if let Some(v) = n.args.first().and_then(|s| distance_m(s)) {
            c.compression_slack_a_m = v;
        }
        if let Some(v) = n.args.get(1).and_then(|s| distance_m(s)) {
            c.compression_slack_b_m = v;
        }
        advanced = true;
    }
    if let Some(n) = spring.find("ORTSBreak") {
        if let Some(v) = n.args.first().and_then(|s| force_n(s)) {
            c.break1_n = v;
        }
        if let Some(v) = n.args.get(1).and_then(|s| force_n(s)) {
            c.break2_n = v;
        }
    }
    c.advanced = advanced;
    c
}

/// Parse `ORTSMaxTractiveForceCurves`. The OpenRails block holds a throttle
/// value and an `( speed force speed force ... )` group for each throttle.
fn parse_traction_curve_from_root(root: &Node) -> Option<TractionCurve> {
    let node = root.find("ORTSMaxTractiveForceCurves")?;
    let mut rows: Vec<(f32, Vec<(f32, f32)>)> = Vec::new();
    let raw_groups: Vec<&Node> = node
        .children
        .iter()
        .filter(|c| c.name.is_empty() || c.name.eq_ignore_ascii_case("Interpolator"))
        .collect();
    let throttles: Vec<f32> = node
        .args
        .iter()
        .filter_map(|a| a.trim().parse::<f32>().ok())
        .collect();
    if !raw_groups.is_empty() {
        for (i, group) in raw_groups.iter().enumerate() {
            let mut pts = Vec::new();
            let mut values = group.args.iter();
            while let (Some(x), Some(y)) = (values.next(), values.next()) {
                if let (Some(x), Some(y)) = (speed_mps_value(x), force_n(y)) {
                    pts.push((x, y));
                }
            }
            if pts.is_empty() {
                // A group can also be a flat list of numbers.
                let nums: Vec<f32> = group
                    .args
                    .iter()
                    .filter_map(|a| leading_number(a))
                    .collect();
                for pair in nums.chunks_exact(2) {
                    pts.push((pair[0], pair[1]));
                }
            }
            if !pts.is_empty() {
                let throttle = throttles.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0);
                rows.push((throttle, pts));
            }
        }
    }
    if rows.is_empty() && node.args.len() >= 5 {
        // Flat fallback: throttle x1 y1 x2 y2 ... for one row.
        let nums: Vec<f32> = node.args.iter().filter_map(|a| leading_number(a)).collect();
        if nums.len() >= 5 {
            let throttle = nums[0].clamp(0.0, 1.0);
            let pts: Vec<(f32, f32)> = nums[1..]
                .chunks_exact(2)
                .map(|p| (p[0], p[1]))
                .collect();
            rows.push((throttle, pts));
        }
    }
    if rows.is_empty() {
        None
    } else {
        Some(TractionCurve { rows })
    }
}

/// Build one vehicle's physics from an already parsed `.eng` or `.wag` root.
pub fn vehicle_physics_from_root(
    root: &Node,
    kind: VehicleKind,
    mass_t: f32,
    length_m: f32,
) -> VehiclePhysics {
    let is_engine = kind == VehicleKind::Loco;
    let length = length_m.clamp(2.0, 60.0);
    let mut p = VehiclePhysics::default_vehicle(length);
    p.mass_kg = (mass_t * 1000.0).max(100.0);
    p.wagon_type = if is_engine {
        WagonType::Engine
    } else {
        WagonType::Freight
    };

    let power_kw = node_quantity(root, "MaxPower", quantity_kw);
    p.power_w = power_kw.unwrap_or(if is_engine { 2200.0 } else { 0.0 }) * 1000.0;
    let traction_kn = node_quantity(root, "MaxTractiveEffort", quantity_kn)
        .or_else(|| {
            root.find("MaxForce")
                .and_then(|n| n.first_arg())
                .and_then(force_n)
                .map(|n| n / 1000.0)
        });
    p.max_tractive_force_n = traction_kn.unwrap_or(if is_engine { 350.0 } else { 0.0 }) * 1000.0;
    let brake_kn = node_quantity(root, "MaxBrakingForce", quantity_kn)
        .or_else(|| node_quantity(root, "MaxBrakeForce", quantity_kn));
    p.max_braking_force_n = brake_kn.unwrap_or(if is_engine { 250.0 } else { 80.0 }) * 1000.0;
    let max_speed_kmh = node_quantity(root, "MaxVelocity", quantity_kmh).unwrap_or(100.0);
    p.max_speed_mps = max_speed_kmh.clamp(5.0, 500.0) / 3.6;

    p.electric = root.find("Electric").is_some()
        || root
            .find("EngineType")
            .and_then(|n| n.first_arg())
            .is_some_and(|s| s.to_ascii_lowercase().contains("electric"));
    p.tilting = root
        .find("ORTSTilt")
        .map(bool_arg)
        .or_else(|| root.find("Tilting").map(bool_arg))
        .unwrap_or(false);
    p.traction_curve = parse_traction_curve_from_root(root);
    if let Some(v) = first_speed(root, "ORTSUnloadingSpeed") {
        p.unloading_speed_mps = v;
    }
    if let Some(v) = first_force(root, "ORTSMaxContinuousForce") {
        p.max_continuous_force_n = v;
    }

    p.bearing_type = match root
        .find("ORTSBearingType")
        .and_then(|n| n.first_arg())
        .map(|s| s.to_ascii_lowercase())
    {
        Some(t) if t.contains("roller") => BearingType::Roller,
        Some(t) if t.contains("low") => BearingType::Low,
        Some(t) if t.contains("grease") => BearingType::Grease,
        _ => BearingType::Friction,
    };
    if let Some((a, b, c)) = parse_curtius_kniffler(root) {
        p.curtius_kniffler_a = a;
        p.curtius_kniffler_b = b;
        p.curtius_kniffler_c = c;
    }

    // Dimensions and bogies. OpenRails MSTSWagon: coupler-face length is
    // Size length unless ORTSLengthCouplerFace is given; car body length is
    // coupler-face length - 0.8 m; bogie centre length is coupler-face
    // length - 4.3 m.
    let face_length = first_distance(root, "ORTSLengthCouplerFace")
        .map(|v| v.clamp(1.0, 80.0))
        .unwrap_or(length);
    p.coupler_face_length_m = face_length;
    p.car_body_length_m = first_distance(root, "ORTSLengthCarBody")
        .map(|v| v.clamp(1.0, 80.0))
        .unwrap_or_else(|| (face_length - 0.8).max(1.0));
    let bogie_centre = first_distance(root, "ORTSLengthBogieCentre")
        .or_else(|| first_distance(root, "BogieCentreLength"))
        .unwrap_or_else(|| (face_length - 4.3).max(1.0));
    p.bogie_centre_length_m = bogie_centre.clamp(0.5, face_length);
    if let Some(v) = first_distance(root, "ORTSBogiePivotHeight") {
        p.bogie_pivot_height_m = v;
    }
    let three_axle = is_engine;
    let axles_per_bogie = if three_axle { 3 } else { 2 };
    let rigid_default = if three_axle {
        physics::RIGID_WHEELBASE_LOCO_3AXLE_M
    } else {
        physics::RIGID_WHEELBASE_FREIGHT_M
    };
    p.rigid_wheelbase_m =
        first_distance(root, "ORTSRigidWheelBase").unwrap_or(rigid_default);
    p.bogie_count = 2;
    p.axle_offsets_m = physics::default_axle_offsets(
        p.bogie_centre_length_m,
        p.rigid_wheelbase_m,
        p.bogie_count,
        axles_per_bogie,
    );
    p.wheel_radius_m = first_distance(root, "WheelRadius")
        .or_else(|| first_distance(root, "DriverWheelRadius"))
        .unwrap_or(physics::WHEEL_RADIUS_M)
        .clamp(0.1, 1.5);
    p.powered_axles = if is_engine { p.axle_offsets_m.len() } else { 0 };

    // Davis values: explicit OpenRails fields or the bearing-based formula.
    let axles = p.axle_offsets_m.len();
    p.davis_a_n = first_force(root, "ORTSDavis_A")
        .unwrap_or_else(|| physics::davis_a_value(p.bearing_type, p.mass_kg, axles));
    p.davis_b_n_per_ms = root
        .find("ORTSDavis_B")
        .and_then(|n| n.first_arg())
        .and_then(force_n)
        .unwrap_or_else(|| physics::davis_b_value(p.bearing_type, p.mass_kg, axles, p.wagon_type));
    p.davis_c_n_per_ms2 = root
        .find("ORTSDavis_C")
        .and_then(|n| n.first_arg())
        .and_then(leading_number)
        .unwrap_or_else(|| physics::davis_c_value(p.frontal_area_m2, p.drag_constant));
    if root.find("ORTSDavis_A").is_none() && root.find("ORTSBearingType").is_none() {
        if let Some((standstill, a, b, c)) = parse_legacy_friction(root) {
            p.standstill_friction_n = standstill;
            p.davis_a_n = a;
            p.davis_b_n_per_ms = b;
            p.davis_c_n_per_ms2 = c;
        }
    }
    if let Some(v) = first_force(root, "ORTSStandstillFriction") {
        p.standstill_friction_n = v;
    }

    // Brake pressures and friction.
    if let Some(n) = root.find("BrakeCylinderPressurePSI").or_else(|| root.find("MaxBrakeCylinderPressurePSI")) {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            p.max_cylinder_pressure_psi = v.max(1.0);
        }
    }
    if let Some(n) = root.find("ReferencePressurePSI") {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            p.reference_pressure_psi = v.max(1.0);
        }
    }
    if let Some(n) = root.find("BrakeCylinderSpringPressurePSI") {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            p.cylinder_spring_pressure_psi = v;
        }
    }
    if let Some(n) = root.find("BrakePipePressurePSI") {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            p.brake_pipe_pressure_psi = v.max(10.0);
        }
    }
    if p.reference_pressure_psi <= p.cylinder_spring_pressure_psi {
        p.reference_pressure_psi = p.max_cylinder_pressure_psi;
    }
    if let Some(n) = root.find("ORTSSkidFriction") {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            p.skid_friction = v.clamp(0.01, 0.5);
        }
    }
    if let Some(n) = root.find("AdhesionFactor") {
        if let Some(v) = n.first_arg().and_then(leading_number) {
            if v > 0.0 {
                p.adhesion_multiplier = v;
            }
        }
    }

    p.coupler = parse_coupler_from_root(root);
    p
}

/// Parse one `.eng` or `.wag` file into vehicle physics (Job 1 public entry).
pub fn parse_vehicle_physics(path: &Path, kind: VehicleKind) -> Result<VehiclePhysics, String> {
    let nodes = parse_file(path)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let mass_t = node_quantity(&root, "Mass", quantity_tonnes)
        .unwrap_or(30.0)
        .max(0.1);
    let length = wagon_length(&root).unwrap_or(18.0);
    Ok(vehicle_physics_from_root(&root, kind, mass_t, length))
}

/// Convert physics back into the serialisable per-vehicle spec used by
/// `VehicleSpec`.
pub fn physics_to_spec(p: &VehiclePhysics) -> VehiclePhysicsSpec {
    VehiclePhysicsSpec {
        mass_t: Some(p.mass_kg / 1000.0),
        power_kw: Some(p.power_w / 1000.0),
        max_tractive_kn: Some(p.max_tractive_force_n / 1000.0),
        max_brake_kn: Some(p.max_braking_force_n / 1000.0),
        max_speed_kmh: Some(p.max_speed_mps * 3.6),
        length_carbody_m: Some(p.car_body_length_m),
        length_coupler_face_m: Some(p.coupler_face_length_m),
        bogie_centre_length_m: Some(p.bogie_centre_length_m),
        bogie_pivot_height_m: Some(p.bogie_pivot_height_m),
        bogie_count: Some(p.bogie_count),
        axle_offsets_m: Some(p.axle_offsets_m.clone()),
        powered_axles: Some(p.powered_axles),
        wheel_radius_m: Some(p.wheel_radius_m),
        rigid_wheelbase_m: Some(p.rigid_wheelbase_m),
        tilting: Some(p.tilting),
        electric: Some(p.electric),
        type_: Some(match p.wagon_type {
            WagonType::Engine => "Engine",
            WagonType::Passenger => "Passenger",
            WagonType::Freight => "Freight",
            WagonType::Tender => "Tender",
        }.to_string()),
        bearing_type: Some(match p.bearing_type {
            BearingType::Friction => "Friction",
            BearingType::Roller => "Roller",
            BearingType::Low => "Low",
            BearingType::Grease => "Grease",
        }.to_string()),
        davis_a_n: Some(p.davis_a_n),
        davis_b_n_per_ms: Some(p.davis_b_n_per_ms),
        davis_c_n_per_ms2: Some(p.davis_c_n_per_ms2),
        standstill_friction_n: Some(p.standstill_friction_n),
        merge_speed_mps: Some(p.merge_speed_mps),
        frontal_area_m2: Some(p.frontal_area_m2),
        drag_constant: Some(p.drag_constant),
        max_cylinder_pressure_psi: Some(p.max_cylinder_pressure_psi),
        reference_pressure_psi: Some(p.reference_pressure_psi),
        cylinder_spring_pressure_psi: Some(p.cylinder_spring_pressure_psi),
        brake_pipe_pressure_psi: Some(p.brake_pipe_pressure_psi),
        skid_friction: Some(p.skid_friction),
        adhesion_multiplier: Some(p.adhesion_multiplier),
        curtius_kniffler_a: Some(p.curtius_kniffler_a),
        curtius_kniffler_b: Some(p.curtius_kniffler_b),
        curtius_kniffler_c: Some(p.curtius_kniffler_c),
        max_continuous_force_n: Some(p.max_continuous_force_n),
        unloading_speed_mps: Some(p.unloading_speed_mps),
        r0_x_m: Some(p.coupler.r0_x_m),
        simple_stiffness_np_m: Some(p.coupler.simple_stiffness_np_m),
        tension_r0_y_m: Some(p.coupler.tension_r0_y_m),
        tension_slack_a_m: Some(p.coupler.tension_slack_a_m),
        tension_slack_b_m: Some(p.coupler.tension_slack_b_m),
        tension_stiffness_1_np_m: Some(p.coupler.tension_stiffness_1_np_m),
        tension_stiffness_2_np_m: Some(p.coupler.tension_stiffness_2_np_m),
        compression_r0_y_m: Some(p.coupler.compression_r0_y_m),
        compression_slack_a_m: Some(p.coupler.compression_slack_a_m),
        compression_slack_b_m: Some(p.coupler.compression_slack_b_m),
        compression_stiffness_1_np_m: Some(p.coupler.compression_stiffness_1_np_m),
        compression_stiffness_2_np_m: Some(p.coupler.compression_stiffness_2_np_m),
        break1_n: Some(p.coupler.break1_n),
        break2_n: Some(p.coupler.break2_n),
        rigid_coupler: Some(p.coupler.rigid),
        advanced_coupler: Some(p.coupler.advanced),
    }
}

fn vec3_node(node: &Node) -> Option<[f32; 3]> {
    let n = node.numbers();
    if n.len() >= 3 {
        Some([n[0], n[1], n[2]])
    } else {
        None
    }
}

fn clean_cab_path(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('"').replace('\\', "/");
    if t.is_empty() || t.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(t)
    }
}

/// Read cab data from an `.eng` or `.wag` root block.
fn parse_cab_spec(root: &Node, folder: &Path) -> Option<CabSpec> {
    let cabview = root
        .find("CabView")
        .and_then(|n| n.args.first())
        .and_then(|s| clean_cab_path(s));
    let head_out = root.find("HeadOut").and_then(vec3_node);
    let cab3d = root.find("ORTS3DCab");
    let shape_3d = cab3d
        .and_then(|b| b.find("ORTS3DCabFile"))
        .or_else(|| root.find("ORTS3DCabFile"))
        .and_then(|n| n.args.first())
        .and_then(|s| clean_cab_path(s));
    let head_pos = cab3d
        .and_then(|b| b.find("ORTS3DCabHeadPos"))
        .or_else(|| root.find("ORTS3DCabHeadPos"))
        .and_then(vec3_node);
    let rotation_limit = cab3d
        .and_then(|b| b.find("ORTS3DCabRotationLimit"))
        .or_else(|| root.find("ORTS3DCabRotationLimit"))
        .and_then(vec3_node);
    let start_direction = cab3d
        .and_then(|b| b.find("ORTS3DCabStartDirection"))
        .or_else(|| root.find("ORTS3DCabStartDirection"))
        .and_then(vec3_node);
    if cabview.is_none() && shape_3d.is_none() && head_out.is_none() {
        return None;
    }
    Some(CabSpec {
        cabview,
        shape_3d,
        head_pos,
        rotation_limit,
        start_direction,
        head_out,
        folder: Some(folder.to_path_buf()),
    })
}

fn parse_engine_spec(path: &Path, wagons: &[WagonSpec]) -> Result<TrainInfo, String> {
    let nodes = parse_file(path)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let loco_folder = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let cab = parse_cab_spec(&root, &loco_folder);
    let engine = root
        .find("Engine")
        .or_else(|| root.find("Diesel"))
        .or_else(|| root.find("Electric"))
        .or_else(|| root.find("Steam"))
        .ok_or_else(|| format!("{}: no Engine block", path.display()))?;
    let name = engine
        .first_arg()
        .map(|s| s.to_string())
        .or_else(|| root.find("EngineID").and_then(|n| n.args.first().cloned()))
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("OpenRails engine")
                .to_string()
        });
    let number = root
        .find("EngineID")
        .and_then(|n| n.args.get(1).cloned())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("OR")
                .to_string()
        });
    let loco_mass_t = node_quantity(&root, "Mass", quantity_tonnes)
        .unwrap_or(120.0)
        .max(1.0);
    let power_kw = node_quantity(&root, "MaxPower", quantity_kw)
        .unwrap_or(1500.0)
        .max(50.0);
    let traction_kn = node_quantity(&root, "MaxTractiveEffort", quantity_kn)
        .unwrap_or(250.0)
        .max(10.0);
    let max_speed_kmh = node_quantity(&root, "MaxVelocity", quantity_kmh)
        .unwrap_or(100.0)
        .clamp(20.0, 350.0);
    let brake_loco_kn = node_quantity(&root, "MaxBrakingForce", quantity_kn)
        .unwrap_or(180.0)
        .max(10.0);

    let loco_length = wagon_length(&root).unwrap_or(18.0);
    let loco_physics = vehicle_physics_from_root(&root, VehicleKind::Loco, loco_mass_t, loco_length);
    let mut vehicles = vec![VehicleSpec {
        kind: VehicleKind::Loco,
        length_m: loco_length,
        livery: Livery::Gbrf,
        label: number.clone(),
        shape: wagon_shape(&root),
        shape_folder: Some(loco_folder),
        physics: physics_to_spec(&loco_physics),
        sound_sms: vehicle_sounds(&root),
        cab,
        exhaust_stack: parse_exhaust_stack(&root),
    }];
    let mut mass_kg = loco_mass_t * 1000.0;
    let mut brake_kn = brake_loco_kn * 1000.0;
    for wagon in wagons.iter().take(8) {
        vehicles.push(VehicleSpec {
            kind: VehicleKind::Wagon,
            length_m: wagon.length_m,
            livery: Livery::Coal,
            label: wagon.name.clone(),
            shape: wagon.shape.clone(),
            shape_folder: Some(wagon.shape_folder.clone()),
            physics: wagon.physics.clone(),
            sound_sms: wagon.sound_sms.clone(),
            cab: None,
            exhaust_stack: None,
        });
        mass_kg += wagon.mass_t * 1000.0;
        brake_kn += wagon.brake_kn * 1000.0;
    }
    // Specs are expressed as totals for the whole consist.
    let power_total_kw = power_kw;
    let traction_total_kn = traction_kn;
    let brake_total_kn = brake_kn / 1000.0;
    let description = format!(
        "OpenRails train from {}. {} kW, {:.0} kN tractive effort, {:.1} t total, {:.0} km/h, {:.0} kN brake. {} wagon(s).",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
        power_total_kw,
        traction_total_kn,
        mass_kg / 1000.0,
        max_speed_kmh,
        brake_total_kn,
        wagons.len().min(8)
    );
    Ok(TrainInfo {
        name: format!("{name} (OpenRails)"),
        description,
        spec: TrainSpec {
            name,
            number,
            description: String::new(),
            kind: TrainKind::DieselLoco,
            mass_kg,
            power_kw: power_total_kw,
            max_tractive_kn: traction_total_kn,
            max_brake_kn: brake_total_kn,
            max_speed_kmh,
            vehicles,
        },
    })
}

/// Find a folder under `parent` with the given name, ignoring letter case.
fn find_subfolder(parent: &Path, name: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(parent).ok()?;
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

/// Find a trainset sub-folder (ignoring letter case) and a file inside it.
fn trainset_file(trainset: &Path, folder: &str, file: &str) -> Option<PathBuf> {
    let folder_path = find_subfolder(trainset, folder)?;
    let wanted = if file.to_ascii_lowercase().ends_with(".eng")
        || file.to_ascii_lowercase().ends_with(".wag")
    {
        file.to_string()
    } else {
        format!("{file}.eng")
    };
    let wanted_wag = wanted.replace(".eng", ".wag");
    let mut candidates = vec![wanted, wanted_wag];
    let stem = file.to_ascii_lowercase();
    let entries = fs::read_dir(&folder_path).ok()?;
    let found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    for ext in ["eng", "wag"] {
        if let Some(path) = found.iter().find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.eq_ignore_ascii_case(&candidates[0])
                    || n.eq_ignore_ascii_case(&candidates[1])
                    || n.to_ascii_lowercase() == format!("{stem}.{ext}")
            })
        }) {
            return Some(path.clone());
        }
    }
    candidates.clear();
    None
}

/// Read one `.eng` or `.wag` file and return its vehicle data.
fn read_vehicle_file(
    path: &Path,
    kind: VehicleKind,
    label: String,
) -> Option<(VehicleSpec, f32, f32, f32, f32, f32)> {
    let nodes = match parse_file(path) {
        Ok(nodes) => nodes,
        Err(error) => {
            content::problem("Trains", format!("{} skipped: {error}", path.display()));
            return None;
        }
    };
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let mass_t = node_quantity(&root, "Mass", quantity_tonnes)
        .unwrap_or(30.0)
        .max(0.1);
    let brake_kn = node_quantity(&root, "MaxBrakingForce", quantity_kn)
        .or_else(|| node_quantity(&root, "MaxBrakeForce", quantity_kn))
        .unwrap_or(if kind == VehicleKind::Loco {
            250.0
        } else {
            80.0
        })
        .max(1.0);
    let is_loco = kind == VehicleKind::Loco;
    let power_kw =
        node_quantity(&root, "MaxPower", quantity_kw).unwrap_or(if is_loco { 2200.0 } else { 0.0 });
    // Some real engine files use only ORTSMaxTractiveForceCurves and have no
    // MaxTractiveEffort or MaxBrakingForce line, so give safe defaults.
    let traction_kn = node_quantity(&root, "MaxTractiveEffort", quantity_kn)
        .unwrap_or(if is_loco { 350.0 } else { 0.0 });
    let max_speed_kmh = node_quantity(&root, "MaxVelocity", quantity_kmh).unwrap_or(0.0);
    let length_m = wagon_length(&root).unwrap_or(18.0);
    let phys = vehicle_physics_from_root(&root, kind, mass_t, length_m);
    let folder = path.parent().unwrap_or(path).to_path_buf();
    let cab = if kind == VehicleKind::Loco {
        parse_cab_spec(&root, &folder)
    } else {
        None
    };
    let spec = VehicleSpec {
        kind,
        length_m,
        livery: if kind == VehicleKind::Loco {
            Livery::Gbrf
        } else {
            Livery::Coal
        },
        label,
        shape: wagon_shape(&root),
        shape_folder: Some(folder),
        physics: physics_to_spec(&phys),
        sound_sms: vehicle_sounds(&root),
        cab,
        exhaust_stack: if kind == VehicleKind::Loco {
            parse_exhaust_stack(&root)
        } else {
            None
        },
    };
    Some((spec, mass_t, brake_kn, power_kw, traction_kn, max_speed_kmh))
}

/// Read one `.con` consist and build a full train: every engine and wagon in
/// the order given by `EngineData` / `WagonData` entries.
fn load_consist_file(con_path: &Path, trainset: &Path, folder: &Path) -> Result<TrainInfo, String> {
    let nodes = parse_file(con_path)?;
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let train = root
        .find("Train")
        .ok_or_else(|| "consist has no Train block".to_string())?;
    let cfg = train
        .child("TrainCfg")
        .or_else(|| train.find("TrainCfg"))
        .ok_or_else(|| "consist has no TrainCfg block".to_string())?;
    let name = cfg.first_arg().map(|s| s.to_string()).unwrap_or_else(|| {
        con_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("OpenRails consist")
            .to_string()
    });
    // `.con` MaxVelocity is stored in m/s, so engine files give the speed.
    let cfg_speed = 0.0_f32;
    let mut engines = Vec::new();
    cfg.collect("Engine", &mut engines);
    let mut wagons = Vec::new();
    cfg.collect("Wagon", &mut wagons);
    let mut vehicles = Vec::new();
    let mut mass_t = 0.0_f32;
    let mut brake_kn = 0.0_f32;
    let mut power_kw = 0.0_f32;
    let mut traction_kn = 0.0_f32;
    let mut max_speed = cfg_speed;
    let mut first_number = String::from("OR");
    let mut missing = 0usize;
    for (index, engine) in engines.iter().enumerate() {
        let Some(data) = engine.child("EngineData") else {
            continue;
        };
        let args = &data.args;
        if args.len() < 2 {
            continue;
        }
        let file = format!("{}.eng", args[0]);
        let Some(path) = trainset_file(trainset, &args[1], &file) else {
            missing += 1;
            content::problem(
                "Trains",
                format!(
                    "{}: engine {} in {} not found",
                    con_path.display(),
                    args[0],
                    args[1]
                ),
            );
            continue;
        };
        let label = if let Ok(nodes) = parse_file(&path) {
            let r = Node {
                name: String::new(),
                args: Vec::new(),
                children: nodes,
            };
            if index == 0 {
                if let Some(id) = r.find("EngineID").and_then(|n| n.args.get(1)) {
                    first_number = id.clone();
                }
            }
            r.find("EngineID")
                .and_then(|n| n.args.get(1).cloned())
                .unwrap_or_else(|| args[0].clone())
        } else {
            args[0].clone()
        };
        if let Some((spec, mass, brake, power, traction, speed)) =
            read_vehicle_file(&path, VehicleKind::Loco, label)
        {
            mass_t += mass;
            brake_kn += brake;
            power_kw += power;
            traction_kn += traction;
            if speed > max_speed {
                max_speed = speed;
            }
            vehicles.push(spec);
        }
    }
    for wagon in wagons.iter() {
        let Some(data) = wagon.child("WagonData") else {
            continue;
        };
        let args = &data.args;
        if args.len() < 2 {
            continue;
        }
        let file = format!("{}.wag", args[0]);
        let Some(path) = trainset_file(trainset, &args[1], &file) else {
            missing += 1;
            content::problem(
                "Trains",
                format!(
                    "{}: wagon {} in {} not found",
                    con_path.display(),
                    args[0],
                    args[1]
                ),
            );
            continue;
        };
        if let Some((spec, mass, brake, _, _, speed)) =
            read_vehicle_file(&path, VehicleKind::Wagon, args[0].clone())
        {
            mass_t += mass;
            brake_kn += brake;
            if speed > max_speed {
                max_speed = speed;
            }
            vehicles.push(spec);
        }
    }
    if vehicles.is_empty() {
        return Err(format!(
            "{}: no engine or wagon files found ({missing} missing)",
            con_path.display()
        ));
    }
    let _ = folder;
    let max_speed = if max_speed.is_finite() && max_speed >= 20.0 {
        max_speed.clamp(20.0, 350.0)
    } else {
        100.0
    };
    let power_kw = power_kw.max(50.0);
    let traction_kn = traction_kn.max(10.0);
    // `read_vehicle_file` already returns brake force in kN for every
    // vehicle; summing gives the consist total in kN.
    let brake_total_kn = brake_kn.max(10.0);
    let description = format!(
        "OpenRails consist from {}. {} vehicle(s): {} engine(s), {} wagon(s). {:.0} kW, {:.0} kN tractive effort, {:.1} t total, {:.0} km/h, {:.0} kN brake.",
        con_path.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
        vehicles.len(),
        engines.len(),
        wagons.len(),
        power_kw,
        traction_kn,
        mass_t,
        max_speed,
        brake_total_kn
    );
    Ok(TrainInfo {
        name: format!("{name} (OpenRails)"),
        description,
        spec: TrainSpec {
            name,
            number: first_number,
            description: String::new(),
            kind: TrainKind::DieselLoco,
            mass_kg: mass_t * 1000.0,
            power_kw,
            max_tractive_kn: traction_kn,
            max_brake_kn: brake_total_kn,
            max_speed_kmh: max_speed,
            vehicles,
        },
    })
}

/// Load every `.con` consist under `folder`.
fn load_consists(folder: &Path, out: &mut Vec<TrainInfo>) {
    let mut consists = Vec::new();
    files_recursive(folder, "con", &mut consists, 0);
    consists.sort();
    let mut trainset = find_subfolder(folder, "trainset");
    if trainset.is_none() {
        let mut sets = Vec::new();
        files_recursive(folder, "eng", &mut sets, 0);
        if let Some(first) = sets.first() {
            trainset = first
                .parent()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);
        }
    }
    let Some(trainset) = trainset else {
        return;
    };
    for con in consists {
        let lower = con
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if lower.contains("(ai)") || lower.contains(" ai") || lower.contains("dead") {
            continue;
        }
        match load_consist_file(&con, &trainset, folder) {
            Ok(info) => out.push(info),
            Err(error) => content::problem("Trains", error),
        }
    }
}

/// Load every `.eng` train under a folder (with the `.wag` files beside it).
/// Real content uses `TRAINS/TRAINSET/<name>/<x>.eng` with a `.wag` in the
/// same folder.
pub fn load_trains(folder: &Path) -> Vec<TrainInfo> {
    let mut engines = Vec::new();
    files_recursive(folder, "eng", &mut engines, 0);
    engines.sort();
    let mut out = Vec::new();
    for engine in engines {
        let parent = engine
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| folder.to_path_buf());
        let wagon_files = files_with_extension(&parent, "wag");
        let wagons: Vec<WagonSpec> = wagon_files
            .iter()
            .filter_map(|path| {
                let nodes = match parse_file(path) {
                    Ok(nodes) => nodes,
                    Err(error) => {
                        content::problem("Trains", format!("{} skipped: {error}", path.display()));
                        return None;
                    }
                };
                let root = Node {
                    name: String::new(),
                    args: Vec::new(),
                    children: nodes,
                };
                let name = root
                    .find("Wagon")
                    .and_then(|n| n.first_arg())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Wagon")
                            .to_string()
                    });
                let mass_t = node_quantity(&root, "Mass", quantity_tonnes)
                    .unwrap_or(30.0)
                    .max(0.1);
                let brake_kn = node_quantity(&root, "MaxBrakingForce", quantity_kn)
                    .unwrap_or(40.0)
                    .max(1.0);
                let length_m = wagon_length(&root).unwrap_or(12.1);
                let phys = vehicle_physics_from_root(
                    &root,
                    VehicleKind::Wagon,
                    mass_t,
                    length_m,
                );
                Some(WagonSpec {
                    name,
                    mass_t,
                    brake_kn,
                    length_m,
                    shape: wagon_shape(&root),
                    shape_folder: path.parent().unwrap_or(&parent).to_path_buf(),
                    physics: physics_to_spec(&phys),
                    sound_sms: vehicle_sounds(&root),
                })
            })
            .collect();
        match parse_engine_spec(&engine, &wagons) {
            Ok(info) => out.push(info),
            Err(error) => {
                content::problem("Trains", format!("{} skipped: {error}", engine.display()))
            }
        }
    }
    load_consists(folder, &mut out);
    out
}
