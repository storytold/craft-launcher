//! Toolbar controls: the refresh button, Update all and a plain icon button.
//!
//! Invariants: every colour comes from [`Tokens`]; nothing here owns state, the caller passes the
//! value in.

use egui::{CornerRadius, Rect, Sense, Ui, vec2};

use crate::theme::Tokens;

/// A square icon control in the same hairline box as the refresh control, lit the same way on
/// hover. `glyph` is a name [`crate::icons::glyph`] knows; `tip` is its accessible name and hover text.
pub fn icon_button(ui: &mut Ui, glyph: &str, tip: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let size = 36.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, if hovered { t.hover } else { t.control });
    p.rect_stroke(rect, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
    if let Some(icon) = crate::icons::glyph(glyph) {
        egui::Image::new(icon)
            .tint(if hovered { t.ink_strong } else { t.muted })
            .paint_at(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)));
    }
    crate::widgets::paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tip));
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The toolbar's Update all button, joined to the refresh control on its right. The Apps and
/// Nightly toolbars both draw it; each page starts its own updates on a click. `updates` is how
/// many apps it would update.
pub fn update_all_button(ui: &mut Ui, updates: usize) -> egui::Response {
    use crate::i18n::fmt;
    let count = updates.to_string();
    let label = if updates == 1 { tl!("Update 1 app").to_string() } else { fmt(tl!("Update all ({count})"), &[("count", &count)]) };
    // The button shows "Update all", so its accessible name starts with that caption.
    let name = fmt(tl!("Update all ({count})"), &[("count", &count)]);
    let size = vec2(104.0 + crate::widgets::JOINED_OVERLAP, 36.0);
    crate::widgets::sized_button(ui, tl!("Update all"), &name, crate::widgets::Kind::Toolbar, size).on_hover_text(label)
}

/// The refresh control: a 36 px square in a hairline box. While `busy` it shows a spinner and
/// ignores clicks.
pub fn refresh_button(ui: &mut Ui, tip: &str, busy: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let size = 36.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), if busy { Sense::hover() } else { Sense::click() });
    let hovered = resp.hovered() && !busy;
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, if hovered { t.hover } else { t.control });
    p.rect_stroke(rect, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
    if busy {
        egui::Spinner::new().size(16.0).color(t.muted).paint_at(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)));
    } else if let Some(icon) = crate::icons::glyph("refresh-cw") {
        egui::Image::new(icon)
            .tint(if hovered { t.ink_strong } else { t.muted })
            .paint_at(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)));
    }
    crate::widgets::paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !busy && ui.is_enabled(), tip));
    let resp = resp.on_hover_text(tip);
    if busy { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) }
}
