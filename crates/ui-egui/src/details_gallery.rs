//! The Gallery tab of an app's details: every picture at once, as tiles of two sizes (one large
//! lead with smaller ones beside it, then rows), each of which opens the enlarged view.
//!
//! Invariants: every tile keeps the pictures' own shape ([`SHOT_ASPECT`]), so nothing is cropped
//! or stretched; the tiles fill the tab's width exactly and never overlap; the lead block's two
//! columns end on the same line. The layout is a pure function of the count and the width
//! ([`bento`]), so it is tested without a window.

use artcraft_launcher_core::details::AppDetails;
use egui::{CornerRadius, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::app::LauncherUi;
use crate::details::{SHOT_ASPECT, placeholder};
use crate::i18n::{current, tr_ctx};
use crate::theme::Tokens;
use crate::widgets;

/// The space between two tiles.
const GAP: f32 = 8.0;

/// Where `count` pictures go in a tab `width` wide, from the tab's top-left corner.
///
/// One or two pictures share a row. From three, the first is the lead at the left with two or
/// three smaller ones stacked beside it, and the rest follow in rows of three (two in the last
/// row when two are left). Three are stacked instead of two whenever that leaves full rows, so no
/// row ever holds a single picture.
pub(crate) fn bento(count: usize, width: f32) -> Vec<Rect> {
    let mut tiles = Vec::with_capacity(count);
    if count == 0 || width <= 0.0 {
        return tiles;
    }
    // A row of `n` equal tiles at `top`; returns where the next row starts.
    let row = |tiles: &mut Vec<Rect>, top: f32, n: usize| {
        let w = (width - GAP * (n as f32 - 1.0)) / n as f32;
        let h = w * SHOT_ASPECT;
        for i in 0..n {
            tiles.push(Rect::from_min_size(pos2(i as f32 * (w + GAP), top), vec2(w, h)));
        }
        top + h + GAP
    };
    let stacked = match count {
        1 | 2 => 0,
        n if (n - 3) % 3 == 1 => 3,
        _ => 2,
    };
    if stacked == 0 {
        row(&mut tiles, 0.0, count);
        return tiles;
    }
    // The stacked tiles and the gaps between them are exactly as tall as the lead:
    // s·b·r + (s − 1)·g = a·r, with a + g + b = width.
    let s = stacked as f32;
    let small = (width - GAP - (s - 1.0) * GAP / SHOT_ASPECT) / (s + 1.0);
    let lead = width - GAP - small;
    tiles.push(Rect::from_min_size(pos2(0.0, 0.0), vec2(lead, lead * SHOT_ASPECT)));
    for i in 0..stacked {
        tiles.push(Rect::from_min_size(pos2(lead + GAP, i as f32 * (small * SHOT_ASPECT + GAP)), vec2(small, small * SHOT_ASPECT)));
    }
    let mut top = lead * SHOT_ASPECT + GAP;
    let mut left = count - 1 - stacked;
    while left > 0 {
        let n = if left == 2 { 2 } else { 3 };
        top = row(&mut tiles, top, n);
        left -= n;
    }
    tiles
}

impl LauncherUi {
    /// The app's pictures as tiles. A click (or Enter on the focused tile) opens that picture
    /// enlarged, where ← and → flip through the rest. A picture that hasn't arrived keeps its
    /// tile, so nothing moves when it does.
    pub(crate) fn gallery(&mut self, ui: &mut Ui, details: &AppDetails, t: &Tokens) {
        let width = ui.available_width().floor();
        let tiles = bento(details.shots.len(), width);
        let height = tiles.iter().map(Rect::bottom).fold(0.0, f32::max);
        if tiles.is_empty() {
            return;
        }
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        for (i, (shot, tile)) in details.shots.iter().zip(tiles).enumerate() {
            let rect = tile.translate(area.min.to_vec2());
            let Some(source) = self.picture_source(details.id, shot.key) else {
                if i == 0 {
                    // Only the lead is large enough for the words.
                    let failed = self.failure(details.id, shot.key);
                    placeholder(ui, rect, Id::unique("gallery-placeholder"), failed, t, false);
                } else {
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.sunken);
                }
                ui.painter().rect_stroke(rect, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
                continue;
            };
            let tile = ui.put(rect, egui::Image::new(source).fit_to_exact_size(rect.size()).sense(Sense::click()));
            let stroke = if tile.hovered() || tile.has_focus() { Stroke::new(1.0, t.line_strong) } else { t.hairline() };
            ui.painter().rect_stroke(rect, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
            widgets::paint_focus(ui, &tile, t);
            let caption = tr_ctx(current(), details.id, shot.caption);
            let name = format!("{}: {caption}", tl!("Enlarge picture"));
            tile.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            let from = tile.id;
            if tile.on_hover_cursor(egui::CursorIcon::ZoomIn).on_hover_text(caption).clicked() {
                self.detail_shot = i;
                self.detail_zoom = true;
                self.detail_zoom_from = Some(from);
                self.detail_zoom_focus = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For every count a page could have and a narrow and a wide tab: one tile per picture, all
    /// inside the tab and in the pictures' shape, none overlapping, the full width used, and the
    /// lead block's two columns ending together.
    #[test]
    fn tiles_fill_the_width_without_overlapping() {
        for width in [320.0, 1072.0] {
            for count in 1..=12 {
                let tiles = bento(count, width);
                assert_eq!(tiles.len(), count, "{count} at {width}");
                let right = tiles.iter().map(|tile| tile.right()).fold(0.0, f32::max);
                assert!((right - width).abs() < 0.01, "{count} at {width}: {right}");
                for (i, tile) in tiles.iter().enumerate() {
                    assert!(tile.left() >= 0.0 && tile.right() <= width + 0.01, "{count} at {width}: {tile:?}");
                    assert!((tile.height() - tile.width() * SHOT_ASPECT).abs() < 0.01, "{count} at {width}: {tile:?}");
                    for other in &tiles[i + 1..] {
                        assert!(!tile.shrink(0.01).intersects(other.shrink(0.01)), "{count} at {width}: {tile:?} {other:?}");
                    }
                }
                if count >= 3 {
                    let lead = tiles[0];
                    let beside = tiles.iter().skip(1).filter(|tile| tile.top() < lead.bottom() - 0.01);
                    let bottom = beside.clone().map(|tile| tile.bottom()).fold(0.0, f32::max);
                    assert!((bottom - lead.bottom()).abs() < 0.01, "{count} at {width}: {bottom} {}", lead.bottom());
                    assert!(beside.clone().all(|tile| tile.width() < lead.width()), "{count} at {width}");
                    // No row is left with a single picture.
                    let last_top = tiles[count - 1].top();
                    assert!(tiles.iter().filter(|tile| (tile.top() - last_top).abs() < 0.01).count() >= 2 || count == 3 || count == 4, "{count}");
                }
            }
        }
    }

    #[test]
    fn nothing_is_laid_out_without_pictures_or_room() {
        assert!(bento(0, 800.0).is_empty());
        assert!(bento(3, 0.0).is_empty());
    }
}
