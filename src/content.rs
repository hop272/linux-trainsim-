//! Content report: one shared list of what loaded, what failed and why.
//!
//! Every loader adds short lines here. The same lines go to the log, so the
//! player can copy them from the log or read them on the pause-menu page.
//! The list is bounded so a broken route with thousands of files cannot grow
//! it without limit.

use bevy::prelude::Resource;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Most lines kept in the report. Older lines are dropped and counted.
pub const MAX_LINES: usize = 400;

#[derive(Default)]
struct ReportState {
    lines: Vec<String>,
    dropped: HashMap<String, usize>,
    dropped_order: Vec<String>,
}

/// Section name of a report line such as `Routes: text`. Sections never
/// contain a colon.
fn section_of(line: &str) -> String {
    line.split_once(':')
        .map(|(section, _)| section.to_string())
        .unwrap_or_default()
}

impl ReportState {
    fn clear_all(&mut self) {
        self.lines.clear();
        self.dropped.clear();
        self.dropped_order.clear();
    }

    fn clear(&mut self, section: &str) {
        self.lines.retain(|line| section_of(line) != section);
        self.dropped.remove(section);
        self.dropped_order.retain(|name| name != section);
    }

    fn add(&mut self, section: &str, text: &str) {
        let line = format!("{section}: {}", text.trim());
        if self.lines.len() >= MAX_LINES {
            // Drop the oldest line of the same section when there is one,
            // else the oldest line overall. Count what was dropped.
            let index = self
                .lines
                .iter()
                .position(|existing| section_of(existing) == section)
                .unwrap_or(0);
            let removed = self.lines.remove(index);
            let removed_section = section_of(&removed);
            if !self.dropped.contains_key(&removed_section) {
                self.dropped_order.push(removed_section.clone());
            }
            *self.dropped.entry(removed_section).or_insert(0) += 1;
        }
        self.lines.push(line);
    }

    fn lines(&self) -> Vec<String> {
        let mut out = self.lines.clone();
        for section in &self.dropped_order {
            if let Some(count) = self.dropped.get(section) {
                if *count > 0 {
                    out.push(format!("{section}: ({count} earlier lines not shown)"));
                }
            }
        }
        out
    }
}

fn state() -> &'static Mutex<ReportState> {
    static STATE: OnceLock<Mutex<ReportState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ReportState::default()))
}

/// Snapshot of the report for the user interface. Use `refresh` to update it.
#[derive(Resource, Default, Clone, Debug)]
pub struct ContentReport {
    pub lines: Vec<String>,
}

impl ContentReport {
    /// Copy the current report text into this resource.
    pub fn refresh(&mut self) {
        self.lines = lines();
    }

    /// Report text joined with newlines.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

/// Remove every line from the report.
pub fn clear_all() {
    if let Ok(mut state) = state().lock() {
        state.clear_all();
    }
}

/// Remove every line of one section.
pub fn clear(section: &str) {
    if let Ok(mut state) = state().lock() {
        state.clear(section);
    }
}

/// Add an information line to `section` and to the log.
pub fn info(section: &str, text: impl AsRef<str>) {
    let text = text.as_ref();
    bevy::log::info!("{section}: {text}");
    if let Ok(mut state) = state().lock() {
        state.add(section, text);
    }
}

/// Add a problem line to `section` and to the log as a warning.
pub fn problem(section: &str, text: impl AsRef<str>) {
    let text = text.as_ref();
    bevy::log::warn!("{section}: {text}");
    if let Ok(mut state) = state().lock() {
        state.add(section, text);
    }
}

/// Log one clear warning for a missing or unreadable resource: the path and
/// the fallback that keeps the game running. Loaders use this instead of
/// silently falling back, so the log and the content report name the file.
pub fn missing_resource(section: &str, path: impl AsRef<std::path::Path>, fallback: &str) {
    problem(
        section,
        format!(
            "missing or unreadable resource {}; {fallback}",
            path.as_ref().display()
        ),
    );
}

/// Copy of all report lines, with a marker for dropped lines.
pub fn lines() -> Vec<String> {
    match state().lock() {
        Ok(state) => state.lines(),
        Err(_) => Vec::new(),
    }
}

/// The whole report as one string, lines joined with `\n`.
pub fn text() -> String {
    lines().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_resource_names_path_and_fallback() {
        let path = std::path::Path::new("/tmp/missing-resource-test/model.s");
        missing_resource("Shapes", path, "using box fallback");
        let lines = lines();
        assert!(lines.iter().any(|line| {
            line.contains("Shapes: missing or unreadable resource")
                && line.contains("/tmp/missing-resource-test/model.s")
                && line.contains("using box fallback")
        }));
    }

    #[test]
    fn adds_lists_and_clears_sections() {
        let mut state = ReportState::default();
        state.add("Routes", "one route");
        state.add("Textures", "missing brick.ace");
        assert_eq!(
            state.lines(),
            vec!["Routes: one route", "Textures: missing brick.ace"]
        );
        state.clear("Routes");
        assert_eq!(state.lines(), vec!["Textures: missing brick.ace"]);
        state.clear_all();
        assert!(state.lines().is_empty());
    }

    #[test]
    fn report_is_bounded_and_counts_dropped_lines() {
        let mut state = ReportState::default();
        for i in 0..(MAX_LINES + 25) {
            state.add("Scenery", &format!("object {i}"));
        }
        let all = state.lines();
        assert!(all.len() <= MAX_LINES + 4, "{} lines", all.len());
        assert!(
            all.last().unwrap().contains("25 earlier lines not shown"),
            "{:?}",
            all.last()
        );
        assert!(all.iter().any(|line| line == "Scenery: object 399"));
        assert!(!all.iter().any(|line| line == "Scenery: object 0"));
    }

    #[test]
    fn global_report_and_snapshot_agree() {
        info("AudioTest", "ready");
        let mut snapshot = ContentReport::default();
        snapshot.refresh();
        assert!(snapshot.text().contains("AudioTest: ready"));
        clear("AudioTest");
    }
}
