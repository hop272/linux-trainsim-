//! OpenRails / MSTS `.cvf` cab view reader.
//!
//! The parser follows the token layout read by OpenRails `CabViewFile.cs`:
//! `Tr_CabViewFile` holds `CabViewFile` images with `Position` / `Direction`
//! eye points, and a `CabViewControls` block holds digital readouts, dials,
//! gauges, levers, switches, buttons and combined controls. It is our own
//! code and copies no OpenRails source.

use crate::openrails::{self, Node};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CabDefinition {
    pub source: String,
    pub cabview_type: i32,
    pub engine_data: String,
    pub views: Vec<CabView>,
    pub controls: Vec<CabControl>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CabView {
    pub file: String,
    pub window: [f32; 4],
    pub position: [f32; 3],
    pub direction: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    Digital,
    Dial,
    Gauge,
    Discrete,
    MultiStateDisplay,
    Screen,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CabControl {
    pub kind: ControlKind,
    /// First type token, upper case, for example `SPEEDOMETER`.
    pub type_name: String,
    /// Second type token, upper case, for example `DIAL` or `DIGITAL`.
    pub sub_type: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub min: f32,
    pub max: f32,
    pub units: String,
    pub graphic: Option<String>,
    pub style: String,
    pub mouse_control: bool,
    pub label: String,

    // Digital displays.
    pub leading_zeros: i32,
    pub accuracy: f32,
    pub accuracy_switch: f32,
    pub justification: i32,
    pub positive_color: [u8; 4],
    pub negative_color: [u8; 4],
    pub decrease_color: [u8; 4],
    pub font_size: f32,
    pub font_style: i32,
    pub rotation: f32,

    // Dials.
    pub pivot: f32,
    pub from_degree: f32,
    pub to_degree: f32,
    pub direction: i32,

    // Gauges and discrete controls.
    pub area: [i32; 4],
    pub orientation: i32,
    pub frames_count: i32,
    pub frames_x: i32,
    pub frames_y: i32,
    /// Values sorted from small to large. For a multi-state display these are
    /// the `SwitchVal` entries. For a lever they are the notch values.
    pub values: Vec<f32>,
    /// Frame index for each value, same length as `values`.
    pub positions: Vec<i32>,
    /// Per-frame styles (1 = flashing), in file order.
    pub styles: Vec<i32>,
    pub reversed: bool,
}

impl Default for CabControl {
    fn default() -> Self {
        Self {
            kind: ControlKind::Unknown,
            type_name: String::new(),
            sub_type: String::new(),
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            min: 0.0,
            max: 1.0,
            units: String::new(),
            graphic: None,
            style: String::new(),
            mouse_control: false,
            label: String::new(),
            leading_zeros: 0,
            accuracy: 0.0,
            accuracy_switch: 0.0,
            justification: 3,
            positive_color: [255, 255, 255, 255],
            negative_color: [0, 0, 0, 0],
            decrease_color: [0, 0, 0, 0],
            font_size: 8.0,
            font_style: 0,
            rotation: 0.0,
            pivot: 0.0,
            from_degree: 181.0,
            to_degree: 179.0,
            direction: 0,
            area: [0, 0, 1, 1],
            orientation: 0,
            frames_count: 0,
            frames_x: 0,
            frames_y: 0,
            values: Vec::new(),
            positions: Vec::new(),
            styles: Vec::new(),
            reversed: false,
        }
    }
}

impl CabControl {
    pub fn is_type(&self, name: &str) -> bool {
        self.type_name.eq_ignore_ascii_case(name)
    }
}

fn child<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    node.children
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
}

fn arg_str(node: &Node) -> String {
    node.first_arg()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .replace('\\', "/")
}

fn first_num(node: &Node) -> Option<f32> {
    node.numbers().into_iter().next()
}

fn numbers_without_count(node: &Node) -> Vec<f32> {
    let nums = node.numbers();
    if nums.len() >= 2 && nums[0] >= 0.0 && (nums[0] as usize) == nums.len() - 1 {
        nums[1..].to_vec()
    } else {
        nums
    }
}

fn color_field(block: &Node, name: &str, default: [u8; 4]) -> [u8; 4] {
    let Some(node) = child(block, name) else {
        return default;
    };
    let colour = child(node, "ControlColour").or_else(|| {
        node.children
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case("ControlColour"))
    });
    if let Some(colour) = colour {
        let nums = colour.numbers();
        if nums.len() >= 3 {
            return [
                nums[0].clamp(0.0, 255.0) as u8,
                nums[1].clamp(0.0, 255.0) as u8,
                nums[2].clamp(0.0, 255.0) as u8,
                255,
            ];
        }
    }
    [0, 0, 0, 0]
}

fn parse_kind_and_type(name: &str) -> ControlKind {
    match name.to_ascii_lowercase().as_str() {
        "digital" | "digitalclock" => ControlKind::Digital,
        "dial" => ControlKind::Dial,
        "gauge" | "firebox" => ControlKind::Gauge,
        "multistatedisplay" | "animateddisplay" => ControlKind::MultiStateDisplay,
        "lever" | "twostate" | "tristate" | "multistate" | "combinedcontrol"
        | "cabsignaldisplay" => ControlKind::Discrete,
        "screendisplay" => ControlKind::Screen,
        _ => ControlKind::Unknown,
    }
}

fn parse_control(node: &Node) -> CabControl {
    let mut control = CabControl {
        kind: parse_kind_and_type(&node.name),
        ..default_control()
    };

    if let Some(tp) = child(node, "Type") {
        let args: Vec<String> = tp
            .args
            .iter()
            .map(|a| a.trim().trim_matches('"').to_ascii_uppercase())
            .filter(|a| !a.is_empty())
            .collect();
        if let Some(first) = args.first() {
            control.type_name = first.clone();
        }
        if let Some(second) = args.get(1) {
            control.sub_type = second.clone();
        }
    }
    if let Some(pos) = child(node, "Position") {
        let nums = pos.numbers();
        if nums.len() >= 4 {
            control.x = nums[0];
            control.y = nums[1];
            control.w = nums[2];
            control.h = nums[3];
        } else if nums.len() == 3 {
            // Some files have middle values; OpenRails keeps the last two as
            // width and height.
            control.x = nums[0];
            control.y = nums[1];
            control.w = nums[1];
            control.h = nums[2];
        }
    }
    if let Some(range) = child(node, "ScaleRange") {
        let nums = range.numbers();
        if nums.len() >= 2 {
            control.min = nums[0];
            control.max = nums[1];
        }
    }
    if let Some(units) = child(node, "Units") {
        control.units = arg_str(units).to_ascii_uppercase();
    }
    if let Some(graphic) = child(node, "Graphic") {
        let g = arg_str(graphic);
        if !g.is_empty() {
            control.graphic = Some(g);
        }
    }
    if let Some(style) = child(node, "Style") {
        control.style = arg_str(style).to_ascii_uppercase();
    }
    if let Some(label) = child(node, "ORTSLabel").or_else(|| child(node, "Label")) {
        control.label = arg_str(label);
    }
    if let Some(v) = child(node, "MouseControl") {
        control.mouse_control = first_num(v).unwrap_or(0.0) != 0.0;
    }

    // Digital fields.
    if let Some(v) = child(node, "LeadingZeros") {
        control.leading_zeros = first_num(v).unwrap_or(0.0) as i32;
    }
    if let Some(v) = child(node, "Accuracy") {
        control.accuracy = first_num(v).unwrap_or(0.0).max(0.0);
    }
    if let Some(v) = child(node, "AccuracySwitch") {
        control.accuracy_switch = first_num(v).unwrap_or(0.0).max(0.0);
    }
    if let Some(v) = child(node, "Justification") {
        control.justification = first_num(v).unwrap_or(3.0) as i32;
    }
    control.positive_color = color_field(node, "PositiveColour", [255, 255, 255, 255]);
    control.negative_color = color_field(node, "NegativeColour", [0, 0, 0, 0]);
    control.decrease_color = color_field(node, "DecreaseColour", [0, 0, 0, 0]);
    if let Some(v) = child(node, "ORTSFont") {
        let nums = v.numbers();
        if let Some(size) = nums.first() {
            control.font_size = size.max(1.0);
        }
        if let Some(style) = nums.get(1) {
            control.font_style = *style as i32;
        }
    }
    if let Some(v) = child(node, "ORTSAngle") {
        control.rotation = first_num(v).unwrap_or(0.0);
    }

    // Dial fields.
    if let Some(v) = child(node, "Pivot") {
        control.pivot = first_num(v).unwrap_or(0.0);
    }
    if let Some(v) = child(node, "ScalePos") {
        let nums = v.numbers();
        if nums.len() >= 2 {
            control.from_degree = nums[0];
            control.to_degree = nums[1];
        }
    }
    if let Some(v) = child(node, "DirIncrease") {
        control.direction = first_num(v).unwrap_or(0.0) as i32;
    }

    // Gauge and discrete fields.
    if let Some(v) = child(node, "Area") {
        let nums = v.numbers();
        if nums.len() >= 4 {
            control.area = [
                nums[0] as i32,
                nums[1] as i32,
                nums[2].max(1.0) as i32,
                nums[3].max(1.0) as i32,
            ];
        }
    }
    if let Some(v) = child(node, "Orientation") {
        control.orientation = first_num(v).unwrap_or(0.0) as i32;
    }

    let mut positions: Vec<i32> = Vec::new();
    let mut values: Vec<f32> = Vec::new();
    if let Some(v) = child(node, "NumFrames") {
        let nums = v.numbers();
        if nums.len() >= 3 {
            control.frames_count = nums[0].max(0.0) as i32;
            control.frames_x = nums[1].max(0.0) as i32;
            control.frames_y = nums[2].max(0.0) as i32;
        } else if nums.len() == 1 {
            control.frames_count = nums[0].max(0.0) as i32;
            control.frames_x = control.frames_count;
            control.frames_y = 1;
        }
    }
    if let Some(v) = child(node, "NumPositions") {
        positions = numbers_without_count(v)
            .into_iter()
            .map(|n| n as i32)
            .collect();
    }
    if let Some(v) = child(node, "NumValues") {
        values = numbers_without_count(v);
    }
    if let Some(states) = child(node, "States") {
        let nums = states.numbers();
        if nums.len() >= 3 {
            control.frames_count = nums[0].max(0.0) as i32;
            control.frames_x = nums[1].max(0.0) as i32;
            control.frames_y = nums[2].max(0.0) as i32;
        }
        let mut state_nodes: Vec<&Node> = Vec::new();
        states.collect("State", &mut state_nodes);
        for state in state_nodes {
            let style = child(state, "Style").and_then(first_num).unwrap_or(0.0) as i32;
            let switch_val = child(state, "SwitchVal").and_then(first_num).unwrap_or(0.0);
            control.styles.push(style);
            values.push(switch_val);
        }
    }

    // Normalize positions and values into pairs sorted by value.
    if control.kind == ControlKind::MultiStateDisplay {
        if values.len() >= 2 && values[0] > values[values.len() - 1] {
            control.reversed = true;
        }
        if let Some(&last) = values.last() {
            while values.len() < control.frames_count.max(0) as usize {
                values.push(last);
            }
        }
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        control.positions = (0..values.len() as i32).collect();
        control.values = values;
    } else if control.kind == ControlKind::Discrete {
        // Large "position" numbers come from a few broken files; renumber.
        if positions.iter().any(|p| *p > 0xFFFF) {
            positions = (0..positions.len() as i32).collect();
        }
        if control.frames_count == 0 && control.frames_x > 0 && control.frames_y > 0 {
            control.frames_count = control.frames_x * control.frames_y;
        }
        if positions.is_empty() && !values.is_empty() {
            positions = (0..values.len() as i32).collect();
        }
        if values.is_empty() && !positions.is_empty() {
            let n = positions.len().max(1);
            for i in 0..positions.len() {
                let f = i as f32 / (n.saturating_sub(1)).max(1) as f32;
                values.push(control.min + (control.max - control.min) * f);
            }
        }
        if values.is_empty() && control.frames_count > 0 {
            let n = control.frames_count.max(2) as f32;
            let frames = control.frames_count;
            for i in 0..frames {
                positions.push(i);
                let f = i as f32 / (n - 1.0);
                values.push(control.min + (control.max - control.min) * f);
            }
        }
        if values.len() < positions.len() {
            if let Some(&last) = values.last() {
                while values.len() < positions.len() {
                    values.push(last);
                }
            }
        }
        if positions.len() < values.len() {
            while positions.len() < values.len() {
                positions.push(positions.len() as i32);
            }
        }
        // Pair, then sort by value ascending.
        let mut pairs: Vec<(f32, i32)> = values.into_iter().zip(positions.into_iter()).collect();
        if pairs.len() >= 2 && pairs[0].0 > pairs[pairs.len() - 1].0 {
            control.reversed = true;
        }
        pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        control.values = pairs.iter().map(|p| p.0).collect();
        control.positions = pairs.iter().map(|p| p.1).collect();
        if control.positions.iter().any(|p| *p > 0xFFFF) {
            control.positions = (0..control.positions.len() as i32).collect();
        }
        if control.frames_count <= 0 {
            control.frames_count = control.positions.iter().copied().max().unwrap_or(0).max(0) + 1;
        }
    }
    if control.frames_x <= 0 || control.frames_y <= 0 {
        if control.frames_count > 0 {
            control.frames_x = control.frames_count;
            control.frames_y = 1;
        } else {
            control.frames_x = 1;
            control.frames_y = 1;
        }
    }
    if control.frames_count <= 0 {
        control.frames_count = 1;
    }
    control
}

fn default_control() -> CabControl {
    CabControl::default()
}

/// Read a `.cvf` file. Returns a reason when the file cannot be read or has
/// no view point.
pub fn load(path: &Path) -> Result<CabDefinition, String> {
    let text = match openrails::read_text(path) {
        Ok(text) => text,
        Err(error) => {
            crate::content::missing_resource(
                "Trains",
                path,
                &format!(
                    "cab view file unreadable ({error}); caller uses the built-in fallback cab"
                ),
            );
            return Err(error);
        }
    };
    let nodes = openrails::parse_text(&text);
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: nodes,
    };
    let cab = root
        .find("Tr_CabViewFile")
        .ok_or_else(|| format!("{}: no Tr_CabViewFile block", path.display()))?;

    let mut def = CabDefinition {
        source: path.display().to_string(),
        ..Default::default()
    };
    if let Some(v) = child(cab, "CabViewType") {
        def.cabview_type = first_num(v).unwrap_or(0.0) as i32;
    }
    if let Some(v) = child(cab, "EngineData") {
        def.engine_data = if v.args.len() > 1 {
            v.args.join(" ").trim_matches('"').to_string()
        } else {
            arg_str(v)
        };
    }

    // Views are sequential blocks: a CabViewFile starts a view and the
    // following Position/Direction/CabViewWindow entries belong to it.
    let mut current: Option<CabView> = None;
    for item in &cab.children {
        let lname = item.name.to_ascii_lowercase();
        match lname.as_str() {
            "cabviewfile" => {
                if let Some(view) = current.take() {
                    def.views.push(view);
                }
                let file = arg_str(item);
                if !file.is_empty() {
                    current = Some(CabView {
                        file,
                        ..Default::default()
                    });
                }
            }
            "position" => {
                if let Some(view) = current.as_mut() {
                    let nums = item.numbers();
                    if nums.len() >= 3 {
                        view.position = [nums[0], nums[1], nums[2]];
                    }
                }
            }
            "direction" => {
                if let Some(view) = current.as_mut() {
                    let nums = item.numbers();
                    if nums.len() >= 3 {
                        view.direction = [nums[0], nums[1], nums[2]];
                    }
                }
            }
            "cabviewwindow" => {
                if let Some(view) = current.as_mut() {
                    let nums = item.numbers();
                    if nums.len() >= 4 {
                        view.window = [nums[0], nums[1], nums[2], nums[3]];
                    }
                }
            }
            "cabviewcontrols" | "ortscabviewcontrols" => {
                for control_node in &item.children {
                    if control_node.name.eq_ignore_ascii_case("_Skip") {
                        continue;
                    }
                    let kind = parse_kind_and_type(&control_node.name);
                    if kind == ControlKind::Unknown {
                        continue;
                    }
                    def.controls.push(parse_control(control_node));
                }
            }
            _ => {}
        }
    }
    if let Some(view) = current.take() {
        def.views.push(view);
    }
    if def.views.is_empty() {
        return Err(format!("{}: no CabViewFile view point", path.display()));
    }
    if def.views.iter().all(|v| v.window == [0.0; 4]) {
        for view in &mut def.views {
            view.window = [0.0, 0.0, 640.0, 480.0];
        }
    }
    Ok(def)
}

/// Dial needle angle in degrees, 0 = 12 o'clock and 90 = 3 o'clock, matching
/// OpenRails `CabViewDialRenderer`.
pub fn dial_angle_degrees(control: &CabControl, fraction: f32) -> f32 {
    let fraction = fraction.clamp(0.0, 1.0);
    let direction = if control.direction == 0 { 1.0 } else { -1.0 };
    let mut sweep = direction * (control.to_degree - control.from_degree);
    while sweep <= 0.0 {
        sweep += 360.0;
    }
    control.from_degree + sweep * fraction
}

/// Nearest entry in `values`; lower index wins on a tie (OpenRails
/// `PercentToIndex`).
pub fn nearest_value_index(values: &[f32], data: f32) -> usize {
    if values.is_empty() {
        return 0;
    }
    let mut best = 0usize;
    let mut best_dist = (values[0] - data).abs();
    for (i, v) in values.iter().enumerate().skip(1) {
        let dist = (*v - data).abs();
        if dist < best_dist {
            best = i;
            best_dist = dist;
        }
    }
    best
}

/// Frame index for a multi-state display or discrete lever.
pub fn frame_index(control: &CabControl, data: f32, time_s: f32) -> usize {
    let index = if control.kind == ControlKind::MultiStateDisplay {
        if control.is_type("DIRECTION_DISPLAY") || control.is_type("DIRECTION") {
            // OpenRails maps Forward -> 2, Neutral -> 1, Reverse -> 0 and
            // uses that as the frame index directly.
            let code = if data > 0.5 {
                2
            } else if data < -0.5 {
                0
            } else {
                1
            };
            code
        } else {
            nearest_value_index(&control.values, data)
        }
    } else if control.values.len() > 1 {
        nearest_value_index(&control.values, data)
    } else {
        let span = (control.max - control.min).abs().max(1e-6);
        let frac = ((data - control.min) / span).clamp(0.0, 1.0);
        (frac * (control.frames_count.max(1) - 1) as f32).round() as usize
    };
    let mut frame = index;
    if control.kind == ControlKind::Discrete && control.positions.len() > index {
        frame = control.positions[index].max(0) as usize;
    }
    if control.reversed && control.kind == ControlKind::MultiStateDisplay {
        // Values were sorted ascending, so the frame order already follows
        // ascending switch values; nothing extra to flip here.
    }
    let max_frame = control.frames_count.max(1) as usize - 1;
    let frame = frame.min(max_frame);
    // Style 1 flashes: visible for 0.75 s of every 1.5 s, as OpenRails does
    // for the alerter and similar warning lamps.
    if control.styles.get(index).copied() == Some(1) && (time_s.rem_euclid(1.5)) > 0.75 {
        return usize::MAX;
    }
    frame
}

/// Format a digital value and pick its colour, following OpenRails
/// `CabViewDigitalRenderer`.
pub fn format_digital(control: &CabControl, value: f32) -> (String, [u8; 4]) {
    let mut value = value;
    if control.min < control.max {
        value = value.clamp(control.min, control.max);
    }
    let decimals = if control.accuracy_switch > 0.0 && value.abs() < control.accuracy_switch {
        (control.accuracy as usize) + 1
    } else {
        control.accuracy as usize
    };
    let abs = value.abs();
    let mut text = format!("{:.*}", decimals, abs);
    // LeadingZeros is the minimum number of integer digits.
    let min_int = control.leading_zeros.max(0) as usize;
    if min_int > 0 {
        let (int_part, frac_part) = match text.split_once('.') {
            Some((a, b)) => (a.to_string(), Some(b.to_string())),
            None => (text.clone(), None),
        };
        let padded = if int_part.len() < min_int {
            format!("{}{}", "0".repeat(min_int - int_part.len()), int_part)
        } else {
            int_part
        };
        text = match frac_part {
            Some(f) => format!("{padded}.{f}"),
            None => padded,
        };
    }
    if value < 0.0 {
        if control.negative_color[3] != 0 {
            (text, control.negative_color)
        } else {
            (format!("-{text}"), control.positive_color)
        }
    } else {
        (text, control.positive_color)
    }
}

/// Pair a control's type with its units to compute the display value.
pub fn value_for_control(
    control: &CabControl,
    speed_mps: f32,
    throttle_fraction: f32,
    brake_fraction: f32,
    reverser: crate::train::Reverser,
    accel_mps2: f32,
    time_s: f32,
    traction_fraction: f32,
    speed_unit: crate::settings::SpeedUnit,
) -> f32 {
    let speed_abs = speed_mps.abs();
    let kmh = speed_abs * 3.6;
    match control.type_name.as_str() {
        "SPEEDOMETER" | "SPEED_PROJECTED" | "SPEEDLIMIT" => {
            // The player's speed unit setting drives the cab speed readout.
            speed_unit.from_kmh(kmh)
        }
        "ACCELEROMETER" => match control.units.as_str() {
            "METRES_SEC_SEC" => accel_mps2,
            "METRES_SEC_HOUR" => accel_mps2 * 3600.0,
            "KM_HOUR_SEC" => accel_mps2 * 3.6,
            "KM_HOUR_MIN" => accel_mps2 * 3.6 * 60.0,
            "KM_HOUR_HOUR" => accel_mps2 * 3.6 * 3600.0,
            "MILES_HOUR_MIN" => accel_mps2 * 2.236_936 * 60.0,
            "MILES_HOUR_HOUR" => accel_mps2 * 2.236_936 * 3600.0,
            _ => accel_mps2,
        },
        "LOAD_METER" | "AMMETER" | "AMMETER_ABS" => {
            let max_current = if control.max > 1.0 {
                control.max
            } else {
                1800.0
            };
            let amps = traction_fraction * max_current;
            if control.is_type("AMMETER_ABS") {
                amps.abs()
            } else {
                amps
            }
        }
        "EQ_RES" => pressure(control, 90.0 - 26.0 * brake_fraction),
        "BRAKE_PIPE" => pressure(control, 90.0 - 26.0 * brake_fraction),
        "BRAKE_CYL" | "FRICTION_BRAKING" => pressure(control, 72.0 * brake_fraction),
        "MAIN_RES" | "MAIN_RES_PIPE" => pressure(control, 135.0 - 4.0 * brake_fraction),
        "THROTTLE" | "THROTTLE_DISPLAY" => throttle_fraction,
        "CPH_DISPLAY" | "CP_HANDLE" => 0.5 * (1.0 - throttle_fraction),
        "TRAIN_BRAKE"
        | "ENGINE_BRAKE"
        | "BRAKEMAN_BRAKE"
        | "FRICTION_BRAKE"
        | "DYNAMIC_BRAKE"
        | "DYNAMIC_BRAKE_DISPLAY" => brake_fraction,
        "DIRECTION" | "DIRECTION_DISPLAY" => match reverser {
            crate::train::Reverser::Forward => 2.0,
            crate::train::Reverser::Neutral => 1.0,
            crate::train::Reverser::Reverse => 0.0,
        },
        "CLOCK" | "ORTS_HOURDIAL" => time_s,
        "RPM" | "RPM_2" => {
            315.0 + 735.0 * (0.35 * throttle_fraction + 0.65 * (speed_abs / 35.0).clamp(0.0, 1.0))
        }
        "FUEL_GAUGE" => control.max * 0.85,
        _ => 0.0,
    }
}

fn pressure(control: &CabControl, psi: f32) -> f32 {
    match control.units.as_str() {
        "KILOPASCALS" | "KPA" => psi * 6.894_757,
        "BAR" => psi * 0.068_947_57,
        "KGS_PER_SQUARE_CM" => psi * 0.070_306_96,
        _ => psi,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
Tr_CabViewFile (
    CabViewType ( 2 )
    CabViewFile ( main.ace )
    CabViewWindow ( 0 0 640 480 )
    Position ( 1 3.95 7.7 )
    Direction ( 5 0 0 )
    EngineData ( Test Loco )
    CabViewControls ( 6
        Digital (
            Type ( SPEEDOMETER DIGITAL )
            Position ( 256 393 22 10 )
            ScaleRange ( 0 120 )
            Accuracy ( 0 )
            AccuracySwitch ( 10 )
            LeadingZeros ( 0 )
            Justification ( 1 )
            PositiveColour ( 1 ControlColour ( 207 205 203 ) )
            NegativeColour ( 0 )
            Units ( MILES_PER_HOUR )
            ORTSFont ( 10 0 "Sans Serif" )
        )
        MultiStateDisplay (
            Type ( CPH_DISPLAY MULTI_STATE_DISPLAY )
            Position ( 330 388 13 6 )
            Graphic ( throttledyn.ace )
            States ( 3 3 1
                State ( Style ( 0 ) SwitchVal ( 0 ) )
                State ( Style ( 0 ) SwitchVal ( 0.5 ) )
                State ( Style ( 0 ) SwitchVal ( 1 ) )
            )
        )
        Dial (
            Type ( SPEEDOMETER DIAL )
            Position ( 265 349 5 35 )
            Graphic ( speedo.ace )
            Style ( NEEDLE )
            ScaleRange ( 0 80 )
            ScalePos ( 239 122 )
            Units ( MILES_PER_HOUR )
            Pivot ( 32 )
            DirIncrease ( 0 )
        )
        Gauge (
            Type ( LOAD_METER GAUGE )
            Position ( 299 373 48 3 )
            Area ( 0 0 16 16 )
            Graphic ( dig_white.ace )
            Style ( SOLID )
            ScaleRange ( -1200 1800 )
            PositiveColour ( 1 ControlColour ( 90 158 112 ) )
            NegativeColour ( 1 ControlColour ( 255 210 0 ) )
            Orientation ( 0 )
            DirIncrease ( 0 )
            Units ( AMPS )
        )
        Lever (
            Type ( THROTTLE LEVER )
            Position ( 100 300 20 80 )
            Graphic ( throttle.ace )
            NumFrames ( 9 9 1 )
            MouseControl ( 1 )
            Orientation ( 1 )
            DirIncrease ( 1 )
            ScaleRange ( 0 1 )
        )
        Digital (
            Type ( MAIN_RES DIGITAL )
            Position ( 218 385 10 5 )
            ScaleRange ( 0 160 )
            PositiveColour ( 1 ControlColour ( 207 205 203 ) )
            Units ( PSI )
        )
    )
)
"#;

    fn sample(name: &str) -> CabDefinition {
        let dir = std::env::temp_dir().join(format!("lts-cvf-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.cvf");
        std::fs::write(&path, SAMPLE).unwrap();
        let def = load(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        def
    }

    #[test]
    fn parses_views_controls_and_fields() {
        let def = sample("parse");
        assert_eq!(def.cabview_type, 2);
        assert_eq!(def.engine_data, "Test Loco");
        assert_eq!(def.views.len(), 1);
        assert_eq!(def.views[0].file, "main.ace");
        assert_eq!(def.views[0].position, [1.0, 3.95, 7.7]);
        assert_eq!(def.views[0].direction, [5.0, 0.0, 0.0]);
        assert_eq!(def.controls.len(), 6);
        assert_eq!(def.controls[0].kind, ControlKind::Digital);
        assert_eq!(def.controls[0].type_name, "SPEEDOMETER");
        assert_eq!(def.controls[0].font_size, 10.0);
        assert_eq!(def.controls[0].positive_color, [207, 205, 203, 255]);
        let dial = &def.controls[2];
        assert_eq!(dial.kind, ControlKind::Dial);
        assert_eq!((dial.from_degree, dial.to_degree), (239.0, 122.0));
        assert_eq!(dial.pivot, 32.0);
        let gauge = &def.controls[3];
        assert_eq!(gauge.kind, ControlKind::Gauge);
        assert_eq!(gauge.min, -1200.0);
        assert_eq!(gauge.negative_color, [255, 210, 0, 255]);
        let lever = &def.controls[4];
        assert_eq!(lever.kind, ControlKind::Discrete);
        assert_eq!(lever.frames_count, 9);
        assert_eq!(lever.values.len(), 9);
        assert_eq!(lever.values[0], 0.0);
        assert!((lever.values[8] - 1.0).abs() < 1e-5);
        assert!(lever.mouse_control);
    }

    #[test]
    fn dial_needle_sweep_matches_openrails() {
        let def = sample("dial");
        let dial = &def.controls[2];
        assert!((dial_angle_degrees(dial, 0.0) - 239.0).abs() < 0.001);
        // 239 -> 122 added 360 because direction 0 sweeps clockwise.
        assert!((dial_angle_degrees(dial, 0.5) - (239.0 + 243.0 * 0.5)).abs() < 0.001);
        assert!((dial_angle_degrees(dial, 1.0) - (239.0 + 243.0)).abs() < 0.001);
    }

    #[test]
    fn digital_format_and_colours() {
        let def = sample("digital");
        let speed = &def.controls[0];
        let (text, color) = format_digital(speed, 5.26);
        assert_eq!(text, "5.3");
        assert_eq!(color, [207, 205, 203, 255]);
        let (text, _) = format_digital(speed, 12.4);
        assert_eq!(text, "12");
        let main = &def.controls[5];
        let (text, _) = format_digital(main, 90.0);
        assert_eq!(text, "90");
    }

    #[test]
    fn frame_selection_uses_switch_values_and_direction_codes() {
        let def = sample("frames");
        let cph = &def.controls[1];
        assert_eq!(frame_index(cph, 0.0, 0.0), 0);
        assert_eq!(frame_index(cph, 0.5, 0.0), 1);
        assert_eq!(frame_index(cph, 1.0, 0.0), 2);
        assert_eq!(frame_index(cph, 0.49, 0.0), 1);
    }

    #[test]
    fn values_follow_units_and_state() {
        let def = sample("values");
        let speed = &def.controls[0];
        // The speed unit setting drives the speed readout, not the CVF file
        // units: default km/h and mph when selected.
        let v = value_for_control(
            speed,
            10.0,
            0.5,
            0.2,
            crate::train::Reverser::Forward,
            0.0,
            0.0,
            0.5,
            crate::settings::SpeedUnit::Kmh,
        );
        assert!((v - 36.0).abs() < 0.01);
        let v = value_for_control(
            speed,
            10.0,
            0.5,
            0.2,
            crate::train::Reverser::Forward,
            0.0,
            0.0,
            0.5,
            crate::settings::SpeedUnit::Mph,
        );
        assert!((v - 22.369_36).abs() < 0.01);
        let leak = &def.controls[5];
        let v = value_for_control(
            leak,
            10.0,
            0.5,
            0.2,
            crate::train::Reverser::Forward,
            0.0,
            0.0,
            0.5,
            crate::settings::SpeedUnit::Kmh,
        );
        assert!((v - (135.0 - 4.0 * 0.2)).abs() < 0.01);
    }

    #[test]
    fn missing_or_broken_cvf_returns_error() {
        let dir = std::env::temp_dir().join(format!("lts-cvf-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.cvf");
        assert!(load(&missing).is_err());
        let lines = crate::content::lines();
        assert!(
            lines.iter().any(|line| {
                line.contains(&missing.display().to_string())
                    && line.contains("built-in fallback cab")
            }),
            "missing cvf warning: {lines:?}"
        );
        let empty = dir.join("empty.cvf");
        std::fs::write(&empty, "nothing here").unwrap();
        assert!(load(&empty).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
