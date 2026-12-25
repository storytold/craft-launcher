//! The launcher's on/off switch track: a square `40 × 24` track with a `20 × 20` knob (design system
//! v1.0, `INV-01`: no rounded corners, toggle switches included).
//!
//! Rows draw it through [`paint_track`] and lay out their own label (`settings_general::switch_row`).
//! Invariants:
//! - The knob's side carries the state as well as the track colour, so colour is never the only
//!   signal (standards/accessibility.md).
//! - The track and its label are one target: clicking either, or Space/Enter with focus, flips it.
//! - Assistive technology sees a `Switch` named after its visible label, with its on/off state.
//! - Colours come only from [`Tokens`] (`toggle_track_on`, `toggle_track_off`, `toggle_knob`).

use egui::{Rect, Response, Stroke, Ui, vec2};

use crate::theme::Tokens;

/// The track's size.
pub const TRACK: egui::Vec2 = vec2(40.0, 24.0);
/// The knob's inset from the track's edge.
const INSET: f32 = 2.0;

/// Makes `response` a switch called `name`: a click flips `on`, and assistive technology hears its
/// role, name and state.
pub(crate) fn answer(ui: &Ui, response: &mut Response, on: &mut bool, name: &str) {
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let state = *on;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), state, name));
}

/// The track, the knob at the side `on` names (eased), and the focus ring. Shared with rows that
/// lay out their own label, such as `switch_row` and the Fonts "Variable fonts only" row.
pub(crate) fn paint_track(ui: &Ui, response: &Response, track: Rect, on: bool, t: &Tokens) {
    let travel = ui.ctx().animate_bool_responsive(response.id, on);
    let fill = if on { t.toggle_track_on } else { t.toggle_track_off };
    let painter = ui.painter();
    let round = crate::theme_shape::corner(t.shape.pill, track);
    painter.rect_filled(track, round, fill);
    if !on && t.toggle_edged {
        painter.rect_stroke(track, round, t.hairline(), egui::StrokeKind::Inside);
    }
    if response.hovered() && ui.is_enabled() {
        painter.rect_stroke(track, round, Stroke::new(1.0, t.hover_border), egui::StrokeKind::Inside);
    }
    let knob_side = TRACK.y - 2.0 * INSET;
    let x = egui::lerp(track.left() + INSET..=track.right() - INSET - knob_side, travel);
    let knob = Rect::from_min_size(egui::pos2(x, track.top() + INSET), vec2(knob_side, knob_side));
    let knob_round = crate::theme_shape::corner(t.shape.pill, knob);
    // The light mode's knob is told from a pale track by its outline, below.
    let knob_fill = if t.dark || on { crate::theme_map::mark_on(t.toggle_knob, fill) } else { t.toggle_knob };
    painter.rect_filled(knob, knob_round, knob_fill);
    // The light off-state track and knob are both pale. Outline the knob with a
    // contrasting token so its position is discernible without changing the fills.
    if !t.dark && !on && ui.is_enabled() {
        painter.rect_stroke(knob, knob_round, Stroke::new(1.0, crate::theme_map::mark_on(t.muted, fill)), egui::StrokeKind::Inside);
    }
    crate::widgets::paint_focus(ui, response, t);
}
