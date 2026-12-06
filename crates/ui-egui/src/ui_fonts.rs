//! The desktop UI font stack: Figtree weights, egui's default fallbacks, optional CJK/Georgian
//! system face, and `craft_ui`'s on-demand loader (`SystemCandidates`) for Indic and all other
//! scripts.

use std::sync::Arc;

use craft_ui::fonts::{
    Emoji, Family, FontRef, I18nScripts, OnDemandFonts, SEMIBOLD, SystemCandidates, SystemFonts, UiFonts, deflated_default_definitions,
    emoji_icon_font, han_for_locale, noto_emoji,
};
use egui::epaint::text::VariationCoords;
use egui::{FontData, FontTweak};

use crate::i18n::Lang;

const FIGTREE: &[u8] = include_bytes!("../../../assets/fonts/Figtree-Variable.ttf");

/// Script registry for `UiFonts`.
static SCRIPTS: I18nScripts = I18nScripts;

fn figtree_face(weight: f32, scale: f32) -> FontData {
    let coords = VariationCoords::new([(*b"wght", weight)]);
    FontData::from_static(FIGTREE).tweak(FontTweak { coords, scale, ..Default::default() })
}

/// Builds the launcher's `UiFonts` configuration on desktop, with `SystemCandidates` for
/// on-demand script coverage (Devanagari/Hindi, other Indic scripts, etc.).
pub(crate) fn ui_fonts(scale: f32, ui_language: &str) -> UiFonts<'static> {
    let mut emoji = Emoji::default();
    if let Some(mut mono) = noto_emoji() {
        mono.tweak.scale *= scale;
        emoji.monochrome = Some(mono);
    }
    UiFonts::new(&SCRIPTS)
        .app_face("Figtree", figtree_face(400.0, scale), &[FontRef::proportional()])
        .app_face("Figtree-Medium", figtree_face(500.0, scale), &[FontRef::named("medium")])
        .app_face("Figtree-SemiBold", figtree_face(600.0, scale), &[FontRef::named(SEMIBOLD)])
        .app_face("Figtree-Bold", figtree_face(700.0, scale), &[FontRef::named("bold")])
        .family(Family::monospace())
        .family(Family::named(SEMIBOLD).weight(600))
        .emoji(emoji)
        .ui_language(ui_language)
        .system_fonts(SystemFonts::Off)
        .on_demand(Arc::new(SystemCandidates))
}

/// Installs the desktop font stack on `ctx`, keeping `cjk` when a CJK/Georgian language is active
/// and registering `SystemCandidates` on demand for all other scripts.
pub(crate) fn install(ctx: &egui::Context, scale: f32, cjk: Option<Lang>) {
    let ui_lang = cjk.map_or("en", Lang::code);
    let all_families = [FontRef::proportional(), FontRef::named("medium"), FontRef::named(SEMIBOLD), FontRef::named("bold"), FontRef::monospace()];
    let mut stack = ui_fonts(scale, ui_lang).stack();
    if (scale - 1.0).abs() > f32::EPSILON {
        let defaults = deflated_default_definitions();
        for name in ["Ubuntu-Light", "Hack", "egui-icons"] {
            if let Some(face) = defaults.font_data.get(name) {
                let mut scaled = (**face).clone();
                scaled.tweak.scale *= scale;
                stack.replace(name, scaled);
            }
        }
    }
    if let Some(mut icon_font) = emoji_icon_font() {
        icon_font.tweak.scale *= scale;
        for family in &all_families {
            stack.insert(family, usize::MAX, "emoji-icon-font", icon_font.clone());
        }
    }
    if let Some(lang) = cjk
        && let Some(cjk_data) = crate::theme::cjk_font(lang)
    {
        let mut face = (*cjk_data).clone();
        face.tweak.scale *= scale;
        for family in &all_families {
            stack.insert(family, usize::MAX, "CJK", face.clone());
        }
    }
    stack.install(ctx);
    OnDemandFonts::new(Arc::new(SystemCandidates), han_for_locale(ui_lang, None)).install(ctx);
}

#[cfg(test)]
mod tests {
    use craft_ui::fonts::{FontCandidates, SystemCandidates};
    use egui::{FontFamily, FontId};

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
