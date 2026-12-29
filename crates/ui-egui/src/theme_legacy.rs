//! The Legacy palette: the launcher's colours before the design-system tokens (to 01/12/2026),
//! matching getartcraft.com. Warm off-white and near-black pages, hairlines drawn as ink at a low
//! alpha, and the site's #2d81ff blue. Every token of today's palette gets a value here, so each
//! widget draws in Legacy without knowing it exists.
//!
//! Invariant: every colour is opaque. The old palette drew muted text and lines as translucent
//! ink. Here that ink is mixed into the page colour once, so contrast checks read what is drawn.

use egui::Color32;

use crate::theme::{Palette, Tokens};

const fn hex(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// One 8-bit channel of `ink` at `alpha` (out of 255) over `page`.
const fn channel(ink: u32, page: u32, alpha: u32, shift: u32) -> u8 {
    let (ink, page) = ((ink >> shift) & 0xff, (page >> shift) & 0xff);
    let [.., value] = ((ink * alpha + page * (255 - alpha) + 127) / 255).to_be_bytes();
    value
}

/// `ink` at `alpha` (out of 255) over `page`, as one opaque colour.
const fn over(ink: u32, alpha: u32, page: u32) -> Color32 {
    Color32::from_rgb(channel(ink, page, alpha, 16), channel(ink, page, alpha, 8), channel(ink, page, alpha, 0))
}

/// The Legacy tokens for one appearance.
pub(crate) const fn tokens(dark: bool) -> Tokens {
    let (page, well, ink) = if dark { (0x12_1316, 0x06_0607, 0xf2_f1ee) } else { (0xf2_f1ee, 0xe9_e8e4, 0x10_1014) };
    let (bg, sunken) = (hex(page), hex(well));
    let muted = over(ink, if dark { 153 } else { 158 }, page);
    // Faint text (version labels, the footer) is denser than the old site's ink so it reads at
    // WCAG AA (4.5:1) on the page and in wells.
    let faint = over(ink, if dark { 122 } else { 155 }, page);
    let line = over(ink, if dark { 38 } else { 41 }, page);
    let line_strong = over(ink, 102, page);
    let accent = hex(0x2d_81ff);
    let accent_ink = hex(if dark { 0x74_aaff } else { 0x16_59c4 });
    let bad_rgb = if dark { 0xff_6259 } else { 0xb3_261e };
    Tokens {
        palette: Palette::Legacy,
        shape: crate::theme_shape::Shape::SQUARE,
        dark,
        bg,
        sunken,
        ink: hex(ink),
        ink_strong: hex(if dark { 0xff_ffff } else { 0x00_0000 }),
        muted,
        faint,
        line,
        line_strong,
        table_divider: line,
        table_header: bg,
        table_action: bg,
        table_action_border: line_strong,
        table_update: bg,
        table_update_border: line_strong,
        table_outline: line,
        context_surface: bg,
        action_menu: bg,
        // The site's deeper blue: white reads on it at AA, which #2d81ff does not.
        consent_action: hex(0x16_59c4),
        accent,
        accent_ink,
        invert_bg: hex(if dark { 0xff_ffff } else { 0x10_1014 }),
        invert_fg: hex(if dark { 0x0b_0b0c } else { 0xf2_f1ee }),
        // Cards, menus and the top bar sit on the page colour, edged by hairlines.
        surface: bg,
        top_bar: bg,
        control: bg,
        popover: bg,
        hover: sunken,
        hover_border: line_strong,
        pressed: sunken,
        focus: accent_ink,
        selected: sunken,
        segment_selected: sunken,
        border_top_bar_edge: line,
        border_nav: line,
        border_popover: line_strong,
        table_row_hover: sunken,
        menu_item_hover: sunken,
        surface_button_hover: sunken,
        toggle_track_on: accent,
        toggle_track_off: if dark { line_strong } else { sunken },
        slider_track: line_strong,
        toggle_knob: hex(if dark { 0xf2_f1ee } else { 0xff_ffff }),
        card_hover_border: line_strong,
        transfer_active: accent_ink,
        transfer_paused: muted,
        transfer_interrupted: hex(bad_rgb),
        danger_hover: over(bad_rgb, 26, page),
        danger_border: over(bad_rgb, 110, page),
        good: hex(if dark { 0x3f_d6b8 } else { 0x0a_7563 }),
        warn: hex(if dark { 0xff_c14d } else { 0x8a_5800 }),
        bad: hex(bad_rgb),
        kept: crate::theme_map::Kept::NONE,
        apart: false,
        toggle_edged: false,
    }
}
