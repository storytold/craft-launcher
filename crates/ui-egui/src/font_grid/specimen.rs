//! The specimen: the sample as one line in a family's preview font, cut with an ellipsis.
//!
//! Invariant: every character shows. A preview font often lacks some of the sample: a subset holds
//! only the characters it was made for, and many fonts have no glyphs for the typed script. Each
//! grapheme cluster (a letter with its marks) is drawn in the preview font only when that font has
//! all of it, else in the UI font, where the on-demand system faces also arrive.
//!
//! Invariant: a cut line ends in a visible ellipsis. A letter's width depends on what follows it
//! (kerning, Arabic joining), so what fits is found by laying out the cut text with its ellipsis.
//!
//! The work for a line depends on its width, not on the length of the sample: reading stops soon
//! after the line is full. A finished line is kept while its card is drawn, and made again when the
//! fonts, the sample, the size, the colour, the language or the width change.

use std::sync::Arc;

use egui::cache::FramePublisher;
use egui::epaint::text::{FontCacheRevision, FontsView, TextDirection};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Color32, FontFamily, FontId, Id, Label, Response, Ui, WidgetInfo};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use unicode_segmentation::UnicodeSegmentation as _;

/// What a cut line ends in.
pub(super) const ELLIPSIS: char = '…';

/// `text` with each letter and its marks as one character where Unicode has one (NFC).
pub(super) fn composed(text: &str) -> std::borrow::Cow<'_, str> {
    const { ComposingNormalizerBorrowed::new_nfc() }.normalize(text)
}

/// The most bytes of a sample that are read, which bounds the work for a line. Text that takes little
/// or no room for its bytes, such as letters with many accents each or thousands of joiners, can
/// reach it before the line is full.
const REACH: usize = 4096;

/// The start of `sample` that a line can show: all of it up to [`REACH`], else what comes before the
/// grapheme cluster at the limit, which may have lost some of its marks. A single cluster longer
/// than the limit is cut between two characters.
pub(super) fn reachable(sample: &str) -> &str {
    let start = &sample[..sample.floor_char_boundary(REACH)];
    if start.len() == sample.len() {
        return sample;
    }
    let last = start.graphemes(true).next_back().map_or(0, str::len);
    if last < start.len() { &start[..start.len() - last] } else { start }
}

/// How far past the line's width the sample is read, in ems. The letters after a cut can make the
/// text before it narrower, and a sample that fits must not be cut.
const SLACK: f32 = 8.0;

/// The start of a sample, each cluster in the form and the font it is drawn in.
#[derive(Default)]
struct Clusters {
    text: String,
    /// Where each cluster ends in `text`, and whether it is drawn in the preview font, else in the
    /// UI font.
    ends: Vec<(usize, bool)>,
}

/// How the two fonts of a line are drawn, the preview font first.
struct Formats {
    /// In a line of one font.
    alone: [TextFormat; 2],
    /// In a line of both, on one baseline.
    together: [TextFormat; 2],
}

/// The two fonts of a line, at the specimen's size.
#[derive(Clone, PartialEq)]
struct Pen {
    preview: FontId,
    ui: FontId,
    color: Color32,
    /// The language of the text around the line, which can change the shapes of letters.
    language: Option<String>,
}

/// Whether `c` draws nothing by itself, so a font without it lacks nothing: controls, the soft
/// hyphen, the grapheme joiner and the variation selectors. egui counts the other invisible
/// characters as present in every font.
fn draws_nothing(c: char) -> bool {
    c.is_control() || matches!(c, '\u{ad}' | '\u{34f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

impl Pen {
    /// Adds `cluster` to `clusters` in the font that has it: as typed, composed or decomposed,
    /// which are the same text to a reader.
    fn read(&self, fonts: &mut FontsView<'_>, cluster: &str, clusters: &mut Clusters) {
        #[cfg(test)]
        tests::READ.with(|read| read.set(read.get() + 1));
        let nfc = composed(cluster);
        let nfd = const { DecomposingNormalizerBorrowed::new_nfd() }.normalize(cluster);
        let forms = [cluster, &*nfc, &*nfd];
        let mut form_in = |font: &FontId| forms.into_iter().find(|form| form.chars().all(|c| draws_nothing(c) || fonts.has_glyph(font, c)));
        let (preview, text) = match form_in(&self.preview) {
            Some(form) => (true, form),
            None => (false, form_in(&self.ui).unwrap_or(&nfc)),
        };
        clusters.text.push_str(text);
        clusters.ends.push((clusters.text.len(), preview));
    }

    fn formats(&self, fonts: &mut FontsView<'_>) -> Formats {
        let both = [&self.preview, &self.ui];
        let alone = both.map(|font| TextFormat::simple(font.clone(), self.color));
        // egui lines sections up by the edges of their rows, not by their baselines. It centres
        // a section in a line height set by hand, so twice the missing ascent moves it down to
        // the lower baseline.
        let metrics = both.map(|font| {
            let galley = fonts.layout_job(LayoutJob::simple_singleline("x".to_owned(), font.clone(), self.color));
            galley.rows.first().and_then(|row| row.glyphs.first()).map_or((0.0, 0.0), |glyph| (glyph.font_ascent, glyph.font_height))
        });
        let baseline = metrics[0].0.max(metrics[1].0);
        let mut together = alone.clone();
        for (format, (ascent, height)) in together.iter_mut().zip(metrics) {
            format.valign = Align::TOP;
            format.line_height = Some(height + 2.0 * (baseline - ascent));
        }
        Formats { alone, together }
    }

    /// The first `count` of `clusters` as one line cut at `width`, then the ellipsis in the preview
    /// font (`Some(true)`) or the UI font (`Some(false)`), if any.
    fn job(&self, formats: &Formats, clusters: &Clusters, count: usize, ellipsis: Option<bool>, width: f32) -> LayoutJob {
        let ends = &clusters.ends[..count];
        let mut fonts = ends.iter().map(|(_, preview)| *preview).chain(ellipsis);
        let first = fonts.next();
        let formats = if fonts.all(|font| Some(font) == first) { &formats.alone } else { &formats.together };
        let mut job = LayoutJob {
            break_on_newline: false,
            language: self.language.clone(),
            wrap: TextWrapping { overflow_character: None, ..TextWrapping::truncate_at_width(width) },
            ..LayoutJob::default()
        };
        let mut start = 0;
        for run in ends.chunk_by(|a, b| a.1 == b.1) {
            let Some(&(end, preview)) = run.last() else { continue };
            job.append(&clusters.text[start..end], 0.0, formats[usize::from(!preview)].clone());
            start = end;
        }
        if let Some(preview) = ellipsis {
            job.append(ELLIPSIS.encode_utf8(&mut [0; 4]), 0.0, formats[usize::from(!preview)].clone());
        }
        job
    }

    /// `sample` as one line at most `width` wide.
    fn line(&self, fonts: &mut FontsView<'_>, sample: &str, width: f32) -> LayoutJob {
        let formats = self.formats(fonts);
        let mut clusters = Clusters::default();
        let reach = reachable(sample);
        let mut rest = reach.graphemes(true);
        // Most lines are full after one step: few scripts average less than a third of an em.
        let mut step = ((width / self.ui.size + SLACK) as usize).saturating_mul(3).max(1);
        let ended = loop {
            let before = clusters.ends.len();
            for cluster in rest.by_ref().take(step) {
                self.read(fonts, cluster, &mut clusters);
            }
            if clusters.ends.len() - before < step {
                break reach.len() == sample.len();
            }
            if fonts.layout_job(self.job(&formats, &clusters, clusters.ends.len(), None, width + SLACK * self.ui.size)).elided {
                break false;
            }
            step = clusters.ends.len();
        };
        let all = clusters.ends.len();
        let whole = self.job(&formats, &clusters, all, None, width);
        if ended && !fonts.layout_job(whole.clone()).elided {
            return whole;
        }

        // egui draws its own ellipsis in the font of the text before it, blank where that has none.
        let ellipsis = Some(fonts.has_glyph(&self.preview, ELLIPSIS));
        // The first guess: what fits of the uncut text in the room the ellipsis leaves. A row has
        // one glyph for each character, in either direction.
        let ellipsis_width = fonts.layout_job(self.job(&formats, &clusters, 0, ellipsis, f32::INFINITY)).size().x;
        let row = fonts.layout_job(self.job(&formats, &clusters, all, None, (width - ellipsis_width).max(0.0)));
        // The direction of a text can depend on letters that are cut off.
        let direction = match row.rows.first() {
            Some(row) if row.rtl_paragraph => TextDirection::RightToLeft,
            _ => TextDirection::Auto,
        };
        let fitting = row.rows.first().map_or(0, |row| row.glyphs.len());
        let (mut start, mut chars) = (0, 0);
        let fits = |(end, _): &&(usize, bool)| {
            chars += clusters.text[start..*end].chars().count();
            start = *end;
            chars <= fitting
        };
        let guess = clusters.ends.iter().take_while(fits).count();

        let cut = |count: usize| LayoutJob { direction, ..self.job(&formats, &clusters, count, ellipsis, width) };
        // The ellipsis alone shows in any width. From the guess, step back until the cut text fits,
        // further each time, then close in on a longer one that does. The cut can be a few characters
        // early, since a shorter text is not always narrower.
        let (mut kept, mut line) = (0, cut(0));
        let (mut over, mut count, mut back) = (guess + 1, guess, 1);
        while count > kept {
            let job = cut(count);
            if fonts.layout_job(job.clone()).elided {
                over = count;
            } else {
                (kept, line) = (count, job);
            }
            count = if kept == 0 && back < over { over - back } else { kept.midpoint(over) };
            back *= 2;
        }
        line
    }
}

/// A finished line and what it was made of.
struct Drawn {
    pen: Pen,
    /// The [`reachable`] part of the sample, and whether that is all of it.
    sample: String,
    whole: bool,
    width: f32,
    pixels_per_point: f32,
    fonts: FontCacheRevision,
    job: Arc<LayoutJob>,
}

/// The line of `sample` for the specimen of `ui`: the one drawn last pass if nothing it is made of
/// has changed since.
fn line(ui: &Ui, pen: Pen, sample: &str) -> Arc<LayoutJob> {
    type Lines = FramePublisher<Id, Arc<Drawn>>;
    let (width, pixels_per_point) = (ui.available_width(), ui.pixels_per_point());
    let reach = reachable(sample);
    let whole = reach.len() == sample.len();
    let fonts = ui.fonts_mut(|fonts| fonts.cache_revision_and_mark_used());
    let last = ui.memory_mut(|memory| memory.caches.cache::<Lines>().get(&ui.scope_id()).cloned()).filter(|last| {
        last.pen == pen
            && last.sample == reach
            && last.whole == whole
            && last.width == width
            && last.pixels_per_point == pixels_per_point
            && last.fonts == fonts
    });
    let drawn = last.unwrap_or_else(|| {
        let job = Arc::new(ui.fonts_mut(|fonts| pen.line(fonts, sample, width)));
        Arc::new(Drawn { pen, sample: reach.to_owned(), whole, width, pixels_per_point, fonts, job })
    });
    let job = Arc::clone(&drawn.job);
    ui.memory_mut(|memory| memory.caches.cache::<Lines>().set(ui.scope_id(), drawn));
    job
}

/// Draws `sample` in `preview` at `size` points, as one line in the width `ui` has left. `ui` holds
/// this specimen only: its id tells the specimens apart.
pub(super) fn show(ui: &mut Ui, sample: &str, preview: FontFamily, size: u16, color: Color32) -> Response {
    let size = f32::from(size);
    let pen = Pen { preview: FontId::new(size, preview), ui: FontId::proportional(size), color, language: ui.language() };
    let job = line(ui, pen, sample);
    let response = ui.add(Label::new(job));
    // The line may hold a cut or composed sample: the tooltip and a screen reader get it as typed,
    // up to the first [`REACH`] bytes.
    let sample = reachable(sample);
    response.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Label, ui.is_enabled(), sample));
    response.on_hover_text(sample)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// The clusters read on this thread, which is the work a new line takes.
        pub(super) static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The clusters `work` reads.
    fn read(work: impl FnOnce()) -> usize {
        let before = READ.get();
        work();
        READ.get() - before
    }

    /// The line of `sample` in `preview`, laid out `width` wide: each character, whether it is
    /// drawn in the preview font, and whether anything shows for it.
    pub(in super::super) fn drawn(ctx: &egui::Context, sample: &str, preview: &FontFamily, width: f32) -> Vec<(char, bool, bool)> {
        let pen = Pen { preview: FontId::new(28.0, preview.clone()), ui: FontId::proportional(28.0), color: Color32::WHITE, language: None };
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
    fn the_ellipsis_shows_in_every_width_when_letters_grow_at_the_cut() {
        let (ctx, ascii) = ascii_preview();
        // At the cut an A or a Т loses the kerning to the letter after it, as an Arabic letter takes
        // its wider final form.
        for sample in ["AVAVAVAVAVAV", "ПТ.ТА.ТА.ТА.ТА"] {
            for preview in [&ascii, &FontFamily::Proportional] {
                for step in 0..630 {
                    let width = 35.0 + 0.5 * step as f32;
                    let line = drawn(&ctx, sample, preview, width);
                    let whole = line.iter().map(|(c, ..)| *c).eq(sample.chars());
                    let ends_in_ellipsis = matches!(line.last(), Some((ELLIPSIS, _, true)));
                    assert!(whole || ends_in_ellipsis, "{sample} in {width} is {line:?}");
                }
            }
        }
    }

    #[test]
    fn a_line_takes_no_more_work_for_a_longer_sample_and_none_while_nothing_changes() {
        let (ctx, ascii) = ascii_preview();
        let draw = |sample: &str, preview: &FontFamily, size: u16, width: f32, color: Color32| {
            let mut text = String::new();
            let work = read(|| {
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.set_max_width(width);
                    show(ui, sample, preview.clone(), size, color);
                });
                for shape in &output.shapes {
                    if let egui::Shape::Text(shape) = &shape.shape {
                        text.push_str(&shape.galley.job.text);
                    }
                }
                output.drop_without_applying_deltas();
            });
            (work, text)
        };
        for preview in [&ascii, &FontFamily::Proportional] {
            // Left to right, right to left, both, marks on one letter, and text that takes no room.
            for part in ["Make every pixel yours ", "שלום עולם ", "one שתיים ", "\u{301}", "\u{200d}"] {
                let (long, longer) = (part.repeat(5000), part.repeat(50_000));
                let (work, _) = draw(&long, preview, 28, 300.0, Color32::WHITE);
                assert_eq!(draw(&long, preview, 28, 300.0, Color32::WHITE).0, 0, "{part:?} is read again though nothing changed");
                // The two start the same: without another line between them the first would be kept.
                draw("", preview, 28, 300.0, Color32::WHITE);
                let (more, text) = draw(&longer, preview, 28, 300.0, Color32::WHITE);
                assert_eq!(more, work, "{part:?}: {work} clusters read, {more} for the longer sample");
                assert!(text.len() <= REACH + ELLIPSIS.len_utf8() && text.ends_with(ELLIPSIS), "{part:?} is drawn as {text:?}");
            }
        }

        // Each thing a line is made of, changed on its own.
        let (sample, other) = ("Make every pixel yours", "Привет");
        let white = Color32::WHITE;
        draw(sample, &ascii, 28, 200.0, white);
        for (what, sample, preview, size, width, color) in [
            ("sample", other, &ascii, 28, 200.0, white),
            ("font", other, &FontFamily::Proportional, 28, 200.0, white),
            ("size", other, &FontFamily::Proportional, 40, 200.0, white),
            ("width", other, &FontFamily::Proportional, 40, 90.0, white),
            ("color", other, &FontFamily::Proportional, 40, 90.0, Color32::RED),
        ] {
            assert_ne!(draw(sample, preview, size, width, color).0, 0, "the line is not made again for a new {what}");
            assert_eq!(draw(sample, preview, size, width, color).0, 0, "{what}");
        }
        ctx.set_fonts(egui::FontDefinitions::default());
        assert_ne!(draw(other, &FontFamily::Proportional, 40, 90.0, Color32::RED).0, 0, "the line is not made again for new fonts");
    }

    #[test]
    fn a_long_sample_is_not_cut_between_a_letter_and_its_accent() {
        let before = "x".repeat(REACH - 1);
        assert_eq!(reachable(&format!("{before}e\u{301} and more")), before);
        // One letter with more accents than are read still shows.
        let accents = format!("e{}", "\u{301}".repeat(REACH));
        assert!(!reachable(&accents).is_empty() && reachable(&accents).len() <= REACH);
    }

    #[test]
    fn both_fonts_of_a_line_share_its_baseline() {
        let (ctx, preview) = ascii_preview();
        let pen = Pen { preview: FontId::new(60.0, preview), ui: FontId::proportional(60.0), color: Color32::WHITE, language: None };
        let baselines: Vec<f32> = ctx.fonts_mut(|fonts| {
            let job = pen.line(fonts, "aПa", 2000.0);
            fonts.layout_job(job).rows[0].glyphs.iter().map(|g| g.pos.y).collect()
        });
        assert!(baselines.iter().all(|y| (y - baselines[0]).abs() <= 1.0), "{baselines:?}");
    }
}
