//! Real drop-down combo state for the OpenRails-style start screen.
//!
//! The state is a resource so it survives menu rebuilds (every click rebuilds
//! the menu). Pure logic lives here so the tests can drive open, move, pick,
//! close, type-search and scrolling without a window.

use bevy::prelude::Resource;
use std::collections::HashMap;

use crate::{
    drive::{self, START_STEPS},
    route::RouteCatalog,
    settings::Settings,
    trains::TrainCatalog,
};

use super::actions::{apply_activity, ensure_route_train};

/// Number of rows shown in an open drop-down list before it scrolls.
pub const COMBO_ROWS: usize = 8;

/// One drop-down field on the start screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComboField {
    Route,
    Activity,
    Train,
    Start,
    Heading,
}

impl ComboField {
    pub const ALL: [ComboField; 5] = [
        ComboField::Route,
        ComboField::Activity,
        ComboField::Train,
        ComboField::Start,
        ComboField::Heading,
    ];
}

/// What picking a choice does to the settings.
#[derive(Debug, Clone, PartialEq)]
pub enum ComboValue {
    Route(usize),
    Activity(usize),
    Train(usize),
    Start(f32),
    Heading { reverse: bool, at: f32 },
}

/// One row in a drop-down list: the text shown and the value behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct ComboChoice {
    pub label: String,
    pub value: ComboValue,
}

/// Drop-down state kept between menu rebuilds.
#[derive(Resource, Debug, Default)]
pub struct ComboState {
    /// The list that is open now, if any.
    pub open: Option<ComboField>,
    /// Field that has keyboard focus (last clicked, or kept after Escape).
    pub focused: Option<ComboField>,
    /// Highlighted row in the open list.
    pub selected: usize,
    /// First visible row in the open list.
    pub scroll: usize,
    /// Letters typed while a list is open (jump to first match).
    pub type_buffer: String,
    loading: Vec<ComboField>,
    choices: HashMap<ComboField, Vec<ComboChoice>>,
}

impl ComboState {
    /// Rebuild every open and dependent list from the current settings.
    /// Like OpenRails MainForm, lists that are still loading hold no items.
    pub fn sync(&mut self, settings: &Settings, routes: &RouteCatalog, trains: &TrainCatalog) {
        self.loading.clear();
        self.choices.clear();

        let route_choices = routes
            .routes
            .iter()
            .enumerate()
            .map(|(index, route)| ComboChoice {
                label: route.name.clone(),
                value: ComboValue::Route(index),
            })
            .collect();
        self.choices.insert(ComboField::Route, route_choices);

        let mut activity_choices = vec![ComboChoice {
            label: "Explore Route".to_string(),
            value: ComboValue::Activity(0),
        }];
        if let Some(route) = routes.routes.get(settings.selected_route) {
            for (index, activity) in route.activities.iter().enumerate() {
                activity_choices.push(ComboChoice {
                    label: activity.name.clone(),
                    value: ComboValue::Activity(index + 1),
                });
            }
        }
        self.choices.insert(ComboField::Activity, activity_choices);

        let train_choices = trains
            .trains
            .iter()
            .enumerate()
            .map(|(index, train)| ComboChoice {
                label: clean_train_name(&train.name),
                value: ComboValue::Train(index),
            })
            .collect();
        self.choices.insert(ComboField::Train, train_choices);

        let stations = route_stations(routes, settings.selected_route);
        let mut start_choices = Vec::new();
        if stations.is_empty() {
            for step in 0..=START_STEPS {
                let fraction = step as f32 / START_STEPS as f32;
                start_choices.push(ComboChoice {
                    label: drive::start_label(fraction),
                    value: ComboValue::Start(fraction),
                });
            }
        } else {
            for (name, fraction) in &stations {
                start_choices.push(ComboChoice {
                    label: name.clone(),
                    value: ComboValue::Start(*fraction),
                });
            }
        }
        self.choices.insert(ComboField::Start, start_choices);

        let mut heading_choices = Vec::new();
        for (name, fraction) in &stations {
            if (*fraction - settings.explore_start).abs() < 0.0001 {
                continue;
            }
            let reverse = *fraction < settings.explore_start;
            heading_choices.push(ComboChoice {
                label: name.clone(),
                value: ComboValue::Heading {
                    reverse,
                    at: *fraction,
                },
            });
        }
        if heading_choices.is_empty() {
            heading_choices.push(ComboChoice {
                label: "Forward".to_string(),
                value: ComboValue::Heading {
                    reverse: false,
                    at: settings.explore_start,
                },
            });
            heading_choices.push(ComboChoice {
                label: "Reverse".to_string(),
                value: ComboValue::Heading {
                    reverse: true,
                    at: settings.explore_start,
                },
            });
        }
        self.choices.insert(ComboField::Heading, heading_choices);

        // Keep the highlight inside the current list after a rebuild.
        let len = self.selected_field_len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(len - 1);
            self.scroll = self.scroll.min(len.saturating_sub(COMBO_ROWS));
        }
    }

    /// Test helper: replace a field's choices with plain labels.
    #[cfg(test)]
    pub fn set_test_items(&mut self, field: ComboField, labels: &[&str]) {
        let choices = labels
            .iter()
            .enumerate()
            .map(|(index, label)| ComboChoice {
                label: (*label).to_string(),
                value: ComboValue::Train(index),
            })
            .collect();
        self.loading.clear();
        self.choices.insert(field, choices);
    }

    /// Items for a field (empty while the list is loading).
    pub fn items(&self, field: ComboField) -> &[ComboChoice] {
        self.choices.get(&field).map(Vec::as_slice).unwrap_or(&[])
    }

    /// True while a dependent list waits for a route to finish loading.
    pub fn is_loading(&self, field: ComboField) -> bool {
        self.loading.contains(&field)
    }

    /// Mark the activity and station lists as loading after a route change.
    pub fn begin_route_load(&mut self) {
        self.loading.clear();
        for field in [ComboField::Activity, ComboField::Start, ComboField::Heading] {
            self.loading.push(field);
        }
        self.choices.insert(ComboField::Activity, Vec::new());
        self.choices.insert(ComboField::Start, Vec::new());
        self.choices.insert(ComboField::Heading, Vec::new());
    }

    fn selected_field_len(&self) -> usize {
        match self.open.or(self.focused) {
            Some(field) => self.items(field).len(),
            None => 0,
        }
    }

    /// Index of the choice that matches the current settings.
    pub fn current_index(&self, field: ComboField, settings: &Settings) -> usize {
        let items = self.items(field);
        if items.is_empty() {
            return 0;
        }
        let found = match field {
            ComboField::Route => settings.selected_route,
            ComboField::Activity => settings.selected_activity,
            ComboField::Train => settings.selected_train,
            ComboField::Start => items
                .iter()
                .enumerate()
                .filter_map(|(index, choice)| match choice.value {
                    ComboValue::Start(fraction) => {
                        Some(((fraction - settings.explore_start).abs(), index))
                    }
                    _ => None,
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, index)| index)
                .unwrap_or(0),
            ComboField::Heading => items
                .iter()
                .enumerate()
                .filter_map(|(index, choice)| match choice.value {
                    ComboValue::Heading { reverse, at } if reverse == settings.explore_reverse => {
                        let distance = match (reverse, at.total_cmp(&settings.explore_start)) {
                            // Forward wants the nearest stop ahead.
                            (false, std::cmp::Ordering::Greater) => at - settings.explore_start,
                            // Reverse wants the nearest stop behind.
                            (true, std::cmp::Ordering::Less) => settings.explore_start - at,
                            _ => 1000.0 + (at - settings.explore_start).abs(),
                        };
                        Some((distance, index))
                    }
                    _ => None,
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, index)| index)
                .unwrap_or(0),
        };
        found.min(items.len() - 1)
    }

    /// Open a field's list with the current choice highlighted.
    pub fn open(&mut self, field: ComboField, settings: &Settings) {
        if self.is_loading(field) {
            return;
        }
        self.open = Some(field);
        self.focused = Some(field);
        self.selected = self.current_index(field, settings);
        self.scroll = 0;
        self.type_buffer.clear();
        self.keep_visible();
    }

    /// Close the open list. Keyboard focus stays on the field.
    pub fn close(&mut self) {
        self.open = None;
        self.type_buffer.clear();
    }

    /// Close the list and drop focus (used after a choice is picked).
    pub fn finish_pick(&mut self) {
        self.open = None;
        self.focused = None;
        self.type_buffer.clear();
    }

    /// Move the highlight by `delta` rows, clamped to the list.
    pub fn move_selection(&mut self, delta: i32) {
        let len = self.selected_field_len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let next = (self.selected as i64 + delta as i64).clamp(0, len as i64 - 1);
        self.selected = next as usize;
        self.keep_visible();
    }

    /// Scroll the visible window without moving the highlight.
    pub fn scroll_by(&mut self, delta: i32) {
        let len = self.selected_field_len();
        let max_scroll = len.saturating_sub(COMBO_ROWS) as i64;
        let next = (self.scroll as i64 + delta as i64).clamp(0, max_scroll);
        self.scroll = next as usize;
    }

    fn keep_visible(&mut self) {
        let len = self.selected_field_len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + COMBO_ROWS {
            self.scroll = self.selected + 1 - COMBO_ROWS;
        }
        let max_scroll = len.saturating_sub(COMBO_ROWS);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    /// Type letters to jump to the first entry that starts with the buffer.
    pub fn type_char(&mut self, ch: char) {
        let Some(field) = self.open else {
            return;
        };
        if !ch.is_ascii_graphic() && ch != ' ' {
            return;
        }
        if self.type_buffer.chars().count() >= 32 {
            self.type_buffer.clear();
        }
        self.type_buffer.push(ch.to_ascii_lowercase());
        let needle = self.type_buffer.clone();
        let items = self.items(field);
        if let Some((index, _)) = items.iter().enumerate().find(|(_, choice)| {
            choice
                .label
                .to_ascii_lowercase()
                .starts_with(&needle)
        }) {
            self.selected = index;
            self.keep_visible();
        }
    }

    /// Type a string, one character at a time.
    pub fn type_search(&mut self, text: &str) {
        for ch in text.chars() {
            self.type_char(ch);
        }
    }

    /// Station name shown in the "Starting at" field, when it matches one.
    pub fn start_label(&self, settings: &Settings) -> Option<String> {
        self.items(ComboField::Start)
            .iter()
            .filter_map(|choice| match choice.value {
                ComboValue::Start(fraction)
                    if (fraction - settings.explore_start).abs() < 0.005 =>
                {
                    Some(choice.label.clone())
                }
                _ => None,
            })
            .next()
    }

    /// Station name shown in the "Heading to" field for the current direction.
    pub fn heading_label(&self, settings: &Settings) -> Option<String> {
        let items = self.items(ComboField::Heading);
        let index = self.current_index(ComboField::Heading, settings);
        items.get(index).map(|choice| choice.label.clone())
    }
}

fn clean_train_name(name: &str) -> String {
    name.replace(" (OpenRails)", "").trim().to_string()
}

/// Stations along the selected route as (name, fraction of line).
fn route_stations(routes: &RouteCatalog, selected_route: usize) -> Vec<(String, f32)> {
    let Ok(track) = routes.load_track(selected_route) else {
        return Vec::new();
    };
    if track.length <= 0.0 {
        return Vec::new();
    }
    track
        .stations
        .iter()
        .map(|station| {
            (
                station.name.clone(),
                (station.at_m / track.length).clamp(0.0, 1.0),
            )
        })
        .collect()
}

/// Pick row `index` of the open list and update settings like the menu does.
/// Returns true when a choice was applied.
pub fn apply_combo_pick(
    combos: &mut ComboState,
    index: usize,
    settings: &mut Settings,
    routes: &RouteCatalog,
    trains: &TrainCatalog,
) -> bool {
    let Some(field) = combos.open else {
        return false;
    };
    let Some(choice) = combos.items(field).get(index).cloned() else {
        return false;
    };
    match choice.value {
        ComboValue::Route(route_index) => {
            if route_index < routes.routes.len() {
                settings.selected_route = route_index;
            }
            settings.selected_activity = 0;
            ensure_route_train(settings, routes, trains);
        }
        ComboValue::Activity(activity_index) => {
            settings.selected_activity = activity_index;
            apply_activity(settings, routes, trains);
        }
        ComboValue::Train(train_index) => {
            if train_index < trains.trains.len() {
                settings.selected_train = train_index;
            }
        }
        ComboValue::Start(fraction) => {
            settings.explore_start = fraction.clamp(0.0, 1.0);
        }
        ComboValue::Heading { reverse, .. } => {
            settings.explore_reverse = reverse;
        }
    }
    combos.finish_pick();
    // Rebuild the dependent lists (route -> activities and stations, activity
    // -> start point, start -> heading choices).
    combos.sync(settings, routes, trains);
    true
}
