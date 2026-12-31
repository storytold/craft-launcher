//! The Fonts page's Grid view: one specimen card per family, in even rows.
//!
//! Invariants: the preview size slider sets the type size and the card makes room for it. The
//! specimen is one line, cut on the right only (with an ellipsis), never at the top or bottom.
//! Every card shares one height ([`card_height`]) so rows stay even, and the narrowest card
//! widens with the size ([`min_card_width`]), so a larger preview means fewer columns.

use std::sync::Arc;

use craft_font_manager::Catalog;
use craft_font_manager::store::Installer;
use egui::{Align, Layout, Rect, RichText, Ui, UiBuilder, pos2, vec2};

use super::list::{cell, preview_loading, specimen_line};
use super::{FontGrid, scroll};
use crate::settings::FontSettings;
use crate::theme::Tokens;

const MIN_CARD_HEIGHT: f32 = 156.0;
const MIN_CARD_WIDTH: f32 = 340.0;
const MAX_COLUMNS: f32 = 6.0;
/// The preview size the narrowest card is drawn for. A larger preview widens it in proportion.
const BASE_SIZE: f32 = 28.0;
/// Clear space above and below the specimen line.
const SPECIMEN_PAD: f32 = 18.0;
/// The fixed part under the specimen: the rule, the name and details, and the install status.
const FOOT: f32 = 64.0;

/// The height every card has for a preview of `size` points.
pub(super) fn card_height(size: u16) -> f32 {
    (specimen_line(size) + 2.0 * SPECIMEN_PAD + FOOT).max(MIN_CARD_HEIGHT)
}

/// The narrowest a card may be for a preview of `size` points.
pub(super) fn min_card_width(size: u16) -> f32 {
    MIN_CARD_WIDTH * (f32::from(size) / BASE_SIZE).max(1.0)
}

/// How many cards share a row `width` wide, with `gap` between them.
pub(super) fn columns(width: f32, size: u16, gap: f32) -> usize {
    ((width + gap) / (min_card_width(size) + gap)).floor().clamp(1.0, MAX_COLUMNS) as usize
}

impl FontGrid {
    /// Draws the cards for the families at `shown`, with `sample` as each card's specimen.
    pub(super) fn cards(
        &mut self,
        ui: &mut Ui,
        catalog: &Arc<Catalog>,
        store: &Arc<dyn Installer>,
        settings: &mut FontSettings,
        shown: &[usize],
        sample: &str,
    ) {
        let t = Tokens::get(ui.ctx());
        // The same gaps as the Apps grid.
        let gap = crate::catalog_layout::CatalogLayout::gap(ui.ctx().content_rect().width());
        let row_gap = crate::card_parts::CARD_ROW_GAP;
        let columns = columns(ui.available_width(), settings.size, gap);
        let width = (ui.available_width() - (columns - 1) as f32 * gap) / columns as f32;
        let height = card_height(settings.size);
        ui.add_space(18.0);
        let held = egui::Id::unique("font-library-held");
        let layout = scroll::Layout { columns, pitch: height + row_gap };
        // The page shell scrolls; only the rows in sight are drawn.
        let rows = scroll::rows(ui, held, layout, height, shown.len().div_ceil(columns));
        {
            for row in rows.range.clone() {
                let Some(items) = shown.get(row * columns..((row + 1) * columns).min(shown.len())) else {
                    continue;
                };
                let area = rows.rect(row);
                for (column, i) in items.iter().enumerate() {
                    let Some(item) = self.families.get(*i).cloned() else {
                        continue;
                    };
                    let (family, loading) = self.typeface(ui, catalog, &item);
                    let rect = Rect::from_min_size(area.min + vec2((width + gap) * column as f32, 0.0), vec2(width, height));
                    let hover_id = ui.scope_id().with(("font-card-hit", &item.family, &item.source));
                    let _ = ui.interact(rect, hover_id, egui::Sense::hover());
                    let hover = crate::card_parts::hover(ui, rect, ("font-card-hover", &item.family, &item.source));
                    crate::card_parts::surface(ui, rect, hover, false);
                    let mut card = ui.new_child(UiBuilder::new().id_salt(("font-preview", &item.family, &item.source)).max_rect(rect.shrink(20.0)));
                    // The fixed parts hang from the card's bottom edge; the specimen has the rest.
                    let rule = rect.bottom() - FOOT;
                    let preview = Rect::from_min_max(rect.min + vec2(18.0, 0.0), pos2(rect.right() - 54.0, rule));
                    cell(&mut card, preview, Layout::left_to_right(Align::Center), "specimen", |ui| {
                        let mut specimen =
                            egui::text::LayoutJob::simple_singleline(sample.to_owned(), egui::FontId::new(f32::from(settings.size), family), t.ink);
                        specimen.wrap = egui::text::TextWrapping::truncate_at_width(preview.width());
                        ui.add(egui::Label::new(specimen)).on_hover_text(sample);
                    });
                    let star = Rect::from_min_size(rect.right_top() + vec2(-45.0, 11.0), egui::Vec2::splat(32.0));
                    Self::favourite(&mut card, star, &item, settings, &t);
                    if loading {
                        // Below the star, outside the specimen bounds, so the text keeps its layout.
                        let mark = Rect::from_min_size(pos2(star.center().x - 12.0, star.bottom() + 6.0), vec2(24.0, 24.0));
                        preview_loading(&mut card, mark, &t, &item.family);
                    }
                    let inner = rect.shrink(20.0);
                    crate::boxes::rule_at(&card, inner.x_range(), rule + 1.0);
                    let metadata = Rect::from_min_max(pos2(rect.left() + 18.0, rule + 12.0), rect.right_bottom() - vec2(116.0, 10.0));
                    card.scope_builder(UiBuilder::new().max_rect(metadata), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::Label::new(RichText::new(&item.family).strong()).truncate());
                        let styles = crate::i18n::fmt(tl!("{count} styles"), &[("count", &item.styles_count.to_string())]);
                        let mut details = Vec::with_capacity(4);
                        if !item.category.is_empty() {
                            details.push(item.category.as_str());
                        }
                        details.push(&styles);
                        if item.variable {
                            details.push(tl!("Variable"));
                        }
                        details.push(&item.source);
                        let info = details.join(" · ");
                        ui.add(egui::Label::new(RichText::new(&info).small().color(t.muted)).truncate()).on_hover_text(info);
                    });
                    let action = Rect::from_min_size(rect.right_bottom() - vec2(110.0, 46.0), vec2(92.0, 32.0));
                    card.scope_builder(UiBuilder::new().max_rect(action).layout(Layout::right_to_left(Align::Center)), |ui| {
                        self.status(ui, &item, store, action.size());
                    });
                }
            }
        }
        crate::sheet::end_space(ui, 24.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gap between cards, as the page passes one in.
    const GAP: f32 = 20.0;

    #[test]
    fn a_card_always_has_room_for_the_specimen_line() {
        for size in 12..=120 {
            let room = card_height(size) - FOOT;
            assert!(room >= specimen_line(size), "{size} pt: a {} px line in {room} px", specimen_line(size));
            assert!(card_height(size) >= MIN_CARD_HEIGHT);
        }
        assert!(card_height(120) > card_height(28), "the card grows for a large preview");
    }

    #[test]
    fn a_larger_preview_never_adds_columns_and_ends_at_one() {
        for width in [700.0, 1100.0, 1400.0, 2400.0] {
            let counts: Vec<_> = (12..=120).map(|size| columns(width, size, GAP)).collect();
            assert!(counts.windows(2).all(|pair| pair[1] <= pair[0]), "{width}: {counts:?}");
            assert!(counts.iter().all(|count| *count >= 1));
        }
        assert!(columns(1400.0, 28, GAP) > columns(1400.0, 64, GAP));
        assert_eq!(columns(1400.0, 120, GAP), 1, "the largest preview gets the full width");
    }

    #[test]
    fn cards_in_a_row_are_never_narrower_than_the_size_asks() {
        for size in [12, 28, 48, 96] {
            for width in [900.0, 1400.0, 2000.0] {
                let count = columns(width, size, GAP);
                let card = (width - (count - 1) as f32 * GAP) / count as f32;
                assert!(count == 1 || card >= min_card_width(size), "{size} pt in {width}: {count} cards of {card}");
            }
        }
    }
}
