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

    let mut vehicles = vec![VehicleSpec {
        kind: VehicleKind::Loco,
        length_m: wagon_length(&root).unwrap_or(18.0),
        livery: Livery::Gbrf,
        label: number.clone(),
        shape: wagon_shape(&root),
        shape_folder: Some(loco_folder),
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
                Some(WagonSpec {
                    name,
                    mass_t,
                    brake_kn,
                    length_m: wagon_length(&root).unwrap_or(12.1),
                    shape: wagon_shape(&root),
                    shape_folder: path.parent().unwrap_or(&parent).to_path_buf(),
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
    out
}
