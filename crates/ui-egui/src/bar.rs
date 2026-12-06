//! Toolbar controls the catalogue pages share: the view button, the dropdown style, the refresh
//! button, Update all, the card order's lock and a plain icon button. A page supplies only labels,
//! choices and state; a new toolbar control goes here, not into one page.
//!
//! Invariants: every control is [`H`] tall; every colour comes from [`Tokens`]; nothing here owns
//! state, the caller passes the value in; every control exposes its visible label or its tip.

use egui::{CornerRadius, Rect, Sense, Ui, vec2};

use crate::theme::Tokens;

/// The height of every toolbar control.
pub(crate) const H: f32 = 36.0;

/// The View button: a square holding `glyph`, the icon of the view shown now. Its accessible
/// name is "View" with `current` as its value; the hover text names `current` and `next`, the
/// view a click moves to. The caller changes the view on a click.
pub(crate) fn view_button(ui: &mut Ui, glyph: &str, current: &str, next: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(H, H), Sense::click());
    ui.painter().rect(rect, CornerRadius::ZERO, if response.hovered() { t.hover } else { t.control }, t.hairline(), egui::StrokeKind::Inside);
    if let Some(icon) = crate::icons::glyph(glyph) {
        egui::Image::new(icon).tint(t.ink).paint_at(ui, Rect::from_center_size(rect.center(), vec2(17.0, 17.0)));
    }
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("View"));
        info.current_text_value = Some(current.to_string());
        info
    });
    response.on_hover_text(format!("{current} → {next}"))
}

/// Makes the dropdowns drawn in `ui` toolbar controls: the sunken fill, the same hairline as the
/// tabs beside them (egui's own widget border is the strong line, which read as bold there:
/// Jeremy, 05/12) and [`H`] tall. Call it inside a `ui.scope`.
pub(crate) fn dropdown_style(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.weak_bg_fill = t.sunken;
    widgets.inactive.bg_fill = t.sunken;
    (widgets.inactive.bg_stroke, widgets.hovered.bg_stroke, widgets.open.bg_stroke) = (t.hairline(), t.hairline(), t.hairline());
    ui.spacing_mut().interact_size.y = H;
}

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

/// The card order's lock, joined to Sort: a square filled like the Sort box, inverted while the
/// order is unlocked (Jeremy, 05/12: unlocked is the lit state), with a closed or an open padlock
/// so colour is not the only sign. `name` is its accessible name, selected while unlocked; `tip`
/// says what a click does.
pub fn lock_toggle(ui: &mut Ui, locked: bool, name: &str, tip: &str) -> egui::Response {
    use crate::widgets::Glyph;
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    let (fill, ink) = match (locked, resp.hovered()) {
        (false, _) => (t.invert_bg, t.invert_fg),
        (true, true) => (t.hover, t.ink_strong),
        (true, false) => (t.sunken, t.muted),
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, fill);
    p.rect_stroke(rect, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
    crate::widgets::paint_glyph(p, rect, if locked { Glyph::Lock } else { Glyph::LockOpen }, ink);
    crate::widgets::paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), !locked, name));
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
