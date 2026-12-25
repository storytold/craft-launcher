//! Launcher colours and square controls. The colours come from the suite theme
//! ([`crate::theme_suite`], built by [`crate::theme_map`]); the launcher's own two palettes are the
//! tables here and in [`crate::theme_legacy`], which its theme files reproduce. A theme changes the
//! colours and the corners and edge ([`crate::theme_shape`]); type and button style
//! ([`crate::skin`]) and fonts ([`crate::theme_faces`]) are the same in every theme.

use egui::{Color32, FontFamily, FontId, Stroke, TextStyle, Visuals};
use serde::{Deserialize, Serialize};

pub use crate::skin::{HUD_SIZE, Skin};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Dark,
    Light,
    /// Follow the system's light or dark setting. Default, including for a choice a newer launcher
    /// saved, so an unknown one does not cost the other settings.
    #[default]
    #[serde(other)]
    System,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    /// The English key translated at draw time into the current UI language
    /// (the shell sets it per frame via `i18n::set_current`). Same-crate lookup,
    /// pure and wasm-safe; no new dependency. Call sites stay unchanged.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => crate::i18n::t("Match system"),
            Self::Dark => crate::i18n::t("Dark"),
            Self::Light => crate::i18n::t("Light"),
        }
    }
}

/// One of the launcher's own palettes: its colours, when its theme shows. Type and button style
/// ([`Skin`]) are the same in every palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Palette {
    /// The launcher design system palette.
    #[default]
    ArtCraft,
    /// The colours before the design system, matching getartcraft.com ([`crate::theme_legacy`]).
    Legacy,
}

impl Palette {
    pub const ALL: [Self; 2] = [Self::ArtCraft, Self::Legacy];

    /// The name in the Theme picker: the names of the two card styles (`CardLook::label`), which
    /// these themes bring. The identifiers keep the names the themes had first, as saved settings do.
    pub fn label(self) -> &'static str {
        match self {
            Self::ArtCraft => crate::i18n::t("Modern"),
            Self::Legacy => crate::i18n::t("Classic"),
        }
    }
}

fn palette_id() -> egui::Id {
    egui::Id::unique("launcher-palette")
}

/// The palette [`apply_look`] (or [`set_palette`]) last stored.
pub(crate) fn palette(ctx: &egui::Context) -> Palette {
    ctx.data(|data| data.get_temp::<Palette>(palette_id())).unwrap_or_default()
}

/// Stores `palette` for [`Tokens::get`], whose colours it gives before a look is applied.
pub(crate) fn set_palette(ctx: &egui::Context, palette: Palette) {
    ctx.data_mut(|data| data.insert_temp(palette_id(), palette));
}

/// Both appearances' tokens, as [`apply_look`] last stored them.
#[derive(Clone, Copy)]
struct Applied {
    dark: Tokens,
    light: Tokens,
}

fn applied_id() -> egui::Id {
    egui::Id::unique("launcher-tokens")
}

/// Colour tokens for one appearance of a palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub palette: Palette,
    pub dark: bool,
    /// The theme's corners and edge ([`crate::theme_shape`]); square and flat in the launcher's own.
    pub shape: crate::theme_shape::Shape,
    /// Window canvas.
    pub bg: Color32,
    /// Badges, wells and row hovers.
    pub sunken: Color32,
    /// Body text.
    pub ink: Color32,
    /// Headings.
    pub ink_strong: Color32,
    /// Secondary text.
    pub muted: Color32,
    /// Labels and tertiary text.
    pub faint: Color32,
    /// Hairlines.
    pub line: Color32,
    /// Outlined buttons and stronger rules.
    pub line_strong: Color32,
    pub table_divider: Color32,
    pub table_header: Color32,
    pub table_action: Color32,
    pub table_action_border: Color32,
    pub table_update: Color32,
    pub table_update_border: Color32,
    pub table_outline: Color32,
    pub context_surface: Color32,
    pub action_menu: Color32,
    pub consent_action: Color32,
    /// The brand blue, for surfaces.
    pub accent: Color32,
    /// The brand blue, for text and icons.
    pub accent_ink: Color32,
    /// Primary buttons and hover inversion.
    pub invert_bg: Color32,
    pub invert_fg: Color32,
    pub surface: Color32,
    pub top_bar: Color32,
    pub control: Color32,
    pub popover: Color32,
    pub hover: Color32,
    pub hover_border: Color32,
    pub pressed: Color32,
    pub focus: Color32,
    pub selected: Color32,
    /// The chosen cell of a joined segment (`segmentSelectedBg`).
    pub segment_selected: Color32,
    /// The hairline under the top bar (`borderTopBarEdge`).
    pub border_top_bar_edge: Color32,
    /// Navigation rails and tab strips (`borderNav`).
    pub border_nav: Color32,
    /// The edge of menus and popovers (`borderPopover`).
    pub border_popover: Color32,
    /// A table row under the pointer (`tableRowHoverBg`).
    pub table_row_hover: Color32,
    /// A menu item under the pointer (`menuItemHoverBg`).
    pub menu_item_hover: Color32,
    /// A borderless surface button under the pointer (`surfaceButtonHoverBg`).
    pub surface_button_hover: Color32,
    /// The switch track (`crate::toggle`) when on and off, and its knob.
    pub toggle_track_on: Color32,
    pub toggle_track_off: Color32,
    /// A slider's bar beyond its value.
    pub slider_track: Color32,
    /// Whether the bar of a switch that is off has a picked colour, and so needs an edge to be seen on a
    /// card of that colour.
    pub toggle_edged: bool,
    pub toggle_knob: Color32,
    pub card_hover_border: Color32,
    pub transfer_active: Color32,
    pub transfer_paused: Color32,
    pub transfer_interrupted: Color32,
    pub danger_hover: Color32,
    pub danger_border: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    /// The text colours drawn as picked, hard to read or not ([`Self::ink_on`], [`Self::muted_on`]).
    pub(crate) kept: crate::theme_map::Kept,
    /// No one text colour reads on every surface of this theme, so text is fitted to the surface it is
    /// painted on (`text_surface`).
    pub(crate) apart: bool,
}

const fn hex(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

const fn appearance_color(dark: bool, dark_rgb: u32, light_rgb: u32) -> Color32 {
    hex(if dark { dark_rgb } else { light_rgb })
}

impl Tokens {
    pub const DARK: Self = Self::for_appearance(true);
    pub const LIGHT: Self = Self::for_appearance(false);

    /// Keep light and dark values for each token together so the palettes stay in sync.
    const fn for_appearance(dark: bool) -> Self {
        Self {
            palette: Palette::ArtCraft,
            dark,
            shape: crate::theme_shape::Shape::SQUARE,
            bg: appearance_color(dark, 0x0d0e11, 0xf5f6f8),
            sunken: appearance_color(dark, 0x161920, 0xf7f8fa),
            ink: appearance_color(dark, 0xf2f3f5, 0x1a1d24),
            ink_strong: appearance_color(dark, 0xf2f3f5, 0x1a1d24),
            muted: appearance_color(dark, 0xa0a3ac, 0x5b5f69),
            faint: appearance_color(dark, 0x7d8390, 0x6d717e),
            line: appearance_color(dark, 0x2b3039, 0xd3d8e2),
            line_strong: appearance_color(dark, 0x404957, 0xc9d0dd),
            table_divider: appearance_color(dark, 0x222630, 0xe7ebf1),
            table_header: appearance_color(dark, 0x181b22, 0xf7f8fa),
            table_action: appearance_color(dark, 0x181b22, 0xffffff),
            table_action_border: appearance_color(dark, 0x333947, 0xcfd5e0),
            table_update: appearance_color(dark, 0x1c2130, 0xf2f5fc),
            table_update_border: appearance_color(dark, 0x3f4c6e, 0xb8c6e8),
            table_outline: appearance_color(dark, 0x2b3039, 0xd6dbe4),
            context_surface: appearance_color(dark, 0x111318, 0xfafbfc),
            action_menu: appearance_color(dark, 0x1c1e24, 0xffffff),
            // A slightly deeper blue keeps the consent action’s white label at AA contrast.
            consent_action: appearance_color(dark, 0x4f5eff, 0x3b55e6),
            accent: appearance_color(dark, 0x5468ff, 0x3b55e6),
            accent_ink: appearance_color(dark, 0x8ea2ff, 0x2a44b8),
            invert_bg: appearance_color(dark, 0xffffff, 0x101014),
            invert_fg: appearance_color(dark, 0x0b0b0c, 0xf2f1ee),
            surface: appearance_color(dark, 0x14161b, 0xffffff),
            top_bar: appearance_color(dark, 0x111216, 0xffffff),
            control: appearance_color(dark, 0x1b1f27, 0xf7f8fa),
            popover: appearance_color(dark, 0x151820, 0xffffff),
            hover: appearance_color(dark, 0x222733, 0xeef1f6),
            hover_border: appearance_color(dark, 0x525d70, 0xaeb7c8),
            pressed: appearance_color(dark, 0x161922, 0xe4e8f0),
            focus: appearance_color(dark, 0x8ea2ff, 0x3b55e6),
            selected: appearance_color(dark, 0x1e222d, 0xffffff),
            segment_selected: appearance_color(dark, 0x1e222d, 0xffffff),
            border_top_bar_edge: appearance_color(dark, 0x292e37, 0xe1e5ec),
            border_nav: appearance_color(dark, 0x303641, 0xd4d9e2),
            border_popover: appearance_color(dark, 0x363e4d, 0xc2cad8),
            table_row_hover: appearance_color(dark, 0x181b22, 0xf8f9fb),
            menu_item_hover: appearance_color(dark, 0x1f2430, 0xf0f3f8),
            surface_button_hover: appearance_color(dark, 0x1b1f27, 0xf5f7fa),
            toggle_track_on: appearance_color(dark, 0x5468ff, 0x3b55e6),
            toggle_track_off: appearance_color(dark, 0x2b3039, 0xcfd5e0),
            slider_track: appearance_color(dark, 0x404957, 0xc9d0dd),
            toggle_knob: appearance_color(dark, 0xf2f3f5, 0xffffff),
            card_hover_border: appearance_color(dark, 0x3a4252, 0xb8c1d1),
            transfer_active: appearance_color(dark, 0x8ea2ff, 0x4c5fe6),
            transfer_paused: appearance_color(dark, 0x818894, 0x818894),
            transfer_interrupted: appearance_color(dark, 0xf58f99, 0xb42335),
            danger_hover: appearance_color(dark, 0x2a181c, 0xfdf2f3),
            danger_border: appearance_color(dark, 0x6b2e37, 0xe5b4bc),
            good: appearance_color(dark, 0x3fd6b8, 0x0a7563),
            warn: appearance_color(dark, 0xffbe4f, 0x9a6100),
            bad: appearance_color(dark, 0xf58f99, 0xb42335),
            kept: crate::theme_map::Kept::NONE,
            apart: false,
            toggle_edged: false,
        }
    }

    /// The tokens of `palette` in the dark or light appearance.
    pub const fn of(palette: Palette, dark: bool) -> Self {
        match palette {
            Palette::ArtCraft => Self::for_appearance(dark),
            Palette::Legacy => crate::theme_legacy::tokens(dark),
        }
    }

    /// The tokens applied to `ctx` in its current appearance; before any, the stored palette's.
    pub fn get(ctx: &egui::Context) -> Self {
        let dark = ctx.theme() == egui::Theme::Dark;
        match ctx.data(|data| data.get_temp::<Applied>(applied_id())) {
            Some(applied) if dark => applied.dark,
            Some(applied) => applied.light,
            None => Self::of(palette(ctx), dark),
        }
    }

    /// The body text colour as it is drawn on `on`: moved until it reads there, but for one kept as
    /// picked (Exact colors). For the surfaces a person can pick far from the page, the buttons and
    /// the header, which one text colour cannot always serve beside the page.
    pub(crate) fn ink_on(&self, on: Color32) -> Color32 {
        if self.kept.text { self.ink } else { crate::theme_map::readable(self.ink, on) }
    }

    /// The muted text colour as it is drawn on `on`, as [`Self::ink_on`]. Each asks after its own
    /// pick: the two can be one colour with only one of them kept.
    pub(crate) fn muted_on(&self, on: Color32) -> Color32 {
        if self.kept.muted { self.muted } else { crate::theme_map::readable(self.muted, on) }
    }

    /// The fill under the pointer of a control or row that is `rest` otherwise: the theme's hover, or a
    /// step from `rest` where that was picked far from it, so light tabs do not turn dark.
    pub(crate) fn hover_on(&self, rest: Color32) -> Color32 {
        crate::theme_map::lit(self.hover, rest)
    }

    /// How type and controls are shaped: the same in every palette ([`Skin`]).
    pub const fn skin(&self) -> Skin {
        Skin::LAUNCHER
    }

    pub fn hairline(&self) -> Stroke {
        Stroke::new(1.0, self.line)
    }

    /// An app's text colour (`--app-ink`): readable on this appearance's background, and on cards
    /// picked far from it.
    pub fn app_ink(&self, app: &artcraft_launcher_core::CraftApp) -> Color32 {
        let ink = rgb(if self.dark { app.ink_dark } else { app.ink_light });
        if self.apart { crate::theme_map::readable(ink, self.surface) } else { ink }
    }

    /// Column headings of the catalog (wide and narrow) and extension tables: the framework's muted text token,
    /// which reads at WCAG AA (4.5:1) on `table_header`, `context_surface`, `bg` and `surface`.
    pub fn table_heading(&self) -> Color32 {
        self.muted
    }
}

/// Mixes `c` into the background at `alpha` (0â€“1): tinted washes.
pub fn tint(c: Color32, alpha: f32) -> Color32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// The shadow under menus, dialogs and toasts.
pub fn shadow(t: &Tokens) -> egui::epaint::Shadow {
    egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if t.dark { 140 } else { 36 }) }
}

/// The dim over the page behind a modal (`bgScrim`); `amount` runs from 0 (none) to 1, so the
/// scrim fades with the modal ([`Skin::scrim`]).
pub fn scrim(t: &Tokens, amount: f32) -> Color32 {
    t.skin().scrim(t, amount)
}

/// Dimming behind a consent dialog leaves the warning and explicit action in focus.
pub fn consent_scrim() -> Color32 {
    Color32::from_black_alpha(148)
}

/// Behind an enlarged picture: near-black in both appearances, as pictures are judged on black.
pub fn backdrop() -> Color32 {
    Color32::from_black_alpha(232)
}

/// A frame standing in for a picture, over [`backdrop`].
pub fn backdrop_panel() -> Color32 {
    Color32::from_white_alpha(14)
}

/// Ink on [`backdrop`], at `alpha` out of 255.
pub fn backdrop_ink(alpha: u8) -> Color32 {
    Color32::from_white_alpha(alpha)
}

fn visuals(t: &Tokens) -> Visuals {
    let mut v = if t.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = t.bg;
    v.disabled_alpha = 0.45;
    v.window_fill = t.popover;
    v.extreme_bg_color = t.sunken;
    v.text_edit_bg_color = Some(t.sunken);
    v.faint_bg_color = t.sunken;
    v.code_bg_color = t.sunken;
    // The caret stands in text fields, whose fill a person can pick.
    v.text_cursor.stroke.color = crate::theme_map::readable(v.text_cursor.stroke.color, t.sunken);
    v.window_stroke = Stroke::new(1.0, t.line_strong);
    v.window_corner_radius = crate::theme_shape::radius(t.shape.surface);
    v.menu_corner_radius = crate::theme_shape::radius(t.shape.surface);
    v.window_shadow = shadow(t);
    v.popup_shadow = shadow(t);
    v.override_text_color = Some(t.ink);
    v.hyperlink_color = t.accent_ink;
    // Selected text is white: the consent blue is the accent deep enough to carry it at AA.
    v.selection.bg_fill = t.consent_action;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.warn_fg_color = t.warn;
    v.error_fg_color = t.bad;
    let w = &mut v.widgets;
    let states = [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open];
    for (w, (fill, stroke, fg)) in states.into_iter().zip(t.skin().widget_states(t)) {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.corner_radius = crate::theme_shape::radius(t.shape.control);
        w.fg_stroke = Stroke::new(1.0, fg);
        w.expansion = 0.0;
    }
    v
}

/// Makes the text of egui's own buttons and dropdowns in `ui` read on the control fill they have at
/// rest. egui gives one text colour to all their states, so where the theme's own does not read
/// there they keep that fill in every state, and their edge answers the pointer. Call it inside a
/// `ui.scope`.
pub(crate) fn text_on_controls(ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let ink = t.ink_on(t.control);
    if ink == t.ink {
        return;
    }
    let v = ui.visuals_mut();
    v.override_text_color = Some(ink);
    for state in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        (state.bg_fill, state.weak_bg_fill, state.fg_stroke.color) = (t.control, t.control, ink);
    }
}

/// Runs `draw` with every text colour moved until it reads, one kept as picked (Exact colors) too.
/// For a prompt that is answered on what it says: a removal, a consent, a message to acknowledge.
pub(crate) fn with_readable_text<R>(ctx: &egui::Context, draw: impl FnOnce() -> R) -> R {
    let Some(applied) = ctx.data(|data| data.get_temp::<Applied>(applied_id())) else { return draw() };
    let set = |applied: Applied| {
        ctx.data_mut(|data| data.insert_temp(applied_id(), applied));
        ctx.set_visuals_of(egui::Theme::Dark, visuals(&applied.dark));
        ctx.set_visuals_of(egui::Theme::Light, visuals(&applied.light));
    };
    if [applied.dark, applied.light].iter().all(|t| t.kept == crate::theme_map::Kept::NONE) {
        return draw();
    }
    let fit = crate::theme_map::with_readable_text;
    set(Applied { dark: fit(applied.dark), light: fit(applied.light) });
    let drawn = draw();
    set(applied);
    drawn
}

/// Applies both appearances of the ArtCraft palette (egui switches between them with the theme
/// preference).
pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    apply_palette(ctx, choice, Palette::ArtCraft);
}

/// Applies both appearances of the launcher's own `palette`; [`Tokens::get`] reads it from then on.
pub fn apply_palette(ctx: &egui::Context, choice: ThemeChoice, palette: Palette) {
    apply_tokens(ctx, choice, palette, Tokens::of(palette, true), Tokens::of(palette, false));
}

/// Applies both appearances of `look` (the suite theme, [`crate::theme_suite`]).
pub fn apply_look(ctx: &egui::Context, choice: ThemeChoice, look: &crate::theme_suite::Look) {
    apply_tokens(ctx, choice, look.palette, look.dark, look.light);
}

fn apply_tokens(ctx: &egui::Context, choice: ThemeChoice, palette: Palette, dark: Tokens, light: Tokens) {
    set_palette(ctx, palette);
    // Added once: egui keeps one plugin of a kind.
    ctx.add_plugin(crate::text_surface::TextSurface);
    ctx.data_mut(|data| data.insert_temp(applied_id(), Applied { dark, light }));
    let skin = Skin::LAUNCHER;
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&dark));
    ctx.set_visuals_of(egui::Theme::Light, visuals(&light));
    ctx.set_theme(match choice {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
        ThemeChoice::Light => egui::ThemePreference::Light,
    });
    let density = crate::density::Density::get(ctx);
    ctx.all_styles_mut(|style| {
        // The gaps, button padding and control height come from the density.
        crate::density::style_spacing(style, &density);
        // Between a checkbox (or radio button) and its label.
        style.spacing.icon_spacing = 10.0;
        style.spacing.menu_margin = egui::Margin::same(4);
        style.spacing.window_margin = egui::Margin::same(4);
        // Keep egui's default delay so scanning many pin/grip squares does not flash tips.
        style.interaction.tooltip_delay = 0.5;
        style.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, display())),
            (TextStyle::Body, FontId::new(skin.body_size, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(skin.egui_button_size, skin.egui_button_family())),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

// Control heights and box padding follow the Density setting: see `density.rs`. Type and
// control shape: `skin.rs`. Fonts: `theme_faces.rs` and `theme_fonts.rs`.

pub use crate::theme_faces::{bold, display, medium, mono, mono_bold, semibold};
#[cfg(test)]
pub(crate) use crate::theme_fonts::CjkFontOverride;
pub use crate::theme_fonts::{cjk_font, cjk_font_available, cjk_font_loaded, install_fonts};

/// The size of button labels ([`Skin::button_size`]).
pub const BUTTON_SIZE: f32 = 13.0;

// ---- layout ------------------------------------------------------------------------------------
// The app page and the large dialogs (Settings, release notes) share these, so they read as one
// family; the toolbar and the footer use the same steps.

/// Padding inside the app page and the dialogs, round their headers, bodies and footers.
pub const PAD: f32 = 24.0;
/// The gap between the two columns of a page or dialog.
pub const COLUMN_GAP: f32 = 32.0;
/// Below this width the toolbar moves the sort and "Update all" to a second row.
pub const TOOLBAR_COMPACT_BELOW: f32 = 640.0;
/// From this width the large dialogs read in two columns.
pub const DIALOG_COLUMNS_FROM: f32 = 760.0;
/// From this width the app page reads in two columns (its pictures need the room).
pub const PAGE_COLUMNS_FROM: f32 = 900.0;
/// Title sizes, largest first: an app page's name, a large dialog's title, a small prompt's title.
pub const PAGE_TITLE: f32 = 32.0;
pub const SHEET_TITLE: f32 = 26.0;
pub const DIALOG_TITLE: f32 = 22.0;
/// A row of icon links (the footer, Settings): the room round each logo, and the gap between their
/// targets; neighbours' logos sit `2 × ICON_LINK_PAD + ICON_LINK_GAP` apart.
pub const ICON_LINK_PAD: f32 = 6.0;
pub const ICON_LINK_GAP: f32 = 2.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(c: Color32) -> f32 {
        let channel = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (relative_luminance(a), relative_luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Both appearances of every palette, and of every built-in suite theme in both contrasts: each
    /// one is held to the same contrast rules.
    fn every_palette() -> Vec<Tokens> {
        let own = Palette::ALL.into_iter().flat_map(|palette| [Tokens::of(palette, true), Tokens::of(palette, false)]);
        own.chain(crate::theme_suite::tests::every_suite_look()).collect()
    }

    /// Table column headings are text, so they need WCAG AA (4.5:1) on both header surfaces in both appearances.
    #[test]
    fn table_headings_read_at_aa_contrast() {
        for t in every_palette() {
            for (name, surface) in [("table_header", t.table_header), ("context_surface", t.context_surface), ("bg", t.bg), ("surface", t.surface)] {
                let ratio = contrast(t.table_heading(), surface);
                assert!(ratio >= 4.5, "table heading on {name} is {ratio:.2}:1 (dark: {})", t.dark);
            }
        }
    }

    /// Widgets read the palette that was applied, in either appearance, not always ArtCraft.
    #[test]
    fn widgets_draw_with_the_applied_palette() {
        for choice in [ThemeChoice::Dark, ThemeChoice::Light] {
            let ctx = egui::Context::default();
            apply_palette(&ctx, choice, Palette::Legacy);
            let legacy = Tokens::get(&ctx);
            apply_palette(&ctx, choice, Palette::ArtCraft);
            assert_ne!(legacy, Tokens::get(&ctx), "{choice:?}: Legacy draws like ArtCraft");
            assert_eq!(legacy.dark, choice == ThemeChoice::Dark, "Legacy follows the mode");
        }
    }

    /// The details scrollbar has a transparent track, so its handle must contrast with the page.
    #[test]
    fn details_scrollbar_handle_has_non_text_contrast() {
        for t in every_palette() {
            egui::Context::default()
                .run_ui(egui::RawInput::default(), |ui| {
                    crate::sheet::quiet_scroll(ui, &t);
                    let widgets = &ui.visuals().widgets;
                    for state in [&widgets.inactive, &widgets.hovered, &widgets.active] {
                        let ratio = contrast(state.bg_fill, t.surface);
                        assert!(ratio >= 3.0, "details scrollbar is {ratio:.2}:1 (dark: {})", t.dark);
                    }
                })
                .drop_without_applying_deltas();
        }
    }

    /// Selected text draws white on the selection fill.
    #[test]
    fn selected_text_reads_at_aa_contrast() {
        for choice in [ThemeChoice::Dark, ThemeChoice::Light] {
            for palette in Palette::ALL {
                let ctx = egui::Context::default();
                apply_palette(&ctx, choice, palette);
                let ratio = contrast(
                    Color32::WHITE,
                    ctx.style_of(if choice == ThemeChoice::Dark { egui::Theme::Dark } else { egui::Theme::Light }).visuals.selection.bg_fill,
                );
                assert!(ratio >= 4.5, "{palette:?} {choice:?}: selected text is {ratio:.2}:1");
            }
        }
    }

    /// The faint text (version labels, the footer) reads at WCAG AA on the page, in wells and on a
    /// table row under the pointer.
    #[test]
    fn faint_text_reads_at_aa_contrast() {
        for t in every_palette() {
            let page = [("bg", t.bg), ("surface", t.surface), ("table header", t.table_header), ("context", t.context_surface)];
            for (name, surface) in page.into_iter().chain([("sunken", t.sunken), ("row", t.table_row_hover)]) {
                let ratio = contrast(t.faint, surface);
                assert!(ratio >= 4.5, "{:?}: faint on {name} is {ratio:.2}:1 (dark: {})", t.palette, t.dark);
            }
        }
    }

    /// The idle consent action paints a white label on its own blue token.
    #[test]
    fn consent_action_text_reads_at_aa_contrast() {
        for t in every_palette() {
            let ratio = contrast(Color32::WHITE, t.consent_action);
            assert!(ratio >= 4.5, "consent action is {ratio:.2}:1 (dark: {})", t.dark);
        }
    }

    /// The visible boundary of each enabled switch state must distinguish the knob from the track.
    #[test]
    fn enabled_toggle_knob_has_non_text_contrast() {
        for t in every_palette() {
            let dark = t.dark;
            assert!(
                contrast(t.toggle_knob, t.toggle_track_on) >= 3.0,
                "on-state knob {:?} on {:?} (dark: {dark}, bg {:?})",
                t.toggle_knob,
                t.toggle_track_on,
                t.bg
            );
            if dark {
                assert!(contrast(t.toggle_knob, t.toggle_track_off) >= 3.0, "dark off-state knob");
            } else {
                assert!(contrast(t.muted, t.toggle_track_off) >= 3.0, "light off-state outline against track");
                assert!(contrast(t.muted, t.toggle_knob) >= 3.0, "light off-state outline against knob");
            }
        }
    }
}
