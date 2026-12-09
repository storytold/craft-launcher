//! The desktop UI font stack: Figtree weights, egui's default fallbacks, optional CJK/Georgian
//! system face, and `craft_ui`'s on-demand loader (`SystemCandidates`) for Indic and all other
//! scripts.
//!
//! Every family's chain keeps the order the launcher always had: its Figtree face, egui's
//! `Ubuntu-Light` and `egui-icons` (Cyrillic, Greek, Vietnamese and symbols Figtree lacks),
//! `NotoEmoji-Regular`, `emoji-icon-font`, then the CJK/Georgian face. A character no face has is
//! loaded from the system on demand.

use std::sync::Arc;

use craft_ui::fonts::{
    Family, FontRef, I18nScripts, OnDemandFonts, SEMIBOLD, Stack, SystemCandidates, SystemFonts, UiFonts, deflated_default_definitions,
    emoji_icon_font, han_for_locale, noto_emoji,
};
use egui::epaint::text::VariationCoords;
use egui::{FontData, FontTweak};

use crate::i18n::Lang;

const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");

/// Script registry for `UiFonts`.
static SCRIPTS: I18nScripts = I18nScripts;

/// The families that start with a Figtree face.
fn figtree_families() -> [FontRef; 4] {
    [FontRef::proportional(), FontRef::named("medium"), FontRef::named(SEMIBOLD), FontRef::named("bold")]
}

/// Every family the launcher draws with.
fn all_families() -> [FontRef; 5] {
    let [proportional, medium, semibold, bold] = figtree_families();
    [proportional, medium, semibold, bold, FontRef::monospace()]
}

fn figtree_face(weight: f32, scale: f32) -> FontData {
    let coords = VariationCoords::new([(*b"wght", weight)]);
    FontData::from_static(FIGTREE).tweak(FontTweak { coords, scale, ..Default::default() })
}

/// Builds the launcher's `UiFonts` configuration on desktop (on-demand `SystemCandidates`
/// loading is installed separately by [`install`]).
pub(crate) fn ui_fonts(scale: f32, ui_language: &str) -> UiFonts<'static> {
    UiFonts::new(&SCRIPTS)
        .app_face("Figtree", figtree_face(400.0, scale), &[FontRef::proportional()])
        .app_face("Figtree-Medium", figtree_face(500.0, scale), &[FontRef::named("medium")])
        .app_face("Figtree-SemiBold", figtree_face(600.0, scale), &[FontRef::named(SEMIBOLD)])
        .app_face("Figtree-Bold", figtree_face(700.0, scale), &[FontRef::named("bold")])
        .family(Family::monospace())
        .family(Family::named(SEMIBOLD).weight(600))
        // egui's faces go right behind the app's face, ahead of the emoji faces and the CJK face
        // that `stack` adds, as they did before the on-demand loader.
        .egui_face("Ubuntu-Light", &figtree_families())
        .egui_face("egui-icons", &figtree_families())
        .ui_language(ui_language)
        .system_fonts(SystemFonts::Off)
}

/// The desktop font stack: `ui_fonts`, the text-size `scale` on egui's own faces, and then the
/// `emoji-icon-font` and the CJK/Georgian face of `cjk` at the end of every chain.
fn stack(scale: f32, cjk: Option<Lang>) -> Stack {
    let ui_lang = cjk.map_or("en", Lang::code);
    let mut stack = ui_fonts(scale, ui_lang).stack();
    if (scale - 1.0).abs() > f32::EPSILON {
        let defaults = deflated_default_definitions();
        for name in ["Ubuntu-Light", "Hack", "egui-icons", "NotoEmoji-Regular"] {
            if let Some(face) = defaults.font_data.get(name) {
                let mut scaled = (**face).clone();
                scaled.tweak.scale *= scale;
                stack.replace(name, scaled);
            }
        }
    }
    // The monochrome emoji faces, in the order egui asks them, after the faces above.
    for (name, face) in [("NotoEmoji-Regular", noto_emoji()), ("emoji-icon-font", emoji_icon_font())] {
        if let Some(mut face) = face {
            face.tweak.scale *= scale;
            for family in &all_families() {
                stack.insert(family, usize::MAX, name, face.clone());
            }
        }
    }
    if let Some(lang) = cjk
        && let Some(cjk_data) = crate::theme::cjk_font(lang)
    {
        let mut face = (*cjk_data).clone();
        face.tweak.scale *= scale;
        for family in &all_families() {
            stack.insert(family, usize::MAX, "CJK", face.clone());
        }
    }
    stack
}

/// Installs the desktop font stack on `ctx`, keeping `cjk` when a CJK/Georgian language is active
/// and registering `SystemCandidates` on demand for all other scripts.
pub(crate) fn install(ctx: &egui::Context, scale: f32, cjk: Option<Lang>) {
    stack(scale, cjk).install(ctx);
    let ui_lang = cjk.map_or("en", Lang::code);
    OnDemandFonts::new(Arc::new(SystemCandidates), han_for_locale(ui_lang, None)).install(ctx);
}

#[cfg(test)]
mod tests {
    use craft_ui::fonts::{FontCandidates, FontRef, SystemCandidates};
    use egui::{FontFamily, FontId};

    use super::{figtree_families, stack};
    use crate::i18n::Lang;
    use crate::theme::CjkFontOverride;

    fn position(chain: &[String], name: &str) -> usize {
        chain.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} missing from {chain:?}"))
    }

    /// Every family keeps the launcher's fallback order: egui's faces, then the monochrome emoji,
    /// then `emoji-icon-font`, then the CJK face last.
    #[test]
    fn fallback_order_puts_egui_faces_before_emoji_icons_and_cjk() {
        let _cjk = CjkFontOverride::available(Lang::JA);
        for scale in [1.0, 1.25] {
            let stack = stack(scale, Some(Lang::JA));
            for family in figtree_families() {
                let chain = stack.chain(&family);
                let order = ["Ubuntu-Light", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font", "CJK"].map(|name| position(chain, name));
                assert!(order.windows(2).all(|w| w[0] < w[1]), "{family:?} at {scale}: {chain:?}");
                assert!(position(chain, "Ubuntu-Light") > 0, "the Figtree face leads {family:?}: {chain:?}");
            }
            let mono = stack.chain(&FontRef::monospace());
            assert!(position(mono, "Hack") < position(mono, "Ubuntu-Light"), "{mono:?}");
            assert!(position(mono, "NotoEmoji-Regular") < position(mono, "emoji-icon-font"), "{mono:?}");
            assert_eq!(mono.last().map(String::as_str), Some("CJK"), "{mono:?}");
        }
    }

    const HINDI: &str = "नमस्ते दुनिया";

    /// When the host has a Devanagari system font, `SystemCandidates` + `OnDemandFonts` loads it
    /// on demand so Hindi text renders without missing-glyph boxes.
    #[test]
    fn hindi_text_covers_devanagari_glyphs_via_system_candidates() {
        if SystemCandidates.files("Deva", None).is_empty() {
            eprintln!("skipped: no Devanagari system font installed on this host");
            return;
        }
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        // Pass 1: initial stack installs; Pass 2: shapes with Hindi trigger OnDemandFonts;
        // Pass 3: newly registered Devanagari face is active in egui's font atlas.
        for _ in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.label(HINDI);
            });
            output.textures_delta.clear();
        }
        ctx.fonts_mut(|fonts| {
            assert!(
                fonts.has_glyphs(&FontId::new(14.0, FontFamily::Proportional), HINDI),
                "Proportional family must cover Hindi text `{HINDI}` without boxes"
            );
        });
    }
}
