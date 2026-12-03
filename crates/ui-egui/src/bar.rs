//! Toolbar controls: the refresh button.
//!
//! Invariants: every colour comes from [`Tokens`]; nothing here owns state, the caller passes the
//! value in.

use egui::{CornerRadius, Rect, Sense, Ui, vec2};

use crate::theme::Tokens;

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
    if resp.has_focus() {
        p.rect_stroke(rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !busy, tip));
    let resp = resp.on_hover_text(tip);
    if busy { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) }
}
