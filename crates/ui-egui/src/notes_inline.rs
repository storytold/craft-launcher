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

use crate::controls::Controls as _;
use artcraft_launcher_core::release::safe_web_link;
use egui::{Color32, RichText, Ui};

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
    let (mut bold, mut plain_from, mut at) = (false, 0, 0);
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
            (bold || closes_bold(line, at + 2)).then_some((None, 2))
        } else {
            atom(line, at, bold).map(|(span, len)| (Some(span), len))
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
fn atom(line: &str, at: usize, bold: bool) -> Option<(Span<'_>, usize)> {
    let rest = &line[at..];
    if let Some(body) = rest.strip_prefix('`') {
        body.find('`').filter(|end| *end > 0).map(|end| (Span { text: &body[..end], bold, kind: Kind::Code }, end + 2))
    } else if rest.starts_with('[') {
        link(rest).map(|(text, url, len)| (Span { text, bold, kind: Kind::Link(url) }, len))
    } else if rest.starts_with("https://") && !line[..at].ends_with(|c: char| c.is_alphanumeric()) {
        let url = bare_url(rest);
        Some((Span { text: url, bold, kind: Kind::Link(url) }, url.len()))
    } else {
        None
    }
}

/// Whether a closing `**` follows from `at`. Code spans and links are stepped over whole, as the
/// scanner takes them, so a `**` inside one is not a partner.
fn closes_bold(line: &str, mut at: usize) -> bool {
    while at < line.len() {
        if line[at..].starts_with("**") {
            return true;
        }
        at += atom(line, at, false).map_or_else(|| line[at..].chars().next().map_or(1, char::len_utf8), |(_, len)| len);
    }
    false
}

/// `[text](url)` at the start of `rest`: the text, the address and the bytes the whole link takes.
fn link(rest: &str) -> Option<(&str, &str, usize)> {
    let close = rest.find("](")?;
    let text = &rest[1..close];
    let after = &rest[close + 2..];
    let end = after.find(')')?;
    let url = after[..end].trim();
    (!text.is_empty() && !text.contains('[') && !url.contains(char::is_whitespace)).then_some((text, url, close + 2 + end + 1))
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
    /// Text whose link `safe_web_link` rejected: not clickable, shown with its address
    /// next to the label so the address is not silently lost.
    RejectedLink(String),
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
                Kind::Link(url) => OwnedKind::RejectedLink(url.to_owned()),
            };
            OwnedSpan { text: span.text.to_owned(), bold: span.bold, kind }
        })
        .collect()
}

/// Draws pre-parsed `spans` in a wrapping row the caller opened (`horizontal_wrapped`, with no gap
/// between items: the runs carry their own spaces). Plain text is `color`; bold is the semibold
/// face in the strong ink; a link is a real link, so a screen reader and the keyboard reach it.
pub(crate) fn show_spans(ui: &mut Ui, spans: &[OwnedSpan], color: Color32, size: f32, t: &Tokens) {
    for span in spans {
        let mut text = RichText::new(&span.text).size(size).color(if span.bold { t.ink_strong } else { color });
        if span.bold {
            text = text.family(theme::semibold());
        }
        match &span.kind {
            // A selectable label allocates each wrapped row separately, so
            // the first row can start beside a bullet or another span.
            OwnedKind::Plain => {
                ui.add(egui::Label::new(text).selectable(true));
            }
            OwnedKind::Code => {
                ui.add(egui::Label::new(text.monospace().color(t.ink)).selectable(true));
            }
            OwnedKind::Link(url) => {
                ui.web_link(text.color(t.accent_ink), url);
            }
            OwnedKind::RejectedLink(url) => {
                ui.add(egui::Label::new(text).selectable(true));
                ui.add(egui::Label::new(RichText::new(format!(" ({url})")).size(size).color(t.muted)).selectable(true));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span<'_> {
        Span { text, bold: false, kind: Kind::Plain }
    }

    #[test]
    fn owned_spans_keep_safe_links_and_mark_unsafe_ones_with_their_address() {
        assert_eq!(
            parse_owned("**Read [docs](https://example.org/docs) and [bad](javascript:alert(1)) `ok`**"),
            vec![
                OwnedSpan { text: "Read ".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: "docs".into(), bold: true, kind: OwnedKind::Link("https://example.org/docs".into()) },
                OwnedSpan { text: " and ".into(), bold: true, kind: OwnedKind::Plain },
                OwnedSpan { text: "bad".into(), bold: true, kind: OwnedKind::RejectedLink("javascript:alert(1".into()) },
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
    fn a_parsed_link_with_parens_or_percent_encoding_keeps_its_url() {
        // `link` closes on the first `)`, so a URL that carries a `(` mid-address is parsed as
        // the link up to it (the trailing `)` stays plain text). Percent-encoded bytes are
        // kept whole. Both are parsed as links but are not clickable, because safe_web_link
        // rejects `(` and `%`; `show` displays the address next to the label instead of
        // silently dropping it.
        let got = spans("[wiki](https://example.org/a(b))");
        assert_eq!(got, vec![Span { text: "wiki", bold: false, kind: Kind::Link("https://example.org/a(b") }, plain(")")]);
        assert!(!safe_web_link("https://example.org/a(b"));
        let pct = spans("[café](https://example.org/caf%C3%A9)");
        assert_eq!(pct, vec![Span { text: "café", bold: false, kind: Kind::Link("https://example.org/caf%C3%A9") }]);
        assert!(!safe_web_link("https://example.org/caf%C3%A9"));
    }

    #[test]
    fn a_mark_without_its_partner_and_names_with_underscores_are_left_as_text() {
        for line in ["2 ** 8 is 256", "a ` alone", "snake_case and _xHH_ escapes", "[not a link] (really)", "héllo ✓ wörld"] {
            let joined: String = spans(line).iter().map(|s| s.text).collect();
            assert_eq!(joined, line);
            assert!(spans(line).iter().all(|s| s.kind == Kind::Plain && !s.bold), "{line}");
        }
    }
}
