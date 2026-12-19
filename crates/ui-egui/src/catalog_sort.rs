//! Clickable catalog headings, using the same typography as the other table labels.

use egui::{Response, Sense, Stroke, Ui, vec2};

use crate::theme::Tokens;
use crate::widgets;

/// `direction` is present only on the active column; true means descending.
pub(crate) fn header(ui: &mut Ui, label: &str, direction: Option<bool>) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let color = if direction.is_some() || response.hovered() { t.accent_ink } else { t.table_heading() };
    let galley = widgets::hud_galley(ui, label, color);
    let text_rect = rect.with_max_x(rect.right() - 18.0);
    ui.painter().with_clip_rect(ui.clip_rect().intersect(text_rect)).galley(
        egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley.clone(),
        color,
    );
    if let Some(descending) = direction {
        let center = egui::pos2((rect.left() + galley.size().x + 10.0).min(rect.right() - 7.0), rect.center().y);
        let y = if descending { 2.0 } else { -2.0 };
        ui.painter().add(egui::Shape::line(vec![center + vec2(-3.0, -y), center + vec2(0.0, y), center + vec2(3.0, -y)], Stroke::new(1.5, color)));
    }
    widgets::paint_focus(ui, &response, &t);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, label);
        info.current_text_value = direction.map(|descending| if descending { tl!("Descending") } else { tl!("Ascending") }.to_owned());
        info
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tl!("Sort"))
}
