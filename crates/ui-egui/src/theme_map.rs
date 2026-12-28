//! Builds the launcher's colour [`Tokens`] from a resolved suite theme (`craft_theme::resolve`).
//!
//! Most launcher tokens read one suite token each ([`MAP`]); the launcher's own theme files pin
//! exactly those, so they resolve to the launcher's palettes. The rest (table, menu and nav
//! colours) have no suite token: the launcher's own themes keep their tuned values, and any other
//! theme derives them from the nearest suite token.
//!
//! Invariants: every colour is opaque (a translucent suite colour is laid over `surface.panel`,
//! where the suite measures it), and [`fit`] holds the launcher's own contrast minimums whatever
//! the theme, without moving a colour that already meets them. A surface is never moved: where they
//! are too far apart for one text colour, text is fitted to the surface it is painted on
//! ([`Tokens::apart`], `text_surface`). The one exception is a text colour the person picked with Exact colors on ([`Kept`]): it is drawn as
//! picked, and the theme editor says so where it is hard to read.

use craft_theme::{ColorTokens, Rgba, contrast_ratio, ensure_contrast};
use egui::Color32;

use crate::theme::{Palette, Tokens};
use crate::theme_shape::Shape;

/// The text colours drawn as the theme has them, hard to read or not: those picked in a theme with
/// Exact colors on (`theme_draft::kept_text`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    pub text: bool,
    /// Muted, and the faint text that is picked with it.
    pub muted: bool,
}

impl Kept {
    pub const NONE: Self = Self { text: false, muted: false };
}

/// The bar of a slider or of a switch that is off. The suite has no token for it, and the launcher
/// takes the edge colour: it is no edge, though, so a pick of Borders does not change it, and one of
/// Tabs and fields, the controls at rest, does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestTrack {
    /// Neither was picked: as the theme has it.
    Theme,
    /// Borders was picked: the edge colour without the pick.
    Edge(Rgba),
    /// Tabs and fields was picked: its colour.
    Well,
}

/// A suite colour as the launcher paints it: opaque, over `on`.
fn paint(c: Rgba, on: Rgba) -> Color32 {
    let [r, g, b, _] = craft_theme::over(c, on).0;
    Color32::from_rgb(r, g, b)
}

fn rgba(c: Color32) -> Rgba {
    Rgba::from(c)
}

/// The suite token each mapped launcher token reads, by path. The launcher's theme files pin these
/// paths, so this list and `themes/*.json` change together; a test holds the files to it.
#[cfg(test)]
pub(crate) const MAP: [&str; 30] = [
    "surface.background",
    "surface.sunken",
    "surface.panel",
    "surface.chrome",
    "surface.control",
    "surface.raised",
    "surface.knob",
    "surface.inverse",
    "text.normal",
    "text.muted",
    "text.faint",
    "text.on_inverse",
    "line.border",
    "line.control_edge",
    "line.divider",
    "line.button_edge",
    "line.focus",
    "accent.indicator",
    "accent.text",
    "accent.fill",
    "accent.soft",
    "accent.border",
    "state.hover",
    "state.pressed",
    "state.selected",
    "status.good.text",
    "status.warn.text",
    "status.bad.text",
    "status.bad.soft",
    "status.bad.border",
];

/// The launcher tokens of one appearance from the suite colours `c`. `tuned` is the launcher's own
/// palette in this appearance when the theme is one of its own (in Standard contrast): its values
/// stand in for the tokens the suite has no name for. `skin` is the palette that fills the rest.
/// `shape` is the theme's corners and edge, `kept` the text colours left as they are.
pub(crate) fn tokens(c: &ColorTokens, dark: bool, tuned: Option<&Tokens>, skin: Palette, shape: Shape, kept: Kept) -> Tokens {
    let panel = c.surface.panel;
    let p = |color: Rgba| paint(color, panel);
    let (bg, sunken, surface, control, popover) =
        (p(c.surface.background), p(c.surface.sunken), p(c.surface.panel), p(c.surface.control), p(c.surface.raised));
    let (ink, muted, faint) = (p(c.text.normal), p(c.text.muted), p(c.text.faint));
    let (line, line_strong, divider, outline) = (p(c.line.border), p(c.line.control_edge), p(c.line.divider), p(c.line.button_edge));
    let (hover, selected) = (p(c.state.hover), p(c.state.selected));
    let (accent, accent_ink, bad) = (p(c.accent.indicator), p(c.accent.text), p(c.status.bad.text));
    // Tokens without a suite name: the tuned palette's, else the nearest suite token.
    let derived = Tokens {
        ink_strong: ink,
        table_header: sunken,
        table_action: control,
        table_action_border: line_strong,
        table_outline: line,
        context_surface: surface,
        action_menu: popover,
        segment_selected: selected,
        border_top_bar_edge: divider,
        border_nav: line,
        border_popover: line_strong,
        table_row_hover: lit(hover, surface),
        menu_item_hover: lit(hover, popover),
        surface_button_hover: lit(hover, surface),
        toggle_track_off: line_strong,
        slider_track: line_strong,
        card_hover_border: outline,
        transfer_active: accent_ink,
        transfer_paused: faint,
        transfer_interrupted: bad,
        ..Tokens::of(skin, dark)
    };
    let extra = tuned.unwrap_or(&derived);
    let t = Tokens {
        palette: skin,
        dark,
        shape,
        bg,
        sunken,
        ink,
        muted,
        faint,
        line,
        line_strong,
        table_divider: divider,
        consent_action: p(c.accent.fill),
        accent,
        accent_ink,
        invert_bg: p(c.surface.inverse),
        invert_fg: paint(c.text.on_inverse, c.surface.inverse),
        surface,
        top_bar: p(c.surface.chrome),
        control,
        popover,
        hover,
        hover_border: outline,
        pressed: p(c.state.pressed),
        focus: p(c.line.focus),
        selected,
        table_update: p(c.accent.soft),
        table_update_border: p(c.accent.border),
        toggle_track_on: accent,
        toggle_knob: p(c.surface.knob),
        danger_hover: p(c.status.bad.soft),
        danger_border: p(c.status.bad.border),
        good: p(c.status.good.text),
        warn: p(c.status.warn.text),
        bad,
        ..*extra
    };
    // With another Muted picked, the faint text is no longer the palette's.
    fit(t, kept, tuned.is_some_and(|own| own.faint == t.faint))
}

/// The most contrast between a surface and the theme's hover fill for the two to belong together.
const HOVER_NEAR: f64 = 1.6;

/// `hover`, the fill of what is under the pointer, for something that is `rest` otherwise: where the
/// two are far apart, a step from `rest` toward black or white, whichever is further from it.
pub(crate) fn lit(hover: Color32, rest: Color32) -> Color32 {
    let contrast = |a: Color32, b: Color32| contrast_ratio(rgba(a), rgba(b));
    if contrast(hover, rest) <= HOVER_NEAR {
        return hover;
    }
    let far = if contrast(rest, Color32::WHITE) >= contrast(rest, Color32::BLACK) { Color32::WHITE } else { Color32::BLACK };
    rest.lerp_to_gamma(far, 0.12)
}

/// The least contrast of a slider's bar with the card it is on, to be drawn in the picked colour.
const TRACK_MIN: f64 = 1.3;

/// `t` with the bars of sliders and of switches that are off as the person's picks have them.
pub(crate) fn with_rest_track(mut t: Tokens, track: RestTrack) -> Tokens {
    match track {
        RestTrack::Theme => {}
        RestTrack::Edge(color) => {
            let edge = paint(color, rgba(t.surface));
            t.slider_track = edge;
            t.toggle_track_off = reach(edge, &[if t.dark { t.toggle_knob } else { t.muted }], 3.0);
        }
        RestTrack::Well => {
            t.toggle_track_off = t.sunken;
            t.toggle_edged = true;
            // A bar has no edge of its own, so one the card's colour would be gone.
            t.slider_track = if contrast_ratio(rgba(t.sunken), rgba(t.surface)) >= TRACK_MIN { t.sunken } else { t.line_strong };
        }
    }
    t
}

/// `mark`, moved until it stands out from `on` as a control's part has to (3:1).
pub(crate) fn mark_on(mark: Color32, on: Color32) -> Color32 {
    reach(mark, &[on], 3.0)
}

/// `fg`, moved along its lightness only as far as it needs to reach `min` on each of `on`.
fn reach(fg: Color32, on: &[Color32], min: f64) -> Color32 {
    let mut fg = rgba(fg);
    // Moving away from one surface can bring it nearer another; a second pass settles it.
    for _ in 0..2 {
        for &bg in on {
            fg = ensure_contrast(fg, rgba(bg), min);
        }
    }
    let [r, g, b, _] = fg.0;
    Color32::from_rgb(r, g, b)
}

/// Whether `fg` has at least `min` contrast on each of `on`.
fn reads(fg: Color32, on: &[Color32], min: f64) -> bool {
    on.iter().all(|&bg| contrast_ratio(rgba(fg), rgba(bg)) >= min)
}

/// The surfaces a page's text lies on.
fn page(t: &Tokens) -> [Color32; 4] {
    [t.table_header, t.context_surface, t.bg, t.surface]
}

/// Every surface text is drawn on: the page's, wells and the header, then controls, menus and their
/// states. Muted and faint text too: a version's note is in the row under the pointer.
fn all_surfaces(t: &Tokens) -> Vec<Color32> {
    let mut t = *t;
    let panel = t.surface;
    text_backgrounds(&mut t).into_iter().map(|on| *on).chain([panel]).collect()
}

/// [`all_surfaces`] but for those a person picks beside the page: the buttons, the header, the wells,
/// the chosen cell and the menus, with the rows lit on them. Text on these is fitted where it is drawn ([`Tokens::ink_on`], `text_surface`).
fn surfaces_not_picked(t: &Tokens) -> Vec<Color32> {
    let on = t.surface;
    let menus = Tokens { popover: on, action_menu: on, menu_item_hover: on, table_row_hover: on, surface_button_hover: on, ..*t };
    all_surfaces(&Tokens { control: on, table_action: on, top_bar: on, sunken: on, selected: on, segment_selected: on, ..menus })
}

/// Whether text in `fg` reads wherever text is drawn.
pub(crate) fn reads_everywhere(fg: Color32, t: &Tokens) -> bool {
    reads(fg, &all_surfaces(t), 4.5)
}

/// `text`, moved until it reads on `on`.
pub(crate) fn readable(text: Color32, on: Color32) -> Color32 {
    reach(text, &[on], 4.5)
}

/// `color`, moved until it has `min` contrast on the first of `tiers` (the most surfaces first)
/// that it can read on, or `other` where that is what reads there. `other` where nothing does.
fn fit_to(color: Color32, tiers: &[&[Color32]], min: f64, other: Color32) -> Color32 {
    let on_tier = |on: &&[Color32]| [reach(color, on, min), other].into_iter().find(|color| reads(*color, on, min));
    tiers.iter().find_map(on_tier).unwrap_or(other)
}

/// The body text colour, moved until it reads on a card: for a line that has to be read even where
/// the picked text colours are not.
pub(crate) fn readable_ink(t: &Tokens) -> Color32 {
    reach(t.ink, &[t.surface], 4.5)
}

/// Every background but the panel that the launcher draws its text colours on: the other page
/// surfaces, then controls, menus and their hovered, pressed and chosen states.
pub(crate) fn text_backgrounds(t: &mut Tokens) -> [&mut Color32; 17] {
    [
        &mut t.table_header,
        &mut t.sunken,
        &mut t.context_surface,
        &mut t.bg,
        &mut t.top_bar,
        &mut t.control,
        &mut t.popover,
        &mut t.action_menu,
        &mut t.table_action,
        &mut t.table_update,
        &mut t.hover,
        &mut t.table_row_hover,
        &mut t.menu_item_hover,
        &mut t.surface_button_hover,
        &mut t.pressed,
        &mut t.selected,
        &mut t.segment_selected,
    ]
}

/// The text colours that share those backgrounds with the muted text.
pub(crate) fn text_colors(t: &mut Tokens) -> [&mut Color32; 10] {
    [
        &mut t.ink,
        &mut t.ink_strong,
        &mut t.faint,
        &mut t.accent_ink,
        &mut t.good,
        &mut t.warn,
        &mut t.bad,
        &mut t.transfer_active,
        &mut t.transfer_paused,
        &mut t.transfer_interrupted,
    ]
}

/// Holds body, muted and faint text to 4.5:1 on every surface text is drawn on. Where no colour
/// reads on them all, as with buttons picked far from the page, it is held on those nobody picks,
/// or else on the page: a picked surface is not moved for a text colour, and text on it is fitted
/// where it is drawn ([`Tokens::ink_on`]). `own`: a palette of
/// the launcher's own, whose muted and faint text are tuned by hand and held to 4.5:1 on
/// the page, so they are drawn as they are.
///
/// A theme can have surfaces no one colour reads on (white cards on a black page): they keep their
/// colours, and so does the text, which is fitted as it is painted ([`Tokens::apart`]).
fn fit_page_text(t: &mut Tokens, own: bool) {
    let page = page(t);
    let muted = reach(t.muted, &page, 4.5);
    if reads(muted, &page, 4.5) {
        // The other text too: a person can pick any colour for it in the theme editor, and one
        // pick serves both modes.
        let (all, not_picked) = (all_surfaces(t), surfaces_not_picked(t));
        let tiers = [all.as_slice(), not_picked.as_slice(), page.as_slice()];
        let small = if own { &tiers[2..] } else { &tiers[..] };
        t.muted = fit_to(t.muted, small, 4.5, muted);
        t.faint = fit_to(t.faint, small, 4.5, t.muted);
        for color in [&mut t.ink, &mut t.ink_strong] {
            *color = fit_to(*color, &tiers, 4.5, t.muted);
        }
        t.apart = !own && ![t.ink, t.muted, t.faint].into_iter().all(|color| reads(color, &all, 4.5));
        return;
    }
    t.apart = true;
}

/// The lightest a text colour of a theme fitted where it is painted ([`Tokens::apart`]) can be. egui
/// draws a picture in its own colours by tinting it white, so white text could not be told from an app's
/// icon, which is never changed (`text_surface`).
pub(crate) const TEXT_WHITE: Color32 = Color32::from_gray(0xfa);

/// Moves the white among the text colours of `t` that are not kept as picked to [`TEXT_WHITE`].
fn no_white_text(t: &mut Tokens) {
    let kept = t.kept;
    let picked = [t.ink, t.ink_strong, t.muted, t.faint];
    for color in text_colors(t).into_iter().filter(|color| **color == Color32::WHITE) {
        *color = TEXT_WHITE;
    }
    if t.muted == Color32::WHITE {
        t.muted = TEXT_WHITE;
    }
    if kept.text {
        [t.ink, t.ink_strong] = [picked[0], picked[1]];
    }
    if kept.muted {
        [t.muted, t.faint] = [picked[2], picked[3]];
    }
}

/// `t` with no text colour kept as picked: each is moved until it reads.
pub(crate) fn with_readable_text(mut t: Tokens) -> Tokens {
    if t.kept.text || t.kept.muted {
        t.kept = Kept::NONE;
        fit_page_text(&mut t, false);
        if t.apart {
            // Told by these colours, which are not the kept ones (`text_surface`).
            for color in [&mut t.ink, &mut t.ink_strong, &mut t.muted, &mut t.faint] {
                *color = reach(*color, &[t.surface], 4.5);
            }
            no_white_text(&mut t);
        }
    }
    t
}

/// Holds the launcher's contrast minimums whatever the theme, but for the text colours `kept`:
/// text 4.5:1 (WCAG AA) and the switch's parts 3:1. A colour that already meets them is left as it is, so the
/// launcher's own palettes pass through unchanged.
fn fit(mut t: Tokens, kept: Kept, own: bool) -> Tokens {
    let picked = t;
    // Everything is fitted as if nothing were kept, so the other colours read whatever was picked.
    fit_page_text(&mut t, own);
    if kept.text {
        (t.ink, t.ink_strong) = (picked.ink, picked.ink_strong);
    }
    if kept.muted {
        (t.muted, t.faint) = (picked.muted, picked.faint);
    }
    if t.apart && kept.text != kept.muted {
        // `text_surface` tells text by its colour, so the text it fits is a step off the pick it leaves.
        let (own, others) =
            if kept.text { ([t.ink, t.ink_strong], [&mut t.muted, &mut t.faint]) } else { ([t.muted, t.faint], [&mut t.ink, &mut t.ink_strong]) };
        for other in others.into_iter().filter(|other| own.contains(other) && !reads(**other, &page(&picked), 4.5)) {
            let [r, g, b, _] = other.to_array();
            *other = Color32::from_rgb(r, g, if b > 0 { b - 1 } else { 1 });
        }
    }
    t.kept = kept;
    if t.apart {
        no_white_text(&mut t);
    }
    t.consent_action = reach(t.consent_action, &[Color32::WHITE], 4.5);
    // The knob stays light (the suite's `surface.knob`); the tracks move away from it. In light
    // mode the knob is edged in muted text, so it first moves away from that.
    if !t.dark {
        t.toggle_knob = reach(t.toggle_knob, &[t.muted], 3.0);
        t.toggle_track_off = reach(t.toggle_track_off, &[t.muted], 3.0);
    } else {
        t.toggle_track_off = reach(t.toggle_track_off, &[t.toggle_knob], 3.0);
    }
    t.toggle_track_on = reach(t.toggle_track_on, &[t.toggle_knob], 3.0);
    t
}
