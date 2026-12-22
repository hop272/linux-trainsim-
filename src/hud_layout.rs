//! Pure HUD layout: font metrics, text wrapping and rectangle placement.
//!
//! The rendered HUD and the layout tests both use these functions, so the
//! tested rectangles match what is drawn.

use bevy::prelude::*;

/// Base design size. Font sizes and gaps scale linearly from this size.
pub const BASE_W: f32 = 1280.0;
pub const BASE_H: f32 = 720.0;
pub const HUD_MARGIN: f32 = 12.0;
pub const HUD_TOP: f32 = 10.0;
pub const MAP_W: f32 = 180.0;
pub const MAP_H: f32 = 112.0;
pub const MAP_PANEL_W: f32 = 196.0;
pub const COMPASS_BASE: f32 = 24.0;

/// Captions in top-left column order.
pub const HUD_ROW_CAPTIONS: [&str; 11] = [
    "ROUTE",
    "NEXT",
    "SPEED",
    "THROTTLE",
    "BRAKE",
    "DIRECTION",
    "TIME",
    "LIMIT",
    "SIGNAL",
    "FORCES",
    "STATUS",
];

// Liberation Sans advance widths (units per em = 2048) for ASCII 32..126,
// read from assets/fonts/LiberationSans-Regular.ttf and
// assets/fonts/LiberationSans-Bold.ttf. These are the real font metrics used
// by Bevy, so layout tests and the rendered HUD use the same text sizes.
const FONT_EM: f32 = 2048.0;
const REGULAR_ADV: [u16; 95] = [
    569, 569, 727, 1139, 1139, 1821, 1366, 391, 682, 682, 797, 1196, 569, 682, 569, 569, 1139,
    1139, 1139, 1139, 1139, 1139, 1139, 1139, 1139, 1139, 569, 569, 1196, 1196, 1196, 1139, 2079,
    1366, 1366, 1479, 1479, 1366, 1251, 1593, 1479, 569, 1024, 1366, 1139, 1706, 1479, 1593, 1366,
    1593, 1479, 1366, 1251, 1479, 1366, 1933, 1366, 1366, 1251, 569, 569, 569, 961, 1139, 682,
    1139, 1139, 1024, 1139, 1139, 569, 1139, 1139, 455, 455, 1024, 455, 1706, 1139, 1139, 1139,
    1139, 682, 1024, 569, 1139, 1024, 1479, 1024, 1024, 1024, 684, 532, 684, 1196,
];
const BOLD_ADV: [u16; 95] = [
    569, 682, 971, 1139, 1139, 1821, 1479, 487, 682, 682, 797, 1196, 569, 682, 569, 569, 1139,
    1139, 1139, 1139, 1139, 1139, 1139, 1139, 1139, 1139, 682, 682, 1196, 1196, 1196, 1251, 1997,
    1479, 1479, 1479, 1479, 1366, 1251, 1593, 1479, 569, 1139, 1479, 1251, 1706, 1479, 1593, 1366,
    1593, 1479, 1366, 1251, 1479, 1366, 1933, 1366, 1366, 1251, 682, 569, 682, 1196, 1139, 682,
    1139, 1251, 1139, 1251, 1139, 682, 1251, 1251, 569, 569, 1139, 569, 1821, 1251, 1251, 1251,
    1251, 797, 1139, 682, 1251, 1139, 1593, 1139, 1139, 1024, 797, 573, 797, 1196,
];

/// Width in pixels of `text` at `size` px in Liberation Sans.
pub fn text_width(text: &str, size: f32, bold: bool) -> f32 {
    let table = if bold { &BOLD_ADV } else { &REGULAR_ADV };
    let mut units = 0u32;
    for ch in text.chars() {
        let code = ch as u32;
        units += if (32..=126).contains(&code) {
            table[(code - 32) as usize] as u32
        } else {
            // Conservative fallback for letters outside ASCII.
            1126
        };
    }
    units as f32 * size / FONT_EM
}

/// Greedy word wrap using the measured text width. Long words break by
/// character so no line can exceed `max_width`.
pub fn wrap_text(text: &str, max_width: f32, size: f32, bold: bool) -> Vec<String> {
    let max_width = max_width.max(size.max(1.0));
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            lines.push(String::new());
            continue;
        }
        if text_width(paragraph, size, bold) <= max_width {
            lines.push(paragraph.to_string());
            continue;
        }
        let mut line = String::new();
        for word in paragraph.split(' ').filter(|word| !word.is_empty()) {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if text_width(&candidate, size, bold) <= max_width {
                line = candidate;
            } else {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                if text_width(word, size, bold) <= max_width {
                    line = word.to_string();
                } else {
                    let mut chunk = String::new();
                    for ch in word.chars() {
                        let mut candidate = chunk.clone();
                        candidate.push(ch);
                        if !chunk.is_empty() && text_width(&candidate, size, bold) > max_width {
                            lines.push(std::mem::take(&mut chunk));
                        }
                        chunk.push(ch);
                    }
                    line = chunk;
                }
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Truncate a single line with `...` so it fits `max_width`.
pub fn ellipsize(text: &str, max_width: f32, size: f32, bold: bool) -> String {
    if text_width(text, size, bold) <= max_width {
        return text.to_string();
    }
    let dots = "...";
    let dots_w = text_width(dots, size, bold);
    if dots_w > max_width {
        return String::new();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        if text_width(&candidate, size, bold) + dots_w > max_width {
            break;
        }
        out.push(ch);
    }
    out.push_str(dots);
    out
}

pub fn shadow() -> TextShadow {
    TextShadow {
        offset: Vec2::new(1.0, 1.0),
        color: Color::srgba(0.0, 0.0, 0.0, 0.85),
    }
}

// --- Pure layout model ------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HudRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl HudRect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn intersects(&self, other: &HudRect) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && other.w > 0.0
            && other.h > 0.0
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn inside(&self, screen_w: f32, screen_h: f32) -> bool {
        self.x >= -0.01
            && self.y >= -0.01
            && self.right() <= screen_w + 0.01
            && self.bottom() <= screen_h + 0.01
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudRowLayout {
    pub caption: String,
    /// Value text with explicit newlines from wrapping.
    pub value: String,
    pub caption_rect: HudRect,
    pub value_rect: HudRect,
    pub row_rect: HudRect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudExtraLayout {
    pub text: String,
    pub rect: HudRect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudMapLayout {
    pub root: HudRect,
    pub title: HudRect,
    pub compass: HudRect,
    pub rose: HudRect,
    pub canvas: HudRect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HudLayout {
    pub screen_w: f32,
    pub screen_h: f32,
    pub scale: f32,
    pub map_scale: f32,
    pub caption_size: f32,
    pub value_size: f32,
    pub notice_size: f32,
    pub small_size: f32,
    pub fps_size: f32,
    pub caption_col_w: f32,
    pub rows: Vec<HudRowLayout>,
    pub extras: Vec<HudExtraLayout>,
    pub fps: HudRect,
    pub map: HudMapLayout,
    pub message: HudRect,
    pub message_text: String,
    pub compass_text: String,
    pub left_rect: HudRect,
}

/// Current HUD text, before wrapping. `update_hud` writes raw values to the
/// text components and `apply_hud_layout` reads them back for measurement.
#[derive(Clone, Debug, PartialEq)]
pub struct HudContent {
    pub rows: Vec<(String, String)>,
    /// Overspeed/slip warning, electric warning, notice line.
    pub warnings: [String; 3],
    pub fps: String,
    pub compass: String,
    pub message: String,
}

impl Default for HudContent {
    fn default() -> Self {
        Self {
            rows: HUD_ROW_CAPTIONS
                .iter()
                .map(|caption| (caption.to_string(), String::new()))
                .collect(),
            warnings: [String::new(), String::new(), String::new()],
            fps: "FPS --".to_string(),
            compass: "HDG 000 N".to_string(),
            message: String::new(),
        }
    }
}

impl HudLayout {
    /// Compute every HUD rectangle from the window size and measured text.
    pub fn compute(screen_w: f32, screen_h: f32, content: &HudContent) -> Self {
        let screen_w = screen_w.max(320.0);
        let screen_h = screen_h.max(240.0);
        let scale = ((screen_w / BASE_W).min(screen_h / BASE_H)).clamp(0.8, 2.0);
        let margin = HUD_MARGIN * scale;
        let top = HUD_TOP * scale;
        let col_gap = 8.0 * scale;
        let row_gap = 1.0 * scale;
        let map_gap = 4.0 * scale;
        let header_gap = 6.0 * scale;
        let caption_size = 12.0 * scale;
        let value_size = 13.0 * scale;
        let notice_size = 12.0 * scale;
        let small_size = 11.0 * scale;
        let fps_size = 11.5 * scale;
        let tiny_size = 7.0 * scale;
        let line_h = |size: f32| size * 1.28;

        // Mini map and compass, bottom right.
        let panel_w = MAP_PANEL_W * scale;
        let map_w = MAP_W * scale;
        let map_h = MAP_H * scale;
        let rose_size = COMPASS_BASE * scale;
        let header_h = rose_size.max(line_h(small_size));
        let map_root_h = header_h + map_gap + map_h;
        let map_root = HudRect {
            x: screen_w - margin - panel_w,
            y: screen_h - margin - map_root_h,
            w: panel_w,
            h: map_root_h,
        };
        let title_text = "ROUTE MAP";
        let title_w = text_width(title_text, small_size, false);
        let rose_rect = HudRect {
            x: map_root.right() - rose_size,
            y: map_root.y + (header_h - rose_size) * 0.5,
            w: rose_size,
            h: rose_size,
        };
        let max_compass_w = (rose_rect.x - header_gap - (map_root.x + title_w + header_gap)).max(0.0);
        let compass_text = ellipsize(&content.compass, max_compass_w, small_size, false);
        let compass_w = text_width(&compass_text, small_size, false);
        let title_rect = HudRect {
            x: map_root.x,
            y: map_root.y + (header_h - line_h(small_size)) * 0.5,
            w: title_w,
            h: line_h(small_size),
        };
        let compass_rect = HudRect {
            x: rose_rect.x - header_gap - compass_w,
            y: map_root.y + (header_h - line_h(small_size)) * 0.5,
            w: compass_w,
            h: line_h(small_size),
        };
        let canvas_rect = HudRect {
            x: map_root.right() - map_w,
            y: map_root.y + header_h + map_gap,
            w: map_w,
            h: map_h,
        };
        let map = HudMapLayout {
            root: map_root,
            title: title_rect,
            compass: compass_rect,
            rose: rose_rect,
            canvas: canvas_rect,
        };

        // FPS counter, top right, normally hidden. Reserve its width anyway.
        let fps_w = text_width(&content.fps, fps_size, false);
        let fps = HudRect {
            x: screen_w - margin - fps_w,
            y: top,
            w: fps_w,
            h: line_h(fps_size),
        };

        // Left column. Its width stops before the right-hand HUD items.
        let right_reserve = panel_w.max(fps.w);
        let left_x = margin;
        let left_w = (screen_w - margin - right_reserve - 12.0 * scale - margin).max(80.0 * scale);
        let caption_col_w = content
            .rows
            .iter()
            .map(|(caption, _)| text_width(caption, caption_size, false))
            .fold(0.0_f32, f32::max)
            + 2.0 * scale;
        let value_x = left_x + caption_col_w + col_gap;
        let value_max_w = (left_w - caption_col_w - col_gap).max(20.0 * scale);

        let mut y = top;
        let mut rows = Vec::with_capacity(content.rows.len());
        let mut max_row_right = left_x + caption_col_w + col_gap;
        for (caption, value) in &content.rows {
            let cap_w = text_width(caption, caption_size, false);
            let wrapped = wrap_text(value, value_max_w, value_size, true);
            let val_w = wrapped
                .iter()
                .map(|line| text_width(line, value_size, true))
                .fold(0.0_f32, f32::max)
                .min(value_max_w);
            let val_h = wrapped.len().max(1) as f32 * line_h(value_size);
            let cap_h = line_h(caption_size);
            let row_h = cap_h.max(val_h);
            let cap_y = y + (row_h - cap_h) * 0.5;
            let caption_rect = HudRect {
                x: left_x,
                y: cap_y,
                w: cap_w,
                h: cap_h,
            };
            let value_rect = HudRect {
                x: value_x,
                y,
                w: val_w.max(1.0),
                h: val_h,
            };
            let row_right = value_rect.right().max(left_x + caption_col_w + col_gap);
            max_row_right = max_row_right.max(row_right);
            let row_rect = HudRect {
                x: left_x,
                y,
                w: row_right - left_x,
                h: row_h,
            };
            rows.push(HudRowLayout {
                caption: caption.clone(),
                value: wrapped.join("\n"),
                caption_rect,
                value_rect,
                row_rect,
            });
            y += row_h + row_gap;
        }

        // Warnings and notices under the rows. Empty lines take no space.
        let mut extras = Vec::with_capacity(3);
        let extra_specs = [
            (content.warnings[0].as_str(), value_size, true),
            (content.warnings[1].as_str(), value_size, true),
            (content.warnings[2].as_str(), notice_size, false),
        ];
        for (text, size, bold) in extra_specs {
            if text.trim().is_empty() {
                extras.push(HudExtraLayout {
                    text: String::new(),
                    rect: HudRect {
                        x: left_x,
                        y,
                        w: 0.0,
                        h: 0.0,
                    },
                });
                continue;
            }
            let wrapped = wrap_text(text, left_w, size, bold);
            let w = wrapped
                .iter()
                .map(|line| text_width(line, size, bold))
                .fold(0.0_f32, f32::max)
                .min(left_w);
            let h = wrapped.len().max(1) as f32 * line_h(size);
            let rect = HudRect {
                x: left_x,
                y,
                w: w.max(1.0),
                h,
            };
            extras.push(HudExtraLayout {
                text: wrapped.join("\n"),
                rect,
            });
            max_row_right = max_row_right.max(rect.right());
            y += h + row_gap;
        }
        let left_rect = HudRect {
            x: left_x,
            y: top,
            w: (max_row_right - left_x).max(caption_col_w + col_gap),
            h: (y - top).max(0.0),
        };

        // Single message line at the bottom, centred in the band left of the
        // mini map so it can never reach the map.
        let band_left = margin;
        let band_right = (map_root.x - 12.0 * scale).max(band_left + 40.0);
        let band_w = (band_right - band_left).max(40.0);
        let message_lines = if content.message.trim().is_empty() {
            Vec::new()
        } else {
            wrap_text(&content.message, band_w, notice_size, false)
        };
        let message_w = message_lines
            .iter()
            .map(|line| text_width(line, notice_size, false))
            .fold(0.0_f32, f32::max)
            .min(band_w);
        let message_h = message_lines.len() as f32 * line_h(notice_size);
        let message = HudRect {
            x: band_left + (band_w - message_w) * 0.5,
            y: screen_h - margin - message_h,
            w: if message_lines.is_empty() {
                0.0
            } else {
                message_w.max(1.0)
            },
            h: message_h,
        };

        Self {
            screen_w,
            screen_h,
            scale,
            map_scale: scale,
            caption_size,
            value_size,
            notice_size,
            small_size,
            fps_size,
            caption_col_w,
            rows,
            extras,
            fps,
            map,
            message,
            message_text: message_lines.join("\n"),
            compass_text,
            left_rect,
        }
    }

    /// Every visible text/graphic rectangle, without container rectangles.
    /// No two of these may overlap.
    pub fn atomic_rects(&self) -> Vec<HudRect> {
        let mut rects = Vec::new();
        for row in &self.rows {
            rects.push(row.caption_rect);
            rects.push(row.value_rect);
        }
        for extra in &self.extras {
            if extra.rect.w > 0.0 && extra.rect.h > 0.0 {
                rects.push(extra.rect);
            }
        }
        if self.fps.w > 0.0 && self.fps.h > 0.0 {
            rects.push(self.fps);
        }
        rects.push(self.map.title);
        rects.push(self.map.compass);
        rects.push(self.map.rose);
        rects.push(self.map.canvas);
        if self.message.w > 0.0 && self.message.h > 0.0 {
            rects.push(self.message);
        }
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pennine_content() -> HudContent {
        let mut content = HudContent::default();
        content.rows[0].1 =
            "Pennine Moors Line - Moorsland Junction to Moorside Terminus".to_string();
        content.rows[1].1 = "Moorside Terminus Platform 2  (6100 m)".to_string();
        content.rows[2].1 = "100 km/h".to_string();
        content.rows[3].1 = "100 %".to_string();
        content.rows[4].1 = "0 %".to_string();
        content.rows[5].1 = "Forward".to_string();
        content.rows[6].1 = "14:35:09".to_string();
        content.rows[7].1 = "100 km/h  >  65 in 2750 m".to_string();
        content.rows[8].1 = "Caution  845 m".to_string();
        content.rows[9].1 = "trac 409 kN  brk 0 kN  grav 7126 kN  res 12 kN  curve 0 kN  cpl 5 kN  cyl 50/50 psi  pipe 72 psi  Overcast with rain".to_string();
        content.rows[10].1 = "FWD  |  Grade +1.8%  |  Chase cam".to_string();
        content.warnings[0] = "OVERSPEED  +12 km/h (light brake assist)  |  WHEEL SLIP".to_string();
        content.warnings[1] = "ELECTRIC: NO POWER (Z override)".to_string();
        content.warnings[2] =
            "Switch 'Moorside Terminus' set to Normal - path ahead rebuilt now (in 123 m)"
                .to_string();
        content.fps = "FPS 60".to_string();
        content.compass = "HDG 315 NW".to_string();
        content.message =
            "Route ready.  Cab not found for this train - using chase view.".to_string();
        content
    }

    #[test]
    fn text_width_uses_font_metrics() {
        let w = text_width("Pennine Moors Line", 13.0, true);
        assert!(w > 100.0 && w < 150.0, "width was {w}");
        assert!(text_width("Moorside Terminus", 13.0, true) > text_width("Grainby", 13.0, true));
        assert_eq!(text_width("", 13.0, true), 0.0);
    }

    #[test]
    fn long_text_wraps_to_fit_width() {
        let name = "Pennine Moors Line - Moorsland Junction to Moorside Terminus via High Moor and Grainby";
        let lines = wrap_text(name, 120.0, 13.0, true);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(
                text_width(line, 13.0, true) <= 120.0 + 0.01,
                "line too wide: {line}"
            );
        }
        let long_word = "MoorsideTerminusMoorsideTerminusMoorsideTerminus";
        let lines = wrap_text(long_word, 60.0, 13.0, true);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(text_width(line, 13.0, true) <= 60.0 + 0.01);
        }
    }

    #[test]
    fn compass_text_gets_ellipsis_when_needed() {
        let short = "HDG 000 N";
        assert_eq!(ellipsize(short, 100.0, 11.0, false), short);
        let long = "HDG 000 NORTH WEST TRAILING LABEL";
        let cut = ellipsize(long, 70.0, 11.0, false);
        assert!(cut.ends_with("..."));
        assert!(text_width(&cut, 11.0, false) <= 70.0 + 0.01);
    }

    #[test]
    fn hud_layout_has_no_overlap_and_fits_screen_at_three_sizes() {
        let content = pennine_content();
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let layout = HudLayout::compute(w, h, &content);
            let rects = layout.atomic_rects();
            assert!(!rects.is_empty());
            for (i, rect) in rects.iter().enumerate() {
                assert!(
                    rect.w > 0.0 && rect.h > 0.0,
                    "empty rect {i} at {w}x{h}: {rect:?}"
                );
                assert!(
                    rect.inside(w, h),
                    "rect {i} outside {w}x{h}: {rect:?}"
                );
            }
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    assert!(
                        !rects[i].intersects(&rects[j]),
                        "rects overlap at {w}x{h}: {:?} and {:?} (index {i} and {j})",
                        rects[i],
                        rects[j]
                    );
                }
            }
            // The map children stay inside the map panel, and the whole left
            // column stays clear of the map.
            for child in [
                layout.map.title,
                layout.map.compass,
                layout.map.rose,
                layout.map.canvas,
            ] {
                assert!(child.x >= layout.map.root.x - 0.01);
                assert!(child.y >= layout.map.root.y - 0.01);
                assert!(child.right() <= layout.map.root.right() + 0.01);
                assert!(child.bottom() <= layout.map.root.bottom() + 0.01);
            }
            assert!(layout.left_rect.right() <= layout.map.root.x);
            assert!(layout.fps.x >= layout.left_rect.right());
        }
    }

    #[test]
    fn long_route_and_station_names_wrap_and_fit() {
        let mut content = pennine_content();
        content.rows[0].1 = "Pennine Moors Line: Moorsland Junction, High Moor Halt, Grainby, Summit Curve, Windy Corner, Moorfoot Central and Moorside Terminus via the High Moor Platform 2 passing loop".to_string();
        content.rows[1].1 = "Moorside Terminus (High Moor Platform 2) - 6100 m ahead".to_string();
        content.message = "Route ready.  Cab not found for this train - using the chase view.  This is a long message line that must wrap instead of crossing the mini map.".to_string();
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0), (2560.0, 1440.0)] {
            let layout = HudLayout::compute(w, h, &content);
            for row in &layout.rows {
                for line in row.value.split('\n') {
                    assert!(
                        text_width(line, layout.value_size, true) <= row.value_rect.w + 0.01,
                        "wrapped line wider than its rect at {w}x{h}: {line}"
                    );
                }
                assert!(row.value_rect.right() <= layout.map.root.x);
            }
            let rects = layout.atomic_rects();
            for i in 0..rects.len() {
                assert!(rects[i].inside(w, h), "outside {w}x{h}: {:?}", rects[i]);
                for j in (i + 1)..rects.len() {
                    assert!(
                        !rects[i].intersects(&rects[j]),
                        "overlap at {w}x{h}: {:?} and {:?}",
                        rects[i],
                        rects[j]
                    );
                }
            }
        }
        // A very long route name must actually wrap at 1280 wide.
        let layout = HudLayout::compute(1280.0, 720.0, &content);
        assert!(layout.rows[0].value.contains('\n'));
    }

    #[test]
    fn hud_scales_with_window_size() {
        let content = pennine_content();
        let small = HudLayout::compute(1280.0, 720.0, &content);
        let medium = HudLayout::compute(1920.0, 1080.0, &content);
        let large = HudLayout::compute(2560.0, 1440.0, &content);
        assert!((small.scale - 1.0).abs() < 0.001);
        assert!((medium.scale - 1.5).abs() < 0.001);
        assert!((large.scale - 2.0).abs() < 0.001);
        assert!(medium.caption_size > small.caption_size);
        assert!(large.value_size > medium.value_size);
        assert!(large.map.canvas.w > small.map.canvas.w);
    }
}
