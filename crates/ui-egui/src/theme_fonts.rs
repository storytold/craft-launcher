//! Installs the launcher's fonts: the bundled faces of the current palette
//! ([`crate::theme_faces`]), egui's fallbacks and the system's CJK face. Desktop builds the stack
//! with [`crate::ui_fonts`]; the web build with [`font_definitions`].

use std::sync::Arc;

use egui::FontData;
#[cfg(any(target_arch = "wasm32", test))]
use egui::{FontDefinitions, FontFamily};

use crate::i18n::Lang;
#[cfg(any(target_arch = "wasm32", test))]
use crate::theme::Palette;

/// Installs the launcher's UI fonts in the palette [`crate::theme::set_palette`] last stored:
/// its faces, then egui's Latin and symbol fallbacks and the monochrome emoji faces. On desktop
/// (`crate::ui_fonts`) the CJK face follows them, and a system font for any other script is loaded
/// when text needs it; the web build has no system fonts (`font_definitions`).
/// `cjk`: the CJK language to draw, whose system font is added behind everything else, or `None`
/// for a language that needs no CJK font.
pub fn install_fonts(ctx: &egui::Context, cjk: Option<Lang>) {
    let pct = ctx.data(|d| d.get_temp::<u16>(egui::Id::unique("launcher-text-size"))).unwrap_or(100);
    let scale = f32::from(pct) / 100.0;
    let palette = crate::theme::palette(ctx);
    #[cfg(not(target_arch = "wasm32"))]
    crate::ui_fonts::install(ctx, palette, scale, cjk);
    #[cfg(target_arch = "wasm32")]
    ctx.set_fonts(font_definitions(palette, scale, cjk));
}

/// The font stack used by the web build and font-stack tests (the desktop build uses
/// [`crate::ui_fonts::install`] instead).
///
/// It starts from egui's `default_fonts` and enables `monochrome_emoji_fonts` at the workspace
/// level, so arbitrary release-note, feed and alert text keeps the monochrome emoji coverage 0.36
/// provided on every target, web included. The fixed gear and refresh controls stay painter-drawn
/// [`crate::widgets::Glyph`]s rather than font glyphs. Neither a CJK face nor a system-font
/// provider is bundled.
#[cfg(any(target_arch = "wasm32", test))]
fn font_definitions(palette: Palette, scale: f32, cjk: Option<Lang>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if (scale - 1.0).abs() > f32::EPSILON {
        for font in fonts.font_data.values_mut() {
            Arc::make_mut(font).tweak.scale *= scale;
        }
    }
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for face in crate::theme_faces::faces(palette) {
        fonts.font_data.insert(face.name.to_owned(), Arc::new(face.data(palette, scale)));
        for fam in face.families {
            let family = fam.family();
            // egui's monospace keeps its own fallbacks (Hack first) behind our face.
            let rest = if family == FontFamily::Monospace { fonts.families.get(&family).cloned().unwrap_or_default() } else { fallback.clone() };
            let mut stack = vec![face.name.to_owned()];
            stack.extend(rest);
            fonts.families.insert(family, stack);
        }
    }
    // The CJK face, behind everything else, from the system: only when asked for, as the font is
    // large.
    if let Some(lang) = cjk
        && let Some(font) = cjk_font(lang)
    {
        let mut font = (*font).clone();
        font.tweak.scale *= scale;
        fonts.font_data.insert("CJK".to_owned(), Arc::new(font));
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
    use crate::theme::{bold, display, medium, mono, mono_bold, semibold};

    /// The web build's bundled font set (`font_definitions`) is deliberate and bounded: the
    /// palette's own faces (four Figtree weights, or Legacy's Inter, Archivo and Geist Mono), egui's
    /// Latin fallbacks, its small monochrome icon face and the two attributed monochrome emoji faces. The desktop stack (`ui_fonts`) has the same faces and adds system fonts
    /// on demand; its order is tested in `ui_fonts::tests`.
    #[test]
    fn production_fonts_are_latin_plus_attributed_monochrome_fallbacks() {
        for palette in Palette::ALL {
            let fonts = font_definitions(palette, 1.0, None);
            let own = crate::theme_faces::faces(palette);
            for expected in own.iter().map(|face| face.name) {
                assert!(fonts.font_data.contains_key(expected), "missing bundled face {expected}: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
            }
            for fallback in ["Ubuntu-Light", "Hack", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font"] {
                assert!(fonts.font_data.contains_key(fallback), "missing egui fallback {fallback}");
            }
            assert_eq!(fonts.font_data.len(), own.len() + 5, "unexpected extra faces: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace, medium(), semibold(), bold(), display(), mono(), mono_bold()]
            {
                let stack = fonts.families.get(&family).unwrap_or_else(|| panic!("family {family:?} missing"));
                assert_eq!(
                    stack.last().map(String::as_str),
                    Some("emoji-icon-font"),
                    "{family:?} must end at the bundled monochrome emoji fallback, without system fonts: {stack:?}"
                );
            }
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
        for palette in Palette::ALL {
            let fonts = font_definitions(palette, 1.0, None);
            assert_eq!(
                fonts.font_data.len(),
                crate::theme_faces::faces(palette).len() + 5,
                "the coverage test is only meaningful for the bundled stack: {:?}",
                fonts.font_data.keys().collect::<Vec<_>>()
            );
            let ctx = egui::Context::default();
            crate::theme::set_palette(&ctx, palette);
            install_fonts(&ctx, None);
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
            output.textures_delta.clear();
            for family in [FontFamily::Proportional, FontFamily::Monospace, medium(), semibold(), bold(), display(), mono(), mono_bold()] {
                ctx.fonts_mut(|fonts| {
                    assert!(
                        fonts.has_glyphs(&FontId::new(14.0, family.clone()), DYNAMIC_TEXT),
                        "{palette:?} {family:?} lacks a glyph in the representative dynamic notes/feed fixture"
                    );
                });
            }
        }
    }
}
