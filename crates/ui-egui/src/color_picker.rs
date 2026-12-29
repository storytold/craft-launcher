//! The body of the theme editor's colour picker: the eyedropper, Copy and the hex value, the R, G
//! and B fields, a sample, the saturation and brightness square, the hue bar, and for a colour that
//! follows the overall look until it is picked, the button that lets the pick go.
//!
//! It stands in for egui's own picker, whose row starts with a U8/F switch (a number format that
//! means nothing to a person picking a colour, and that egui applies to the whole app) and cannot
//! be changed. The eyedropper itself is `color_dropper`; this only says that it was asked for.
//!
//! Invariants: every row is [`WIDTH`] wide. Hue and saturation are remembered while the colour is
//! the one they gave: grey has no hue and black no saturation, so reading them back from the
//! colour would throw the markers to a corner in the middle of a drag.

use craft_theme::Rgba;
use egui::ecolor::{Hsva, HsvaGamma};
use egui::{Color32, Pos2, Rect, Response, Sense, Ui, pos2, vec2};

use crate::buttons::{Mark, Tone, square};
use crate::theme::Tokens;
use crate::widgets;

/// The width of every row, enough for the two buttons and three fields that hold "R 255".
const WIDTH: f32 = 264.0;
const GAP: f32 = 6.0;
const SAMPLE_H: f32 = 32.0;
const SQUARE_H: f32 = 220.0;
const HUE_H: f32 = 28.0;
/// The side of the marker on the square, and the width of the one on the hue bar.
const MARKER: f32 = 12.0;
const HUE_MARKER: f32 = 6.0;
/// Colour steps across a gradient; the graphics card blends between them.
const STEPS: usize = 24;
/// How far one arrow key press moves a marker, and with Shift.
const KEY_STEP: f32 = 0.01;
const KEY_LEAP: f32 = 0.1;
/// How long Copy shows its tick, in seconds.
const COPIED_FOR: f64 = 1.5;

/// What the picker was used for this frame.
#[derive(Default)]
pub(crate) struct Edit {
    pub color: Option<Rgba>,
    pub eyedropper: bool,
    /// The pick is let go.
    pub release: bool,
}

/// The markers' place for `color`: the remembered one while it still gives that colour.
fn markers(color: Rgba, remembered: Option<(Rgba, HsvaGamma)>) -> HsvaGamma {
    let Rgba([r, g, b, _]) = color;
    match remembered {
        Some((of, hsv)) if of == color => hsv,
        _ => Hsva::from_srgb([r, g, b]).into(),
    }
}

fn to_rgba(hsv: HsvaGamma) -> Rgba {
    let [r, g, b] = Hsva::from(hsv).to_srgb();
    Rgba([r, g, b, 255])
}

/// Draws the picker for `current`. `id` keeps its state apart from another colour's. `picked`: whether
/// a colour that can follow the overall look is a pick, `None` for one that always has its own.
pub(crate) fn color_picker(ui: &mut Ui, id: egui::Id, current: Rgba, picked: Option<bool>, t: &Tokens) -> Edit {
    let memory = id.with("picker-markers");
    let mut hsv = markers(current, ui.data(|d| d.get_temp(memory)));
    let mut edit = Edit::default();
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);

    ui.horizontal(|ui| {
        edit.eyedropper = icon(ui, "pipette", tl!("Pick a color from the window")).clicked();
        copy_button(ui, id.with("copied"), current);
        if let Some(color) = hex_field(ui, id, current) {
            hsv = markers(color, None);
            edit.color = Some(color);
        }
    });
    ui.horizontal(|ui| {
        let Rgba([mut r, mut g, mut b, _]) = current;
        let field = vec2((ui.available_width() - 2.0 * GAP) / 3.0, crate::bar::h(ui));
        let mut changed = false;
        for (prefix, name, value) in [("R ", tl!("Red"), &mut r), ("G ", tl!("Green"), &mut g), ("B ", tl!("Blue"), &mut b)] {
            let response = ui.add_sized(field, egui::DragValue::new(value).speed(0.5).prefix(prefix));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
            changed |= response.changed();
        }
        if changed {
            hsv = markers(Rgba([r, g, b, 255]), None);
            edit.color = Some(Rgba([r, g, b, 255]));
        }
    });

    let (sample, _) = ui.allocate_exact_size(vec2(WIDTH, SAMPLE_H), Sense::hover());
    ui.painter().rect(sample, 0.0, Color32::from(hsv), t.hairline(), egui::StrokeKind::Inside);

    let before = hsv;
    let area = gradient(ui, vec2(WIDTH, SQUARE_H), STEPS, |x, y| HsvaGamma { s: x, v: 1.0 - y, ..hsv }.into(), t);
    let moved = moved(ui, &area, pos2(hsv.s, 1.0 - hsv.v), true, 100.0);
    (hsv.s, hsv.v) = (moved.x, 1.0 - moved.y);
    let sat = f64::from((hsv.s * 100.0).round());
    let bright = f64::from((hsv.v * 100.0).round());
    area.widget_info(|| egui::WidgetInfo::slider(true, sat, tl!("Saturation and brightness")));
    let value_text = crate::i18n::fmt(
        tl!("Saturation {saturation}%, brightness {brightness}%"),
        &[("saturation", &format!("{sat:.0}")), ("brightness", &format!("{bright:.0}"))],
    );
    slider_actions(ui, area.id, sat, 0.0..=100.0, f64::from(KEY_STEP) * 100.0, Some(&value_text));
    let at = area.rect.lerp_inside(vec2(moved.x, moved.y));
    marker(ui, Rect::from_center_size(at, vec2(MARKER, MARKER)), hsv.into());

    let bar = gradient(ui, vec2(WIDTH, HUE_H), 1, |x, _| HsvaGamma { h: x, s: 1.0, v: 1.0, a: 1.0 }.into(), t);
    hsv.h = self::moved(ui, &bar, pos2(hsv.h, 0.0), false, 360.0).x;
    let hue = f64::from((hsv.h * 360.0).round());
    bar.widget_info(|| egui::WidgetInfo::slider(true, hue, tl!("Hue")));
    slider_actions(ui, bar.id, hue, 0.0..=360.0, f64::from(KEY_STEP) * 360.0, None);
    let at = bar.rect.lerp_inside(vec2(hsv.h, 0.5));
    marker(ui, Rect::from_center_size(at, vec2(HUE_MARKER, HUE_H)), HsvaGamma { h: hsv.h, s: 1.0, v: 1.0, a: 1.0 }.into());

    if hsv != before {
        edit.color = Some(to_rgba(hsv));
    }
    if let Some(picked) = picked {
        // There and off before the first pick, so the picker does not change size under the pointer.
        ui.add_enabled_ui(picked, |ui| {
            edit.release = widgets::button(ui, tl!("Follow overall look"), widgets::Kind::Secondary, WIDTH).clicked();
        });
    }
    let of = edit.color.unwrap_or(current);
    ui.data_mut(|d| d.insert_temp(memory, (of, hsv)));
    edit
}

/// One of the row's icon squares, with its name for a screen reader and on hover.
fn icon(ui: &mut Ui, glyph: &str, name: &str) -> Response {
    let response = square(ui, Mark::Named(glyph), Tone::Raised, false);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    response.on_hover_text(name)
}

/// Copies the hex value, as the field beside the well shows it, and answers with a tick.
fn copy_button(ui: &mut Ui, id: egui::Id, current: Rgba) {
    let hex = current.to_hex();
    let now = ui.input(|i| i.time);
    let left = ui.data(|d| d.get_temp::<f64>(id)).map_or(0.0, |at| at + COPIED_FOR - now);
    let name = crate::i18n::fmt(tl!("Copy {hex}"), &[("hex", &hex)]);
    let response = if left > 0.0 {
        ui.ctx().request_repaint_after_secs(left as f32);
        icon(ui, "check", tl!("Copied"))
    } else {
        icon(ui, "copy", &name)
    };
    if response.clicked() {
        ui.ctx().copy_text(hex);
        ui.data_mut(|d| d.insert_temp(id, now));
    }
}

/// `#rrggbb`, with or without its `#`, as an opaque colour.
fn parse_hex(text: &str) -> Option<Rgba> {
    let text = text.trim();
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6).then(|| Rgba::from_hex(&format!("#{digits}"))).flatten()
}

/// The exact value, in the rest of the buttons' line. A valid `#rrggbb` applies as it is typed;
/// anything else waits, and leaving the field shows the colour in force again.
fn hex_field(ui: &mut Ui, id: egui::Id, current: Rgba) -> Option<Rgba> {
    // The text typed so far, kept between frames only while the field has the keyboard.
    let typed = id.with("typed");
    let hex_id = id.with("hex");
    let mut text = if ui.memory(|m| m.has_focus(hex_id)) {
        ui.data(|d| d.get_temp::<String>(typed)).unwrap_or_else(|| current.to_hex())
    } else {
        ui.data_mut(|d| d.remove::<String>(typed));
        current.to_hex()
    };
    let size = vec2(ui.available_width(), crate::bar::h(ui));
    let field = egui::TextEdit::singleline(&mut text).id(hex_id).char_limit(7).font(egui::TextStyle::Monospace);
    let response = ui.add_sized(size, field.align(egui::Align2::LEFT_CENTER));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(tl!("Hex value")));
    let picked = response.changed().then(|| parse_hex(&text)).flatten();
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(typed, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(typed));
    }
    picked.filter(|color| *color != current)
}

/// A rectangle filled by `color_at` (0 to 1 across and down), that takes a drag and the keyboard.
fn gradient(ui: &mut Ui, size: egui::Vec2, rows: usize, color_at: impl Fn(f32, f32) -> Color32, t: &Tokens) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let mut mesh = egui::Mesh::default();
    let across = STEPS as u32 + 1;
    for row in 0..=rows {
        for column in 0..=STEPS {
            let (x, y) = (column as f32 / STEPS as f32, row as f32 / rows as f32);
            mesh.colored_vertex(rect.lerp_inside(vec2(x, y)), color_at(x, y));
            if row < rows && column < STEPS {
                let corner = row as u32 * across + column as u32;
                mesh.add_triangle(corner, corner + 1, corner + across);
                mesh.add_triangle(corner + 1, corner + across, corner + across + 1);
            }
        }
    }
    ui.painter().add(mesh);
    ui.painter().rect_stroke(rect, 0.0, t.hairline(), egui::StrokeKind::Inside);
    widgets::paint_focus(ui, &response, t);
    response
}

/// Advertises numeric bounds, optional text value, and slider actions to assistive technology.
fn slider_actions(ui: &Ui, id: egui::Id, value: f64, bounds: std::ops::RangeInclusive<f64>, step: f64, value_text: Option<&str>) {
    ui.ctx().accesskit_node_builder(id, |node| {
        use egui::accesskit::Action;
        node.set_min_numeric_value(*bounds.start());
        node.set_max_numeric_value(*bounds.end());
        node.set_numeric_value_step(step);
        if let Some(text) = value_text {
            node.set_value(text);
        }
        node.add_action(Action::SetValue);
        if value < *bounds.end() {
            node.add_action(Action::Increment);
        }
        if value > *bounds.start() {
            node.add_action(Action::Decrement);
        }
    });
}

/// Where `response`'s marker is now (0 to 1 across and down): under the pointer while it is held,
/// adjusted by assistive technology, or moved by the arrow keys. `vertical`: whether it moves up
/// and down at all. `scale`: the AccessKit numeric range (`100.0` or `360.0`).
fn moved(ui: &Ui, response: &Response, from: Pos2, vertical: bool, scale: f64) -> Pos2 {
    let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: vertical, ..Default::default() };
    if let Some(pointer) = response.interact_pointer_pos() {
        ui.memory_mut(|m| m.request_focus_with_filter(response.id, filter));
        let at = (pointer - response.rect.min) / response.rect.size();
        return pos2(at.x.clamp(0.0, 1.0), if vertical { at.y.clamp(0.0, 1.0) } else { from.y });
    }
    // Keyboard and assistive-technology focus can arrive without a pointer press.
    // Register the filter in the pass focus is gained, before an action can return.
    if response.has_focus() {
        ui.memory_mut(|m| m.request_focus_with_filter(response.id, filter));
    }
    let at_action = ui.input(|i| {
        use egui::accesskit::{Action, ActionData, TreeId};
        let mut at = None;
        for event in &i.events {
            if let egui::Event::AccessKitActionRequest(request) = event
                && request.target_node == response.id.accesskit_id()
                && request.target_tree == TreeId::ROOT
            {
                let x = at.unwrap_or(from.x);
                let next = match (request.action, &request.data) {
                    (Action::SetValue, Some(ActionData::NumericValue(value))) if value.is_finite() => (*value / scale) as f32,
                    (Action::Increment, _) => x + KEY_STEP,
                    (Action::Decrement, _) => x - KEY_STEP,
                    _ => continue,
                };
                at = Some(next.clamp(0.0, 1.0));
            }
        }
        at
    });
    if let Some(x) = at_action {
        return pos2(x, from.y);
    }
    if !response.has_focus() {
        return from;
    }
    let by = arrows(ui.ctx()) * if ui.input(|i| i.modifiers.shift) { KEY_LEAP } else { KEY_STEP };
    pos2((from.x + by.x).clamp(0.0, 1.0), if vertical { (from.y + by.y).clamp(0.0, 1.0) } else { from.y })
}

/// The arrow keys pressed this frame, as steps right and down.
pub(crate) fn arrows(ctx: &egui::Context) -> egui::Vec2 {
    use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    ctx.input(|i| {
        let presses = |key| i.num_presses(key) as f32;
        vec2(presses(ArrowRight) - presses(ArrowLeft), presses(ArrowDown) - presses(ArrowUp))
    })
}

/// A square marker filled with its colour, in white over black so it shows on any gradient.
fn marker(ui: &Ui, rect: Rect, fill: Color32) {
    ui.painter().rect(rect, 0.0, fill, egui::Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Inside);
    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, Color32::BLACK), egui::StrokeKind::Outside);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dragging to grey or black keeps the hue, so dragging back gives the same colour family.
    #[test]
    fn grey_and_black_keep_the_hue_they_came_from() {
        let blue = markers(Rgba([40, 80, 200, 255]), None);
        for hsv in [HsvaGamma { s: 0.0, ..blue }, HsvaGamma { v: 0.0, ..blue }] {
            let color = to_rgba(hsv);
            assert_eq!(markers(color, Some((color, hsv))).h, blue.h);
            assert_ne!(markers(Rgba([200, 40, 40, 255]), Some((color, hsv))).h, blue.h, "another colour has its own hue");
        }
    }

    /// Clicking the square keeps arrow keys moving its marker on the very next pass, exposes both
    /// saturation and brightness, and handles assistive-technology slider actions.
    #[test]
    fn picker_sliders_keep_arrows_and_expose_accessible_state() {
        use egui::accesskit::{Action, Role};
        use egui_kittest::kittest::{NodeT as _, Queryable as _};
        let id = egui::Id::unique("test-picker-a11y");
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(320.0, 460.0)).build_ui_state(
            |ui, color: &mut Rgba| {
                egui_extras::install_image_loaders(ui.ctx());
                let t = Tokens::get(ui.ctx());
                if let Some(next) = color_picker(ui, id, *color, None, &t).color {
                    *color = next;
                }
            },
            Rgba([60, 120, 180, 255]),
        );
        harness.run();
        for label in ["Red", "Green", "Blue"] {
            assert!(harness.query_by_label(label).is_some(), "missing accessible label {label}");
        }
        let square_center = harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").rect().center();
        harness.drag_at(square_center);
        harness.drop_at(square_center);
        harness.run();
        let before_val = harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").value();
        let before_color = *harness.state();
        // Immediately after a pointer press, Up moves brightness rather than moving focus away.
        harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowUp);
        harness.run();
        let after = harness.get_by_role_and_label(Role::Slider, "Saturation and brightness");
        assert!(after.is_focused(), "arrow key should not move focus off the square");
        assert_ne!(*harness.state(), before_color, "Up should change brightness");
        assert_ne!(after.value(), before_val, "accessible state should reflect brightness");

        // Assistive-technology actions move both sliders directly.
        let before_sat = after.accesskit_node().numeric_value();
        after.increment_accesskit();
        harness.run();
        let after_sat = harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").accesskit_node().numeric_value();
        assert!(after_sat > before_sat, "Increment should raise saturation: {before_sat:?} -> {after_sat:?}");
        // The platform can deliver several actions in one frame. The harness normally
        // advances a frame for each queued node action, so put this batch directly in RawInput.
        use egui::accesskit::{ActionData, ActionRequest};
        let (target_node, target_tree) = harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").accesskit_node().locate();
        let request = |action, data| egui::Event::AccessKitActionRequest(ActionRequest { target_node, target_tree, action, data });
        harness.input_mut().events.extend([
            request(Action::SetValue, Some(ActionData::NumericValue(100.0))),
            request(Action::Increment, None),
            request(Action::Decrement, None),
        ]);
        harness.run_steps(1);
        assert_eq!(harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").accesskit_node().numeric_value(), Some(99.0));
        harness.input_mut().events.extend([request(Action::SetValue, Some(ActionData::NumericValue(50.0))), request(Action::Increment, None)]);
        harness.run_steps(1);
        assert_eq!(harness.get_by_role_and_label(Role::Slider, "Saturation and brightness").accesskit_node().numeric_value(), Some(51.0));

        // AccessKit can focus a slider without clicking it. Do not warm up a
        // second pass before the first arrow key, which must move the marker.
        let hue = harness.get_by_role_and_label(Role::Slider, "Hue");
        let hue_before = hue.accesskit_node().numeric_value();
        hue.focus();
        harness.run_steps(1);
        assert!(harness.get_by_role_and_label(Role::Slider, "Hue").is_focused());
        assert!(
            harness.ctx.memory(|m| m.focus_lock_filter().is_some_and(|filter| filter.horizontal_arrows)),
            "the first arrow must be treated as a slider action, not a focus-navigation request"
        );
        harness.input_mut().events.push(egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
        let hue = harness.get_by_role_and_label(Role::Slider, "Hue");
        assert!(hue.is_focused(), "focus gained without a pointer must keep the first arrow key");
        assert!(hue.accesskit_node().numeric_value() > hue_before);
        assert!(hue.accesskit_node().data().supports_action(Action::SetValue));
        hue.set_value_accesskit(120.0);
        harness.run();
        assert_eq!(harness.get_by_role_and_label(Role::Slider, "Hue").accesskit_node().numeric_value(), Some(120.0));
    }

    /// Reopening the picker after leaving partial text in the hex field shows the live colour on the
    /// very first frame, not the stale partial text.
    #[test]
    fn hex_field_drops_stale_typed_text_when_unfocused() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable as _;
        let id = egui::Id::unique("test-picker-hex");
        let start = Rgba([51, 102, 153, 255]);
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(320.0, 460.0)).build_ui_state(
            |ui, (open, color): &mut (bool, Rgba)| {
                egui_extras::install_image_loaders(ui.ctx());
                let t = Tokens::get(ui.ctx());
                if *open && let Some(next) = color_picker(ui, id, *color, None, &t).color {
                    *color = next;
                }
            },
            (true, start),
        );
        harness.run();
        harness.get_by_role_and_label(Role::TextInput, "Hex value").click();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.get_by_role_and_label(Role::TextInput, "Hex value").type_text("#abc");
        harness.run();
        assert_eq!(harness.get_by_role_and_label(Role::TextInput, "Hex value").value().as_deref(), Some("#abc"));
        // Close while the field still has focus, then reopen without focusing it.
        harness.state_mut().0 = false;
        harness.run();
        harness.state_mut().0 = true;
        harness.run_steps(1);
        assert_eq!(harness.get_by_role_and_label(Role::TextInput, "Hex value").value().as_deref(), Some("#336699"));
    }
}
