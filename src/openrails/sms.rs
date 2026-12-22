//! OpenRails / MSTS `.sms` sound definitions, without any OpenRails code.
//!
//! The parser follows the documented SMS file format: scalability groups,
//! activation and deactivation conditions, streams, triggers, sound commands,
//! and volume and frequency curves. The runtime in `sound_engine.rs` uses
//! these values each frame.

use crate::openrails::{Node, parse_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Variable {
    Distance,
    Speed,
    Variable1,
    Variable2,
    Variable3,
    BrakeCyl,
    CurveForce,
    #[default]
    Other,
}

impl Variable {
    pub fn from_name(name: &str) -> Self {
        let lower = name.trim().to_ascii_lowercase();
        let lower = lower.strip_suffix("controlled").unwrap_or(&lower);
        match lower {
            "distance" => Variable::Distance,
            "speed" => Variable::Speed,
            "variable1" => Variable::Variable1,
            "variable2" => Variable::Variable2,
            "variable3" => Variable::Variable3,
            "brakecyl" => Variable::BrakeCyl,
            "curveforce" => Variable::CurveForce,
            _ => Variable::Other,
        }
    }
}

/// Inputs used by SMS curves and triggers for one car or world source.
#[derive(Debug, Clone, Copy, Default)]
pub struct SoundEnv {
    /// Absolute speed in metres per second (`Speed`).
    pub speed_mps: f32,
    /// Throttle fraction 0..1 (OpenRails `Variable1`).
    pub variable1: f32,
    /// Engine RPM ratio 0..1 after smoothing (`Variable2`).
    pub variable2: f32,
    /// Dynamic brake fraction 0..1 (`Variable3`).
    pub variable3: f32,
    /// Brake cylinder pressure in PSI (`BrakeCyl`).
    pub brake_psi: f32,
    /// Curve force in newtons (`CurveForce`).
    pub curve_force_n: f32,
    /// Squared distance from the listener in metres (`Distance`).
    pub distance_sq: f32,
}

impl SoundEnv {
    pub fn value(&self, variable: Variable) -> f32 {
        match variable {
            Variable::Distance => self.distance_sq,
            Variable::Speed => self.speed_mps,
            Variable::Variable1 => self.variable1,
            Variable::Variable2 => self.variable2,
            Variable::Variable3 => self.variable3,
            Variable::BrakeCyl => self.brake_psi,
            Variable::CurveForce => self.curve_force_n,
            Variable::Other => 0.0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Curve {
    pub variable: Variable,
    pub points: Vec<(f32, f32)>,
}

impl Curve {
    /// Piecewise linear interpolation with flat ends, as OpenRails does.
    pub fn eval(&self, x: f32) -> f32 {
        if self.points.is_empty() {
            return 1.0;
        }
        if self.points.len() == 1 {
            return self.points[0].1;
        }
        let first = self.points[0];
        let last = self.points[self.points.len() - 1];
        if x <= first.0 {
            return first.1;
        }
        if x >= last.0 {
            return last.1;
        }
        let mut i = 1;
        while i < self.points.len() - 1 && self.points[i].0 < x {
            i += 1;
        }
        let (x0, y0) = self.points[i - 1];
        let (x1, y1) = self.points[i];
        let span = x1 - x0;
        if span.abs() < 1e-9 {
            return y1;
        }
        y0 + (x - x0) / span * (y1 - y0)
    }

    pub fn eval_env(&self, env: &SoundEnv) -> f32 {
        self.eval(env.value(self.variable))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Activation {
    pub cab: bool,
    pub external: bool,
    pub passenger: bool,
    pub distance_m: f32,
}

impl Activation {
    pub fn activation_default() -> Self {
        Self {
            cab: true,
            external: true,
            passenger: true,
            distance_m: 1000.0,
        }
    }

    pub fn deactivation_default() -> Self {
        Self {
            cab: false,
            external: false,
            passenger: false,
            distance_m: 1000.0,
        }
    }
}

impl Default for Activation {
    fn default() -> Self {
        Self::deactivation_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerDir {
    IncPast,
    DecPast,
}

/// Cross a threshold in the given direction. OpenRails compares the previous
/// value with the threshold, and starts the previous value at zero.
pub fn crossed(dir: TriggerDir, previous: f32, current: f32, threshold: f32) -> bool {
    match dir {
        TriggerDir::IncPast => current > threshold && previous <= threshold,
        TriggerDir::DecPast => current < threshold && previous >= threshold,
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    PlayOneShot { files: Vec<String>, random: bool },
    StartLoop { files: Vec<String>, random: bool },
    StartLoopRelease { files: Vec<String>, random: bool },
    ReleaseLoopRelease,
    ReleaseLoopReleaseWithJump,
    EnableTrigger(usize),
    DisableTrigger(usize),
    SetStreamVolume(f32),
}

#[derive(Debug, Clone)]
pub enum Trigger {
    Initial {
        actions: Vec<Action>,
    },
    Variable {
        variable: Variable,
        dir: TriggerDir,
        threshold: f32,
        actions: Vec<Action>,
    },
    Discrete {
        id: u32,
        actions: Vec<Action>,
    },
    Random {
        delay_min: f32,
        delay_max: f32,
        volume_min: f32,
        volume_max: f32,
        actions: Vec<Action>,
    },
}

impl Trigger {
    pub fn actions(&self) -> &[Action] {
        match self {
            Trigger::Initial { actions }
            | Trigger::Variable { actions, .. }
            | Trigger::Discrete { actions, .. }
            | Trigger::Random { actions, .. } => actions,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SmsStream {
    pub priority: i32,
    pub volume: f32,
    pub triggers: Vec<Trigger>,
    pub volume_curves: Vec<Curve>,
    pub frequency_curve: Option<Curve>,
}

impl SmsStream {
    pub fn referenced_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for trigger in &self.triggers {
            for action in trigger.actions() {
                let files = match action {
                    Action::PlayOneShot { files, .. }
                    | Action::StartLoop { files, .. }
                    | Action::StartLoopRelease { files, .. } => files,
                    _ => continue,
                };
                for file in files {
                    if !file.is_empty()
                        && !out.iter().any(|f: &String| f.eq_ignore_ascii_case(file))
                    {
                        out.push(file.clone());
                    }
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct ScalabilityGroup {
    pub index: i32,
    pub activation: Activation,
    pub deactivation: Activation,
    pub stereo: bool,
    pub ignore_3d: bool,
    pub volume: f32,
    pub streams: Vec<SmsStream>,
}

#[derive(Debug, Clone, Default)]
pub struct SmsFile {
    pub groups: Vec<ScalabilityGroup>,
}

impl SmsFile {
    /// The highest numbered group is the best-quality group in the file.
    pub fn best_group(&self) -> Option<&ScalabilityGroup> {
        self.groups.iter().max_by_key(|group| group.index)
    }

    pub fn group(&self, index: usize) -> Option<&ScalabilityGroup> {
        self.groups.get(index)
    }
}

fn child<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    node.children
        .iter()
        .find(|child| child.name.eq_ignore_ascii_case(name))
}

fn is_skip(node: &Node) -> bool {
    node.name.eq_ignore_ascii_case("Skip") || node.name.eq_ignore_ascii_case("Comment")
}

fn first_number(node: &Node) -> Option<f32> {
    node.args
        .iter()
        .find_map(|arg| arg.trim().parse::<f32>().ok())
}

fn parse_activation(node: &Node, default: Activation) -> Activation {
    let mut out = default;
    out.cab = false;
    out.external = false;
    out.passenger = false;
    out.distance_m = 1000.0;
    for child in &node.children {
        if is_skip(child) {
            continue;
        }
        match child.name.to_ascii_lowercase().as_str() {
            "cabcam" => out.cab = true,
            "externalcam" => out.external = true,
            "passengercam" => out.passenger = true,
            "distance" => {
                if let Some(value) = first_number(child) {
                    out.distance_m = value.max(0.0);
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_curve(node: &Node) -> Curve {
    let control = node.args.first().map(String::as_str).unwrap_or("");
    let variable = Variable::from_name(control);
    let mut points = Vec::new();
    if let Some(points_node) = child(node, "CurvePoints") {
        let numbers: Vec<f32> = points_node
            .args
            .iter()
            .filter_map(|arg| arg.trim().parse::<f32>().ok())
            .collect();
        let start = if numbers.len() >= 3 && numbers.len() % 2 == 1 {
            1
        } else {
            0
        };
        let mut index = start;
        while index + 1 < numbers.len() {
            points.push((numbers[index], numbers[index + 1]));
            index += 2;
        }
    }
    Curve { variable, points }
}

fn parse_files(node: &Node) -> Vec<String> {
    let mut out = Vec::new();
    for child in &node.children {
        if child.name.eq_ignore_ascii_case("File") {
            if let Some(name) = child.first_arg() {
                let name = name.trim().replace('\\', "/");
                if !name.is_empty() {
                    out.push(name);
                }
            }
        }
    }
    out
}

fn parse_random_selection(node: &Node) -> bool {
    child(node, "SelectionMethod")
        .and_then(|method| method.first_arg())
        .is_some_and(|method| method.eq_ignore_ascii_case("RandomSelection"))
}

fn parse_action(node: &Node) -> Option<Action> {
    match node.name.to_ascii_lowercase().as_str() {
        "playoneshot" => Some(Action::PlayOneShot {
            files: parse_files(node),
            random: parse_random_selection(node),
        }),
        "startloop" => Some(Action::StartLoop {
            files: parse_files(node),
            random: parse_random_selection(node),
        }),
        "startlooprelease" => Some(Action::StartLoopRelease {
            files: parse_files(node),
            random: parse_random_selection(node),
        }),
        "releaselooprelease" => Some(Action::ReleaseLoopRelease),
        "releaseloopreleasewithjump" => Some(Action::ReleaseLoopReleaseWithJump),
        "enabletrigger" => first_number(node).map(|n| Action::EnableTrigger(n.max(1.0) as usize)),
        "disabletrigger" => first_number(node).map(|n| Action::DisableTrigger(n.max(1.0) as usize)),
        "setstreamvolume" => first_number(node).map(|n| Action::SetStreamVolume(n)),
        _ => None,
    }
}

fn parse_actions(node: &Node) -> Vec<Action> {
    let mut out = Vec::new();
    for child in &node.children {
        if is_skip(child) {
            continue;
        }
        if let Some(action) = parse_action(child) {
            out.push(action);
        }
    }
    out
}

fn parse_trigger(node: &Node) -> Option<Trigger> {
    match node.name.to_ascii_lowercase().as_str() {
        "initial_trigger" => Some(Trigger::Initial {
            actions: parse_actions(node),
        }),
        "discrete_trigger" => {
            let id = first_number(node)?;
            if id < 0.0 {
                return None;
            }
            Some(Trigger::Discrete {
                id: id as u32,
                actions: parse_actions(node),
            })
        }
        "variable_trigger" => {
            let spec = node.args.first()?.trim().to_ascii_lowercase();
            let (name, dir) = if let Some(index) = spec.find("_inc_past") {
                (&spec[..index], TriggerDir::IncPast)
            } else if let Some(index) = spec.find("_dec_past") {
                (&spec[..index], TriggerDir::DecPast)
            } else {
                return None;
            };
            let threshold = node
                .args
                .get(1)
                .and_then(|value| value.trim().parse::<f32>().ok())?;
            Some(Trigger::Variable {
                variable: Variable::from_name(name),
                dir,
                threshold,
                actions: parse_actions(node),
            })
        }
        "random_trigger" => {
            let delay = child(node, "Delay_Min_Max");
            let delay_nums: Vec<f32> = delay
                .map(|n| {
                    n.args
                        .iter()
                        .filter_map(|a| a.trim().parse::<f32>().ok())
                        .collect()
                })
                .unwrap_or_default();
            let volume = child(node, "Volume_Min_Max");
            let volume_nums: Vec<f32> = volume
                .map(|n| {
                    n.args
                        .iter()
                        .filter_map(|a| a.trim().parse::<f32>().ok())
                        .collect()
                })
                .unwrap_or_default();
            let delay_min = delay_nums.first().copied().unwrap_or(0.0).max(0.0);
            let delay_max = delay_nums
                .get(1)
                .copied()
                .unwrap_or(delay_min)
                .max(delay_min);
            let volume_min = volume_nums.first().copied().unwrap_or(1.0);
            let volume_max = volume_nums
                .get(1)
                .copied()
                .unwrap_or(volume_min)
                .max(volume_min);
            Some(Trigger::Random {
                delay_min,
                delay_max,
                volume_min,
                volume_max,
                actions: parse_actions(node),
            })
        }
        // Dist_Travelled_Trigger, Joint_* and Switch_* triggers need wheel or
        // track-joint events that this simulator does not generate.
        _ => None,
    }
}

fn parse_stream(node: &Node) -> SmsStream {
    let priority = child(node, "Priority")
        .and_then(first_number)
        .map(|n| n as i32)
        .unwrap_or(0);
    let volume = child(node, "Volume")
        .and_then(first_number)
        .unwrap_or(1.0)
        .max(0.0);
    let volume_curves = node
        .children
        .iter()
        .filter(|child| child.name.eq_ignore_ascii_case("VolumeCurve"))
        .map(parse_curve)
        .collect();
    let frequency_curve = node
        .children
        .iter()
        .find(|child| child.name.eq_ignore_ascii_case("FrequencyCurve"))
        .map(parse_curve);
    let mut triggers = Vec::new();
    if let Some(list) = child(node, "Triggers") {
        for trigger_node in &list.children {
            if is_skip(trigger_node) {
                continue;
            }
            if let Some(trigger) = parse_trigger(trigger_node) {
                triggers.push(trigger);
            }
        }
    }
    SmsStream {
        priority,
        volume,
        triggers,
        volume_curves,
        frequency_curve,
    }
}

fn parse_group(node: &Node) -> ScalabilityGroup {
    let index = node
        .args
        .first()
        .and_then(|arg| arg.trim().parse::<i32>().ok())
        .unwrap_or(0);
    let activation = child(node, "Activation")
        .map(|n| parse_activation(n, Activation::activation_default()))
        .unwrap_or_else(Activation::activation_default);
    let deactivation = child(node, "Deactivation")
        .map(|n| parse_activation(n, Activation::deactivation_default()))
        .unwrap_or_else(Activation::deactivation_default);
    let stereo = child(node, "Stereo").is_some();
    let ignore_3d = child(node, "Ignore3d").is_some();
    let volume = child(node, "Volume")
        .and_then(first_number)
        .unwrap_or(1.0)
        .max(0.0);
    let mut streams = Vec::new();
    if let Some(list) = child(node, "Streams") {
        for stream_node in &list.children {
            if is_skip(stream_node) {
                continue;
            }
            if stream_node.name.eq_ignore_ascii_case("Stream") {
                streams.push(parse_stream(stream_node));
            }
        }
    }
    ScalabilityGroup {
        index,
        activation,
        deactivation,
        stereo,
        ignore_3d,
        volume,
        streams,
    }
}

/// Parse the text of one `.sms` file.
pub fn parse_sms_text(text: &str) -> Result<SmsFile, String> {
    let nodes = parse_text(text);
    let root = nodes
        .iter()
        .find(|node| node.name.eq_ignore_ascii_case("Tr_SMS"))
        .ok_or_else(|| "no Tr_SMS block".to_string())?;
    let mut groups = Vec::new();
    for child in &root.children {
        if is_skip(child) {
            continue;
        }
        if child.name.eq_ignore_ascii_case("ScalabiltyGroup")
            || child.name.eq_ignore_ascii_case("ScalabilityGroup")
        {
            groups.push(parse_group(child));
        }
    }
    Ok(SmsFile { groups })
}

/// Metadata from a RIFF/WAVE header. Used to convert SMS frequency curves
/// (in Hz) to playback speed, and to apply the Stereo() + mono WAV rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WavInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub frames: usize,
}

impl WavInfo {
    pub fn duration_s(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames as f32 / self.sample_rate as f32
        }
    }
}

pub fn wav_info(bytes: &[u8]) -> Option<WavInfo> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut data_len = 0usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let start = pos + 8;
        if start.saturating_add(len) > bytes.len() {
            return None;
        }
        if id == b"fmt " && len >= 16 {
            let tag = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
            let channels = u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]);
            let rate = u32::from_le_bytes([
                bytes[start + 4],
                bytes[start + 5],
                bytes[start + 6],
                bytes[start + 7],
            ]);
            let bits = u16::from_le_bytes([bytes[start + 14], bytes[start + 15]]);
            format = Some((tag, channels, rate, bits));
        } else if id == b"data" {
            data_len = len;
        }
        pos = start + len + (len & 1);
    }
    let (tag, channels, sample_rate, bits) = format?;
    if data_len == 0 || sample_rate == 0 || channels == 0 || bits == 0 {
        return None;
    }
    if !matches!(tag, 1 | 3 | 0xfffe) {
        return None;
    }
    let bytes_per_frame = channels as usize * (bits as usize / 8);
    if bytes_per_frame == 0 {
        return None;
    }
    Some(WavInfo {
        sample_rate,
        channels,
        bits,
        frames: data_len / bytes_per_frame,
    })
}

/// One `Soundsource` in a route `.ws` world sound file.
#[derive(Debug, Clone)]
pub struct WorldSound {
    pub position: [f32; 3],
    pub file_name: String,
}

pub fn parse_world_sounds(text: &str) -> Vec<WorldSound> {
    let nodes = parse_text(text);
    let mut out = Vec::new();
    for node in &nodes {
        if !node.name.eq_ignore_ascii_case("Tr_Worldsoundfile") {
            continue;
        }
        for source in &node.children {
            if !source.name.eq_ignore_ascii_case("Soundsource") {
                continue;
            }
            let position = child(source, "Position")
                .map(|n| {
                    n.args
                        .iter()
                        .filter_map(|arg| arg.trim().parse::<f32>().ok())
                        .collect::<Vec<f32>>()
                })
                .and_then(|v| match v.as_slice() {
                    [x, y, z, ..] => Some([*x, *y, *z]),
                    _ => None,
                });
            let file_name = child(source, "FileName")
                .and_then(|n| n.first_arg())
                .map(|name| name.trim().replace('\\', "/"));
            if let (Some(position), Some(file_name)) = (position, file_name) {
                if !file_name.is_empty() {
                    out.push(WorldSound {
                        position,
                        file_name,
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sms() -> &'static str {
        r#"
Tr_SMS (
 ScalabiltyGroup ( 0
  Activation ( ExternalCam () Distance ( 500 ) )
  Deactivation ( CabCam () Distance ( 500 ) )
  Streams ( 2
   Stream (
    Priority ( 6 )
    Volume ( 0.5 )
    Triggers ( 3
     Initial_Trigger ( StartLoop ( 1 File ( "idle.wav" -1 ) SelectionMethod ( SequentialSelection ) ) )
     Variable_Trigger ( Speed_Inc_Past 4.0 StartLoopRelease ( 2 File ( "a.wav" -1 ) File ( "b.wav" -1 ) SelectionMethod ( RandomSelection ) ) )
     Variable_Trigger ( Speed_Dec_Past 4.0 ReleaseLoopRelease () )
    )
    FrequencyCurve ( SpeedControlled CurvePoints ( 3 0 44100 20 50100 40 60100 ) Granularity ( 0.05 ) )
    VolumeCurve ( SpeedControlled CurvePoints ( 3 0 0.0 20 1.0 40 0.5 ) Granularity ( 0.01 ) )
   )
   Stream (
    Priority ( 5 )
    Triggers ( 2
     Discrete_Trigger ( 8 PlayOneShot ( 1 File ( "horn.wav" -1 ) ) )
     Random_Trigger ( Delay_Min_Max ( 20 60 ) Volume_Min_Max ( 0.4 0.9 ) PlayOneShot ( 2 File ( "x.wav" -1 ) File ( "y.wav" -1 ) SelectionMethod ( RandomSelection ) ) )
    )
   )
  )
 )
 ScalabiltyGroup ( 3
  Activation ( CabCam () Distance ( 100 ) )
  Stereo ()
  Streams ( 0 )
 )
)"#
    }

    #[test]
    fn parses_groups_activation_and_stereo() {
        let file = parse_sms_text(sample_sms()).unwrap();
        assert_eq!(file.groups.len(), 2);
        let best = file.best_group().unwrap();
        assert_eq!(best.index, 3);
        assert!(best.stereo);
        assert!(best.activation.cab);
        assert!(!best.activation.external);
        assert_eq!(best.activation.distance_m, 100.0);
        let group0 = file.group(0).unwrap();
        assert_eq!(group0.streams.len(), 2);
        assert!(group0.activation.external);
        assert!(!group0.activation.cab);
        assert_eq!(group0.activation.distance_m, 500.0);
        assert_eq!(group0.streams[0].triggers.len(), 3);
        assert_eq!(group0.streams[0].priority, 6);
        assert!((group0.streams[0].volume - 0.5).abs() < 1e-6);
        assert_eq!(
            group0.streams[0].referenced_files(),
            vec!["idle.wav", "a.wav", "b.wav"]
        );
    }

    #[test]
    fn parses_trigger_actions_and_random_parameters() {
        let file = parse_sms_text(sample_sms()).unwrap();
        let group = file.group(0).unwrap();
        let stream = &group.streams[0];
        match &stream.triggers[1] {
            Trigger::Variable {
                variable,
                dir,
                threshold,
                actions,
            } => {
                assert_eq!(*variable, Variable::Speed);
                assert_eq!(*dir, TriggerDir::IncPast);
                assert!((*threshold - 4.0).abs() < 1e-6);
                match &actions[0] {
                    Action::StartLoopRelease { files, random } => {
                        assert_eq!(files.len(), 2);
                        assert_eq!(files[0], "a.wav");
                        assert!(*random);
                    }
                    other => panic!("unexpected action {other:?}"),
                }
            }
            other => panic!("unexpected trigger {other:?}"),
        }
        assert!(matches!(
            stream.triggers[2],
            Trigger::Variable {
                dir: TriggerDir::DecPast,
                ..
            }
        ));
        match &group.streams[1].triggers[1] {
            Trigger::Random {
                delay_min,
                delay_max,
                volume_min,
                volume_max,
                actions,
            } => {
                assert_eq!((*delay_min, *delay_max), (20.0, 60.0));
                assert_eq!((*volume_min, *volume_max), (0.4, 0.9));
                assert!(matches!(actions[0], Action::PlayOneShot { .. }));
            }
            other => panic!("unexpected trigger {other:?}"),
        }
        match &group.streams[1].triggers[0] {
            Trigger::Discrete { id, .. } => assert_eq!(*id, 8),
            other => panic!("unexpected trigger {other:?}"),
        }
    }

    #[test]
    fn curves_follow_openrails_interpolation() {
        let file = parse_sms_text(sample_sms()).unwrap();
        let stream = &file.group(0).unwrap().streams[0];
        let curve = stream.frequency_curve.as_ref().unwrap();
        assert_eq!(curve.variable, Variable::Speed);
        assert_eq!(curve.eval(0.0), 44100.0);
        assert_eq!(curve.eval(-10.0), 44100.0);
        assert!((curve.eval(10.0) - 47100.0).abs() < 1e-3);
        assert!((curve.eval(30.0) - 55100.0).abs() < 1e-3);
        assert_eq!(curve.eval(100.0), 60100.0);
        let volume = &stream.volume_curves[0];
        assert_eq!(volume.eval(0.0), 0.0);
        assert!((volume.eval(10.0) - 0.5).abs() < 1e-6);
        assert!((volume.eval(40.0) - 0.5).abs() < 1e-6);
        // A single point curve returns its only Y value; an empty curve is 1.
        let single = Curve {
            variable: Variable::Speed,
            points: vec![(0.0, 0.25)],
        };
        assert_eq!(single.eval(99.0), 0.25);
        assert_eq!(Curve::default().eval(3.0), 1.0);
    }

    #[test]
    fn variable_triggers_cross_in_one_direction() {
        assert!(!crossed(TriggerDir::IncPast, 0.0, 0.2, 0.25));
        assert!(crossed(TriggerDir::IncPast, 0.2, 0.3, 0.25));
        assert!(!crossed(TriggerDir::IncPast, 0.3, 0.4, 0.25));
        assert!(crossed(TriggerDir::DecPast, 0.3, 0.2, 0.25));
        assert!(crossed(TriggerDir::DecPast, 0.3, 0.1, 0.25));
        assert!(!crossed(TriggerDir::DecPast, 0.1, 0.05, 0.25));
    }

    #[test]
    fn variables_map_from_control_names() {
        assert_eq!(Variable::from_name("SpeedControlled"), Variable::Speed);
        assert_eq!(
            Variable::from_name("Variable2Controlled"),
            Variable::Variable2
        );
        assert_eq!(Variable::from_name("Variable3"), Variable::Variable3);
        assert_eq!(
            Variable::from_name("BrakeCylControlled"),
            Variable::BrakeCyl
        );
        assert_eq!(Variable::from_name("CurveForce"), Variable::CurveForce);
        assert_eq!(
            Variable::from_name("DistanceControlled"),
            Variable::Distance
        );
        assert_eq!(Variable::from_name("TractiveEffort"), Variable::Other);
    }

    #[test]
    fn wav_header_reads_rate_channels_and_rejects_bad_files() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + 8).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&88200u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        let info = wav_info(&bytes).unwrap();
        assert_eq!(info.sample_rate, 44100);
        assert_eq!(info.channels, 1);
        assert_eq!(info.bits, 16);
        assert_eq!(info.frames, 4);
        assert!(wav_info(b"not a wave").is_none());
        let mut truncated = bytes.clone();
        truncated.truncate(20);
        assert!(wav_info(&truncated).is_none());
        let mut no_data = bytes.clone();
        no_data[40..44].copy_from_slice(&0u32.to_le_bytes());
        assert!(wav_info(&no_data).is_none());
    }

    #[test]
    fn world_sound_file_lists_position_and_file_name() {
        let text = r#"
Tr_Worldsoundfile (
 Soundsource ( Position ( 10.5 20.25 -3.5 ) FileName ( city.sms ) UiD ( 1 ) )
 Soundsource ( Position ( 1 2 3 ) FileName ( missing.sms ) UiD ( 2 ) )
)"#;
        let sounds = parse_world_sounds(text);
        assert_eq!(sounds.len(), 2);
        assert_eq!(sounds[0].position, [10.5, 20.25, -3.5]);
        assert_eq!(sounds[0].file_name, "city.sms");
        assert_eq!(sounds[1].file_name, "missing.sms");
    }

    #[test]
    fn missing_tr_sms_is_an_error_and_skip_is_ignored() {
        assert!(parse_sms_text("Tr_Other ( )").is_err());
        let text = r#"
Tr_SMS (
 ScalabiltyGroup ( 0
  Streams ( 1
   Skip ( 01 )
   Stream (
    Skip ( comment ) Triggers ( 1 Skip ( ignored ) Initial_Trigger ( StartLoop ( 1 File ( "a.wav" -1 ) ) ) )
   )
  )
 )
)"#;
        let file = parse_sms_text(text).unwrap();
        let group = file.best_group().unwrap();
        assert_eq!(group.streams.len(), 1);
        assert_eq!(group.streams[0].triggers.len(), 1);
    }
}
