//! Installs the launcher's fonts: the bundled faces ([`crate::theme_faces`]), egui's fallbacks and
//! the system's CJK face. Desktop builds the stack with [`crate::ui_fonts`]; the web build with
//! [`font_definitions`].

use std::sync::Arc;

use egui::FontData;
#[cfg(any(target_arch = "wasm32", test))]
use egui::{FontDefinitions, FontFamily};

use crate::i18n::Lang;

/// Installs the launcher's UI fonts: the bundled faces, then egui's Latin and symbol fallbacks
/// and the monochrome emoji faces. On desktop
/// (`crate::ui_fonts`) the CJK face follows them, and a system font for any other script is loaded
/// when text needs it; the web build has no system fonts (`font_definitions`).
/// `cjk`: the CJK language to draw, whose system font is added behind everything else, or `None`
/// for a language that needs no CJK font.
pub fn install_fonts(ctx: &egui::Context, cjk: Option<Lang>) {
    let pct = ctx.data(|d| d.get_temp::<u16>(egui::Id::unique("launcher-text-size"))).unwrap_or(100);
    let scale = f32::from(pct) / 100.0;
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::ui_fonts::install(ctx, scale, cjk);
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(fonts_installed_id(), pass));
    }
    #[cfg(target_arch = "wasm32")]
    ctx.set_fonts(font_definitions(scale, cjk));
}

/// The pass the app last replaced its font set. Preview eviction must wait until the next
/// pass so it does not overwrite the new set with its copy of the old one.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fonts_installed_on(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp(fonts_installed_id()))
}

#[cfg(not(target_arch = "wasm32"))]
fn fonts_installed_id() -> egui::Id {
    egui::Id::unique("launcher-fonts-installed-pass")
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
fn font_definitions(scale: f32, cjk: Option<Lang>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if (scale - 1.0).abs() > f32::EPSILON {
        for font in fonts.font_data.values_mut() {
            Arc::make_mut(font).tweak.scale *= scale;
        }
    }
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for face in crate::theme_faces::faces() {
        fonts.font_data.insert(face.name.to_owned(), Arc::new(face.data(scale)));
        for fam in face.families {
            let family = fam.family();
            // egui's monospace keeps its own fallbacks (Hack first) behind our face.
            let rest = if family == FontFamily::Monospace { fonts.families.get(&family).cloned().unwrap_or_default() } else { fallback.clone() };
            let mut stack = vec![face.name.to_owned()];
            stack.extend(rest);
            fonts.families.insert(family, stack);
        }
    }
    // Inter is already registered for Classic cards. Append it only where it is absent,
    // behind egui's Latin, symbol and emoji faces, before any optional CJK face.
    let latin = crate::theme_faces::latin_fallback();
    for stack in fonts.families.values_mut() {
        if !stack.iter().any(|name| name == latin.name) {
            stack.push(latin.name.to_owned());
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

    /// The web build's bundled font set (`font_definitions`) is deliberate and bounded: the four
    /// Figtree weights, the Classic card's four faces, egui's Latin fallbacks, its small monochrome icon face and the two attributed
    /// monochrome emoji faces. The desktop stack (`ui_fonts`) has the same faces and adds system
    /// fonts on demand; its order is tested in `ui_fonts::tests`.
    #[test]
    fn production_fonts_are_latin_plus_attributed_monochrome_fallbacks() {
        let fonts = font_definitions(1.0, None);
        let own = crate::theme_faces::faces();
        for expected in own.iter().map(|face| face.name) {
            assert!(fonts.font_data.contains_key(expected), "missing bundled face {expected}: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
        }
        for fallback in ["Ubuntu-Light", "Hack", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font"] {
            assert!(fonts.font_data.contains_key(fallback), "missing egui fallback {fallback}");
        }
        assert_eq!(fonts.font_data.len(), own.len() + 5, "unexpected extra faces: {:?}", fonts.font_data.keys().collect::<Vec<_>>());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace, medium(), semibold(), bold(), display(), mono(), mono_bold()] {
            let stack = fonts.families.get(&family).unwrap_or_else(|| panic!("family {family:?} missing"));
            assert!(
                stack.ends_with(&["emoji-icon-font".to_owned(), "Inter".to_owned()]),
                "{family:?} must keep the bundled emoji fallback before Inter, without system fonts: {stack:?}"
            );
        }
    }

    /// A language name must render before it is selected. Both the desktop and web stacks
    /// cover Vietnamese in every family using the already bundled Inter face, without tofu.
    #[test]
    fn bundled_stacks_cover_vietnamese_picker_and_catalog() {
        use egui::FontId;
        let text: String = include_str!("i18n/vi.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split('\t').nth(2))
            .flat_map(str::chars)
            .chain("Tiếng Việt".chars())
            .filter(|c| (0x80..0x2000).contains(&u32::from(*c)))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert!(text.contains('ệ') && text.contains('Ứ'), "include the observed missing glyphs");
        let bundled = font_definitions(1.0, None);
        let families: Vec<_> = bundled.families.keys().cloned().collect();
        for (family, chain) in &bundled.families {
            assert_eq!(chain.iter().filter(|name| name.as_str() == "Inter").count(), 1, "{family:?}: {chain:?}");
        }
        for web in [true, false] {
            let ctx = egui::Context::default();
            if web {
                ctx.set_fonts(bundled.clone());
            } else {
                install_fonts(&ctx, None);
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
            output.textures_delta.clear();
            for family in &families {
                ctx.fonts_mut(|fonts| {
                    assert!(fonts.has_glyphs(&FontId::new(14.0, family.clone()), &text), "{family:?}, web={web}: missing Vietnamese glyphs");
                });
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
        let fonts = font_definitions(1.0, None);
        assert_eq!(
            fonts.font_data.len(),
            crate::theme_faces::faces().len() + 5,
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
