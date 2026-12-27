//! The specimen: the sample as one line in a family's preview font, cut with an ellipsis.
//!
//! Invariant: every character shows. A preview font often lacks some of the sample: a subset holds
//! only the characters it was made for, and many fonts have no glyphs for the typed script. Each
//! grapheme cluster (a letter with its marks) is drawn in the preview font only when that font has
//! all of it, else in the UI font, where the on-demand system faces also arrive. What a font has is
//! asked anew each time, so the line follows both as they change.

use egui::epaint::text::FontsView;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Color32, FontFamily, FontId, Label, Response, Ui, WidgetInfo};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use unicode_segmentation::UnicodeSegmentation as _;

/// What a cut line ends in.
pub(super) const ELLIPSIS: char = '…';

/// `text` with each letter and its marks as one character where Unicode has one (NFC).
pub(super) fn composed(text: &str) -> std::borrow::Cow<'_, str> {
    const { ComposingNormalizerBorrowed::new_nfc() }.normalize(text)
}

/// Part of the line drawn in one font.
struct Run {
    /// Drawn in the preview font, else in the UI font.
    preview: bool,
    text: String,
}

/// The two fonts of a line, at the specimen's size.
struct Pen {
    preview: FontId,
    ui: FontId,
    color: Color32,
}

/// Whether `c` draws nothing by itself, so a font without it lacks nothing: controls, the soft
/// hyphen, the grapheme joiner and the variation selectors. egui counts the other invisible
/// characters as present in every font.
fn draws_nothing(c: char) -> bool {
    c.is_control() || matches!(c, '\u{ad}' | '\u{34f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

impl Pen {
    /// Splits `sample` into runs by the font that has each cluster: as typed, composed or
    /// decomposed, which are the same text to a reader.
    fn runs(&self, fonts: &mut FontsView<'_>, sample: &str) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        for cluster in sample.graphemes(true) {
            let nfc = composed(cluster);
            let nfd = const { DecomposingNormalizerBorrowed::new_nfd() }.normalize(cluster);
            let forms = [cluster, &*nfc, &*nfd];
            let mut form_in = |font: &FontId| forms.into_iter().find(|form| form.chars().all(|c| draws_nothing(c) || fonts.has_glyph(font, c)));
            let (preview, text) = match form_in(&self.preview) {
                Some(form) => (true, form),
                None => (false, form_in(&self.ui).unwrap_or(&nfc)),
            };
            match runs.last_mut() {
                Some(run) if run.preview == preview => run.text.push_str(text),
                _ => runs.push(Run { preview, text: text.to_owned() }),
            }
        }
        runs
    }

    /// `runs` as one line of any width, on one baseline.
    fn job(&self, fonts: &mut FontsView<'_>, runs: &[Run]) -> LayoutJob {
        let mut preview = TextFormat::simple(self.preview.clone(), self.color);
        let mut ui = TextFormat::simple(self.ui.clone(), self.color);
        if runs.iter().any(|run| run.preview) && runs.iter().any(|run| !run.preview) {
            // egui lines sections up by the edges of their rows, not by their baselines. It centres
            // a section in a line height set by hand, so twice the missing ascent moves it down to
            // the lower baseline.
            let mut metrics = |font: &FontId| {
                let galley = fonts.layout_job(LayoutJob::simple_singleline("x".to_owned(), font.clone(), self.color));
                galley.rows.first().and_then(|row| row.glyphs.first()).map_or((0.0, 0.0), |glyph| (glyph.font_ascent, glyph.font_height))
            };
            let both = [metrics(&self.preview), metrics(&self.ui)];
            let baseline = both[0].0.max(both[1].0);
            for (format, (ascent, height)) in [&mut preview, &mut ui].into_iter().zip(both) {
                format.valign = Align::TOP;
                format.line_height = Some(height + 2.0 * (baseline - ascent));
            }
        }
        let mut job = LayoutJob { break_on_newline: false, ..LayoutJob::default() };
        for run in runs {
            job.append(&run.text, 0.0, if run.preview { preview.clone() } else { ui.clone() });
        }
        job
    }

    /// `sample` as one line at most `width` wide.
    fn line(&self, fonts: &mut FontsView<'_>, sample: &str, width: f32) -> LayoutJob {
        let mut runs = self.runs(fonts, sample);
        let mut job = self.job(fonts, &runs);
        job.wrap = TextWrapping::truncate_at_width(width);
        // egui draws the ellipsis in the font of the text before it, blank where that has none.
        if fonts.has_glyph(&self.preview, ELLIPSIS) || !fonts.layout_job(job.clone()).elided {
            return job;
        }
        let ellipsis = Run { preview: false, text: ELLIPSIS.to_string() };
        let alone = self.job(fonts, std::slice::from_ref(&ellipsis));
        let ellipsis_width = fonts.layout_job(alone).size().x;
        // One point spare: rounding must not cut the ellipsis itself.
        job.wrap.max_width = (width - ellipsis_width - 1.0).max(0.0);
        job.wrap.overflow_character = None;
        let room = job.wrap.max_width;
        let kept = fonts.layout_job(job.clone());
        // A row has one glyph for each character, in either direction, and at least one glyph
        // however narrow it is.
        let fitting = kept.rows.first().filter(|row| row.rect().width() <= room).map_or(0, |row| row.glyphs.len());
        let mut left = 0;
        let mut chars = 0;
        for (start, cluster) in job.text.grapheme_indices(true) {
            chars += cluster.chars().count();
            if chars > fitting {
                break;
            }
            left = start + cluster.len();
        }
        runs.retain_mut(|run| {
            let kept = run.text.get(..left).unwrap_or(&run.text).to_owned();
            left -= kept.len();
            run.text = kept;
            !run.text.is_empty()
        });
        runs.push(ellipsis);
        let mut cut = self.job(fonts, &runs);
        cut.wrap = TextWrapping { overflow_character: None, ..TextWrapping::truncate_at_width(width) };
        cut
    }
}

/// Draws `sample` in `preview` at `size` points, as one line in the width `ui` has left.
pub(super) fn show(ui: &mut Ui, sample: &str, preview: FontFamily, size: u16, color: Color32) -> Response {
    let size = f32::from(size);
    let pen = Pen { preview: FontId::new(size, preview), ui: FontId::proportional(size), color };
    let width = ui.available_width();
    let job = ui.fonts_mut(|fonts| pen.line(fonts, sample, width));
    let response = ui.add(Label::new(job));
    // The line may hold a cut or composed sample: a screen reader gets the sample as typed.
    response.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Label, ui.is_enabled(), sample));
    response.on_hover_text(sample)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The line of `sample` in `preview`, laid out `width` wide: each character, whether it is
    /// drawn in the preview font, and whether anything shows for it.
    pub(in super::super) fn drawn(ctx: &egui::Context, sample: &str, preview: &FontFamily, width: f32) -> Vec<(char, bool, bool)> {
        let pen = Pen { preview: FontId::new(28.0, preview.clone()), ui: FontId::proportional(28.0), color: Color32::WHITE };
        ctx.fonts_mut(|fonts| {
            let job = pen.line(fonts, sample, width);
            let families: Vec<bool> = job
                .sections
                .iter()
                .flat_map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].chars().map(|_| s.format.font_id == pen.preview))
                .collect();
            let galley = fonts.layout_job(job);
            assert_eq!(galley.rows.len(), 1);
            assert!(galley.size().x <= width, "the line is {} wide in {width}", galley.size().x);
            let last = families.last().copied().unwrap_or(false);
            let glyphs = &galley.rows[0].glyphs;
            glyphs
                .iter()
                .zip(families.into_iter().chain(std::iter::repeat(last)))
                .map(|(g, preview)| (g.chr, preview, g.uv_rect.size.x > 0.0))
                .collect()
        })
    }

    /// A context whose UI font has Latin with accents and Cyrillic, and a `preview` family with
    /// printable ASCII only.
    fn ascii_preview() -> (egui::Context, FontFamily) {
        let ctx = egui::Context::default();
        let family = FontFamily::Name("ascii".into());
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("ascii".into(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../../../../docs/preview-fonts/dmsans.ttf"))));
        fonts.families.insert(family.clone(), vec!["ascii".into()]);
        ctx.set_fonts(fonts);
        ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
        (ctx, family)
    }

    #[test]
    fn a_character_the_preview_font_lacks_shows_in_the_ui_font() {
        let (ctx, preview) = ascii_preview();
        // An accent, another script, and an accent typed after its letter, which takes the letter along.
        for (sample, elsewhere) in [("vôtre", "ô"), ("a Привет b", "Привет"), ("co\u{302}te", "oô\u{302}"), ("Hello", "")] {
            let line = drawn(&ctx, sample, &preview, 2000.0);
            for (c, in_preview, shows) in &line {
                // An accent after its letter is part of the letter's glyph.
                assert!(*shows || c.is_whitespace() || *c == '\u{302}', "{sample}: {c:?} is blank");
                assert_eq!(*in_preview, !elsewhere.contains(*c), "{sample}: {c:?} is in the wrong font");
            }
        }
    }

    #[test]
    fn a_cut_line_shows_its_ellipsis_whether_or_not_the_preview_font_has_one() {
        let (ctx, ascii) = ascii_preview();
        for preview in [ascii, FontFamily::Proportional] {
            for (sample, width) in [("Make every pixel yours", 90.0), ("Привет, привет, привет", 90.0), ("Make every pixel yours", 35.0)]
            {
                let line = drawn(&ctx, sample, &preview, width);
                assert!(line.len() > 1 || width < 40.0, "{sample} in {width}: nothing but {line:?}");
                assert!(matches!(line.last(), Some((ELLIPSIS, _, true))), "{sample} in {width} ends in {:?}", line.last());
            }
            let whole = drawn(&ctx, "Make", &preview, 2000.0);
            assert_eq!(whole.iter().map(|(c, ..)| c).collect::<String>(), "Make", "a line that fits was cut");
        }
    }

    #[test]
    fn both_fonts_of_a_line_share_its_baseline() {
        let (ctx, preview) = ascii_preview();
        let pen = Pen { preview: FontId::new(60.0, preview), ui: FontId::proportional(60.0), color: Color32::WHITE };
        let baselines: Vec<f32> = ctx.fonts_mut(|fonts| {
            let job = pen.line(fonts, "aПa", 2000.0);
            fonts.layout_job(job).rows[0].glyphs.iter().map(|g| g.pos.y).collect()
        });
        assert!(baselines.iter().all(|y| (y - baselines[0]).abs() <= 1.0), "{baselines:?}");
    }
}
