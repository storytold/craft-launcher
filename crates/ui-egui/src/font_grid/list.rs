//! The Fonts page's List view: one framed table, a heading row and one row per family
//! (FONT | PREVIEW | STYLES & SOURCE | STATUS), drawn from the same filtered families as the grid.
//!
//! Also holds the two controls a card and a row share, the favourite star and the install status,
//! so both views install and favourite a family in exactly one way.
//!
//! Invariants: columns never overlap and never leave the frame at any width ([`columns`]); a row
//! is at least [`MIN_ROW_H`] tall and grows with the preview size so the specimen is never cut
//! vertically. Colours come only from [`Tokens`].

use std::sync::Arc;

use craft_font_manager::Catalog;
use craft_font_manager::store::Installer;
use egui::{Align, Layout, Rangef, Rect, RichText, Ui, UiBuilder, pos2, vec2};

use super::{FontGrid, LibraryFamily, scroll};
use crate::settings::FontSettings;
use crate::table::HEADER_H;
use crate::theme::Tokens;
use crate::widgets;

const MIN_ROW_H: f32 = 54.0;
/// Space above and below the specimen line in a row: 54 px rows at the default 28 pt preview,
/// as epic #1803 (P4-5) asks. The design's Fonts / List frame draws 80 px rows.
const ROW_PAD: f32 = 9.0;
/// Clear space under the table, at the end of the page.
const BOTTOM_GAP: f32 = 24.0;
const PAD: f32 = 24.0;
const NAME_W: f32 = 220.0;
const NAME_GAP: f32 = 20.0;
const PREVIEW_GAP: f32 = 36.0;
const STYLES_W: f32 = 200.0;
const STYLES_GAP: f32 = 20.0;
const STAR: f32 = 32.0;
const STAR_GAP: f32 = 12.0;
const STATUS_W: f32 = 120.0;
const STATUS_H: f32 = 32.0;
/// Right inset of the status column: the padding plus room for the scroll bar.
const END_PAD: f32 = 36.0;
/// Below this frame width the STYLES & SOURCE column gives its room to the preview.
const STYLES_FROM: f32 = 900.0;

/// The horizontal extent of each column inside a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Columns {
    name: Rangef,
    preview: Rangef,
    styles: Option<Rangef>,
    star: Rangef,
    status: Rangef,
}

/// Lays the columns out from both edges of `frame`: name on the left, status, star and styles on
/// the right, and the preview takes what is left (nothing, on a very narrow frame).
pub(super) fn columns(frame: Rangef) -> Columns {
    let width = frame.span();
    let status_max = (frame.max - END_PAD).max(frame.min);
    let status = Rangef::new((status_max - STATUS_W).max(frame.min), status_max);
    let star = Rangef::new((status.min - STAR_GAP - STAR).max(frame.min), (status.min - STAR_GAP).max(frame.min));
    let styles = (width >= STYLES_FROM).then(|| Rangef::new(star.min - STYLES_GAP - STYLES_W, star.min - STYLES_GAP));
    let right = styles.map_or(star.min, |s| s.min);
    let name_min = (frame.min + PAD).min(right);
    let name = Rangef::new(name_min, (name_min + NAME_W.min(width * 0.3)).min(right));
    let preview_min = (name.max + NAME_GAP).min(right);
    let preview = Rangef::new(preview_min, (right - PREVIEW_GAP).max(preview_min));
    Columns { name, preview, styles, star, status }
}

/// The height one specimen line is given at `size` points, in a row and in a card.
pub(super) fn specimen_line(size: u16) -> f32 {
    (f32::from(size) * 1.3).round()
}

/// A row's height for a preview of `size` points.
pub(super) fn row_height(size: u16) -> f32 {
    (specimen_line(size) + 2.0 * ROW_PAD).max(MIN_ROW_H)
}

/// `text` with its first letter in upper case: the index's categories are lower case.
fn sentence_case(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// A child of `ui` confined to `rect`; `salt` keeps the ids of its widgets apart from other rows'.
pub(super) fn cell<R>(ui: &mut Ui, rect: Rect, layout: Layout, salt: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout));
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    add(&mut child)
}

/// A small spinner marking a preview of `family` that is still loading, with an accessible name
/// that includes the family and hover text. It takes no layout space; the caller places it
/// outside the specimen bounds.
pub(super) fn preview_loading(ui: &mut Ui, rect: Rect, t: &Tokens, family: &str) {
    let response = ui.interact(rect, ui.scope_id().with("preview-loading"), egui::Sense::hover());
    egui::Spinner::new().size(14.0).color(t.muted).paint_at(ui, Rect::from_center_size(rect.center(), egui::Vec2::splat(14.0)));
    let loading = tl!("Loading…");
    let name = format!("{loading} · {family}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &name));
    response.on_hover_text(loading);
}

impl FontGrid {
    /// The favourite star at `rect`, lit while the family is a favourite.
    pub(super) fn favourite(ui: &mut Ui, rect: Rect, item: &LibraryFamily, settings: &mut FontSettings, t: &Tokens) {
        let Some(star) = crate::icons::glyph("star") else { return };
        let active = settings.favourites.contains(&item.family);
        let tint = if active { t.accent_ink } else { t.muted };
        let button = egui::Button::image(egui::Image::new(star).fit_to_exact_size(egui::Vec2::splat(18.0)).tint(tint)).selected(active);
        let response = ui.put(rect, button).accessible_name(format!("{} · {}", tl!("Favorites"), item.family));
        if response.clicked() {
            if active {
                settings.favourites.remove(&item.family);
            } else {
                settings.favourites.insert(item.family.clone());
            }
        }
    }

    /// The family's install status in the caller's layout: quiet "Installed" text, a spinner
    /// while this family installs, or an Install button of `size`.
    pub(super) fn status(&mut self, ui: &mut Ui, item: &LibraryFamily, store: &Arc<dyn Installer>, size: egui::Vec2) {
        if item.installed {
            ui.label(RichText::new(tl!("Installed")).small().color(Tokens::get(ui.ctx()).muted));
        } else if self.job.as_ref().is_some_and(|(name, _)| name == &item.family) {
            crate::widgets::busy_spinner(ui, None, None);
        } else {
            let enabled = self.job.is_none() && self.index.is_some() && self.downloads_allowed;
            let install =
                ui.add_enabled_ui(enabled, |ui| widgets::sized_button(ui, tl!("Install"), tl!("Install"), widgets::Kind::Primary, size)).inner;
            if install.clicked() {
                self.start(item, store, ui.ctx());
            }
        }
    }

    /// Draws the framed table for the families at `shown`, with `sample` as each row's specimen.
    pub(super) fn list(
        &mut self,
        ui: &mut Ui,
        catalog: &Arc<Catalog>,
        store: &Arc<dyn Installer>,
        settings: &mut FontSettings,
        shown: &[usize],
        sample: &str,
    ) {
        let t = Tokens::get(ui.ctx());
        let row_h = row_height(settings.size);
        // The frame, heading row, dividers and row hover every table shares (`table.rs`). This
        // table places its own columns from edge to edge, so the frame adds no side room.
        crate::table::frame(ui, 0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), egui::Sense::hover());
            let cols = columns(head.x_range());
            crate::table::header_band(ui, head);
            let headings = [
                (Some(cols.name), tl!("Font")),
                (Some(cols.preview), tl!("Preview")),
                (cols.styles, tl!("Styles & source")),
                (Some(cols.status), tl!("Status")),
            ];
            for (range, label) in headings {
                let Some(mut range) = range.filter(|range| range.span() > 0.0) else { continue };
                if range == cols.status {
                    // Over the centred "Installed" text and Install button.
                    let width = widgets::hud_galley(ui, label, t.table_heading()).size().x.min(range.span());
                    range = Rangef::new(range.center() - width / 2.0, range.center() + width / 2.0);
                }
                cell(ui, Rect::from_x_y_ranges(range, head.y_range()), Layout::left_to_right(Align::Center), ("font-list-heading", label), |ui| {
                    crate::table::heading(ui, label);
                });
            }
            let held = egui::Id::unique("font-list-held");
            let layout = scroll::Layout { columns: 1, pitch: row_h };
            // The page shell scrolls; only the rows in sight are drawn.
            let rows = scroll::rows(ui, held, layout, row_h, shown.len());
            {
                for row in rows.range.clone() {
                    let Some(item) = shown.get(row).and_then(|i| self.families.get(*i)).cloned() else { continue };
                    let area = rows.rect(row);
                    let hover_id = ui.scope_id().with(("font-list-hover", &item.family, &item.source));
                    let _ = ui.interact(area, hover_id, egui::Sense::hover());
                    crate::table::row_hover(ui, area);
                    if row + 1 < shown.len() {
                        crate::table::rule(ui, area.x_range(), area.bottom());
                    }
                    let salt = ("font-list-row", item.family.as_str(), item.source.as_str());
                    cell(ui, area, Layout::left_to_right(Align::Center), salt, |ui| {
                        self.row(ui, area, cols, catalog, store, settings, &item, sample, &t)
                    });
                }
            }
        });
        ui.add_space(BOTTOM_GAP);
    }

    #[expect(clippy::too_many_arguments, reason = "one row reads the shared catalog, store and settings and the row's own geometry")]
    fn row(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        cols: Columns,
        catalog: &Arc<Catalog>,
        store: &Arc<dyn Installer>,
        settings: &mut FontSettings,
        item: &LibraryFamily,
        sample: &str,
        t: &Tokens,
    ) {
        let centred =
            |range: Rangef, height: f32| Rect::from_x_y_ranges(range, Rangef::new(area.center().y - height / 2.0, area.center().y + height / 2.0));
        let stacked = Layout::top_down(Align::Min);

        cell(ui, centred(cols.name, 40.0), stacked, "name", |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let name = RichText::new(&item.family).size(14.0).family(crate::theme::semibold()).color(t.ink);
            ui.add(egui::Label::new(name).truncate()).on_hover_text(&item.family);
            let category = sentence_case(&item.category);
            let kind: Vec<&str> =
                [category.as_str(), if item.variable { tl!("Variable") } else { "" }].into_iter().filter(|s| !s.is_empty()).collect();
            if !kind.is_empty() {
                ui.add(egui::Label::new(RichText::new(kind.join(" · ")).size(11.5).color(t.muted)).truncate());
            }
        });

        if cols.preview.span() > 0.0 {
            let (family, loading) = self.typeface(ui, catalog, item);
            let rect = Rect::from_x_y_ranges(cols.preview, area.y_range());
            cell(ui, rect, Layout::left_to_right(Align::Center), "preview", |ui| {
                let mut specimen =
                    egui::text::LayoutJob::simple_singleline(sample.to_owned(), egui::FontId::new(f32::from(settings.size), family), t.ink);
                specimen.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
                ui.add(egui::Label::new(specimen)).on_hover_text(sample);
            });
            if loading {
                // Centred in the gap after the preview column, outside the specimen bounds.
                let mark = Rect::from_min_size(pos2(rect.right() + (PREVIEW_GAP - 24.0) / 2.0, rect.center().y - 12.0), vec2(24.0, 24.0));
                preview_loading(ui, mark, t, &item.family);
            }
        }

        if let Some(styles) = cols.styles {
            cell(ui, centred(styles, 34.0), stacked, "styles", |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let count = crate::i18n::fmt(tl!("{count} styles"), &[("count", &item.styles_count.to_string())]);
                ui.add(egui::Label::new(RichText::new(count).size(12.5).color(t.muted)).truncate());
                ui.add(egui::Label::new(RichText::new(&item.source).size(11.5).color(t.muted)).truncate()).on_hover_text(&item.source);
            });
        }

        if cols.star.span() >= STAR {
            Self::favourite(ui, centred(cols.star, STAR), item, settings, t);
        }

        let status = centred(cols.status, STATUS_H);
        cell(ui, status, Layout::centered_and_justified(egui::Direction::LeftToRight), "status", |ui| self.status(ui, item, store, status.size()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_stay_ordered_and_inside_the_frame_at_every_width() {
        for width in (160..=2880).step_by(40) {
            let frame = Rangef::new(40.0, 40.0 + width as f32);
            let c = columns(frame);
            let mut ordered = vec![c.name, c.preview];
            ordered.extend(c.styles);
            ordered.extend([c.star, c.status]);
            for range in &ordered {
                assert!(range.min <= range.max, "{width}: {range:?} is inverted");
                assert!(range.min >= frame.min && range.max <= frame.max, "{width}: {range:?} leaves {frame:?}");
            }
            for pair in ordered.windows(2) {
                assert!(pair[0].max <= pair[1].min, "{width}: {:?} overlaps {:?}", pair[0], pair[1]);
            }
        }
    }

    #[test]
    fn a_narrow_frame_gives_the_styles_column_to_the_preview() {
        let wide = columns(Rangef::new(0.0, 1360.0));
        let narrow = columns(Rangef::new(0.0, 800.0));
        assert!(wide.styles.is_some() && narrow.styles.is_none());
        assert!(narrow.preview.span() > 0.0, "the preview keeps room once the styles column is gone");
    }

    #[test]
    fn rows_grow_with_the_preview_size_and_never_shrink_below_the_minimum() {
        assert!(row_height(8) >= MIN_ROW_H);
        assert!(row_height(64) > row_height(28));
        assert!(row_height(120) > f32::from(120_u16), "the largest specimen fits inside its row");
    }
}
