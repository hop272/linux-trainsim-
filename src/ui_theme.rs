//! Shared OpenRails-style fonts and colours for the interface.
//!
//! OpenRails uses the Windows default dialog font (SystemFonts.MessageBoxFont)
//! on its start screen and Arial inside the simulator. Liberation Sans is an
//! Arial-metric-compatible font, so the same face is used for both here.

use bevy::prelude::*;
use std::sync::OnceLock;

static FONTS: OnceLock<(Handle<Font>, Handle<Font>)> = OnceLock::new();

pub fn load_fonts(mut commands: Commands, assets: Res<AssetServer>) {
    let regular = assets.load("fonts/LiberationSans-Regular.ttf");
    let bold = assets.load("fonts/LiberationSans-Bold.ttf");
    let _ = FONTS.set((regular, bold));
    let _ = &mut commands;
}

/// Regular Liberation Sans at `size` px, matching OpenRails' Arial text.
pub fn text_font(size: f32) -> TextFont {
    match FONTS.get() {
        Some((regular, _)) => TextFont::from_font_size(size).with_font(regular.clone()),
        None => TextFont::from_font_size(size),
    }
}

/// Bold Liberation Sans at `size` px.
pub fn bold_font(size: f32) -> TextFont {
    match FONTS.get() {
        Some((_, bold)) => TextFont::from_font_size(size).with_font(bold.clone()),
        None => TextFont::from_font_size(size),
    }
}

// --- OpenRails start screen / Windows Forms colours -------------------------
// MainForm uses the default Windows dialog colours: SystemColors.Control
// (#F0F0F0), SystemColors.Window (#FFFFFF) and SystemColors.WindowText
// (#000000) with standard Windows buttons (#E1E1E1, border #ADADAD).
pub const BG: Color = Color::srgb(0.941, 0.941, 0.941);
pub const PANEL: Color = Color::srgb(0.941, 0.941, 0.941);
pub const ROW_BG: Color = Color::srgb(0.965, 0.965, 0.965);
pub const LIST_BG: Color = Color::srgb(1.0, 1.0, 1.0);
pub const FIELD_BG: Color = Color::srgb(1.0, 1.0, 1.0);
pub const BUTTON: Color = Color::srgb(0.882, 0.882, 0.882);
pub const BUTTON_HOVER: Color = Color::srgb(0.898, 0.945, 0.984);
pub const BUTTON_PRESSED: Color = Color::srgb(0.80, 0.894, 0.969);
pub const SELECTED: Color = Color::srgb(0.0, 0.471, 0.843);
pub const SELECTED_HOVER: Color = Color::srgb(0.125, 0.549, 0.922);
pub const SELECTED_PRESSED: Color = Color::srgb(0.0, 0.35, 0.65);
pub const PRIMARY: Color = Color::srgb(0.882, 0.882, 0.882);
pub const PRIMARY_HOVER: Color = Color::srgb(0.898, 0.945, 0.984);
pub const PRIMARY_PRESSED: Color = Color::srgb(0.80, 0.894, 0.969);
pub const PRIMARY_HOVER2: Color = BUTTON_HOVER;
pub const TEXT_MAIN: Color = Color::srgb(0.0, 0.0, 0.0);
pub const TEXT_DIM: Color = Color::srgb(0.35, 0.35, 0.35);
pub const TEXT_ERROR: Color = Color::srgb(0.75, 0.0, 0.0);
pub const ACCENT: Color = Color::srgb(0.0, 0.0, 0.0);
pub const BORDER: Color = Color::srgb(0.49, 0.49, 0.49);
pub const BUTTON_BORDER: Color = Color::srgb(0.678, 0.678, 0.678);
pub const BOX_BORDER: Color = Color::srgb(0.49, 0.49, 0.49);
pub const WHITE: Color = Color::srgb(1.0, 1.0, 1.0);
