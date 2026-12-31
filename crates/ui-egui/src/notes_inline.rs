//! The Markdown inside one line of release notes: `**bold**`, `` `code` ``, `[text](link)` and bare
//! web addresses. Hand-written notes use them, and shown raw they read as stray symbols.
//!
//! Deliberately small, with no Markdown engine: release notes are short, and a new dependency for
//! four marks is not worth its weight. Italics are left alone on purpose: `_` and `*` are common
//! inside names (`snake_case`, `_xHH_`), and the launcher has no italic face to show them in.
//!
//! Invariants:
//! - No text is lost. A mark with no partner (`**` with no closing `**`) stays as plain text.
//! - A link is only clickable when [`safe_web_link`] accepts it; otherwise its text shows alone.

use artcraft_launcher_core::release::safe_web_link;
use egui::{Color32, FontFamily, FontId, RichText, TextFormat, Ui, text::ByteIndex, text::LayoutJob};

use crate::theme::{self, Tokens};

/// What a run of text is.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Kind<'a> {
    Plain,
    Code,
    /// Text that opens this address.
    Link(&'a str),
}

/// One run of a line: its text, whether it is inside `**…**`, and what it is.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct Span<'a> {
    pub(crate) text: &'a str,
    pub(crate) bold: bool,
    pub(crate) kind: Kind<'a>,
}

/// Splits `line` into runs. Every mark is ASCII, so each cut lands on a character boundary.
pub(crate) fn spans(line: &str) -> Vec<Span<'_>> {
    let mut out = Vec::new();
    let (mut bold, mut plain_from, mut at, mut links_possible) = (false, 0, 0, true);
    fn flush<'a>(out: &mut Vec<Span<'a>>, line: &'a str, from: usize, to: usize, bold: bool) {
        if from < to {
            out.push(Span { text: &line[from..to], bold, kind: Kind::Plain });
        }
    }
    while at < line.len() {
        let rest = &line[at..];
        // (what the mark produces, how many bytes it takes)
        let found: Option<(Option<Span<'_>>, usize)> = if rest.starts_with("**") {
            // Opening needs a partner later in the line; closing is the partner.
            (bold || closes_bold(line, at + 2, links_possible)).then_some((None, 2))
        } else {
            atom(line, at, bold, &mut links_possible).map(|(span, len)| (Some(span), len))
        };
        match found {
            Some((span, len)) => {
                flush(&mut out, line, plain_from, at, bold);
                match span {
                    Some(span) => out.push(span),
                    None => bold = !bold,
                }
                at += len;
                plain_from = at;
            }
            None => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    flush(&mut out, line, plain_from, line.len(), bold);
    out
}

/// The code span, link or bare address that starts at `at`, and the bytes it takes.
fn atom<'a>(line: &'a str, at: usize, bold: bool, links_possible: &mut bool) -> Option<(Span<'a>, usize)> {
    let rest = &line[at..];
    if let Some(body) = rest.strip_prefix('`') {
        body.find('`').filter(|end| *end > 0).map(|end| (Span { text: &body[..end], bold, kind: Kind::Code }, end + 2))
    } else if *links_possible && rest.starts_with('[') {
        match scan_link(rest) {
            LinkScan::Match { text, url, len } => Some((Span { text, bold, kind: Kind::Link(url) }, len)),
            LinkScan::NoMatch => None,
            LinkScan::Exhausted => {
                *links_possible = false;
                None
            }
        }
    } else if rest.starts_with("https://") && !line[..at].ends_with(|c: char| c.is_alphanumeric()) {
        let url = bare_url(rest);
        Some((Span { text: url, bold, kind: Kind::Link(url) }, url.len()))
    } else {
        None
    }
}

/// Whether a closing `**` follows from `at`. Code spans and links are stepped over whole, as the
/// scanner takes them, so a `**` inside one is not a partner.
fn closes_bold(line: &str, mut at: usize, mut links_possible: bool) -> bool {
    while at < line.len() {
        if line[at..].starts_with("**") {
            return true;
        }
        at += atom(line, at, false, &mut links_possible).map_or_else(|| line[at..].chars().next().map_or(1, char::len_utf8), |(_, len)| len);
    }
    false
}

enum LinkScan<'a> {
    Match {
        text: &'a str,
        url: &'a str,
        len: usize,
    },
    NoMatch,
    /// Neither `](` nor `)` exists in the remainder of the line, so no later link can close.
    Exhausted,
}

/// `[text](url)` at the start of `rest`: the text, the address and the bytes the whole link takes.
fn scan_link(rest: &str) -> LinkScan<'_> {
    let Some(close) = rest.find("](") else { return LinkScan::Exhausted };
    let Some(after) = rest.get(close + 2..) else { return LinkScan::Exhausted };
    let Some(end) = after.find(')') else { return LinkScan::Exhausted };
    let Some(text) = rest.get(1..close) else { return LinkScan::NoMatch };
    let Some(url) = after.get(..end).map(str::trim) else { return LinkScan::NoMatch };
    if !text.is_empty() && !text.contains('[') && !url.contains(char::is_whitespace) {
        LinkScan::Match { text, url, len: close + 2 + end + 1 }
    } else {
        LinkScan::NoMatch
    }
}

/// The address at the start of `rest`, without the punctuation that ends the sentence around it.
fn bare_url(rest: &str) -> &str {
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '*', '>'])
}

/// What a cached run of text is (links are already validated against [`safe_web_link`]).
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum OwnedKind {
    Plain,
    Code,
    /// Text that opens this validated web address.
    Link(String),
}

/// One cached run of a line: its text, whether it is inside `**…**`, and what it is.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) struct OwnedSpan {
    pub(crate) text: String,
    pub(crate) bold: bool,
    pub(crate) kind: OwnedKind,
}

/// Parses `line` into owned runs suitable for caching across frames.
pub(crate) fn parse_owned(line: &str) -> Vec<OwnedSpan> {
    spans(line)
        .into_iter()
        .map(|span| {
            let kind = match span.kind {
                Kind::Plain => OwnedKind::Plain,
                Kind::Code => OwnedKind::Code,
                Kind::Link(url) if safe_web_link(url) => OwnedKind::Link(url.to_owned()),
                Kind::Link(_) => OwnedKind::Plain,
            };
            OwnedSpan { text: span.text.to_owned(), bold: span.bold, kind }
        })
        .collect()
}

fn append_run(job: &mut LayoutJob, text: &str, format: TextFormat, needs_space: &mut bool) {
    let text = if job.text.is_empty() {
        let trimmed = text.trim_start();
        if trimmed.len() < text.len() {
            *needs_space = true;
        }
        trimmed
    } else {
        text
    };
    if !text.is_empty() {
        job.append(text, 0.0, format);
    }
}

fn flush_run(ui: &mut Ui, job: &mut LayoutJob, needs_space: &mut bool, space_w: f32) {
    let space_before = *needs_space;
    let trimmed_len = job.text.trim_end().len();
    let space_after = trimmed_len < job.text.len();
    if trimmed_len == 0 {
        job.text.clear();
        job.sections.clear();
        *needs_space = space_before || space_after;
        return;
    }
    if space_after {
        job.text.truncate(trimmed_len);
        let limit = ByteIndex(trimmed_len);
        while let Some(last) = job.sections.last_mut() {
            if last.byte_range.start >= limit {
                job.sections.pop();
            } else {
                last.byte_range.end = last.byte_range.end.min(limit);
                break;
            }
        }
    }
    if space_before {
        ui.add_space(space_w);
    }
    ui.add(egui::Label::new(std::mem::take(job)).wrap());
    *needs_space = space_after;
}

/// Draws pre-parsed `spans` in a wrapping row the caller opened (`horizontal_wrapped`, with no gap
/// between items: the runs carry their own spaces). Adjacent plain, bold, and code spans are
/// batched into one [`LayoutJob`] per run between links so text selection and screen readers treat
/// each run as a single label; links stay separate interactive widgets.
pub(crate) fn show_spans(ui: &mut Ui, spans: &[OwnedSpan], color: Color32, size: f32, t: &Tokens) {
    let space_w = ui.fonts_mut(|f| f.glyph_width(&FontId::new(size, FontFamily::Proportional), ' ')).max(2.0);
    let valign = ui.text_valign();
    let mut needs_space = false;
    let mut job = LayoutJob::default();

    for span in spans {
        match &span.kind {
            OwnedKind::Plain => {
                let format = TextFormat {
                    font_id: FontId::new(size, if span.bold { theme::semibold() } else { FontFamily::Proportional }),
                    color: if span.bold { t.ink_strong } else { color },
                    valign,
                    ..Default::default()
                };
                append_run(&mut job, &span.text, format, &mut needs_space);
            }
            OwnedKind::Code => {
                let format = TextFormat { font_id: FontId::new(size, FontFamily::Monospace), color: t.ink, valign, ..Default::default() };
                append_run(&mut job, &span.text, format, &mut needs_space);
            }
            OwnedKind::Link(url) => {
                flush_run(ui, &mut job, &mut needs_space, space_w);
                if needs_space || span.text.starts_with(char::is_whitespace) {
                    ui.add_space(space_w);
                }
                let mut text = RichText::new(&span.text).size(size).color(t.accent_ink);
                if span.bold {
                    text = text.family(theme::semibold());
                }
                ui.hyperlink_to(text, url);
                needs_space = span.text.ends_with(char::is_whitespace);
            }
        }
    }
    flush_run(ui, &mut job, &mut needs_space, space_w);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span<'_> {
        Span { text, bold: false, kind: Kind::Plain }
    }

    #[test]
    fn owned_spans_keep_safe_links_and_downgrade_unsafe_ones_to_plain_text() {
        assert_eq!(
            parse_owned("**Read [docs](https://example.org/docs) and [bad](javascript:alert(1)) `ok`**"),
            vec![
                OwnedSpan { text: "Read ".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: "docs".into(), bold: true, kind: OwnedKind::Link("https://example.org/docs".into()) },
                OwnedSpan { text: " and ".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: "bad".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: ") ".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: "ok".into(), bold: true, kind: OwnedKind::Code },
            ]
        );
    }

    #[test]
    fn marks_become_runs_and_the_text_between_them_stays() {
        assert_eq!(
            spans("**Alpha build.** Run `gh verify` or see [the guide](https://example.org/g)."),
            vec![
                Span { text: "Alpha build.", bold: true, kind: Kind::Plain },
                plain(" Run "),
                Span { text: "gh verify", bold: false, kind: Kind::Code },
                plain(" or see "),
                Span { text: "the guide", bold: false, kind: Kind::Link("https://example.org/g") },
                plain("."),
            ]
        );
    }

    #[test]
    fn a_link_inside_bold_is_both_and_a_bare_address_drops_the_full_stop() {
        let got = spans("**Moving to [UCSLabs](https://github.com/UCSLabs).** Live at https://example.org/demo/.");
        assert_eq!(got[1], Span { text: "UCSLabs", bold: true, kind: Kind::Link("https://github.com/UCSLabs") });
        assert_eq!(got.last(), Some(&plain(".")));
        assert!(got.contains(&Span { text: "https://example.org/demo/", bold: false, kind: Kind::Link("https://example.org/demo/") }));
    }

    #[test]
    fn a_bold_mark_whose_only_partner_is_inside_code_stays_as_text() {
        assert_eq!(spans("**a `b**` c"), vec![plain("**a "), Span { text: "b**", bold: false, kind: Kind::Code }, plain(" c")]);
    }

    #[test]
    fn a_mark_without_its_partner_and_names_with_underscores_are_left_as_text() {
        for line in ["2 ** 8 is 256", "a ` alone", "snake_case and _xHH_ escapes", "[not a link] (really)", "[a](x [b](y", "héllo ✓ wörld"] {
            let joined: String = spans(line).iter().map(|s| s.text).collect();
            assert_eq!(joined, line);
            assert!(spans(line).iter().all(|s| s.kind == Kind::Plain && !s.bold), "{line}");
        }
    }

    #[test]
    fn show_spans_batches_text_runs_between_links() {
        use egui_kittest::kittest::Queryable as _;

        let parsed = parse_owned("**Alpha** `beta` [site](https://example.org) gamma");
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                theme::install_fonts(ctx, None);
            })
            .with_size(egui::vec2(600.0, 120.0))
            .build_ui(move |ui| {
                let t = Tokens::get(ui.ctx());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    show_spans(ui, &parsed, t.ink, 14.0, &t);
                });
            });
        harness.run();
        assert_eq!(harness.query_all_by_role(egui::accesskit::Role::Label).count(), 2);
        harness.get_by_role_and_label(egui::accesskit::Role::Label, "Alpha beta");
        harness.get_by_role_and_label(egui::accesskit::Role::Link, "site");
        harness.get_by_role_and_label(egui::accesskit::Role::Label, "gamma");
    }
}
