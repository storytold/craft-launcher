//! The house slider: egui's own slider for dragging, the arrow keys and the accessibility tree,
//! with the launcher's face painted over it (a 2 px track, the accent up to the value, an upright
//! thumb in the colour of a switch's knob). Fonts' preview size and the Theme page's roundness and spacing use it.
//!
//! Invariants: colours and the thumb's corners come only from [`Tokens`]; the native slider keeps
//! its keyboard steps, value and name for assistive technology, and only its paint is replaced.

use std::ops::RangeInclusive;

use egui::{Response, Ui, emath::Numeric};

use crate::theme::Tokens;

/// The thumb's width to its height.
const THUMB_ASPECT: f32 = 0.55;

/// Marks under the track of the slider `response` drew, at `values` of its `range`: the places the
/// slider snaps to. Paint only: the slider keeps its value and name for assistive technology.
pub(crate) fn paint_marks(ui: &Ui, response: &Response, range: RangeInclusive<f64>, values: impl IntoIterator<Item = f64>) {
    let t = Tokens::get(ui.ctx());
    let (low, high) = (*range.start(), *range.end());
    if high <= low {
        return;
    }
    // As in `slider`: the native slider insets each end by half the thumb's width.
    let thumb_y = response.rect.height() / 2.5;
    let thumb_x = thumb_y * THUMB_ASPECT;
    let (left, right) = (response.rect.left() + thumb_x, response.rect.right() - thumb_x);
    let top = response.rect.center().y + thumb_y + 1.0;
    for value in values {
        let x = egui::lerp(left..=right, (((value - low) / (high - low)) as f32).clamp(0.0, 1.0)).round();
        ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(x - 0.5, top), egui::vec2(1.0, 3.0)), 0.0, t.muted);
    }
}

/// A slider `width` wide over `range`, moving `step` at a time, named by the label `label`.
pub(crate) fn slider<N: Numeric>(ui: &mut Ui, value: &mut N, range: RangeInclusive<N>, step: f64, width: f32, label: egui::Id) -> Response {
    let t = Tokens::get(ui.ctx());
    let (low, high) = (range.start().to_f64(), range.end().to_f64());
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().interact_size.y = 18.0;
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = egui::Color32::TRANSPARENT;
            let states = &mut visuals.widgets;
            for state in [&mut states.inactive, &mut states.hovered, &mut states.active, &mut states.open] {
                state.bg_fill = egui::Color32::TRANSPARENT;
                state.fg_stroke = egui::Stroke::NONE;
            }
            ui.add(
                egui::Slider::new(value, range)
                    .step_by(step)
                    .show_value(false)
                    .trailing_fill(false)
                    .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: THUMB_ASPECT }),
            )
            .labelled_by(label)
        })
        .inner;

    // The native slider insets each end by half the thumb's width.
    let thumb_y = response.rect.height() / 2.5;
    let thumb_x = thumb_y * THUMB_ASPECT;
    let left = response.rect.left() + thumb_x;
    let right = response.rect.right() - thumb_x;
    let y = response.rect.center().y;
    let ratio = if high > low { ((value.to_f64() - low) / (high - low)) as f32 } else { 0.0 };
    let x = egui::lerp(left..=right, ratio.clamp(0.0, 1.0));
    let painter = ui.painter();
    let track = egui::Rect::from_min_max(egui::pos2(left, y - 1.0), egui::pos2(right, y + 1.0));
    painter.rect_filled(track, 0.0, t.slider_track);
    painter.rect_filled(track.with_max_x(x), 0.0, t.accent);
    let thumb = egui::Rect::from_center_size(egui::pos2(x, y), 2.0 * egui::vec2(thumb_x, thumb_y));
    let corner = crate::theme_shape::corner(t.shape.sm, thumb);
    painter.rect_filled(thumb, corner, t.toggle_knob);
    if !t.dark || craft_theme::contrast_ratio(t.toggle_knob.into(), t.surface.into()) < 3.0 {
        // A light thumb would vanish on a light card or page without its edge.
        let edge = crate::theme_map::mark_on(t.muted, t.surface);
        painter.rect_stroke(thumb, corner, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    }
    if response.has_focus() {
        painter.rect_stroke(response.rect.expand(1.0), 0.0, egui::Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In dark mode with light cards picked, the pale slider thumb gets a contrasting edge so it
    /// stays visible on the card.
    #[test]
    fn dark_slider_thumb_is_outlined_on_light_cards() {
        let own = crate::theme_suite::own_theme(crate::theme::Palette::ArtCraft).expect("the Modern theme");
        let picked = crate::theme_draft::set_part(own, crate::theme_draft::Part::Cards, craft_theme::Rgba::rgb(255, 255, 255)).expect("valid");
        let [dark, light] = crate::theme_suite::tests::drafted(&picked);
        let look = crate::theme_suite::Look {
            palette: crate::theme::Palette::ArtCraft,
            dark,
            light,
            themes: [None, None],
            contrast: craft_theme::Contrast::Standard,
        };
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(240.0, 60.0)).build_ui(|ui| {
            let mut value = 50.0_f32;
            let label = ui.label("Roundness").id;
            slider(ui, &mut value, 0.0..=100.0, 1.0, 160.0, label);
        });
        crate::theme::apply_look(&harness.ctx, crate::theme::ThemeChoice::Dark, &look);
        harness.run();
        let mut strokes = Vec::new();
        fn collect(shape: &egui::Shape, out: &mut Vec<egui::Color32>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                egui::Shape::Rect(rect) if rect.stroke.width > 0.0 => out.push(rect.stroke.color),
                _ => {}
            }
        }
        harness.output().shapes.iter().for_each(|c| collect(&c.shape, &mut strokes));
        assert!(
            strokes.iter().any(|&color| craft_theme::contrast_ratio(color.into(), egui::Color32::WHITE.into()) >= 3.0),
            "thumb should have a contrasting outline on white cards: {strokes:?}"
        );
    }
}
