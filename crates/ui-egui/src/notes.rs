//! Release notes: GitHub's generated Markdown, shown readably without a Markdown engine.
//! This file reads the notes line by line (headings, bullets, quotes, code blocks, rules);
//! `notes_inline.rs` reads the marks inside a line (bold, code, links).

use std::borrow::Cow;

use egui::{Color32, RichText, Ui};

use crate::theme::{self, Tokens};

/// One line of notes, classified.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line<'a> {
    Heading(&'a str),
    /// A bullet: its text, and the pull request link GitHub appends (`… in https://…/pull/12`).
    Bullet(&'a str, Option<&'a str>),
    /// A markdown table row: cells are the pipe-separated fields, with the header row first.
    /// The separator row (`|---|---|`) is not a separate variant; it's identified by all cells
    /// being `---` (or empty after trim) and skipped when rendering.
    Table(Vec<&'a str>),
    Text(&'a str),
    /// A `> quoted` line, without its mark.
    Quote(&'a str),
    /// A line inside a fenced code block, as written.
    Code(&'a str),
    /// A `---` rule.
    Rule,
    Blank,
}

/// One piece of a line's inline markup.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Span<'a> {
    Plain(&'a str),
    /// `**bold**`.
    Bold(&'a str),
    /// `` `code` ``.
    Code(&'a str),
    /// `[label](url)`. GitHub writes a file reference as `` [`docs/x.md`](url) ``, so a label
    /// wrapped in backticks keeps its text without them.
    Link {
        label: &'a str,
        url: &'a str,
    },
}

pub(crate) fn classify(line: &str) -> Line<'_> {
    let l = line.trim();
    if l.is_empty() {
        return Line::Blank;
    }
    if l.len() >= 3 && l.bytes().all(|b| b == b'-') {
        return Line::Rule;
    }
    if let Some(quote) = l.strip_prefix('>') {
        return Line::Quote(quote.trim());
    }
    if let Some(h) = l.strip_prefix('#') {
        return Line::Heading(h.trim_start_matches('#').trim());
    }
    // Table row: starts and ends with '|', has at least two pipes (header or data).
    if l.starts_with('|') && l.ends_with('|') && l.matches('|').count() >= 3 {
        // Split by '|', drop first and last (empty fields from boundary pipes), trim each cell.
        // Interior empty cells are preserved so column positions stay correct: "| A | | C |"
        // must yield ["A", "", "C"], not ["A", "C"].
        let parts: Vec<&str> = l.split('|').collect();
        let cells: Vec<&str> = if parts.len() > 2 { parts[1..parts.len() - 1].iter().map(|c| c.trim()).collect() } else { Vec::new() };
        return Line::Table(cells);
    }
    if let Some(b) = l.strip_prefix("* ").or_else(|| l.strip_prefix("- ")) {
        if let Some((text, url)) = b.rsplit_once(" in https://")
            && !url.contains(' ')
        {
            let start = b.len() - url.len() - "https://".len();
            return Line::Bullet(text, b.get(start..));
        }
        return Line::Bullet(b, None);
    }
    Line::Text(l)
}

/// A line's inline pieces, in order. Empty for an empty line.
pub(crate) fn spans(text: &str) -> Vec<Span<'_>> {
    let mut out: Vec<Span<'_>> = Vec::new();
    let mut plain_from = 0;
    let mut i = 0;
    while let Some(rest) = text.get(i..) {
        if rest.is_empty() {
            break;
        }
        match piece(rest) {
            Some((span, len)) => {
                if i > plain_from
                    && let Some(plain) = text.get(plain_from..i)
                {
                    out.push(Span::Plain(plain));
                }
                out.push(span);
                i += len;
                plain_from = i;
            }
            // No markup here: step over one character (never a byte, so `i` stays on a boundary)
            // and let the plain run keep growing.
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if let Some(plain) = text.get(plain_from..)
        && !plain.is_empty()
    {
        out.push(Span::Plain(plain));
    }
    out
}

/// The line's text with the markup markers dropped: what a heading, which draws no emphasis,
/// should show.
pub(crate) fn without_markup(text: &str) -> String {
    spans(text)
        .iter()
        .map(|span| match span {
            Span::Plain(s) | Span::Bold(s) | Span::Code(s) => *s,
            Span::Link { label, .. } => *label,
        })
        .collect()
}

/// Does this line carry markup that a plain label would show as typed?
fn marked_up(text: &str) -> bool {
    !matches!(spans(text).as_slice(), [] | [Span::Plain(_)])
}

/// The longest label and address a link may carry. GitHub's are far shorter, and a bounded search
/// is what keeps this linear: `spans` retries after every unmatched `[`, so an unbounded search
/// here would scan the rest of the line once per bracket.
const MAX_LABEL: usize = 128;
const MAX_URL: usize = 512;

/// The markup at the start of `rest`: the piece and how many bytes it takes.
fn piece(rest: &str) -> Option<(Span<'_>, usize)> {
    if let Some(inner) = rest.strip_prefix('`') {
        let end = inner.find('`')?;
        let text = inner.get(..end)?;
        // Empty or space-padded runs are not code: a lone pair of backticks stays as written.
        if text.is_empty() || padded(text) {
            return None;
        }
        return Some((Span::Code(text), end + 2));
    }
    if let Some(inner) = rest.strip_prefix("**") {
        let end = inner.find("**")?;
        let text = inner.get(..end)?;
        // CommonMark refuses emphasis with a space just inside the markers, and nested emphasis
        // (`***x***`) stays literal rather than coming out half-rendered.
        if text.is_empty() || text.contains('*') || padded(text) {
            return None;
        }
        return Some((Span::Bold(text), end + 4));
    }
    if let Some(inner) = rest.strip_prefix('[') {
        // Both searches run over a bounded window, never the rest of the line: `spans` retries
        // after every unmatched `[`, so an unbounded search would cost a scan per bracket.
        // Snap the bound to a UTF-8 character boundary: `MAX_LABEL` is a byte count, and slicing
        // at a byte inside a multi-byte character returns `None`, dropping a link whose label
        // crosses the cap. `char_indices` lands on the first boundary strictly past the cap, so a
        // character that starts before it and ends after it is still inside the window.
        let label_cap = inner.char_indices().find(|(i, _)| *i > MAX_LABEL).map_or(inner.len(), |(i, _)| i);
        let label_end = inner.get(..label_cap)?.find("](")?;
        let label = inner.get(..label_end)?;
        let after = inner.get(label_end + 2..)?;
        // Snap the bound to a UTF-8 character boundary: `MAX_URL` is a byte count, and slicing
        // at a byte inside a multi-byte character returns `None`, dropping a link whose URL
        // crosses the cap. `char_indices` lands on the first boundary strictly past the cap, so a
        // character that starts before it and ends after it is still inside the window.
        let url_cap = after.char_indices().find(|(i, _)| *i > MAX_URL).map_or(after.len(), |(i, _)| i);
        // Find the matching closing paren by counting nested parentheses.
        // Wikipedia links like `_(disambiguation)` have parens inside; we need the *matching* one.
        let url_end = after.get(..url_cap).and_then(|window| {
            let mut depth = 0;
            window.char_indices().find_map(|(i, ch)| match ch {
                '(' => {
                    depth += 1;
                    None
                }
                ')' => {
                    if depth == 0 {
                        Some(i)
                    } else {
                        depth -= 1;
                        None
                    }
                }
                _ => None,
            })
        })?;
        let url = after.get(..url_end)?;
        // A URL is one word: `[text](url "title")` and `[text][ref]` are not links.
        if label.is_empty() || url.is_empty() || url.contains(char::is_whitespace) {
            return None;
        }
        let label = label.strip_prefix('`').and_then(|l| l.strip_suffix('`')).unwrap_or(label);
        return Some((Span::Link { label, url }, label_end + url_end + 4));
    }
    None
}

/// A space just inside a marker pair means it is not markup.
fn padded(text: &str) -> bool {
    text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace)
}

/// How many changes show before the rest folds away.
const SHOWN: usize = 6;

pub(crate) fn show_in_details(ui: &mut Ui, notes: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        show_lines(ui, notes, 1.0, true);
    });
}

/// The notes at `scale` times their usual size (the notes dialog's own zoom).
pub(crate) fn show_scaled(ui: &mut Ui, notes: &str, scale: f32) {
    ui.scope(|ui| {
        for font in ui.style_mut().text_styles.values_mut() {
            font.size *= scale;
        }
        show_lines(ui, notes, scale, false);
    });
}

/// The notes, short: the first few changes in full, the rest behind "Show N more changes", and the
/// link to the full changelog always in view.
fn show_lines(ui: &mut Ui, notes: &str, scale: f32, has_section_heading: bool) {
    let t = Tokens::get(ui.ctx());
    if notes.trim().is_empty() {
        ui.label(RichText::new(tl!("No notes were published with this release.")).color(t.muted));
        return;
    }
    let rows = rows(notes);
    let (changelog, mut lines): (Vec<Line<'_>>, Vec<Line<'_>>) =
        blocks(&rows).into_iter().filter(|line| *line != Line::Blank).partition(|l| full_changelog(l).is_some());
    if has_section_heading
        && matches!(lines.first(), Some(Line::Heading(title)) if title.eq_ignore_ascii_case("What's Changed") || title.eq_ignore_ascii_case("Whats Changed"))
    {
        lines.remove(0);
    }
    let (head, rest) = lines.split_at(fold_at(&lines).unwrap_or(lines.len()));
    draw_lines(ui, head, &t, scale);
    if !rest.is_empty() {
        let hidden = rest.iter().filter(|l| matches!(l, Line::Bullet(..))).count();
        let label = crate::i18n::fmt(tl!("Show {n} more changes"), &[("n", &hidden.to_string())]);
        egui::CollapsingHeader::new(label).id_salt(ui.scope_id().with(("more-notes", notes.len()))).show(ui, |ui| {
            draw_lines(ui, rest, &t, scale);
        });
    }
    for line in &changelog {
        if let Some(url) = full_changelog(line) {
            ui.add_space(6.0);
            ui.hyperlink_to(tl!("Full changelog"), url);
        }
    }
}

/// A line of the notes before it is classified.
#[derive(Debug)]
enum Row<'a> {
    /// A line inside a fenced code block, as written.
    Code(&'a str),
    /// Any other line, without its `<!-- … -->` comments. The text either side of a comment is
    /// joined, so the line is classified whole: a bullet stays one bullet.
    Text(Cow<'a, str>),
}

/// The notes line by line. The lines of a fenced code block are kept as written, and `<!-- … -->`
/// comments outside one are left out: they are for the people who write the notes. A line that
/// held nothing but a comment is left out too.
fn rows(notes: &str) -> Vec<Row<'_>> {
    // The length of the fence that opened the code block we are in.
    let mut fence: Option<usize> = None;
    let mut in_comment = false;
    let mut out = Vec::new();
    for raw in notes.lines() {
        if let Some(open) = fence {
            // Only a fence at least as long, with nothing after it, closes the block.
            let marks = fence_marks(raw);
            if marks >= open && raw.trim().len() == marks {
                fence = None;
            } else {
                out.push(Row::Code(raw));
            }
            continue;
        }
        let text = visible(raw, &mut in_comment);
        if let Some(marks) = fence_opener(&text) {
            fence = Some(marks);
        } else if matches!(text, Cow::Borrowed(_)) || !text.trim().is_empty() {
            out.push(Row::Text(text));
        }
    }
    out
}

/// Every row classified.
fn blocks<'r>(rows: &'r [Row<'_>]) -> Vec<Line<'r>> {
    rows.iter()
        .map(|row| match row {
            Row::Code(raw) => Line::Code(raw),
            Row::Text(text) => classify(text),
        })
        .collect()
}

/// How many backticks `raw` starts with, after its indent.
fn fence_marks(raw: &str) -> usize {
    raw.trim_start().bytes().take_while(|b| *b == b'`').count()
}

/// The length of the fence `line` opens, if it opens a code block: three or more backticks, then
/// at most a language name. A backtick after the fence makes the line inline code instead
/// (` ```example``` `), so it opens nothing.
fn fence_opener(line: &str) -> Option<usize> {
    let marks = fence_marks(line);
    let info = line.trim_start().get(marks..)?;
    (marks >= 3 && !info.contains('`')).then_some(marks)
}

/// `raw` without its `<!-- … -->` comments, borrowed when it has none. `open` says a comment from
/// an earlier line is still open, and is left saying whether one is open at the end of this line.
/// Where a comment stood between two spaces, one space is kept.
fn visible<'a>(raw: &'a str, open: &mut bool) -> Cow<'a, str> {
    if !*open && comment_start(raw).is_none() {
        return Cow::Borrowed(raw);
    }
    let mut out = String::new();
    let mut rest = raw;
    loop {
        if *open {
            let Some(end) = rest.find("-->") else { break };
            rest = &rest[end + 3..];
            *open = false;
        } else {
            let (part, after) = comment_start(rest).map_or((rest, None), |start| (&rest[..start], Some(&rest[start + 4..])));
            out.push_str(if out.ends_with(char::is_whitespace) { part.trim_start() } else { part });
            let Some(after) = after else { break };
            rest = after;
            *open = true;
        }
    }
    Cow::Owned(out)
}

/// Where the first `<!--` outside inline code starts. A code span keeps what it holds, so a
/// change that names the mark (`` `<!--` ``) does not open a comment.
fn comment_start(text: &str) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = text.get(at..)?.find(['`', '<']) {
        let start = at + found;
        let tail = text.get(start..)?;
        if tail.starts_with("<!--") {
            return Some(start);
        }
        let ticks = fence_marks(tail);
        // Without a closing run the marks are text, and the search goes on after them.
        at = start + if ticks == 0 { 1 } else { ticks + tail.get(ticks..).and_then(|body| code_span_end(body, ticks)).unwrap_or(0) };
    }
    None
}

/// Where the code span that `ticks` backticks opened ends in `body`: just past the next run of
/// exactly that many backticks. A longer or shorter run is part of the code, not its end.
fn code_span_end(body: &str, ticks: usize) -> Option<usize> {
    let mut at = 0;
    while let Some(found) = body.get(at..)?.find('`') {
        let start = at + found;
        let run = fence_marks(body.get(start..)?);
        if run == ticks {
            return Some(start + run);
        }
        at = start + run;
    }
    None
}

/// Where a long list folds: just before its (SHOWN + 1)th change. A short list is shown whole.
/// Only bullets that appear after a "What's Changed" (or similar) heading are counted.
/// A short list has SHOWN + 1 or fewer relevant bullets; a long list folds at the (SHOWN + 1)th.
fn fold_at(lines: &[Line<'_>]) -> Option<usize> {
    // Find the index of the first "What's Changed" or "Whats Changed" heading (case-insensitive, any # level).
    let whats_changed_idx = lines
        .iter()
        .position(|l| matches!(l, Line::Heading(h) if h.eq_ignore_ascii_case("What's Changed") || h.eq_ignore_ascii_case("Whats Changed")));
    let start = whats_changed_idx.map_or(0, |i| i + 1);
    let bullets = lines[start..].iter().filter(|l| matches!(l, Line::Bullet(..))).count();
    if bullets <= SHOWN + 1 {
        return None;
    }
    lines[start..].iter().enumerate().filter(|(_, l)| matches!(l, Line::Bullet(..))).nth(SHOWN).map(|(i, _)| start + i)
}

/// The address on a "**Full Changelog**: …" line, when it is a safe web link.
fn full_changelog<'a>(line: &Line<'a>) -> Option<&'a str> {
    let Line::Text(text) = line else { return None };
    text.strip_prefix("**Full Changelog**: ").map(str::trim).filter(|url| artcraft_launcher_core::release::safe_web_link(url))
}

fn draw_lines(ui: &mut Ui, lines: &[Line<'_>], t: &Tokens, scale: f32) {
    let mut i = 0;
    while i < lines.len() {
        if matches!(lines[i], Line::Table(_)) {
            let mut end = i;
            while end < lines.len() && matches!(lines[end], Line::Table(_)) {
                end += 1;
            }
            draw_table(ui, &lines[i..end], t, scale);
            i = end;
        } else {
            draw(ui, &lines[i], t, scale);
            i += 1;
        }
    }
}

/// One table: every row in `rows` shares a single `Grid`, so `striped(true)` alternates across
/// rows and the columns of one row line up with the ones of the next. A separator row
/// (`|---|---|`) is not a row at all.
fn draw_table(ui: &mut Ui, rows: &[Line<'_>], t: &Tokens, scale: f32) {
    if rows.iter().all(|line| matches!(line, Line::Table(cells) if is_separator(cells))) {
        return;
    }
    ui.add_space(4.0);
    egui::Grid::new(ui.scope_id().with("notes-table")).striped(true).spacing([8.0 * scale, 2.0 * scale]).show(ui, |ui| {
        for line in rows {
            let Line::Table(cells) = line else { continue };
            if is_separator(cells) {
                continue;
            }
            for (i, cell) in cells.iter().enumerate() {
                let text = if marked_up(cell) { without_markup(cell) } else { (*cell).to_string() };
                let color = if i == 0 { t.ink } else { t.muted };
                ui.label(RichText::new(text).color(color).size(12.0 * scale));
            }
            ui.end_row();
        }
    });
}

/// A separator row of a table: every cell is dashes, or empty, with the optional alignment
/// colons a `:---` or `---:` column writes (like `| :--- | ---: |`).
fn is_separator(cells: &[&str]) -> bool {
    cells.iter().all(|c| c.trim_matches(|ch| ch == '-' || ch == ':').is_empty())
}

fn draw(ui: &mut Ui, line: &Line<'_>, t: &Tokens, scale: f32) {
    // The body size the caller's style already holds (the notes dialog scales it).
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    match line {
        Line::Heading(h) => {
            ui.add_space(6.0);
            if marked_up(h) {
                ui.label(crate::widgets::heading(&without_markup(h), 16.0 * scale, t.ink_strong));
            } else {
                ui.label(crate::widgets::heading(h, 16.0 * scale, t.ink_strong));
            }
        }
        Line::Bullet(text, link) => {
            // The author's handle is noise in a list of what changed.
            let text = text.rsplit_once(" by @").map_or(*text, |(change, _)| change);
            ui.horizontal_wrapped(|ui| {
                // The runs carry their own spaces (notes_inline.rs), so none is added between them.
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("•").color(t.faint));
                ui.add_space(4.0);
                inline(ui, text, t.ink);
                if let Some(url) = link.filter(|u| artcraft_launcher_core::release::safe_web_link(u)) {
                    let short = url.rsplit('/').next().map_or_else(|| tl!("link").to_string(), |n| format!("#{n}"));
                    ui.label(" ");
                    ui.hyperlink_to(RichText::new(short).size(12.0 * scale), url);
                }
            });
        }
        Line::Table(_) => {
            // Never reached from `draw_lines`: consecutive `Line::Table` rows are grouped and drawn
            // together by `draw_table`, one shared `Grid`. Kept only to stay exhaustive.
        }
        Line::Text(text) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                inline(ui, text, t.muted);
            });
        }
        Line::Quote(text) => {
            // Set in from a rule at the left, so a quote reads as one without the ">" mark.
            let row = ui
                .horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(12.0);
                    inline(ui, text, t.ink);
                })
                .response
                .rect;
            ui.painter().vline(row.left() + 1.0, row.y_range(), egui::Stroke::new(2.0, t.line_strong));
        }
        Line::Code(text) => {
            ui.label(RichText::new(*text).size(body).monospace().color(t.ink));
        }
        Line::Rule => {
            ui.separator();
        }
        Line::Blank => {}
    }
}

/// One line's inline pieces: bold in Inter 600, code in Geist Mono, and a link as a hyperlink
/// carrying its own label, so the URL itself never has to be read (or wrapped) in the note.
///
/// The pieces are laid out flush: the runs already carry the spaces the note wrote, and egui's
/// item spacing between them would push a trailing period away from the number it follows.
fn inline(ui: &mut Ui, text: &str, color: Color32) {
    ui.spacing_mut().item_spacing.x = 0.0;
    for span in spans(text) {
        match span {
            Span::Plain(s) => ui.label(RichText::new(s).color(color)),
            Span::Bold(s) => ui.label(RichText::new(s).family(theme::semibold()).color(color)),
            Span::Code(s) => ui.label(RichText::new(s).family(theme::mono()).color(color)),
            Span::Link { label, url } => match clickable(url) {
                Some(url) => ui.hyperlink_to(RichText::new(label), url),
                None => ui.label(RichText::new(label).color(color)),
            },
        };
    }
}

/// The address to open for a link, when it is one: a release body is hostile input, so it gets the
/// same check as the pull-request link beside it, and anything else is drawn as plain text.
fn clickable(url: &str) -> Option<&str> {
    artcraft_launcher_core::release::safe_web_link(url).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The notes drawn at the default scale, so the tests read them as a frame would.
    fn show(ui: &mut egui::Ui, notes: &str) {
        show_scaled(ui, notes, 1.0);
    }

    #[test]
    fn reads_githubs_generated_notes() {
        assert_eq!(classify("## What's Changed"), Line::Heading("What's Changed"));
        assert_eq!(
            classify("* Add the Patch tool (#213) by @a in https://github.com/storytold/photocraft/pull/381"),
            Line::Bullet("Add the Patch tool (#213) by @a", Some("https://github.com/storytold/photocraft/pull/381"))
        );
        assert_eq!(classify("- plain bullet"), Line::Bullet("plain bullet", None));
        assert_eq!(classify("   "), Line::Blank);
        assert_eq!(classify("hello"), Line::Text("hello"));
        // Table rows
        assert_eq!(classify("| Tool | Score |"), Line::Table(vec!["Tool", "Score"]));
        assert_eq!(classify("|---|---|"), Line::Table(vec!["---", "---"]));
        assert_eq!(classify("| a | 1 |"), Line::Table(vec!["a", "1"]));
    }

    #[test]
    fn reads_hand_written_notes_and_keeps_fenced_lines_as_code() {
        assert_eq!(classify("> **Moving** soon"), Line::Quote("**Moving** soon"));
        assert_eq!(classify("---"), Line::Rule);
        let notes = "Run:
```sh
# not a heading
- not a bullet
```
- a bullet";
        assert_eq!(
            blocks(&rows(notes)),
            vec![Line::Text("Run:"), Line::Code("# not a heading"), Line::Code("- not a bullet"), Line::Bullet("a bullet", None)]
        );
    }

    #[test]
    fn comments_are_left_out_and_the_text_around_them_stays() {
        assert_eq!(blocks(&rows("<!-- release-notes -->")), vec![]);
        assert_eq!(blocks(&rows("<!--\n- unpublished draft\n-->\n- a bullet")), vec![Line::Bullet("a bullet", None)]);
        assert_eq!(blocks(&rows("<!-- a --> kept <!-- b -->")), vec![Line::Text("kept")]);
        assert_eq!(blocks(&rows("before <!-- a\nhidden\n--> after")), vec![Line::Text("before"), Line::Text("after")]);
        // A comment inside a line does not split it: the line is classified whole.
        assert_eq!(blocks(&rows("- Fix <!-- internal --> crashes")), vec![Line::Bullet("Fix crashes", None)]);
        assert_eq!(blocks(&rows("- <!-- x -->Fix")), vec![Line::Bullet("Fix", None)]);
        assert_eq!(blocks(&rows("# Fix <!-- x --> crashes")), vec![Line::Heading("Fix crashes")]);
        assert_eq!(blocks(&rows("**bo<!-- x -->ld**")), vec![Line::Text("**bold**")]);
        // Inline code keeps a comment mark as text, and the lines after it stay.
        assert_eq!(
            blocks(&rows(
                "- Show `<!--` literally
- next <!-- x -->`a`"
            )),
            vec![Line::Bullet("Show `<!--` literally", None), Line::Bullet("next `a`", None)]
        );
        // Only a run of as many backticks closes a code span: none of these three runs has a partner.
        assert_eq!(blocks(&rows("- ``x``` <!-- internal --> `")), vec![Line::Bullet("``x``` `", None)]);
        // Inside a code block a comment is code.
        assert_eq!(blocks(&rows("```\n<!-- kept -->\n```")), vec![Line::Code("<!-- kept -->")]);
    }

    #[test]
    fn a_code_block_ends_only_at_a_fence_as_long_as_its_own() {
        let notes = "````md\n```\n# still code\n```text\n````\n# heading";
        assert_eq!(blocks(&rows(notes)), vec![Line::Code("```"), Line::Code("# still code"), Line::Code("```text"), Line::Heading("heading")]);
    }

    #[test]
    fn backticks_after_a_fence_make_inline_code_not_a_code_block() {
        let notes = "```example```
# heading
```sh
# code
```";
        assert_eq!(blocks(&rows(notes)), vec![Line::Text("```example```"), Line::Heading("heading"), Line::Code("# code")]);
    }

    #[test]
    fn a_long_list_folds_after_six_changes_and_a_short_one_does_not() {
        let many: Vec<Line> = std::iter::once(Line::Heading("What's Changed")).chain((0..10).map(|_| Line::Bullet("change", None))).collect();
        // The heading, then six bullets: the seventh bullet (index 7) is the first one folded.
        assert_eq!(fold_at(&many), Some(7));
        let few: Vec<Line> = (0..7).map(|_| Line::Bullet("change", None)).collect();
        assert_eq!(fold_at(&few), None);
        assert_eq!(fold_at(&[]), None);
    }

    #[test]
    fn fold_at_only_counts_bullets_after_whats_changed() {
        // Bullets before "What's Changed" don't count toward SHOWN.
        // SHOWN = 6, short list threshold = SHOWN + 1 = 7 bullets.
        // 7 bullets after heading = short list, no fold.
        let notes: Vec<Line> = vec![
            Line::Bullet("pre-change 1", None),
            Line::Bullet("pre-change 2", None),
            Line::Bullet("pre-change 3", None),
            Line::Bullet("pre-change 4", None),
            Line::Bullet("pre-change 5", None),
            Line::Heading("What's Changed"),
            Line::Bullet("change 1", None),
            Line::Bullet("change 2", None),
            Line::Bullet("change 3", None),
            Line::Bullet("change 4", None),
            Line::Bullet("change 5", None),
            Line::Bullet("change 6", None),
            Line::Bullet("change 7", None),
        ];
        // 7 bullets after heading = short list (≤ SHOWN+1), no fold
        assert_eq!(fold_at(&notes), None);
        // 8 bullets after heading = long list, fold at 7th (index 13 = 5 pre + 1 heading + 7)
        let long: Vec<Line> = vec![
            Line::Bullet("pre-change 1", None),
            Line::Bullet("pre-change 2", None),
            Line::Bullet("pre-change 3", None),
            Line::Bullet("pre-change 4", None),
            Line::Bullet("pre-change 5", None),
            Line::Heading("What's Changed"),
            Line::Bullet("change 1", None),
            Line::Bullet("change 2", None),
            Line::Bullet("change 3", None),
            Line::Bullet("change 4", None),
            Line::Bullet("change 5", None),
            Line::Bullet("change 6", None),
            Line::Bullet("change 7", None),
            Line::Bullet("change 8", None),
        ];
        assert_eq!(fold_at(&long), Some(12));
        // Only 6 bullets after heading = no fold
        let few: Vec<Line> = vec![
            Line::Heading("What's Changed"),
            Line::Bullet("c1", None),
            Line::Bullet("c2", None),
            Line::Bullet("c3", None),
            Line::Bullet("c4", None),
            Line::Bullet("c5", None),
            Line::Bullet("c6", None),
        ];
        assert_eq!(fold_at(&few), None);
        // No heading = counts from start (old behavior)
        let no_heading: Vec<Line> = (0..8).map(|_| Line::Bullet("c", None)).collect();
        // 8 bullets, no heading: nth(6) gives 7th bullet at index 6
        assert_eq!(fold_at(&no_heading), Some(6));
    }

    #[test]
    fn reads_bold_code_and_links() {
        // A file reference, as GitHub writes one: the label is code and the URL is a link.
        assert_eq!(
            spans("From [`docs/scorecard.md`](https://github.com/storytold/photocraft/blob/v0.10.0/docs/scorecard.md) (done):"),
            vec![
                Span::Plain("From "),
                Span::Link { label: "docs/scorecard.md", url: "https://github.com/storytold/photocraft/blob/v0.10.0/docs/scorecard.md" },
                Span::Plain(" (done):"),
            ]
        );
        // Two runs of bold on one line, the markers gone.
        assert_eq!(
            spans("**Tools:** 29 / 13 / 1 → **33 / 11 / 0**."),
            vec![Span::Bold("Tools:"), Span::Plain(" 29 / 13 / 1 → "), Span::Bold("33 / 11 / 0"), Span::Plain(".")]
        );
        assert_eq!(spans("run `cargo test` first"), vec![Span::Plain("run "), Span::Code("cargo test"), Span::Plain(" first")]);
        assert_eq!(spans("[notes](https://example.com/n)"), vec![Span::Link { label: "notes", url: "https://example.com/n" }]);
        assert_eq!(spans("**whole line**"), vec![Span::Bold("whole line")]);
        // A heading keeps its text and loses its markers.
        assert_eq!(without_markup("**Backend** and [docs](https://example.com/d)"), "Backend and docs");
        assert_eq!(without_markup("plain heading"), "plain heading");
    }

    #[test]
    fn leaves_text_that_only_looks_like_markup_alone() {
        for text in [
            "29 * 3 and 7 * 4",
            "snake_case_name",
            "a `b starts no code",
            "** left open",
            "** padded **",
            "see https://example.com/a(b)",
            "[]()",
            "[text][ref]",
            "[text](url \"title\")",
        ] {
            assert_eq!(spans(text), vec![Span::Plain(text)], "{text}");
        }
        assert!(spans("").is_empty());
        // Nested emphasis is the one thing left half-rendered: the inner run is taken and the
        // outer asterisks stay visible. No character is dropped.
        assert_eq!(spans("***nested***"), vec![Span::Plain("*"), Span::Bold("nested"), Span::Plain("*")]);
    }

    #[test]
    fn the_dialog_draws_the_text_not_the_markup() {
        // `i18n::tests`' idiom: a bare context, the app's fonts installed before the first pass.
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let notes = "From [`docs/scorecard.md`](https://example.com/scorecard.md) (done):\n* **Tools:** 29 / 13 / 1";
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| show(ui, notes));
        output.textures_delta.clear();
        let drawn = drawn_text(output.shapes);

        // The link is drawn with its label and the bold run with its text, each as a run of its
        // own: the markers themselves are what these last two assertions refuse.
        assert!(drawn.iter().any(|s| s.as_str() == "docs/scorecard.md"), "the link's label is not drawn: {drawn:?}");
        assert!(drawn.iter().any(|s| s.as_str() == "Tools:"), "the bold run is not drawn: {drawn:?}");
        assert!(!drawn.iter().any(|s| s.contains("**")), "markdown markers reached the dialog: {drawn:?}");
        assert!(!drawn.iter().any(|s| s.contains("](http")), "the link's markup reached the dialog: {drawn:?}");
    }

    #[test]
    fn a_line_full_of_brackets_is_not_a_scan_per_bracket() {
        // Every unmatched `[` is retried, so the link searches stay inside a window. Searching the
        // rest of the line instead cost 57 ms at 16 k brackets and about a second at the 64 KiB
        // `release::MAX_NOTES` allows — twice per frame, because a line is parsed twice.
        let hostile = "[".repeat(64 * 1024);
        let started = std::time::Instant::now();
        assert_eq!(spans(&hostile), vec![Span::Plain(&hostile)]);
        assert!(started.elapsed() < std::time::Duration::from_millis(250), "the parse took {:?}", started.elapsed());
    }

    #[test]
    fn a_link_has_to_fit_inside_the_window() {
        let long_label = format!("[{}](https://example.com/x)", "a".repeat(MAX_LABEL));
        assert_eq!(spans(&long_label), vec![Span::Plain(&long_label)]);
        let long_url = format!("[label](https://example.com/{})", "a".repeat(MAX_URL));
        assert_eq!(spans(&long_url), vec![Span::Plain(&long_url)]);
        // Just inside the window the same shape is still read as a link.
        let just_fits = format!("[{}](https://example.com/x)", "a".repeat(MAX_LABEL - 2));
        assert!(matches!(spans(&just_fits).as_slice(), [Span::Link { .. }]), "{:?}", spans(&just_fits));
    }

    #[test]
    fn a_link_whose_label_crosses_the_byte_cap_is_still_read() {
        // `MAX_LABEL` is a byte count. If the cap byte falls inside a multi-byte character
        // in the URL that immediately follows the label, the old slice returned `None` and
        // dropped the link. The cap now snaps to the first character boundary strictly past
        // the cap, so a link whose label fits and whose URL starts with a multi-byte char
        // is still parsed.
        // Label = 123 'a' + 'é' = 125 bytes; `](` at 125,126; URL starts at 127 with 'é'
        // (2 bytes: 127,128). Byte 128 is a continuation → old `get(..128)` returned `None`.
        let label = format!("{}é", "a".repeat(123));
        let line = format!("[{label}](éx)");
        assert!(matches!(spans(&line).as_slice(), [Span::Link { .. }]), "{:?}", spans(&line));
    }

    #[test]
    fn the_runs_of_a_line_are_drawn_flush() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let notes = "From [`docs/scorecard.md`](https://example.com/scorecard.md) (done):\n* **Tools:** 29 / 13 / 1";
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| show(ui, notes));
        output.textures_delta.clear();
        let runs = drawn_runs(output.shapes);
        let starts = |text: &str| runs.iter().find(|run| run.text == text).map_or(f32::NAN, |run| run.starts);
        let ends = |text: &str| runs.iter().find(|run| run.text == text).map_or(f32::NAN, |run| run.ends);

        // A run starts where the one before it ended: the note's own spaces are the only ones drawn,
        // and a period stays on the number it follows instead of floating a gap away.
        assert!((starts("docs/scorecard.md") - ends("From ")).abs() < 0.5, "the link is not flush: {runs:?}");
        assert!((starts(" (done):") - ends("docs/scorecard.md")).abs() < 0.5, "the tail is not flush: {runs:?}");
        assert!((starts(" 29 / 13 / 1") - ends("Tools:")).abs() < 0.5, "the bullet's runs are not flush: {runs:?}");
        // The bullet's own gap survives: four points of air between the dot and the text.
        assert!((starts("Tools:") - ends("•") - 4.0).abs() < 0.5, "the bullet lost its gap: {runs:?}");
    }

    /// One run a frame drew: its text and the range it covers along its row.
    #[derive(Debug)]
    struct Run {
        text: String,
        starts: f32,
        ends: f32,
    }

    /// Every run a frame drew, with where it landed: what the user reads, and how far apart.
    fn drawn_runs(shapes: Vec<egui::epaint::ClippedShape>) -> Vec<Run> {
        fn walk(shape: &egui::Shape, out: &mut Vec<Run>) {
            match shape {
                egui::Shape::Text(text) => {
                    // A run's own offset lives in its section's leading space; `pos` is the row's.
                    let indent = text.galley.job.sections.first().map_or(0.0, |section| section.leading_space);
                    out.push(Run { text: text.galley.text().to_owned(), starts: text.pos.x + indent, ends: text.pos.x + text.galley.rect.max.x });
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// Everything a frame drew, as egui laid it out: what the user reads.
    fn drawn_text(shapes: Vec<egui::epaint::ClippedShape>) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }
}
