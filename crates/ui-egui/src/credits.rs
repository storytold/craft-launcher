//! Contributor and AI-model credits for the About dialog, baked in at build time by `build.rs`.

use std::cmp::Ordering;

use egui::{RichText, Ui};

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contributor {
    pub login: &'static str,
    pub display_name: Option<&'static str>,
    pub real_name: Option<&'static str>,
    pub prs: u64,
    pub commits: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
    pub binary_added: u64,
    pub binary_deleted: u64,
    pub first_commit: &'static str,
    pub last_commit: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub company: &'static str,
    pub model: &'static str,
    pub version: &'static str,
    pub commits: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
}

include!(concat!(env!("OUT_DIR"), "/credits.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameMode {
    #[default]
    Username,
    DisplayName,
    RealName,
}

impl NameMode {
    const ALL: [NameMode; 3] = [NameMode::Username, NameMode::DisplayName, NameMode::RealName];

    fn label(self) -> &'static str {
        match self {
            NameMode::Username => tl!("Username"),
            NameMode::DisplayName => tl!("Display name"),
            NameMode::RealName => tl!("Real name"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Prs,
    Commits,
    LinesAdded,
    LinesDeleted,
    LinesDelta,
    BinaryAdded,
    BinaryDeleted,
    #[default]
    FirstCommit,
    LastCommit,
}

impl SortKey {
    const ALL: [SortKey; 10] = [
        SortKey::Name,
        SortKey::Prs,
        SortKey::Commits,
        SortKey::LinesAdded,
        SortKey::LinesDeleted,
        SortKey::LinesDelta,
        SortKey::BinaryAdded,
        SortKey::BinaryDeleted,
        SortKey::FirstCommit,
        SortKey::LastCommit,
    ];

    fn label(self) -> (&'static str, &'static str) {
        match self {
            SortKey::Name => (tl!("Name (A–Z)"), tl!("Name")),
            SortKey::Prs => (tl!("Merged PRs"), "PRs"),
            SortKey::Commits => (tl!("Commits"), tl!("Commits")),
            SortKey::LinesAdded => (tl!("Lines added"), "+LOC"),
            SortKey::LinesDeleted => (tl!("Lines deleted"), "−LOC"),
            SortKey::LinesDelta => (tl!("Line delta"), "ΔLOC"),
            SortKey::BinaryAdded => (tl!("Binary assets added"), "+Bin"),
            SortKey::BinaryDeleted => (tl!("Binary assets removed"), "−Bin"),
            SortKey::FirstCommit => (tl!("First commit"), tl!("First")),
            SortKey::LastCommit => (tl!("Last commit"), tl!("Last")),
        }
    }

    fn default_ascending(self) -> bool {
        matches!(self, SortKey::Name | SortKey::FirstCommit | SortKey::LastCommit)
    }

    fn numeric(self) -> bool {
        !self.default_ascending()
    }

    fn cell(self, c: &Contributor) -> String {
        match self {
            SortKey::Name => c.login.to_string(),
            SortKey::Prs => group(c.prs),
            SortKey::Commits => group(c.commits),
            SortKey::LinesAdded => group(c.lines_added),
            SortKey::LinesDeleted => group(c.lines_deleted),
            SortKey::LinesDelta => signed(c.lines_delta()),
            SortKey::BinaryAdded => group(c.binary_added),
            SortKey::BinaryDeleted => group(c.binary_deleted),
            SortKey::FirstCommit => day(c.first_commit).to_string(),
            SortKey::LastCommit => day(c.last_commit).to_string(),
        }
    }
}

impl Contributor {
    pub fn name(&self, mode: NameMode) -> String {
        let chosen = match mode {
            NameMode::Username => None,
            NameMode::DisplayName => self.display_name,
            NameMode::RealName => self.real_name,
        };
        chosen.map_or_else(|| format!("@{}", self.login), str::to_string)
    }

    pub fn lines_delta(&self) -> i128 {
        i128::from(self.lines_added) - i128::from(self.lines_deleted)
    }

    fn summary(&self) -> String {
        fmt(
            tl!(
                "@{login}: {prs} PRs, {commits} commits, +{added} / −{deleted} lines (Δ {delta}), +{binAdded} / −{binDeleted} binary assets, {first} – {last}"
            ),
            &[
                ("login", self.login),
                ("prs", &group(self.prs)),
                ("commits", &group(self.commits)),
                ("added", &group(self.lines_added)),
                ("deleted", &group(self.lines_deleted)),
                ("delta", &signed(self.lines_delta())),
                ("binAdded", &group(self.binary_added)),
                ("binDeleted", &group(self.binary_deleted)),
                ("first", day(self.first_commit)),
                ("last", day(self.last_commit)),
            ],
        )
    }
}

fn name_key(name: &str) -> String {
    name.trim_start_matches('@').to_lowercase()
}

fn compare(a: &Contributor, b: &Contributor, mode: NameMode, key: SortKey) -> Ordering {
    match key {
        SortKey::Name => name_key(&a.name(mode)).cmp(&name_key(&b.name(mode))),
        SortKey::Prs => a.prs.cmp(&b.prs),
        SortKey::Commits => a.commits.cmp(&b.commits),
        SortKey::LinesAdded => a.lines_added.cmp(&b.lines_added),
        SortKey::LinesDeleted => a.lines_deleted.cmp(&b.lines_deleted),
        SortKey::LinesDelta => a.lines_delta().cmp(&b.lines_delta()),
        SortKey::BinaryAdded => a.binary_added.cmp(&b.binary_added),
        SortKey::BinaryDeleted => a.binary_deleted.cmp(&b.binary_deleted),
        SortKey::FirstCommit => (a.first_commit.is_empty(), a.first_commit).cmp(&(b.first_commit.is_empty(), b.first_commit)),
        SortKey::LastCommit => (a.last_commit.is_empty(), a.last_commit).cmp(&(b.last_commit.is_empty(), b.last_commit)),
    }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn signed(n: i128) -> String {
    let g = group(u64::try_from(n.unsigned_abs()).unwrap_or(u64::MAX));
    if n < 0 { format!("−{g}") } else { format!("+{g}") }
}

fn day(iso: &str) -> &str {
    if iso.is_empty() { "—" } else { iso.get(..10).unwrap_or(iso) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct View {
    names: NameMode,
    key: SortKey,
    ascending: bool,
    table: bool,
}

impl Default for View {
    fn default() -> Self {
        View { names: NameMode::Username, key: SortKey::FirstCommit, ascending: true, table: false }
    }
}

const TABLE_HEADER_H: f32 = 24.0;
const TABLE_ROW_H: f32 = 22.0;
const SORT_ARROW_W: f32 = 12.0;
const CELL_PAD: f32 = 8.0;

pub fn contributors_ui(ui: &mut Ui, height: f32) {
    contributors_in(ui, CONTRIBUTORS, TOTAL_COMMITS, height);
}

fn contributors_in(ui: &mut Ui, contributors: &[Contributor], total_commits: u64, height: f32) {
    let id = egui::Id::unique("launcher_credits_view");
    let mut v = ui.data_mut(|d| d.get_temp::<View>(id)).unwrap_or_default();
    let t = Tokens::get(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tl!("Show")).small().color(t.muted));
            for m in NameMode::ALL {
                if ui.selectable_label(v.names == m, m.label()).clicked() {
                    v.names = m;
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tl!("Sort")).small().color(t.muted));
            egui::ComboBox::from_id_salt("launcher_credits_sort").selected_text(v.key.label().0).show_ui(ui, |ui| {
                for k in SortKey::ALL {
                    if ui.selectable_label(v.key == k, k.label().0).clicked() {
                        v.key = k;
                        v.ascending = k.default_ascending();
                    }
                }
            });
            if ui.button(if v.ascending { "▲" } else { "▼" }).on_hover_text(tl!("Reverse the order")).clicked() {
                v.ascending = !v.ascending;
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.selectable_label(!v.table, tl!("Grab bag")).clicked() {
                v.table = false;
            }
            if ui.selectable_label(v.table, tl!("Table")).clicked() {
                v.table = true;
            }
        });
    });
    let font_bits = egui::TextStyle::Body.resolve(ui.style()).size.to_bits();
    let list = cached_contributors(ui, id.with("cache"), contributors, v.names, v.key, v.ascending, font_bits);
    let counts = fmt(
        tl!("Contributors: {contributors} · Commits: {commits}"),
        &[("contributors", &group(list.indices.len() as u64)), ("commits", &group(total_commits))],
    );
    ui.label(RichText::new(counts).small().color(t.muted));
    ui.separator();
    let list_h = (height - 64.0).max(120.0);
    if list.indices.is_empty() {
        ui.label(tl!("No contributor data was built into this copy."));
    } else if v.table {
        contributors_table(ui, contributors, &list, &mut v, list_h);
    } else {
        egui::ScrollArea::vertical().id_salt("launcher_credits_bag").auto_shrink([false, false]).max_height(list_h).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 8.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal_wrapped(|ui| {
                for &idx in &list.indices {
                    contributor_link(ui, &contributors[idx], v.names);
                }
            });
        });
    }
    ui.data_mut(|d| d.insert_temp(id, v));
}

#[derive(Clone)]
struct CachedContributors {
    names: NameMode,
    key: SortKey,
    ascending: bool,
    font_bits: u32,
    indices: Vec<usize>,
    widths: Vec<f32>,
}

fn cached_contributors(
    ui: &Ui,
    cache_id: egui::Id,
    contributors: &[Contributor],
    names: NameMode,
    key: SortKey,
    ascending: bool,
    font_bits: u32,
) -> CachedContributors {
    if let Some(cached) = ui.data(|d| d.get_temp::<CachedContributors>(cache_id))
        && cached.names == names
        && cached.key == key
        && cached.ascending == ascending
        && cached.font_bits == font_bits
        && cached.indices.len() == contributors.len()
    {
        return cached;
    }
    let mut indices: Vec<usize> = (0..contributors.len()).collect();
    indices.sort_by(|&a, &b| {
        let ord = compare(&contributors[a], &contributors[b], names, key);
        let ord = if ascending { ord } else { ord.reverse() };
        ord.then_with(|| compare(&contributors[a], &contributors[b], names, SortKey::Name))
            .then_with(|| contributors[a].login.cmp(contributors[b].login))
    });
    let name_strings: Vec<String> = indices.iter().map(|&i| contributors[i].name(names)).collect();
    let widths: Vec<f32> = SortKey::ALL
        .iter()
        .map(|&k| {
            if k == SortKey::Name {
                column_width(ui, k.label().1, name_strings.iter().map(String::as_str)).max(140.0)
            } else {
                let cells: Vec<String> = indices.iter().map(|&i| k.cell(&contributors[i])).collect();
                column_width(ui, k.label().1, cells.iter().map(String::as_str))
            }
        })
        .collect();
    let cached = CachedContributors { names, key, ascending, font_bits, indices, widths };
    ui.data_mut(|d| d.insert_temp(cache_id, cached.clone()));
    cached
}

fn contributor_link(ui: &mut Ui, c: &Contributor, names: NameMode) {
    let url = format!("https://github.com/{}", c.login);
    let r = ui.add(egui::Link::new(c.name(names))).on_hover_text(c.summary());
    if r.clicked() {
        widgets::open_external_link(ui.ctx(), &url);
    }
}

fn text_width(ui: &Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), egui::Color32::WHITE).size().x)
}

fn column_width<'a>(ui: &Ui, header: &str, cells: impl Iterator<Item = &'a str>) -> f32 {
    let body = egui::TextStyle::Body.resolve(ui.style());
    let widest = cells.map(|c| text_width(ui, c, &body)).fold(0.0, f32::max);
    let head = text_width(ui, header, &egui::FontId::new(body.size, crate::theme::semibold())) + SORT_ARROW_W;
    (widest.max(head) + 2.0 * CELL_PAD).ceil()
}

fn credits_table(
    ui: &mut Ui,
    id: impl std::hash::Hash + Copy + std::fmt::Debug,
    widths: &[f32],
    height: f32,
    header: impl FnOnce(egui_extras::TableRow<'_, '_>),
    body: impl FnOnce(egui_extras::TableBody<'_>),
) {
    let body_h = (height - TABLE_HEADER_H - ui.spacing().item_spacing.y).max(TABLE_ROW_H);
    egui::ScrollArea::horizontal().id_salt((id, "h")).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut b = egui_extras::TableBuilder::new(ui)
            .id_salt(id)
            .striped(true)
            .resizable(true)
            .auto_shrink([false, false])
            .min_scrolled_height(body_h)
            .max_scroll_height(body_h)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        for &w in widths {
            b = b.column(egui_extras::Column::initial(w).at_least(48.0).clip(true));
        }
        b.header(TABLE_HEADER_H, header).body(body);
    });
}

fn contributors_table(ui: &mut Ui, contributors: &[Contributor], cached: &CachedContributors, v: &mut View, height: f32) {
    let t = Tokens::get(ui.ctx());
    let names = v.names;
    credits_table(
        ui,
        ("launcher_credits_table", names as u8),
        &cached.widths,
        height,
        |mut header| {
            for k in SortKey::ALL {
                header.col(|ui| {
                    let sort = (v.key == k).then_some(v.ascending);
                    let (long, short) = k.label();
                    if header_cell(ui, &t, short, k.numeric(), Some(sort)).on_hover_text(long).clicked() {
                        if v.key == k {
                            v.ascending = !v.ascending;
                        } else {
                            v.key = k;
                            v.ascending = k.default_ascending();
                        }
                    }
                });
            }
        },
        |body| {
            body.rows(TABLE_ROW_H, cached.indices.len(), |mut row| {
                let Some(&idx) = cached.indices.get(row.index()) else { return };
                let c = &contributors[idx];
                row.col(|ui| {
                    ui.add_space(CELL_PAD);
                    contributor_link(ui, c, names);
                });
                for k in SortKey::ALL.into_iter().skip(1) {
                    row.col(|ui| cell(ui, k.numeric(), &k.cell(c)));
                }
            });
        },
    );
}

fn cell(ui: &mut Ui, numeric: bool, text: &str) {
    let layout = if numeric { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
    ui.with_layout(layout, |ui| {
        ui.add_space(CELL_PAD);
        ui.add(egui::Label::new(text).selectable(false));
    });
}

fn header_cell(ui: &mut Ui, t: &Tokens, label: &str, numeric: bool, sort: Option<Option<bool>>) -> egui::Response {
    let rect = ui.max_rect();
    let resp = ui.allocate_rect(rect, if sort.is_some() { egui::Sense::click() } else { egui::Sense::hover() });
    let resp = if sort.is_some() { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(if sort.is_some() { egui::Role::Button } else { egui::Role::ColumnHeader }, true, label);
        if let Some(Some(asc)) = sort {
            info.current_text_value = Some(if asc { "ascending" } else { "descending" }.to_owned());
        }
        info
    });
    let current = sort.flatten();
    let color = if sort.is_none() || current.is_some() || resp.hovered() || resp.has_focus() { t.ink_strong } else { t.muted };
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), 2.0, egui::Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    }
    let size = egui::TextStyle::Body.resolve(ui.style()).size;
    let galley = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::new(size, crate::theme::semibold()), color);
    let inner = rect.shrink2(egui::vec2(CELL_PAD, 0.0));
    let y = rect.center().y - galley.size().y / 2.0;
    let (text_x, arrow_x) = if numeric {
        let x = inner.right() - galley.size().x;
        (x, x - SORT_ARROW_W / 2.0)
    } else {
        (inner.left(), inner.left() + galley.size().x + SORT_ARROW_W / 2.0)
    };
    ui.painter().galley(egui::pos2(text_x, y), galley, color);
    if let Some(ascending) = current {
        let (c, h) = (egui::pos2(arrow_x, rect.center().y), 3.0);
        let pts = if ascending {
            vec![c + egui::vec2(-h, h * 0.6), c + egui::vec2(h, h * 0.6), c + egui::vec2(0.0, -h * 0.9)]
        } else {
            vec![c + egui::vec2(-h, -h * 0.6), c + egui::vec2(h, -h * 0.6), c + egui::vec2(0.0, h * 0.9)]
        };
        ui.painter().add(egui::Shape::convex_polygon(pts, t.accent, egui::Stroke::NONE));
    }
    let line = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 1.0), rect.max);
    ui.painter().rect_filled(line, 0.0, t.hairline().color);
    resp
}

pub fn models_ui(ui: &mut Ui, height: f32) {
    models_in(ui, MODELS, TOTAL_COMMITS, height);
}

fn percent(commits: u64, total: u64) -> String {
    let p = 100.0 * commits as f64 / total.max(1) as f64;
    if commits > 0 && p < 0.5 { "<1%".into() } else { format!("{:.0}%", p.min(100.0)) }
}

fn model_cells(m: &Model, total: u64) -> [String; 6] {
    [
        m.company.to_string(),
        m.model.to_string(),
        m.version.to_string(),
        group(m.commits),
        percent(m.commits, total),
        format!("+{} / −{}", group(m.lines_added), group(m.lines_deleted)),
    ]
}

fn models_in(ui: &mut Ui, models: &[Model], total_commits: u64, height: f32) {
    if models.is_empty() {
        ui.label(tl!("No model credits were built into this copy."));
        return;
    }
    let t = Tokens::get(ui.ctx());
    let total = total_commits.max(models.iter().map(|m| m.commits).max().unwrap_or(0));
    let heads = [tl!("Company"), tl!("Model"), tl!("Version"), tl!("Commits"), tl!("% of all commits"), tl!("Lines +/−")];
    let rows: Vec<[String; 6]> = models.iter().map(|m| model_cells(m, total)).collect();
    let widths: Vec<f32> = (0..heads.len()).map(|i| column_width(ui, heads[i], rows.iter().filter_map(|r| r.get(i)).map(String::as_str))).collect();
    let numeric = |i: usize| i >= 3;
    credits_table(
        ui,
        "launcher_credits_models",
        &widths,
        height,
        |mut header| {
            for (i, h) in heads.iter().enumerate() {
                header.col(|ui| {
                    header_cell(ui, &t, h, numeric(i), None);
                });
            }
        },
        |body| {
            body.rows(TABLE_ROW_H, rows.len(), |mut row| {
                let Some(cells) = rows.get(row.index()) else { return };
                for (i, text) in cells.iter().enumerate() {
                    row.col(|ui| cell(ui, numeric(i), text));
                }
            });
        },
    );
}
