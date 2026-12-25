//! The theme editor's eyedropper: picks a colour from anything the launcher's window shows.
//!
//! [`start`] asks for a picture of the window once the picker's popup is gone. A clear layer then
//! covers the window, so no control under it reacts, with a loupe beside the pointer. A click or
//! Enter picks the pixel in the loupe's middle; the arrow keys move it by a pixel (ten with Shift);
//! Escape, a right-click or a resized window cancels.
//!
//! shortcut: it reads the launcher's own window, not the rest of the screen. That needs no
//! screen-recording permission, no new dependency, and an installer that captures the desktop looks
//! like spyware to antivirus. Move to craft-color-ui's `ScreenPick` if picking from other apps is
//! wanted, once the launcher installs the craft-ui runtime for every page.
//!
//! Invariants: one eyedropper at a time, owned by the well that asked. It ends by itself when its
//! well is no longer drawn, so it cannot hold the Escape key on another page.

use std::sync::Arc;

use craft_theme::Rgba;
use egui::mutex::Mutex;
use egui::{Color32, ColorImage, Context, Pos2, Rect, Sense, Vec2, pos2, vec2};

use crate::theme::Tokens;

/// Pixels on each side of the loupe (odd, so one is in the middle), and the size each is drawn at.
const LOUPE_PIXELS: i32 = 11;
const LOUPE_ZOOM: f32 = 10.0;
/// The line under the loupe with the hex value, and the loupe's distance from the pointer.
const LOUPE_LINE: f32 = 28.0;
const LOUPE_GAP: f32 = 18.0;
/// How long to wait for the window's picture, in seconds, before saying it could not be read.
const PATIENCE: f64 = 3.0;

/// How the eyedropper ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Picked(Rgba),
    Cancelled,
}

#[derive(Clone)]
struct Dropper {
    owner: egui::Id,
    /// The last frame that drew it.
    seen: u64,
    started: f64,
    /// Whether the picture has been asked for.
    asked: bool,
    picture: Arc<Mutex<Option<Arc<ColorImage>>>>,
    /// The window's area the picture is of.
    area: Rect,
    /// The point being picked.
    at: Option<Pos2>,
}

fn state_id() -> egui::Id {
    egui::Id::unique("color-dropper")
}

fn failure_id() -> egui::Id {
    egui::Id::unique("color-dropper-failure")
}

/// Starts the eyedropper for `owner`, whose popup must close in this frame.
pub(crate) fn start(ctx: &Context, owner: egui::Id) {
    let dropper = Dropper {
        owner,
        seen: ctx.cumulative_frame_nr(),
        started: ctx.input(|i| i.time),
        asked: false,
        picture: Arc::default(),
        area: ctx.viewport_rect(),
        at: None,
    };
    // The overlay has a known size and position. Seed its area on the arming frame,
    // instead of letting egui make it non-interactable during its first sizing pass.
    ctx.memory_mut(|memory| {
        memory.areas_mut().set_state(
            egui::LayerId::new(egui::Order::Foreground, state_id().with("layer")),
            egui::AreaState { pivot_pos: Some(dropper.area.min), size: Some(dropper.area.size()), ..Default::default() },
        );
    });
    ctx.data_mut(|d| d.insert_temp(state_id(), dropper));
    ctx.request_repaint();
}

/// Whether the eyedropper is in use, and so has the Escape key.
pub(crate) fn active(ctx: &Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Dropper>(state_id())).is_some_and(|dropper| dropper.seen + 1 >= frame)
}

/// Whether the window's picture did not come, once.
pub(crate) fn take_failure(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(failure_id())).unwrap_or(false)
}

/// Runs `owner`'s eyedropper for this frame, if it has one. `from` is where it begins when the
/// pointer is not over the window.
pub(crate) fn show(ctx: &Context, owner: egui::Id, from: Pos2, t: &Tokens) -> Option<End> {
    let mut dropper = ctx.data(|d| d.get_temp::<Dropper>(state_id())).filter(|dropper| dropper.owner == owner)?;
    let frame = ctx.cumulative_frame_nr();
    let end = if dropper.seen + 1 < frame { Some(End::Cancelled) } else { step(ctx, &mut dropper, frame, from, t) };
    ctx.data_mut(|d| match end {
        Some(_) => d.remove::<Dropper>(state_id()),
        None => {
            d.insert_temp(state_id(), Dropper { seen: frame, ..dropper });
        }
    });
    if end.is_some() {
        ctx.request_repaint();
    }
    end
}

fn step(ctx: &Context, dropper: &mut Dropper, frame: u64, from: Pos2, t: &Tokens) -> Option<End> {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || ctx.viewport_rect() != dropper.area {
        return Some(End::Cancelled);
    }
    let picture = dropper.picture.lock().clone();
    let Some(picture) = picture else {
        // Keep an invisible layer over the window while waiting for the screenshot so clicks
        // intended for sampling cannot activate Settings controls underneath.
        let area = dropper.area;
        let layer = egui::Area::new(state_id().with("layer")).order(egui::Order::Foreground).fixed_pos(area.min).constrain(false);
        let cancelled =
            layer.show(ctx, |ui| ui.allocate_rect(area, Sense::click()).on_hover_cursor(egui::CursorIcon::Crosshair).secondary_clicked()).inner;
        if cancelled {
            return Some(End::Cancelled);
        }
        // The frame of the click still shows the popup; the picture is of the one after it.
        if !dropper.asked && frame > dropper.seen {
            dropper.asked = true;
            let (slot, repaint) = (dropper.picture.clone(), ctx.clone());
            ctx.request_screenshot(move |image| {
                *slot.lock() = Some(image);
                repaint.request_repaint();
            });
        }
        let elapsed = ctx.input(|i| i.time) - dropper.started;
        if elapsed >= PATIENCE {
            ctx.data_mut(|d| d.insert_temp(failure_id(), true));
            return Some(End::Cancelled);
        }
        // The screenshot callback calls `request_repaint()` when the image arrives; while waiting,
        // schedule a single wakeup at the timeout instead of polling at 10 Hz.
        if !dropper.asked {
            ctx.request_repaint();
        } else if let Ok(delay) = std::time::Duration::try_from_secs_f64((PATIENCE - elapsed.max(0.0)).max(0.0)) {
            ctx.request_repaint_after(delay);
        }
        return None;
    };
    pick(ctx, dropper, &picture, from, t)
}

/// The layer over the window, once there is a picture to pick from.
fn pick(ctx: &Context, dropper: &mut Dropper, picture: &ColorImage, from: Pos2, t: &Tokens) -> Option<End> {
    let area = dropper.area;
    // The loupe and sampled pixel follow every pointer move inside this single full-window layer.
    #[cfg(not(target_arch = "wasm32"))]
    craft_ui::runtime::pointer::follows_pointer(ctx, area);
    let layer = egui::Area::new(state_id().with("layer")).order(egui::Order::Foreground).fixed_pos(area.min).constrain(false);
    layer
        .show(ctx, |ui| {
            let response = ui.allocate_rect(area, Sense::click()).on_hover_cursor(egui::CursorIcon::Crosshair);
            let first = dropper.at.is_none();
            let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            if first {
                ui.memory_mut(|m| m.request_focus_with_filter(response.id, arrows));
            } else {
                ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
            }

            let pointer = ctx.pointer_latest_pos().filter(|_| first || ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_click()));
            let pixel = area.width() / picture.width().max(1) as f32;
            let by = crate::color_picker::arrows(ctx) * pixel * if ctx.input(|i| i.modifiers.shift) { 10.0 } else { 1.0 };
            let at = (pointer.or(dropper.at).unwrap_or(from) + by).clamp(area.min, area.max);
            dropper.at = Some(at);

            let [x, y] = pixel_at(picture, area, at);
            let color = color_of(picture, x, y).unwrap_or(Color32::BLACK);
            let hex = Rgba([color.r(), color.g(), color.b(), 255]);
            let spoken = crate::i18n::fmt(tl!("{hex}. Click or press Enter to pick it, Escape to cancel."), &[("hex", &hex.to_hex())]);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
            ctx.accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
            paint_loupe(ui, picture, [x, y], loupe_rect(at, area), &hex.to_hex(), t);

            if response.secondary_clicked() { Some(End::Cancelled) } else { response.clicked().then_some(End::Picked(hex)) }
        })
        .inner
}

/// The pixel of `picture` under the point `at` of the window's `area`, whatever the display's scale.
fn pixel_at(picture: &ColorImage, area: Rect, at: Pos2) -> [i32; 2] {
    let share = (at - area.min) / area.size();
    let along = |share: f32, pixels: usize| ((share * pixels as f32).floor() as i32).clamp(0, pixels.saturating_sub(1) as i32);
    [along(share.x, picture.width()), along(share.y, picture.height())]
}

/// The colour of one pixel, or `None` past the picture's edge.
fn color_of(picture: &ColorImage, x: i32, y: i32) -> Option<Color32> {
    let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
    if x >= picture.width() {
        return None;
    }
    picture.pixels.get(y * picture.width() + x).copied()
}

/// The loupe's place: right of and under the pointer, or on its other side where the window ends,
/// clamped inside `area` in short or narrow windows.
fn loupe_rect(at: Pos2, area: Rect) -> Rect {
    let side = LOUPE_PIXELS as f32 * LOUPE_ZOOM;
    let size = vec2(side, side + LOUPE_LINE);
    let place = |at: f32, size: f32, start: f32, end: f32| {
        let min = if at + LOUPE_GAP + size <= end { at + LOUPE_GAP } else { at - LOUPE_GAP - size };
        min.clamp(start, (end - size).max(start))
    };
    Rect::from_min_size(pos2(place(at.x, size.x, area.left(), area.right()), place(at.y, size.y, area.top(), area.bottom())), size)
}

fn paint_loupe(ui: &egui::Ui, picture: &ColorImage, [x, y]: [i32; 2], rect: Rect, hex: &str, t: &Tokens) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, t.popover);
    let cell = |column: i32, row: i32| {
        let min = rect.min + vec2(column as f32, row as f32) * LOUPE_ZOOM;
        Rect::from_min_size(min, Vec2::splat(LOUPE_ZOOM))
    };
    let middle = LOUPE_PIXELS / 2;
    for row in 0..LOUPE_PIXELS {
        for column in 0..LOUPE_PIXELS {
            if let Some(color) = color_of(picture, x + column - middle, y + row - middle) {
                p.rect_filled(cell(column, row), 0.0, color);
            }
        }
    }
    let picked = cell(middle, middle);
    p.rect_stroke(picked, 0.0, egui::Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Outside);
    p.rect_stroke(picked.expand(1.0), 0.0, egui::Stroke::new(1.0, Color32::BLACK), egui::StrokeKind::Outside);
    let line = pos2(rect.center().x, rect.bottom() - LOUPE_LINE / 2.0);
    p.text(line, egui::Align2::CENTER_CENTER, hex, egui::TextStyle::Monospace.resolve(ui.style()), t.ink_strong);
    p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, t.line_strong), egui::StrokeKind::Outside);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A display at 150 % has more pixels than points: the pixel is the one under the pointer, and
    /// the window's far edge is its last pixel, not one past it.
    #[test]
    fn the_pixel_is_the_one_under_the_pointer_at_any_scale() {
        let picture = ColorImage::filled([300, 150], Color32::RED);
        let area = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        assert_eq!(pixel_at(&picture, area, pos2(100.0, 50.0)), [150, 75]);
        assert_eq!(pixel_at(&picture, area, area.max), [299, 149]);
        assert_eq!(color_of(&picture, 300, 0), None, "past the edge is not the next row");
    }

    /// The loupe is inside the window and off the pointer in every corner, and in short windows too.
    #[test]
    fn the_loupe_stays_in_the_window_and_off_the_pointer() {
        for size in [vec2(800.0, 600.0), vec2(800.0, 294.0)] {
            let area = Rect::from_min_size(Pos2::ZERO, size);
            for at in [area.left_top(), area.right_top(), area.left_bottom(), area.right_bottom(), area.center()] {
                let loupe = loupe_rect(at, area);
                assert!(area.contains_rect(loupe) && !loupe.contains(at), "{size:?} {at:?}: {loupe:?}");
            }
        }
    }

    /// While waiting for the screenshot, even the first click after arming is absorbed.
    #[test]
    fn pending_screenshot_blocks_clicks_underneath() {
        use egui_kittest::kittest::Queryable as _;
        let owner = egui::Id::unique("test-dropper-owner");
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(400.0, 300.0)).build_ui_state(
            |ui, (arm, clicks): &mut (bool, usize)| {
                let t = Tokens::get(ui.ctx());
                if ui.button("Behind").clicked() {
                    *clicks += 1;
                }
                if std::mem::take(arm) {
                    start(ui.ctx(), owner);
                    // A capture is pending but has not returned yet.
                    ui.ctx().data_mut(|d| {
                        if let Some(mut dropper) = d.get_temp::<Dropper>(state_id()) {
                            dropper.asked = true;
                            d.insert_temp(state_id(), dropper);
                        }
                    });
                }
                show(ui.ctx(), owner, pos2(10.0, 10.0), &t);
            },
            (false, 0_usize),
        );
        harness.run();
        let behind = harness.get_by_label("Behind").rect().center();
        harness.state_mut().0 = true;
        // Only the arming frame; do not warm up the overlay before clicking.
        harness.run_steps(1);
        harness.drag_at(behind);
        harness.drop_at(behind);
        harness.run_steps(1);
        assert_eq!(harness.state().1, 0, "the first click must not reach the button behind the pending dropper");
        harness.drag_at(behind);
        harness.drop_at(behind);
        harness.run();
        assert_eq!(harness.state().1, 0, "later clicks must also be blocked");
    }

    /// While the eyedropper is active, moving within its full-window layer still requests a pass
    /// so the loupe and sampled pixel follow the pointer; dismissing it restores normal gating.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn eyedropper_follows_pointer_moves_within_its_layer() {
        use egui_kittest::kittest::Queryable as _;
        let owner = egui::Id::unique("test-dropper-follow");
        let mut pixels = vec![Color32::from_rgb(200, 30, 40); 400 * 300];
        for y in 0..300 {
            for x in 200..400 {
                pixels[y * 400 + x] = Color32::from_rgb(30, 80, 210);
            }
        }
        let picture = Arc::new(ColorImage::new([400, 300], pixels));
        let mut harness =
            egui_kittest::Harness::builder().with_size(vec2(400.0, 300.0)).with_context_setup(crate::framework::install_headless).build_ui_state(
                move |ui, arm: &mut bool| {
                    let t = Tokens::get(ui.ctx());
                    ui.label("Surface");
                    if std::mem::take(arm) {
                        start(ui.ctx(), owner);
                        ui.ctx().data_mut(|d| {
                            if let Some(mut dropper) = d.get_temp::<Dropper>(state_id()) {
                                dropper.asked = true;
                                *dropper.picture.lock() = Some(Arc::clone(&picture));
                                d.insert_temp(state_id(), dropper);
                            }
                        });
                    }
                    show(ui.ctx(), owner, pos2(100.0, 150.0), &t);
                },
                true,
            );
        let left = pos2(100.0, 150.0);
        let right = pos2(300.0, 150.0);
        harness.hover_at(left);
        harness.run();
        assert!(harness.query_by_label_contains("#c81e28").is_some(), "left half should sample red");
        assert!(
            harness.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(left), right),
            "pointer motion inside the active eyedropper layer must request a pass"
        );
        harness.hover_at(right);
        harness.run();
        assert!(harness.query_by_label_contains("#1e50d2").is_some(), "right half should sample blue");

        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!active(&harness.ctx));
        assert!(
            !harness.ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, Some(right), right + vec2(2.0, 0.0)),
            "dismissing the eyedropper should restore pointer-move gating"
        );
    }

    /// Waiting for the window screenshot relies on the screenshot callback's repaint and schedules
    /// a single timeout wakeup at `PATIENCE` instead of polling every 100 ms.
    #[test]
    fn pending_screenshot_waits_for_patience_instead_of_polling() {
        let owner = egui::Id::unique("test-dropper-patience");
        let ctx = Context::default();
        let run = |time: f64, arm: bool| {
            let mut ended = None;
            let input =
                egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), time: Some(time), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let t = Tokens::get(ui.ctx());
                if arm {
                    start(ui.ctx(), owner);
                    ui.ctx().data_mut(|d| {
                        if let Some(mut dropper) = d.get_temp::<Dropper>(state_id()) {
                            dropper.asked = true;
                            d.insert_temp(state_id(), dropper);
                        }
                    });
                }
                ended = show(ui.ctx(), owner, pos2(10.0, 10.0), &t);
            });
            output.textures_delta.clear();
            let delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay);
            (ended, delay)
        };
        // Settle the initial egui frame before arming the eyedropper.
        run(0.0, false);
        run(0.5, false);
        let (ended, _) = run(1.0, true);
        assert_eq!(ended, None);
        // On the arming frame `start()` requested an immediate repaint; the following waiting frame
        // must schedule only the timeout wakeup near `PATIENCE`, not a 100 ms poll.
        let (ended, _) = run(1.2, false);
        assert_eq!(ended, None);
        let (ended, delay2) = run(1.6, false);
        assert_eq!(ended, None);
        assert!(delay2 > std::time::Duration::from_secs(2), "waiting dropper polled instead of sleeping until timeout: {delay2:?}");
        assert!(delay2 <= std::time::Duration::from_secs_f64(PATIENCE), "timeout wakeup must not exceed PATIENCE: {delay2:?}");

        let (ended, _) = run(1.0 + PATIENCE, false);
        assert_eq!(ended, Some(End::Cancelled));
        assert!(take_failure(&ctx), "timing out must record the capture failure");
    }
}
