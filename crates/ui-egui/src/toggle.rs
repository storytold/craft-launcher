//! The launcher's on/off switch: a square `40 × 24` track with a `20 × 20` knob (design system
//! v1.0, `INV-01`: no rounded corners, toggle switches included).
//!
//! It replaces `ui.checkbox` for settings and filters. Invariants:
//! - The knob's side carries the state as well as the track colour, so colour is never the only
//!   signal (standards/accessibility.md).
//! - The track and its label are one target: clicking either, or Space/Enter with focus, flips it.
//! - Assistive technology sees a `Switch` named after its visible label, with its on/off state.
//! - Colours come only from [`Tokens`] (`toggle_track_on`, `toggle_track_off`, `toggle_knob`).

use egui::{CornerRadius, Rect, Response, Sense, Stroke, Ui, Widget, WidgetText, vec2};

use crate::theme::Tokens;

/// The track's size.
pub const TRACK: egui::Vec2 = vec2(40.0, 24.0);
/// The knob's inset from the track's edge.
const INSET: f32 = 2.0;

/// An on/off switch with a label to its right. Use like `egui::Checkbox`:
/// `ui.add(Toggle::new(&mut on, tl!("Label")))`, or `ui.add_enabled(false, ...)` to disable it.
pub struct Toggle<'a> {
    on: &'a mut bool,
    text: WidgetText,
}

impl<'a> Toggle<'a> {
    pub fn new(on: &'a mut bool, text: impl Into<WidgetText>) -> Self {
        Self { on, text: text.into() }
    }
}

/// The track, then the label, laid out like a checkbox row so swapping one for the other keeps
/// the settings columns aligned.
impl Widget for Toggle<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { on, text } = self;
        let t = Tokens::get(ui.ctx());
        let gap = ui.spacing().icon_spacing;
        let wrap_width = (ui.available_width() - TRACK.x - gap).max(0.0);
        let galley = text.into_galley(ui, None, wrap_width, egui::TextStyle::Body);
        let size = vec2(TRACK.x + gap + galley.size().x, TRACK.y.max(galley.size().y));
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        let label = galley.text().to_owned();
        let state = *on;
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), state, &label));

        if ui.is_rect_visible(rect) {
            let track = Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - TRACK.y / 2.0), TRACK);
            paint_track(ui, &response, track, state, &t);
            let text_pos = egui::pos2(track.right() + gap, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(text_pos, galley, t.ink);
        }
        response
    }
}

/// The track, the knob at the side `on` names (eased), and the focus ring. Shared with rows that
/// lay out their own label, such as the Fonts "Variable fonts only" row.
pub(crate) fn paint_track(ui: &Ui, response: &Response, track: Rect, on: bool, t: &Tokens) {
    let travel = ui.ctx().animate_bool_responsive(response.id, on);
    let fill = if on { t.toggle_track_on } else { t.toggle_track_off };
    let painter = ui.painter();
    painter.rect_filled(track, CornerRadius::ZERO, fill);
    if response.hovered() && ui.is_enabled() {
        painter.rect_stroke(track, CornerRadius::ZERO, Stroke::new(1.0, t.hover_border), egui::StrokeKind::Inside);
    }
    let knob_side = TRACK.y - 2.0 * INSET;
    let x = egui::lerp(track.left() + INSET..=track.right() - INSET - knob_side, travel);
    let knob = Rect::from_min_size(egui::pos2(x, track.top() + INSET), vec2(knob_side, knob_side));
    painter.rect_filled(knob, CornerRadius::ZERO, t.toggle_knob);
    // The light off-state track and knob are both pale. Outline the knob with a
    // contrasting token so its position is discernible without changing the fills.
    if !t.dark && !on && ui.is_enabled() {
        painter.rect_stroke(knob, CornerRadius::ZERO, Stroke::new(1.0, t.muted), egui::StrokeKind::Inside);
    }
    crate::widgets::paint_focus(ui, response, t);
}

#[cfg(test)]
mod tests {
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::Toggle;

    /// Clicking the label (not only the track) flips the switch, and assistive technology hears
    /// a Switch named after its label whose state follows the value.
    #[test]
    fn label_click_flips_and_reports_switch_state() {
        let mut harness = Harness::new_ui_state(
            |ui, on: &mut bool| {
                ui.add(Toggle::new(on, "Show font previews"));
            },
            false,
        );
        harness.run();
        let node = harness.get_by_role_and_label(Role::Switch, "Show font previews");
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::False));
        harness.get_by_label("Show font previews").click();
        harness.run();
        assert!(*harness.state(), "a click flips it on");
        let node = harness.get_by_role_and_label(Role::Switch, "Show font previews");
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::True));
    }

    /// A disabled switch ignores clicks (Settings disables the Developer Builds switch where
    /// builds can't be verified).
    #[test]
    fn disabled_switch_ignores_clicks() {
        let mut harness = Harness::new_ui_state(
            |ui, on: &mut bool| {
                ui.add_enabled(false, Toggle::new(on, "Discover nightly builds"));
            },
            false,
        );
        harness.run();
        harness.get_by_label("Discover nightly builds").click();
        harness.run();
        assert!(!*harness.state());
    }
}
