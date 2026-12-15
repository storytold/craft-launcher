//! Release notes: GitHub's generated Markdown, shown readably without a Markdown engine.
//! This file reads the notes line by line (headings, bullets, quotes, code blocks, rules, tables);
//! `notes_inline.rs` reads the marks inside a line (bold, code, links).

use std::borrow::Cow;

use egui::{RichText, Ui};

use crate::theme::Tokens;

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

/// Classifies a single Markdown line into a `Line` variant.
///
/// Handles headings (`#`), bullets (`*`/`-` with optional PR link), table rows (`|…|`),
/// quotes (`>`), fenced code blocks, rules (`---`), and plain text. Interior empty
/// table cells are preserved so column positions stay correct: `| A | | C |` yields
/// `["A", "", "C"]`. Separator rows (`|---|`, `|:---|---:|`) are returned as
/// `Line::Table` with dash-only cells; they are recognized by [`is_separator`] and
/// skipped during rendering.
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
        && matches!(
            lines.first(),
            Some(Line::Heading(title)) if title.eq_ignore_ascii_case("What's Changed") || title.eq_ignore_ascii_case("Whats Changed")
        )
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
/// Only bullets that appear after a "What's Changed" or "Whats Changed" heading are counted.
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

/// Draws `lines` in order, grouping every run of consecutive `Line::Table` rows so each
/// run renders as one shared `Grid`. Each group gets its own grid ID, so separate tables
/// do not share egui state (column widths, striping).
fn draw_lines(ui: &mut Ui, lines: &[Line<'_>], t: &Tokens, scale: f32) {
    let mut i = 0;
    let mut group = 0;
    while i < lines.len() {
        if matches!(lines[i], Line::Table(_)) {
            let mut end = i;
            while end < lines.len() && matches!(lines[end], Line::Table(_)) {
                end += 1;
            }
            draw_table(ui, &lines[i..end], t, scale, group);
            group += 1;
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
fn draw_table(ui: &mut Ui, rows: &[Line<'_>], t: &Tokens, scale: f32, group: usize) {
    if rows.iter().all(|line| matches!(line, Line::Table(cells) if is_separator(cells))) {
        return;
    }
    ui.add_space(4.0);
    egui::Grid::new(ui.scope_id().with(("notes-table", group))).striped(true).spacing([8.0 * scale, 2.0 * scale]).show(ui, |ui| {
        for line in rows {
            let Line::Table(cells) = line else { continue };
            if is_separator(cells) {
                continue;
            }
            for (i, cell) in cells.iter().enumerate() {
                // Render cell content with inline markup via notes_inline
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let color = if i == 0 { t.ink } else { t.muted };
                    crate::notes_inline::show(ui, cell, color, 12.0 * scale, t);
                });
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
            ui.label(crate::widgets::heading(h, 16.0 * scale, t.ink_strong));
        }
        Line::Bullet(text, link) => {
            // The author's handle is noise in a list of what changed.
            let text = text.rsplit_once(" by @").map_or(*text, |(change, _)| change);
            ui.horizontal_wrapped(|ui| {
                // The runs carry their own spaces (notes_inline.rs), so none is added between them.
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("•  ").color(t.faint));
                crate::notes_inline::show(ui, text, t.ink, body, t);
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
                crate::notes_inline::show(ui, text, t.muted, body, t);
            });
        }
        Line::Quote(text) => {
            // Set in from a rule at the left, so a quote reads as one without the ">" mark.
            let row = ui
                .horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(12.0);
                    crate::notes_inline::show(ui, text, t.ink, body, t);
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn recognizes_whats_changed_without_apostrophe() {
        let many: Vec<Line> = std::iter::once(Line::Heading("Whats Changed")).chain((0..10).map(|_| Line::Bullet("change", None))).collect();
        assert_eq!(fold_at(&many), Some(7));
        let few: Vec<Line> = std::iter::once(Line::Heading("WHATS CHANGED")).chain((0..7).map(|_| Line::Bullet("change", None))).collect();
        assert_eq!(fold_at(&few), None);
    }

    #[test]
    fn table_parsing_preserves_empty_cells_and_skips_alignment_separators() {
        // Interior empty cells are kept so column positions stay correct.
        assert_eq!(classify("| A | | C |"), Line::Table(vec!["A", "", "C"]));
        assert_eq!(classify("|---|---|---|"), Line::Table(vec!["---", "---", "---"]));
        assert_eq!(classify("| a | 1 |"), Line::Table(vec!["a", "1"]));
        // A separator row with alignment colons is still classified as a table row, and
        // `is_separator` (the helper `draw_table` uses to skip it) recognizes the colons.
        assert_eq!(classify("| :--- | ---: |"), Line::Table(vec![":---", "---:"]));
        assert!(is_separator(&[":---", "---:"]));
        assert!(is_separator(&["---", "---"]));
        assert!(is_separator(&["", ""]));
        assert!(!is_separator(&["A", "1"]));
    }
}
