//! Release notes: GitHub's generated Markdown, shown readably without a Markdown engine.
//! This file reads the notes line by line (headings, bullets, quotes, code blocks, rules, tables);
//! `notes_inline.rs` reads the marks inside a line (bold, code, links).

use crate::controls::Controls as _;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use egui::{RichText, Ui};

use crate::notes_inline::OwnedSpan;
use crate::theme::Tokens;

/// Maximum number of unique release-notes documents retained in the per-context parse cache.
const MAX_CACHED_NOTES: usize = 256;

/// One line of notes, classified.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum Line<'a> {
    Heading(&'a str),
    /// A bullet: its text, and the pull request link GitHub appends (`… in https://…/pull/12`).
    Bullet(&'a str, Option<&'a str>),
    /// A markdown table row: cells are the pipe-separated fields, with the header row first.
    /// The delimiter row (`|---|---|`) is not a separate variant; it is identified by its
    /// position and [`is_separator`] and skipped when rendering.
    Table(Vec<Cow<'a, str>>),
    Text(&'a str),
    /// A `> quoted` line, without its mark.
    Quote(&'a str),
    /// A line inside a fenced code block, as written.
    Code(&'a str),
    /// A `---` rule.
    Rule,
    Blank,
}

/// Splits a table row into its cells, treating only unescaped `|` as delimiters. Interior empty
/// cells are preserved so column positions stay correct: `| A | | C |` yields `["A", "", "C"]`.
/// An escaped `\|` stays in its cell as a literal `|`.
fn table_cells(line: &str) -> Option<Vec<Cow<'_, str>>> {
    let inner = line.strip_prefix('|')?.strip_suffix('|')?;
    let mut cells = Vec::new();
    let (mut start, mut at, mut escaped) = (0, 0, false);
    let bytes = inner.as_bytes();
    while at < bytes.len() {
        // Step by the char at `at`, never a fixed byte count: a backslash may be followed by a
        // multibyte char (`\é`), and stepping two bytes would land inside it and panic on the slice.
        let width = inner[at..].chars().next().map_or(1, char::len_utf8);
        match bytes[at] {
            b'\\' => {
                // An escaped pipe (`\|`) stays in the cell; skip the pipe too so it is no delimiter.
                if bytes.get(at + 1) == Some(&b'|') {
                    escaped = true;
                    at += 2;
                } else {
                    at += width;
                }
            }
            b'|' => {
                cells.push(table_cell(&inner[start..at], escaped));
                escaped = false;
                at += 1;
                start = at;
            }
            _ => at += width,
        }
    }
    cells.push(table_cell(&inner[start..], escaped));
    Some(cells)
}

/// One trimmed table cell; `escaped` says it held `\|` and needs the backslash dropped.
fn table_cell(raw: &str, escaped: bool) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if escaped { Cow::Owned(trimmed.replace("\\|", "|")) } else { Cow::Borrowed(trimmed) }
}

/// Classifies a single Markdown line into a `Line` variant.
///
/// Handles headings (`#`), bullets (`*`/`-` with optional PR link), table rows (`|…|`),
/// quotes (`>`), fenced code blocks, rules (`---`), and plain text. Interior empty
/// table cells are preserved so column positions stay correct: `| A | | C |` yields
/// `["A", "", "C"]`. The header delimiter (`|---|`, `|:---|---:|`) is returned as
/// `Line::Table` with dash-only cells; it is recognized by [`is_header_delimiter`] and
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
    // Table row: starts and ends with '|' (two boundary pipes, even for one column).
    if let Some(cells) = table_cells(l) {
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
/// Returns whether the height is stable enough to reuse on the next frame.
pub fn show_scaled(ui: &mut Ui, notes: &str, scale: f32) -> bool {
    ui.scope(|ui| {
        for font in ui.style_mut().text_styles.values_mut() {
            font.size *= scale;
        }
        show_lines(ui, notes, scale, false)
    })
    .inner
}

/// The mark of "Show N more changes": the chevron the dropdowns have, pointing right while the
/// rest is folded and turning down as it opens (`openness` from 0 to 1).
fn fold_chevron(ui: &mut Ui, openness: f32, response: &egui::Response) {
    let Some(icon) = crate::icons::glyph("chevron-down") else { return };
    let t = Tokens::get(ui.ctx());
    let ink = if response.hovered() || response.has_focus() { t.ink } else { t.muted };
    let at = egui::Rect::from_center_size(response.rect.center(), egui::Vec2::splat(response.rect.height().min(14.0)));
    let turn = (openness.clamp(0.0, 1.0) - 1.0) * std::f32::consts::FRAC_PI_2;
    egui::Image::new(icon).tint(ink).rotate(turn, egui::Vec2::splat(0.5)).paint_at(ui, at);
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct BulletLink {
    /// Short label (`#123`) extracted from the trailing path segment, if any.
    short: Option<String>,
    /// Validated safe web link.
    url: String,
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum ParsedBlock {
    Heading(String),
    /// A bullet with any trailing ` by @author` stripped, inline spans pre-parsed, and optional
    /// validated PR link.
    Bullet {
        spans: Vec<OwnedSpan>,
        link: Option<BulletLink>,
    },
    Text(Vec<OwnedSpan>),
    /// A Markdown table: rows of cells, each cell pre-parsed. The header delimiter row
    /// (`|---|---|`) is dropped while parsing, so every row here is drawn.
    Table(Vec<Vec<Vec<OwnedSpan>>>),
    Quote(Vec<OwnedSpan>),
    Code(String),
    Rule,
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct ParsedNotes {
    /// Non-blank, non-changelog blocks in display order.
    blocks: Vec<ParsedBlock>,
    /// Whether `blocks[0]` is a `"What's Changed"` heading (case-insensitive), skipped when the
    /// caller already drew that section heading.
    starts_with_whats_changed: bool,
    /// Total bullet count across `blocks`.
    bullets: usize,
    /// Index in `blocks` where the folded tail begins, if `bullets > SHOWN + 1`.
    fold_at: Option<usize>,
    /// Validated `**Full Changelog**: …` URLs in appearance order.
    changelogs: Vec<String>,
}

#[derive(Clone)]
struct CacheEntry {
    parsed: Arc<ParsedNotes>,
    last_used: u64,
}

#[derive(Clone, Default)]
struct NotesCache {
    entries: HashMap<Arc<str>, CacheEntry>,
    tick: u64,
}

impl NotesCache {
    fn get_or_parse(&mut self, notes: &str) -> Arc<ParsedNotes> {
        self.tick = self.tick.wrapping_add(1);
        if let Some(entry) = self.entries.get_mut(notes) {
            entry.last_used = self.tick;
            return Arc::clone(&entry.parsed);
        }
        let parsed = Arc::new(parse(notes));
        if self.entries.len() >= MAX_CACHED_NOTES {
            self.evict_oldest();
        }
        self.entries.insert(Arc::from(notes), CacheEntry { parsed: Arc::clone(&parsed), last_used: self.tick });
        parsed
    }

    fn evict_oldest(&mut self) {
        let oldest = self.entries.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| Arc::clone(key));
        if let Some(key) = oldest {
            self.entries.remove(&key);
        }
    }
}

fn notes_cache_id() -> egui::Id {
    egui::Id::unique("parsed-release-notes-cache")
}

#[cfg(test)]
pub(crate) fn take_cached_notes(ctx: &egui::Context) -> Vec<Arc<str>> {
    ctx.data_mut(|d| d.remove_temp::<NotesCache>(notes_cache_id()).unwrap_or_default().entries.into_keys().collect())
}

fn cached_parsed(ctx: &egui::Context, notes: &str) -> Arc<ParsedNotes> {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<NotesCache>(notes_cache_id()).get_or_parse(notes))
}

fn parse(notes: &str) -> ParsedNotes {
    let rows = rows(notes);
    let lines = blocks(&rows);
    let mut parsed_blocks: Vec<ParsedBlock> = Vec::new();
    let mut changelogs = Vec::new();
    // Consecutive table rows accumulate into one block so they draw as one shared grid;
    // a blank line (or any other line) ends the table.
    let mut table: Vec<Vec<Vec<OwnedSpan>>> = Vec::new();
    let mut table_row = 0usize;
    let flush_table = |parsed_blocks: &mut Vec<ParsedBlock>, table: &mut Vec<Vec<Vec<OwnedSpan>>>, table_row: &mut usize| {
        if !table.is_empty() {
            parsed_blocks.push(ParsedBlock::Table(std::mem::take(table)));
        }
        *table_row = 0;
    };
    for line in &lines {
        if let Some(url) = full_changelog(line) {
            flush_table(&mut parsed_blocks, &mut table, &mut table_row);
            changelogs.push(url.to_owned());
            continue;
        }
        match line {
            Line::Blank => flush_table(&mut parsed_blocks, &mut table, &mut table_row),
            Line::Table(cells) => {
                if !is_header_delimiter(table_row, cells) {
                    table.push(cells.iter().map(|cell| crate::notes_inline::parse_owned(cell)).collect());
                }
                table_row += 1;
            }
            Line::Heading(h) => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                parsed_blocks.push(ParsedBlock::Heading((*h).to_owned()));
            }
            Line::Bullet(text, link) => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                // The author's handle is noise in a list of what changed.
                let text = text.rsplit_once(" by @").map_or(*text, |(change, _)| change);
                let link = link.filter(|u| artcraft_launcher_core::release::safe_web_link(u)).map(|url| {
                    let short = url.rsplit('/').next().map(|n| format!("#{n}"));
                    BulletLink { short, url: url.to_owned() }
                });
                parsed_blocks.push(ParsedBlock::Bullet { spans: crate::notes_inline::parse_owned(text), link });
            }
            Line::Text(text) => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                parsed_blocks.push(ParsedBlock::Text(crate::notes_inline::parse_owned(text)));
            }
            Line::Quote(text) => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                parsed_blocks.push(ParsedBlock::Quote(crate::notes_inline::parse_owned(text)));
            }
            Line::Code(text) => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                parsed_blocks.push(ParsedBlock::Code((*text).to_owned()));
            }
            Line::Rule => {
                flush_table(&mut parsed_blocks, &mut table, &mut table_row);
                parsed_blocks.push(ParsedBlock::Rule);
            }
        }
    }
    flush_table(&mut parsed_blocks, &mut table, &mut table_row);
    let starts_with_whats_changed = matches!(parsed_blocks.first(), Some(ParsedBlock::Heading(title)) if title.eq_ignore_ascii_case("What's Changed") || title.eq_ignore_ascii_case("Whats Changed"));
    let bullets = parsed_blocks.iter().filter(|b| matches!(b, ParsedBlock::Bullet { .. })).count();
    let fold_at = fold_at_blocks(&parsed_blocks);
    ParsedNotes { blocks: parsed_blocks, starts_with_whats_changed, bullets, fold_at, changelogs }
}

/// Where a long list folds, in block terms: just before the (SHOWN + 1)th bullet after the
/// "What's Changed" heading (either spelling), or from the start without one. A short list
/// (SHOWN + 1 or fewer such bullets) is shown whole.
fn fold_at_blocks(blocks: &[ParsedBlock]) -> Option<usize> {
    let start = blocks
        .iter()
        .position(|b| matches!(b, ParsedBlock::Heading(h) if h.eq_ignore_ascii_case("What's Changed") || h.eq_ignore_ascii_case("Whats Changed")))
        .map_or(0, |i| i + 1);
    let bullets = blocks[start..].iter().filter(|b| matches!(b, ParsedBlock::Bullet { .. })).count();
    if bullets <= SHOWN + 1 {
        return None;
    }
    blocks[start..].iter().enumerate().filter(|(_, b)| matches!(b, ParsedBlock::Bullet { .. })).nth(SHOWN).map(|(i, _)| start + i)
}

/// The notes, short: the first few changes in full, the rest behind "Show N more changes", and the
/// link to the full changelog always in view.
fn show_lines(ui: &mut Ui, notes: &str, scale: f32, has_section_heading: bool) -> bool {
    let t = Tokens::get(ui.ctx());
    if notes.trim().is_empty() {
        ui.caption(RichText::new(tl!("No notes were published with this release.")).color(t.muted));
        return true;
    }
    let parsed = cached_parsed(ui.ctx(), notes);
    let skip_heading = has_section_heading && parsed.starts_with_whats_changed;
    let visible = if skip_heading { parsed.blocks.get(1..).unwrap_or(&[]) } else { &parsed.blocks };
    let split = parsed.fold_at.map_or(visible.len(), |i| i.saturating_sub(usize::from(skip_heading)).min(visible.len()));
    let (head, rest) = visible.split_at(split);
    for (at, block) in head.iter().enumerate() {
        draw(ui, block, &t, scale, at);
    }
    let mut stable = true;
    if !rest.is_empty() {
        let hidden = rest.iter().filter(|b| matches!(b, ParsedBlock::Bullet { .. })).count();
        let label = crate::i18n::fmt(tl!("Show {n} more changes"), &[("n", &hidden.to_string())]);
        // egui's collapsing header, for its keyboard and expanded state, with the house chevron
        // in place of egui's triangle. Unindented: the rest are more of the same list, so they
        // line up with the changes above.
        let fold = egui::CollapsingHeader::new(label).id_salt(ui.scope_id().with(("more-notes", notes.len()))).icon(fold_chevron).show_unindented(
            ui,
            |ui| {
                for (at, block) in rest.iter().enumerate() {
                    draw(ui, block, &t, scale, split + at);
                }
            },
        );
        // The click frame may still have the old endpoint. Measure through the transition.
        stable = !fold.header_response.clicked() && !fold.header_response.changed() && (fold.fully_closed() || fold.fully_open());
    }
    for url in &parsed.changelogs {
        ui.add_space(6.0);
        ui.web_link(tl!("Full changelog"), url);
    }
    stable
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
#[cfg(test)]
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

/// The leading presentation-only "What's Changed" heading `show_in_details` removes, and where
/// the lines fold after removing it. The fold is measured before the removal so showing or
/// dropping that heading never changes which bullets fold.
#[cfg(test)]
fn fold_after_heading_removal(lines: &[Line<'_>], has_section_heading: bool) -> (Option<usize>, usize) {
    let fold = fold_at(lines);
    let heading = has_section_heading
        .then(|| {
            lines.iter().position(|l| *l != Line::Blank).filter(|&i| {
                matches!(&lines[i], Line::Heading(title) if title.eq_ignore_ascii_case("What's Changed") || title.eq_ignore_ascii_case("Whats Changed"))
            })
        })
        .flatten();
    let fold =
        fold.map(|at| if heading.is_some_and(|i| i < at) { at - 1 } else { at }).unwrap_or_else(|| lines.len() - usize::from(heading.is_some()));
    (heading, fold)
}

/// The address on a "**Full Changelog**: …" line, when it is a safe web link.
fn full_changelog<'a>(line: &Line<'a>) -> Option<&'a str> {
    let Line::Text(text) = line else { return None };
    text.strip_prefix("**Full Changelog**: ").map(str::trim).filter(|url| artcraft_launcher_core::release::safe_web_link(url))
}

/// One table: every row shares a single `Grid`, so `striped(true)` alternates across rows
/// and the columns of one row line up with the ones of the next. `at` is the block's index,
/// so separate tables do not share egui state (column widths, striping). The header
/// delimiter row was already dropped while parsing.
fn draw_table(ui: &mut Ui, rows: &[Vec<Vec<OwnedSpan>>], t: &Tokens, scale: f32, at: usize) {
    ui.add_space(4.0);
    egui::Grid::new(ui.scope_id().with(("notes-table", at))).striped(true).spacing([8.0 * scale, 2.0 * scale]).show(ui, |ui| {
        for row in rows {
            for (i, cell) in row.iter().enumerate() {
                // A non-wrapping cell lets the column grow to its content width instead of
                // wrapping inside the grid's initial minimum column width.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let color = if i == 0 { t.ink } else { t.muted };
                    crate::notes_inline::show_spans(ui, cell, color, 12.0 * scale, t);
                });
            }
            ui.end_row();
        }
    });
}

/// Whether a row is the Markdown header delimiter (`|---|`, `|:---|---:|`): only the row right
/// after the header is structural. A later data row of dashes or empty cells (`| - | - |`) is
/// content and stays visible.
fn is_header_delimiter(row: usize, cells: &[Cow<'_, str>]) -> bool {
    row == 1 && is_separator(cells)
}

/// A separator row of a table: every cell is dashes, or empty, with the optional alignment
/// colons a `:---` or `---:` column writes (like `| :--- | ---: |`).
fn is_separator<S: AsRef<str>>(cells: &[S]) -> bool {
    cells.iter().all(|c| c.as_ref().trim_matches(|ch| ch == '-' || ch == ':').is_empty())
}

/// The end of the run of consecutive `Line::Table` rows starting at `start`. A blank line
/// between two tables ends the run, so each table gets its own grid.
#[cfg(test)]
fn table_run_end(lines: &[Line<'_>], start: usize) -> usize {
    let mut end = start;
    while end < lines.len() && matches!(lines[end], Line::Table(_)) {
        end += 1;
    }
    end
}

fn draw(ui: &mut Ui, block: &ParsedBlock, t: &Tokens, scale: f32, at: usize) {
    // The body size the caller's style already holds (the notes dialog scales it).
    let body = egui::TextStyle::Body.resolve(ui.style()).size;
    match block {
        ParsedBlock::Heading(h) => {
            ui.add_space(6.0);
            ui.caption(crate::widgets::heading(h, 16.0 * scale, t.ink_strong));
        }
        ParsedBlock::Bullet { spans, link } => {
            ui.horizontal_wrapped(|ui| {
                // The runs carry their own spaces (notes_inline.rs), so none is added between them.
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.caption(RichText::new("•  ").color(t.faint));
                crate::notes_inline::show_spans(ui, spans, t.ink, body, t);
                if let Some(link) = link {
                    let short = link.short.as_deref().unwrap_or_else(|| tl!("link"));
                    ui.caption(" ");
                    ui.hyperlink_to(RichText::new(short).size(12.0 * scale), &link.url);
                }
            });
        }
        ParsedBlock::Table(rows) => {
            draw_table(ui, rows, t, scale, at);
        }
        ParsedBlock::Text(spans) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                crate::notes_inline::show_spans(ui, spans, t.muted, body, t);
            });
        }
        ParsedBlock::Quote(spans) => {
            // Set in from a rule at the left, so a quote reads as one without the ">" mark.
            let row = ui
                .horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(12.0);
                    crate::notes_inline::show_spans(ui, spans, t.ink, body, t);
                })
                .response
                .rect;
            ui.painter().vline(row.left() + 1.0, row.y_range(), egui::Stroke::new(2.0, t.line_strong));
        }
        ParsedBlock::Code(text) => {
            ui.add(egui::Label::new(RichText::new(text).size(body).monospace().color(t.ink)).selectable(true));
        }
        ParsedBlock::Rule => {
            ui.rule();
        }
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
        assert_eq!(classify("| Tool | Score |"), table(&["Tool", "Score"]));
        assert_eq!(classify("|---|---|"), table(&["---", "---"]));
        assert_eq!(classify("| a | 1 |"), table(&["a", "1"]));
        // A single-column table has only its two boundary pipes.
        assert_eq!(classify("| Feature |"), table(&["Feature"]));
        assert_eq!(classify("| --- |"), table(&["---"]));
        // Escaped pipes stay inside their cell; empty interior cells are still kept.
        assert_eq!(classify("| x\\|y | z |"), table(&["x|y", "z"]));
        // A backslash before a multibyte char steps by the whole char, not two bytes into it.
        assert_eq!(classify("| a\\é | b |"), table(&["a\\é", "b"]));
        assert_eq!(classify("| 日本\\字 | 二 |"), table(&["日本\\字", "二"]));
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
    fn parsed_notes_cache_reuses_identical_structure_across_repeated_frames() {
        let sample = "## What's Changed\n\
<!-- draft note -->\n\
* Fix **bold** `code` by @dev in https://github.com/storytold/photocraft/pull/42\n\
* Change 2\n\
* Change 3\n\
* Change 4\n\
* Change 5\n\
* Change 6\n\
* Change 7\n\
* Change 8\n\
> Quoted [guide](https://example.org/guide)\n\
```sh\n\
# kept literal\n\
```\n\
---\n\
**Full Changelog**: https://github.com/storytold/photocraft/compare/v0.4.0...v0.5.0";
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        for frame in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 600.0))),
                time: Some(f64::from(frame) * 0.1),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    show_scaled(ui, sample, 1.0);
                    show_in_details(ui, sample);
                });
            })
            .drop_without_applying_deltas();
        }
        let first = cached_parsed(&ctx, sample);
        let second = cached_parsed(&ctx, sample);
        assert!(Arc::ptr_eq(&first, &second), "repeated lookups must reuse the cached ParsedNotes allocation");
        assert_eq!(*first, parse(sample));
        assert!(first.starts_with_whats_changed);
        assert_eq!(first.bullets, 8);
        assert_eq!(first.fold_at, Some(7));
        assert_eq!(first.changelogs, vec!["https://github.com/storytold/photocraft/compare/v0.4.0...v0.5.0"]);
        let entry_count = ctx.data(|d| d.get_temp::<NotesCache>(notes_cache_id()).map_or(0, |c| c.entries.len()));
        assert_eq!(entry_count, 1, "one unique markdown string occupies one cache slot");
    }

    #[test]
    fn parsed_notes_cache_stays_bounded_and_evicts_least_recently_used() {
        let mut cache = NotesCache::default();
        let kept_key = "## Release 0\n- **kept** change";
        let kept = cache.get_or_parse(kept_key);
        let victim_key = "## Release 1\n- `evicted` change";
        let victim = cache.get_or_parse(victim_key);
        for i in 2..MAX_CACHED_NOTES {
            cache.get_or_parse(&format!("## Release {i}\n- item {i}"));
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_NOTES);
        // Touch `kept_key` so `victim_key` becomes the oldest entry.
        assert!(Arc::ptr_eq(&cache.get_or_parse(kept_key), &kept));
        for i in MAX_CACHED_NOTES..MAX_CACHED_NOTES + 32 {
            cache.get_or_parse(&format!("## Release {i}\n- item {i}"));
            assert!(cache.entries.len() <= MAX_CACHED_NOTES, "cache size {} exceeded cap {MAX_CACHED_NOTES}", cache.entries.len());
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_NOTES);
        assert!(Arc::ptr_eq(&cache.get_or_parse(kept_key), &kept), "recently used notes stay cached");
        let reparsed = cache.get_or_parse(victim_key);
        assert!(!Arc::ptr_eq(&reparsed, &victim), "least recently used notes must have been evicted");
        assert_eq!(*reparsed, *victim, "re-parsing an evicted document yields identical blocks and spans");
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
        assert_eq!(classify("| A | | C |"), table(&["A", "", "C"]));
        assert_eq!(classify("|---|---|---|"), table(&["---", "---", "---"]));
        assert_eq!(classify("| a | 1 |"), table(&["a", "1"]));
        // A separator row with alignment colons is still classified as a table row, and
        // `is_separator` (the helper `draw_table` uses to skip it) recognizes the colons.
        assert_eq!(classify("| :--- | ---: |"), table(&[":---", "---:"]));
        assert!(is_separator(&[":---", "---:"]));
        assert!(is_separator(&["---", "---"]));
        assert!(is_separator(&["", ""]));
        assert!(!is_separator(&["A", "1"]));
        // Only the delimiter right after the header is structural; a later `| - | - |` data
        // row is content and must stay visible.
        let dash_row = classify("| - | - |");
        let Line::Table(cells) = &dash_row else { panic!("a dash row is a table row") };
        assert!(is_header_delimiter(1, cells));
        assert!(!is_header_delimiter(2, cells));
        assert!(!is_header_delimiter(1, &classify_cells("| A | B |")));
    }

    #[test]
    fn blank_lines_separate_tables_and_showing_the_change_heading_keeps_the_fold() {
        let notes = "| A | B |\n| --- | --- |\n| 1 | 2 |\n\n| C | D |\n| --- | --- |\n| 3 | 4 |";
        let rows = rows(notes);
        let lines = blocks(&rows);
        assert!(lines.contains(&Line::Blank));
        let first_end = table_run_end(&lines, 0);
        assert_eq!(first_end, 3);
        assert_eq!(lines[first_end], Line::Blank);
        assert_eq!(table_run_end(&lines, first_end + 1), lines.len());

        let mut long: Vec<Line> = vec![Line::Heading("What's Changed")];
        long.extend((0..8).map(|_| Line::Bullet("change", None)));
        long.push(Line::Heading("What's Changed"));
        long.push(Line::Bullet("last", None));
        let (heading, folded) = fold_after_heading_removal(&long, true);
        let (_, scaled) = fold_after_heading_removal(&long, false);
        assert_eq!(heading, Some(0));
        assert_eq!(scaled, 7);
        assert_eq!(folded, 6);
        let mut removed = long.clone();
        removed.remove(0);
        let head = removed[..folded].iter().filter(|l| matches!(l, Line::Bullet(..))).count();
        let rest = removed[folded..].iter().filter(|l| matches!(l, Line::Bullet(..))).count();
        assert_eq!((head, rest), (6, 3));
    }

    fn table<'a>(cells: &[&'a str]) -> Line<'a> {
        Line::Table(cells.iter().map(|cell| Cow::Borrowed(*cell)).collect())
    }

    fn classify_cells(line: &str) -> Vec<Cow<'_, str>> {
        match classify(line) {
            Line::Table(cells) => cells,
            other => panic!("expected a table row, got {other:?}"),
        }
    }
}
