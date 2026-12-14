//! The desktop UI font stack: the palette's faces (`theme_faces`), egui's default fallbacks, optional CJK/Georgian
//! system face, and `craft_ui`'s on-demand loader (`SystemCandidates`) for Indic and all other
//! scripts.
//!
//! Every family's chain keeps the order the launcher always had: its own face, egui's
//! `Ubuntu-Light` and `egui-icons` (Cyrillic, Greek, Vietnamese and symbols our faces lack),
//! `NotoEmoji-Regular`, `emoji-icon-font`, then the CJK/Georgian face. A character no face has is
//! loaded from the system on demand.

use std::sync::Arc;

use craft_ui::fonts::{
    Family, FontRef, I18nScripts, OnDemandFonts, Stack, SystemCandidates, SystemFonts, UiFonts, deflated_default_definitions, emoji_icon_font,
    han_for_locale, noto_emoji,
};

use crate::i18n::Lang;
use crate::theme::Palette;
use crate::theme_faces::{FAMILIES, Fam, faces, weight};

/// Script registry for `UiFonts`.
static SCRIPTS: I18nScripts = I18nScripts;

fn font_ref(fam: Fam) -> FontRef {
    match fam {
        Fam::Proportional => FontRef::proportional(),
        Fam::Monospace => FontRef::monospace(),
        Fam::Named(name) => FontRef::named(name),
    }
}

/// The families that start with one of the palette's own faces, egui's monospace aside.
fn app_families() -> Vec<FontRef> {
    FAMILIES.into_iter().map(font_ref).collect()
}

/// Every family the launcher draws with.
fn all_families() -> Vec<FontRef> {
    let mut families = app_families();
    families.push(FontRef::monospace());
    families
}

/// Builds the launcher's `UiFonts` configuration for `palette` on desktop (on-demand
/// `SystemCandidates` loading is installed separately by [`install`]).
pub(crate) fn ui_fonts(palette: Palette, scale: f32, ui_language: &str) -> UiFonts<'static> {
    let mut fonts = UiFonts::new(&SCRIPTS);
    for face in faces(palette) {
        let families: Vec<FontRef> = face.families.iter().copied().map(font_ref).collect();
        fonts = fonts.app_face(face.name, face.data(palette, scale), &families);
    }
    fonts = fonts.family(Family::monospace());
    for fam in FAMILIES {
        if let (Fam::Named(name), Some(w)) = (fam, weight(palette, fam)) {
            fonts = fonts.family(Family::named(name).weight(w));
        }
    }
    if faces(palette).iter().any(|face| face.families.contains(&Fam::Monospace)) {
        // A monospace led by our face loses egui's: Hack and Ubuntu-Light follow it, as they lead
        // the monospace family that has none of ours.
        let mono = [FontRef::monospace()];
        fonts = fonts.egui_face("Hack", &mono).egui_face("Ubuntu-Light", &mono).egui_face("egui-icons", &mono);
    }
    let families = app_families();
    // egui's faces go right behind the app's face, ahead of the emoji faces and the CJK face
    // that `stack` adds, as they did before the on-demand loader.
    fonts.egui_face("Ubuntu-Light", &families).egui_face("egui-icons", &families).ui_language(ui_language).system_fonts(SystemFonts::Off)
}

/// The desktop font stack: `ui_fonts`, the text-size `scale` on egui's own faces, and then the
/// `emoji-icon-font` and the CJK/Georgian face of `cjk` at the end of every chain.
fn stack(palette: Palette, scale: f32, cjk: Option<Lang>) -> Stack {
    let ui_lang = cjk.map_or("en", Lang::code);
    let mut stack = ui_fonts(palette, scale, ui_lang).stack();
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
pub(crate) fn install(ctx: &egui::Context, palette: Palette, scale: f32, cjk: Option<Lang>) {
    stack(palette, scale, cjk).install(ctx);
    let ui_lang = cjk.map_or("en", Lang::code);
    OnDemandFonts::new(Arc::new(SystemCandidates), han_for_locale(ui_lang, None)).install(ctx);
}

#[cfg(test)]
mod tests {
    use craft_ui::fonts::{FontCandidates, FontRef, SystemCandidates};
    use egui::{FontFamily, FontId};

    use super::{app_families, stack};
    use crate::i18n::Lang;
    use crate::theme::CjkFontOverride;
    use crate::theme::Palette;

    fn position(chain: &[String], name: &str) -> usize {
        chain.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} missing from {chain:?}"))
    }

    /// Every family keeps the launcher's fallback order: egui's faces, then the monochrome emoji,
    /// then `emoji-icon-font`, then the CJK face last.
    #[test]
    fn fallback_order_puts_egui_faces_before_emoji_icons_and_cjk() {
        let _cjk = CjkFontOverride::available(Lang::JA);
        for (palette, scale) in Palette::ALL.into_iter().flat_map(|palette| [(palette, 1.0), (palette, 1.25)]) {
            let stack = stack(palette, scale, Some(Lang::JA));
            for family in app_families() {
                let chain = stack.chain(&family);
                let order = ["Ubuntu-Light", "egui-icons", "NotoEmoji-Regular", "emoji-icon-font", "CJK"].map(|name| position(chain, name));
                assert!(order.windows(2).all(|w| w[0] < w[1]), "{palette:?} {family:?} at {scale}: {chain:?}");
                assert!(position(chain, "Ubuntu-Light") > 0, "the palette's face leads {family:?}: {chain:?}");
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
