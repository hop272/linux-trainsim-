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

    let mut vehicles = vec![VehicleSpec {
        kind: VehicleKind::Loco,
        length_m: wagon_length(&root).unwrap_or(18.0),
        livery: Livery::Gbrf,
        label: number.clone(),
        shape: wagon_shape(&root),
        shape_folder: Some(loco_folder),
        cab,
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
            cab: None,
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
    let folder = path.parent().unwrap_or(path).to_path_buf();
    let cab = if kind == VehicleKind::Loco {
        parse_cab_spec(&root, &folder)
    } else {
        None
    };
    let spec = VehicleSpec {
        kind,
        length_m: wagon_length(&root).unwrap_or(18.0),
        livery: if kind == VehicleKind::Loco {
            Livery::Gbrf
        } else {
            Livery::Coal
        },
        label,
        shape: wagon_shape(&root),
        shape_folder: Some(folder),
        cab,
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
    load_consists(folder, &mut out);
    out
}
