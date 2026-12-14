//! Launcher colours, Figtree typography and square controls.

use std::sync::Arc;

#[cfg(any(target_arch = "wasm32", test))]
use egui::epaint::text::VariationCoords;
use egui::{Color32, CornerRadius, FontData, FontFamily, FontId, Stroke, TextStyle, Visuals};
#[cfg(any(target_arch = "wasm32", test))]
use egui::{FontDefinitions, FontTweak};
use serde::{Deserialize, Serialize};

use crate::i18n::Lang;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Follow the system's light or dark setting.
    #[default]
    System,
    Dark,
    Light,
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

/// Colour tokens for one appearance: the launcher design system palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub dark: bool,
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
            dark,
            bg: appearance_color(dark, 0x0d0e11, 0xf5f6f8),
            sunken: appearance_color(dark, 0x161920, 0xf7f8fa),
            ink: appearance_color(dark, 0xf2f3f5, 0x1a1d24),
            ink_strong: appearance_color(dark, 0xf2f3f5, 0x1a1d24),
            muted: appearance_color(dark, 0xa0a3ac, 0x5b5f69),
            faint: appearance_color(dark, 0x6e7380, 0x7b818e),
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
        }
    }

    pub fn get(ctx: &egui::Context) -> Self {
        if ctx.theme() == egui::Theme::Dark { Self::DARK } else { Self::LIGHT }
    }

    pub fn hairline(&self) -> Stroke {
        Stroke::new(1.0, self.line)
    }

    /// An app's text colour (`--app-ink`): readable on this appearance's background.
    pub fn app_ink(&self, app: &artcraft_launcher_core::CraftApp) -> Color32 {
        rgb(if self.dark { app.ink_dark } else { app.ink_light })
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
/// scrim fades with the modal. Tinted, not black: the canvas hue in dark, slate in light.
pub fn scrim(t: &Tokens, amount: f32) -> Color32 {
    let (rgb, alpha) = if t.dark { ([7, 8, 11], 0.72) } else { ([18, 22, 31], 0.42) };
    tint(self::rgb(rgb), alpha * amount.clamp(0.0, 1.0))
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
    v.window_stroke = Stroke::new(1.0, t.line_strong);
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    v.window_shadow = shadow(t);
    v.popup_shadow = shadow(t);
    v.override_text_color = Some(t.ink);
    v.hyperlink_color = t.accent_ink;
    v.selection.bg_fill = t.accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.warn_fg_color = t.warn;
    v.error_fg_color = t.bad;
    for (w, fill, stroke, fg) in [
        (&mut v.widgets.noninteractive, t.bg, t.line, t.muted),
        (&mut v.widgets.inactive, t.control, t.line_strong, t.ink),
        (&mut v.widgets.hovered, t.hover, t.hover_border, t.ink_strong),
        (&mut v.widgets.active, t.pressed, t.accent, t.ink_strong),
        (&mut v.widgets.open, t.selected, t.line_strong, t.ink_strong),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.corner_radius = CornerRadius::ZERO;
        w.fg_stroke = Stroke::new(1.0, fg);
        w.expansion = 0.0;
    }
    v
}

/// Applies both appearances (egui switches between them with the theme preference).
pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&Tokens::DARK));
    ctx.set_visuals_of(egui::Theme::Light, visuals(&Tokens::LIGHT));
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
            (TextStyle::Body, FontId::new(BODY_SIZE, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, semibold())),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

// Control heights and box padding follow the Density setting: see `density.rs`.

/// Uppercase table and metadata labels.
pub const HUD_SIZE: f32 = 11.0;
pub const HUD_SPACING: f32 = 0.6;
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

/// Figtree 500.
pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

/// Figtree 600.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Figtree 700, for emphasis inside body prose.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Bold display text.
pub fn display() -> FontFamily {
    bold()
}

/// Label and badge weight.
pub fn mono() -> FontFamily {
    semibold()
}

/// Emphasized label weight.
pub fn mono_bold() -> FontFamily {
    bold()
}

/// Installs the launcher's UI fonts: Figtree, then egui's Latin and symbol fallbacks and the
/// monochrome emoji faces. On desktop (`crate::ui_fonts`) the CJK face follows them, and a system
/// font for any other script is loaded when text needs it; the web build has no system fonts
/// (`font_definitions`).
/// `cjk`: the CJK language to draw, whose system font is added behind everything else, or `None`
/// for a language that needs no CJK font.
pub fn install_fonts(ctx: &egui::Context, cjk: Option<Lang>) {
    let pct = ctx.data(|d| d.get_temp::<u16>(egui::Id::unique("launcher-text-size"))).unwrap_or(100);
    let scale = f32::from(pct) / 100.0;
    #[cfg(not(target_arch = "wasm32"))]
    crate::ui_fonts::install(ctx, scale, cjk);
    #[cfg(target_arch = "wasm32")]
    {
        let mut definitions = font_definitions(cjk);
        if pct != 100 {
            for font in definitions.font_data.values_mut() {
                Arc::make_mut(font).tweak.scale *= scale;
            }
        }
        ctx.set_fonts(definitions);
    }
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(fonts_installed_id(), pass));
}

/// The pass the launcher's fonts were last installed on. A new set only reaches the context on
/// the next pass, so whoever edits the fonts on that same pass would undo it (`font_grid`, which
/// only the desktop build has).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fonts_installed_on(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp(fonts_installed_id()))
}

fn fonts_installed_id() -> egui::Id {
    egui::Id::unique("launcher-fonts-installed-pass")
}

/// The size of body text. Settings reads its scale back from this (`settings_dialog::scaled`).
pub(crate) const BODY_SIZE: f32 = 13.0;

/// The font stack used by the web build and font-stack tests (the desktop build uses
/// [`crate::ui_fonts::install`] instead).
///
/// It starts from egui's `default_fonts` and enables `monochrome_emoji_fonts` at the workspace
/// level, so arbitrary release-note, feed and alert text keeps the monochrome emoji coverage 0.36
/// provided on every target, web included. The fixed gear and refresh controls stay painter-drawn
/// [`crate::widgets::Glyph`]s rather than font glyphs. Neither a CJK face nor a system-font
/// provider is bundled.
#[cfg(any(target_arch = "wasm32", test))]
fn font_definitions(cjk: Option<Lang>) -> FontDefinitions {
    const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (name, weight, family) in [
        ("Figtree", 400.0, FontFamily::Proportional),
        ("Figtree-Medium", 500.0, medium()),
        ("Figtree-SemiBold", 600.0, semibold()),
        ("Figtree-Bold", 700.0, bold()),
    ] {
        let coords = VariationCoords::new([(*b"wght", weight)]);
        let face = FontData::from_static(FIGTREE).tweak(FontTweak { coords, ..Default::default() });
        fonts.font_data.insert(name.to_owned(), Arc::new(face));
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    }
    // The CJK face, behind everything else, from the system: only when asked for, as the font is
    // large.
    if let Some(lang) = cjk
        && let Some(font) = cjk_font(lang)
    {
        fonts.font_data.insert("CJK".to_owned(), font);
        for stack in fonts.families.values_mut() {
            stack.push("CJK".to_owned());
        }
    }
    fonts
}

/// The system's font for a CJK language, read once per language (tens of MB). Desktop only: the
/// web build has none, so CJK text can't be drawn there.
pub fn cjk_font(lang: Lang) -> Option<Arc<FontData>> {
    #[cfg(test)]
    {
        let overridden = CJK_FONT_OVERRIDE.with(|slot| slot.borrow().as_ref().and_then(|overrides| overrides.get(lang.code()).cloned()));
        if let Some(font) = overridden {
            return font;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        CJK_FONTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(lang.code()).or_insert_with(|| load_cjk(lang)).clone()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = lang;
        None
    }
}

/// Loads the system font for the CJK language `lang`: the face for its script, or `None` where the
/// system has none. Nothing falls back to another script's face — a face for a different script
/// leaves its characters as tofu — so a language without its font stays in English, like any other.
#[cfg(not(target_arch = "wasm32"))]
fn load_cjk(lang: Lang) -> Option<Arc<FontData>> {
    crate::cjk_font::load(lang.script()?).map(Arc::new)
}

/// The system fonts looked for so far, by language code.
#[cfg(not(target_arch = "wasm32"))]
static CJK_FONTS: std::sync::Mutex<std::collections::BTreeMap<&str, Option<Arc<FontData>>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(test)]
type CjkFontOverrides = std::collections::BTreeMap<&'static str, Option<Arc<FontData>>>;

// Test-only per-thread answer for cjk_font, scoped by CjkFontOverride.
#[cfg(test)]
thread_local! {
    static CJK_FONT_OVERRIDE: std::cell::RefCell<Option<CjkFontOverrides>> =
        const { std::cell::RefCell::new(None) };
}

/// Scopes a test-only answer for [`cjk_font`], restoring the previous answer on drop.
#[cfg(test)]
pub(crate) struct CjkFontOverride {
    previous: Option<CjkFontOverrides>,
}

#[cfg(test)]
impl CjkFontOverride {
    /// The system has a face for `lang`: a real bundled face with no CJK glyphs stands in, so a
    /// test can prove the font gate installed a face without faking CJK coverage or depending on
    /// the machine.
    pub(crate) fn available(lang: Lang) -> Self {
        const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Variable.ttf");
        Self::install(lang, Some(Arc::new(FontData::from_static(INTER))))
    }

    /// The system has no face for `lang`.
    pub(crate) fn unavailable(lang: Lang) -> Self {
        Self::install(lang, None)
    }

    fn install(lang: Lang, font: Option<Arc<FontData>>) -> Self {
        let mut overrides = std::collections::BTreeMap::new();
        overrides.insert(lang.code(), font);
        let previous = CJK_FONT_OVERRIDE.with(|slot| slot.borrow_mut().replace(overrides));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for CjkFontOverride {
    fn drop(&mut self) {
        CJK_FONT_OVERRIDE.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

/// Has the system font for `lang` already been loaded? Never loads it.
pub fn cjk_font_loaded(lang: Lang) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        CJK_FONTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(lang.code()).is_some_and(Option::is_some)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = lang;
        false
    }
}

/// Can the CJK language `lang` be drawn? Loads the system font on the first call ([`cjk_font`]).
pub fn cjk_font_available(lang: Lang) -> bool {
    cjk_font(lang).is_some()
}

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

    /// Table column headings are text, so they need WCAG AA (4.5:1) on both header surfaces in both appearances.
    #[test]
    fn table_headings_read_at_aa_contrast() {
        for t in [Tokens::DARK, Tokens::LIGHT] {
            for (name, surface) in [("table_header", t.table_header), ("context_surface", t.context_surface), ("bg", t.bg), ("surface", t.surface)] {
                let ratio = contrast(t.table_heading(), surface);
                assert!(ratio >= 4.5, "table heading on {name} is {ratio:.2}:1 (dark: {})", t.dark);
            }
        }
    }

    /// The details scrollbar has a transparent track, so its handle must contrast with the page.
    #[test]
    fn details_scrollbar_handle_has_non_text_contrast() {
        for t in [Tokens::DARK, Tokens::LIGHT] {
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

    /// The idle consent action paints a white label on its own blue token.
    #[test]
    fn consent_action_text_reads_at_aa_contrast() {
        for t in [Tokens::DARK, Tokens::LIGHT] {
            let ratio = contrast(Color32::WHITE, t.consent_action);
            assert!(ratio >= 4.5, "consent action is {ratio:.2}:1 (dark: {})", t.dark);
        }
    }

    /// The visible boundary of each enabled switch state must distinguish the knob from the track.
    #[test]
    fn enabled_toggle_knob_has_non_text_contrast() {
        for dark in [false, true] {
            // Exercise the palette factory for each appearance, not just the precomputed constants.
            let t = Tokens::for_appearance(dark);
            assert_eq!(t.dark, dark);
            assert!(contrast(t.toggle_knob, t.toggle_track_on) >= 3.0, "on-state knob");
            if dark {
                assert!(contrast(t.toggle_knob, t.toggle_track_off) >= 3.0, "dark off-state knob");
            } else {
                assert!(contrast(t.muted, t.toggle_track_off) >= 3.0, "light off-state outline against track");
                assert!(contrast(t.muted, t.toggle_knob) >= 3.0, "light off-state outline against knob");
            }
        }
    }

    /// The web build's bundled font set (`font_definitions`) is deliberate and bounded: four Figtree
    /// weights, egui's Latin fallbacks, its small monochrome icon face and the two attributed
    /// monochrome emoji faces. The desktop stack (`ui_fonts`) has the same faces and adds system fonts
    /// on demand; its order is tested in `ui_fonts::tests`.
    #[test]
    fn production_fonts_are_latin_plus_attributed_monochrome_fallbacks() {
        let fonts = font_definitions(None);
        for expected in ["Figtree", "Figtree-Medium", "Figtree-SemiBold", "Figtree-Bold"] {
            assert!(fonts.font_data.contains_key(expected), "missing bundled face {expected}: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
        }
        for fallback in ["Ubuntu-Light", "Hack", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font"] {
            assert!(fonts.font_data.contains_key(fallback), "missing egui fallback {fallback}");
        }
        assert_eq!(fonts.font_data.len(), 9, "unexpected extra faces: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace, medium(), semibold(), bold(), display(), mono(), mono_bold()] {
            let stack = fonts.families.get(&family).unwrap_or_else(|| panic!("family {family:?} missing"));
            assert_eq!(
                stack.last().map(String::as_str),
                Some("emoji-icon-font"),
                "{family:?} must end at the bundled monochrome emoji fallback, without system fonts: {stack:?}"
            );
        }
    }

    /// Arbitrary network text must not depend on a system font: release notes, feed notices and
    /// alerts can contain emoji. This is a strict fixture over representative dynamic text, not
    /// just the fixed controls (whose gear/refresh glyphs are painter-drawn). It also pins the
    /// bundled font-data upper bound of the web stack (`font_definitions`), so a stray system face
    /// cannot make coverage pass. `install_fonts` runs the desktop stack here, which has the same
    /// bundled faces.
    #[test]
    fn bundled_font_stack_covers_representative_dynamic_release_and_feed_text() {
        use egui::{FontFamily, FontId};
        const DYNAMIC_TEXT: &str = concat!(
            "What's Changed: Faster exports 🚀 and fewer bugs 🐛 — New templates 🎨, ",
            "warnings ⚠ and a celebration 🎉 — ArtCraft news: ✨ ✅ ❌ 💡 🔒"
        );
        let fonts = font_definitions(None);
        assert_eq!(
            fonts.font_data.len(),
            9,
            "the coverage test is only meaningful for the bundled stack: {:?}",
            fonts.font_data.keys().collect::<Vec<_>>()
        );
        let ctx = egui::Context::default();
        install_fonts(&ctx, None);
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        for family in [FontFamily::Proportional, FontFamily::Monospace, medium(), semibold(), bold(), display(), mono(), mono_bold()] {
            ctx.fonts_mut(|fonts| {
                assert!(
                    fonts.has_glyphs(&FontId::new(14.0, family.clone()), DYNAMIC_TEXT),
                    "{family:?} lacks a glyph in the representative dynamic notes/feed fixture"
                );
            });
        }
    }
}
