//! The shape the launcher's large dialogs (Settings, release notes) share, so they sit
//! beside the app page as one family: a card that nearly fills the window, a header with a wash of
//! the brand colour under a 2 px rule, a body that scrolls (the bar in the brand colour), and
//! sections laid out in two columns once there is room.
//!
//! Invariants: every colour comes from [`Tokens`]; nothing here owns state; the card is never
//! larger than the window, and a window too narrow for two columns gets one.

use crate::controls::Controls as _;
use egui::{Color32, Context, CornerRadius, Frame, ImageSource, Margin, Ui, Vec2, vec2};

use crate::theme::{self, Tokens, tint};
use crate::widgets;

/// The launcher header stays available while a sheet or picture is open.
pub(crate) fn content_rect(ctx: &Context) -> egui::Rect {
    let mut rect = ctx.content_rect();
    rect.min.y = (rect.min.y + crate::views::header_height(ctx)).min(rect.max.y);
    rect
}

/// Center modal content below the header, using egui's modal backdrop and focus behavior.
pub(crate) fn modal(id: egui::Id) -> egui::Modal {
    egui::Modal::new(id).area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, crate::views::HEADER_H / 2.0)))
}

/// The size of a large dialog: the window less a margin all round, no larger than `max`.
pub(crate) fn size(ctx: &Context, max: Vec2) -> Vec2 {
    let screen = content_rect(ctx);
    vec2((screen.width() - 64.0).clamp(1.0, max.x), (screen.height() - 48.0).clamp(1.0, max.y))
}

/// The modal's frame: no inner margin, so the header can run to the edges.
pub(crate) fn frame(t: &Tokens) -> Frame {
    Frame::new()
        .fill(t.bg)
        .stroke(egui::Stroke::new(1.0, t.line_strong))
        .corner_radius(crate::theme_shape::radius(t.shape.window))
        .shadow(crate::theme::shadow(t))
        .inner_margin(0)
}

/// The header: an icon, the title and a small caption, with whatever `right` puts at the right
/// edge. Returns its height.
pub(crate) fn hero(ui: &mut Ui, icon: Option<ImageSource<'static>>, title: &str, caption: &str, right: impl FnOnce(&mut Ui)) -> f32 {
    let t = Tokens::get(ui.ctx());
    let top = ui.cursor().top();
    let shown =
        Frame::new().fill(tint(t.accent, if t.dark { 0.09 } else { 0.07 })).inner_margin(Margin::symmetric(theme::PAD as i8, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some(icon) = icon {
                    // Decorative: the heading beside it carries the title.
                    ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(44.0, 44.0)));
                    ui.add_space(6.0);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.caption(widgets::heading(title, theme::SHEET_TITLE, t.ink_strong));
                    if !caption.is_empty() {
                        widgets::hud(ui, caption, t.faint);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
            });
        });
    let r = shown.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, vec2(r.width(), 2.0)), CornerRadius::ZERO, t.accent);
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, t.hairline());
    ui.cursor().top() - top
}

/// A solid scroll bar in `bar` (the brand colour, or an app's on its page) on a tint of it, so it
/// stands out from the page; egui's floating one is invisible until the pointer is over it.
/// Returns the visuals to put back inside the scroll area's contents (the bar's colours are for the
/// bar alone).
pub(crate) fn accent_scroll(ui: &mut Ui, t: &Tokens, bar: Color32) -> egui::Visuals {
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
    ui.spacing_mut().scroll.bar_width = 10.0;
    let page = ui.visuals().clone();
    let v = ui.visuals_mut();
    v.extreme_bg_color = t.bg.blend(tint(bar, if t.dark { 0.14 } else { 0.10 }));
    v.widgets.inactive.bg_fill = bar.gamma_multiply(0.8);
    v.widgets.hovered.bg_fill = bar;
    v.widgets.active.bg_fill = bar;
    page
}

/// The details card's scroll bar, from Jeremy's mockup (03/12): a 3 px grey handle 5 px in from
/// the card's border, with no track. Returns the visuals to put back inside the scroll area's
/// contents, as [`accent_scroll`] does.
pub(crate) fn quiet_scroll(ui: &mut Ui, t: &Tokens) -> egui::Visuals {
    let scroll = &mut ui.spacing_mut().scroll;
    *scroll = egui::style::ScrollStyle::solid();
    scroll.bar_width = 3.0;
    scroll.bar_inner_margin = 4.0;
    scroll.bar_outer_margin = 5.0;
    scroll.handle_min_length = 32.0;
    let page = ui.visuals().clone();
    let v = ui.visuals_mut();
    v.extreme_bg_color = Color32::TRANSPARENT;
    v.widgets.inactive.bg_fill = t.muted;
    v.widgets.hovered.bg_fill = t.muted;
    v.widgets.active.bg_fill = t.muted;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = egui::CornerRadius::ZERO;
    }
    page
}

/// The width a scrolled column's content takes: the column less the scroll bar's gutter, whether
/// the bar shows or not. Content laid out in the room the bar leaves would reflow taller when the
/// bar appears (fewer tiles or colours to a line), and keep the bar showing when nothing needs it.
pub(crate) fn scrolled_width(ui: &Ui, column: f32) -> f32 {
    (column - ui.spacing().scroll.allocated_width()).max(0.0)
}

// A column a little over its view gets one of two answers. They are different things:
//
// - Fitting changes a size, so the content is whole in its view and there is nothing left to
//   scroll: [`end_space`], the spare room of [`fitted_scroll`], `settings_general::fitted_row`.
// - Hiding the bar changes no size ([`scroll_hiding_small_bar`]). The content is still over its
//   view and still scrolls, by the wheel, a drag and keyboard focus. Only the bar is not drawn.
//
// A column that fits must not also count as one that hides its bar, and a column that hides its
// bar must keep every way to scroll: its last control is out of view until it does.

/// A column that scrolls up and down in `height`, and fits content that is a little over it:
/// it takes up to `spare` more under it, so content over by less than the margin left under the
/// column is shown whole in that margin and does not scroll (Jeremy, 18/12/2026). The content's
/// height is known from the frame before, so the column settles one frame after a change.
///
/// Content over by more than `spare` is not fitted. The column keeps `height` and scrolls, as
/// [`scroll_hiding_small_bar`] shows it.
pub(crate) fn fitted_scroll<R>(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    height: f32,
    spare: f32,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let id = ui.scope_id().with(("fitted-scroll", salt));
    let content = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    // Half a point of slack: a height that only rounding puts over the room is not an overflow.
    let room = if content > height && content <= height + spare + 0.5 { height + spare } else { height };
    let out = scroll_hiding_small_bar(ui, egui::ScrollArea::vertical().max_height(room), salt, |ui| {
        page_start(ui);
        // Before the content: a list that fills the column must not grow into the spare room.
        let taken = SpareTaken { points: (ui.clip_rect().height() - height).max(0.0), frame: ui.ctx().cumulative_frame_nr() };
        let outer = ui.data_mut(|d| {
            let outer = d.get_temp::<SpareTaken>(spare_taken_id());
            d.insert_temp(spare_taken_id(), taken);
            outer
        });
        let inner = add_contents(ui);
        // Put back what an enclosing column noted, or nothing: what is drawn after this column
        // is not in it, and must not read its spare room.
        ui.data_mut(|d| match outer {
            Some(outer) => {
                d.insert_temp(spare_taken_id(), outer);
            }
            None => d.remove::<SpareTaken>(spare_taken_id()),
        });
        inner
    });
    ui.data_mut(|d| d.insert_temp(id, out.content_size.y));
    out
}

/// How much of its spare room the [`fitted_scroll`] column being drawn has taken, and the frame.
#[derive(Clone, Copy)]
struct SpareTaken {
    points: f32,
    frame: u64,
}

fn spare_taken_id() -> egui::Id {
    egui::Id::unique("fitted-scroll-spare-taken")
}

/// How far the view of the [`fitted_scroll`] column being drawn reaches past the column's own
/// height: the spare room it has taken to fit a small overflow. Nothing outside such a column.
///
/// Content sized from the view's bottom edge (`settings_general::fill_height`) takes this off.
/// Sized from the stretched view it grew with the view, was then over by more than the spare
/// room, and the column went back to its own height: the page changed height on every frame.
pub(crate) fn spare_taken(ui: &Ui) -> f32 {
    let frame = ui.ctx().cumulative_frame_nr();
    ui.data(|d| d.get_temp::<SpareTaken>(spare_taken_id())).filter(|taken| taken.frame == frame).map_or(0.0, |taken| taken.points)
}

/// The most a column may be over its view and still show no scroll bar
/// ([`scroll_hiding_small_bar`]): under half a row of a list.
const SMALL_OVERFLOW: f32 = 24.0;

/// Shows `scroll`, an up-and-down column named by `salt`, with no scroll bar while its content
/// is over the view by [`SMALL_OVERFLOW`] or less. This hides the bar and nothing else: no size
/// changes, so the content is still over its view and has to scroll. The wheel and a drag move
/// it, and a control that takes keyboard focus is scrolled into view ([`follow_focus`]), but a
/// bar for a few points of travel is noise (Jeremy, 18/12/2026). The overflow is the frame
/// before's.
pub(crate) fn scroll_hiding_small_bar<R>(
    ui: &mut Ui,
    scroll: egui::ScrollArea,
    salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let id = ui.scope_id().with(("scroll-overflow", salt));
    let over = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let small = over > 0.0 && over <= SMALL_OVERFLOW;
    let bar = if small { egui::scroll_area::ScrollBarVisibility::AlwaysHidden } else { egui::scroll_area::ScrollBarVisibility::default() };
    let focus = ui.scope_id().with(("scroll-focus", salt));
    let out = scroll.id_salt(salt).scroll_bar_visibility(bar).show_viewport(ui, |ui, viewport| {
        let inner = add_contents(ui);
        follow_focus(ui, focus, viewport);
        inner
    });
    ui.data_mut(|d| d.insert_temp(id, out.content_size.y - out.inner_rect.height()));
    out
}

/// Scrolls the column `ui` is the content of so that the control keyboard focus has just moved
/// to is in view. Call it last inside the scroll area. egui moves focus on Tab but does not
/// scroll to it, so a control under the view's edge took focus unseen, and with the bar hidden
/// nothing showed there was more. It acts once, when focus changes, so the wheel is free to move
/// the column away from a focused control. `id` keeps the focus of the frame before.
///
/// A list that scrolls inside a page calls this before the page does. The list moves the control
/// into its own view, so the page scrolls to where the control lands ([`Landing`]), not to where
/// it was drawn this frame: that place can be past the end of the list's view, and the page then
/// scrolled further than the control needed.
fn follow_focus(ui: &Ui, id: egui::Id, viewport: egui::Rect) {
    let focused = ui.memory(|m| m.focused());
    let before = ui.data(|d| d.get_temp::<Option<egui::Id>>(id)).flatten();
    ui.data_mut(|d| d.insert_temp(id, focused));
    if focused == before {
        return;
    }
    let Some(control) = focused.and_then(|focused| ui.ctx().read_response(focused)) else {
        return;
    };
    // Only a control of this column: one in another column, or in a popup over it, is not ours.
    if control.layer_id == ui.layer_id() && ui.min_rect().intersects(control.rect) {
        let frame = ui.ctx().cumulative_frame_nr();
        let landed = ui.data(|d| d.get_temp::<Landing>(landing_id())).filter(|landing| landing.frame == frame && landing.control == control.id);
        let rect = landed.map_or(control.rect, |landing| landing.rect);
        ui.scroll_to_rect(rect, None);
        let landing = Landing { control: control.id, rect: moved_into(rect, ui.clip_rect(), viewport, ui.min_rect().height()), frame };
        ui.data_mut(|d| d.insert_temp(landing_id(), landing));
    }
}

/// Where the control that has just taken focus will be once the column drawn last has scrolled
/// to it, and the frame. The column around that one scrolls to this place ([`follow_focus`]).
#[derive(Clone, Copy)]
struct Landing {
    control: egui::Id,
    rect: egui::Rect,
    frame: u64,
}

fn landing_id() -> egui::Id {
    egui::Id::unique("scroll-focus-landing")
}

/// `rect` moved up or down by the least that brings it into `view`, as a column scrolls a
/// control into its view. A rect taller than the view, or already in it, stays where it is.
fn moved_into(rect: egui::Rect, view: egui::Rect, viewport: egui::Rect, content_height: f32) -> egui::Rect {
    let down = if rect.bottom() > view.bottom() && rect.top() > view.top() {
        -(rect.bottom() - view.bottom()).min(rect.top() - view.top())
    } else if rect.top() < view.top() && rect.bottom() < view.bottom() {
        (view.top() - rect.top()).min(view.bottom() - rect.bottom())
    } else {
        0.0
    };
    // The parent may clip part of the child. Only predict motion the child can make
    // within its own scroll range, leaving the rest for the parent.
    let above = viewport.top().max(0.0);
    let below = (content_height - viewport.bottom()).max(0.0);
    rect.translate(egui::vec2(0.0, down.clamp(-below, above)))
}

/// Where the scrolled page being drawn starts, how tall its view is, and the frame it was noted in.
#[derive(Clone, Copy)]
struct PageFrame {
    top: f32,
    view: f32,
    frame: u64,
}

fn page_frame_id() -> egui::Id {
    egui::Id::unique("scrolled-page-frame")
}

/// Notes the start of a scrolled page: call it first inside the scroll area, before any content.
/// [`end_space`] then knows how much of the view the page's content has used.
pub(crate) fn page_start(ui: &Ui) {
    let noted = PageFrame { top: ui.cursor().top(), view: ui.clip_rect().height(), frame: ui.ctx().cumulative_frame_nr() };
    ui.data_mut(|d| d.insert_temp(page_frame_id(), noted));
}

/// The empty space that ends a scrolled page, up to `pad`. A page whose content fits its view
/// gets only the space the view has left, so the space alone never makes the page scroll: a
/// scroll bar for a few points of nothing (Jeremy, 18/12/2026: common on most pages). A page
/// that scrolls anyway gets `pad` whole. Use it for the last space of every scrolled page, in
/// place of `add_space`. Outside a page noted this frame ([`page_start`]) it is `pad`.
pub(crate) fn end_space(ui: &mut Ui, pad: f32) {
    let frame = ui.ctx().cumulative_frame_nr();
    let noted = ui.data(|d| d.get_temp::<PageFrame>(page_frame_id())).filter(|noted| noted.frame == frame);
    let space = noted.map_or(pad, |noted| {
        // Measured from the page's start, so it is the same wherever the page is scrolled to.
        let content = ui.cursor().top() - noted.top;
        // Half a point under the view: a height that rounding puts over it would scroll.
        if content <= noted.view { pad.min((noted.view - content - 0.5).max(0.0)) } else { pad }
    });
    ui.add_space(space);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    /// The space that ends a page never makes the page scroll: content that fits its view keeps
    /// fitting with the space after it. A page that scrolls anyway, and a page with room to
    /// spare, get the space whole.
    #[test]
    fn the_space_that_ends_a_page_never_makes_it_scroll() {
        const PAD: f32 = 24.0;
        // The content's height with its end space, and the view's, for content `tall` in a view of 200.
        let page = |tall: f32| {
            let seen = Rc::new(Cell::new((0.0, 0.0)));
            let out = seen.clone();
            let mut harness = egui_kittest::Harness::new_ui(move |ui| {
                let scroll = super::fitted_scroll(ui, "page", 200.0, 0.0, |ui| {
                    ui.allocate_space(egui::vec2(40.0, tall));
                    super::end_space(ui, PAD);
                });
                out.set((scroll.content_size.y, scroll.inner_rect.height()));
            });
            harness.run_steps(3);
            seen.get()
        };
        let (content, view) = page(190.0);
        assert!(content <= view, "content that fits must not scroll for its end space: {content} in {view}");
        let (content, _) = page(100.0);
        assert!(content >= 100.0 + PAD, "room to spare: the space is whole: {content}");
        let (content, view) = page(300.0);
        assert!(content >= 300.0 + PAD && content > view, "a page that scrolls keeps the space whole: {content}");
    }

    /// Content a little taller than the column, by no more than the spare room under it, is
    /// shown whole with nothing to scroll. Taller than that, the column keeps its height and scrolls.
    #[test]
    fn a_small_overflow_takes_the_spare_room_and_a_large_one_scrolls() {
        let overflow = |over: f32| {
            let seen = Rc::new(Cell::new((0.0, 0.0)));
            let out = seen.clone();
            let mut harness = egui_kittest::Harness::new_ui(move |ui| {
                let scroll = super::fitted_scroll(ui, "column", 200.0, 12.0, |ui| ui.allocate_space(egui::vec2(40.0, 200.0 + over)));
                out.set((scroll.content_size.y, scroll.inner_rect.height()));
            });
            harness.run_steps(3);
            let (content, view) = seen.get();
            content - view
        };
        assert!(overflow(0.0) <= 0.0);
        assert!(overflow(8.0) <= 0.0, "a few points over must not scroll: {}", overflow(8.0));
        assert!(overflow(60.0) > 12.0, "content well over the room scrolls: {}", overflow(60.0));
    }

    /// The spare room a column took is known to the column's own content and to nothing drawn
    /// after it: a list sized after the column would lose height the column never took from it.
    #[test]
    fn spare_room_taken_is_not_seen_after_the_column() {
        let seen = Rc::new(Cell::new((0.0, 0.0)));
        let out = seen.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            let scroll = super::fitted_scroll(ui, "column", 200.0, 12.0, |ui| {
                ui.allocate_space(egui::vec2(40.0, 208.0));
                super::spare_taken(ui)
            });
            out.set((scroll.inner, super::spare_taken(ui)));
        });
        harness.run_steps(3);
        let (inside, after) = seen.get();
        assert!(inside > 0.0, "the column took spare room for its small overflow: {inside}");
        assert!(after <= 0.0, "nothing after the column reads its spare room: {after}");
    }

    /// Tab to a row out of view in a list that scrolls inside a page: the list scrolls to the
    /// row. The list is whole in the page's view, so the page has no reason to move. The list
    /// ends at the page's last line, so the row is drawn under the page's view until the list
    /// has scrolled.
    #[test]
    fn a_list_that_scrolls_to_its_focused_row_leaves_the_page_where_it_was() {
        const ROWS: usize = 16;
        let seen = Rc::new(Cell::new((egui::Rect::NOTHING, egui::Rect::NOTHING)));
        let out = seen.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            let page = super::fitted_scroll(ui, "page", 200.0, 12.0, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.allocate_space(egui::vec2(60.0, 100.0));
                let list = super::scroll_hiding_small_bar(ui, egui::ScrollArea::vertical().max_height(100.0), "list", |ui| {
                    (0..ROWS).map(|row| ui.add_sized(egui::vec2(60.0, 20.0), egui::Button::new(format!("Row {row}"))).rect).last()
                });
                ui.allocate_space(egui::vec2(60.0, 400.0));
                (list.inner.unwrap_or(egui::Rect::NOTHING), list.inner_rect)
            });
            out.set(page.inner);
        });
        harness.run_steps(3);
        // The list is drawn in the page, so it is on screen where the page's scrolling puts it.
        let before = seen.get().1.top();
        for _ in 0..ROWS {
            harness.key_press(egui::Key::Tab);
            harness.run_steps(1);
        }
        harness.run_steps(30);
        let (last, list) = seen.get();
        let hidden = (list.top() - last.top()).max(last.bottom() - list.bottom()).max(0.0);
        assert!(hidden <= 0.5, "the list must bring its focused last row into view: {hidden} hidden");
        let moved = (list.top() - before).abs();
        assert!(moved <= 0.5, "the page must stay where it was: scrolled by {moved}");
    }

    #[test]
    fn the_page_reveals_a_focused_row_when_the_list_is_already_at_the_top() {
        let seen = Rc::new(Cell::new(0.0));
        let out = seen.clone();
        let focus = Rc::new(Cell::new(false));
        let ask = focus.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            let mut page = egui::ScrollArea::vertical().max_height(200.0);
            if !ask.get() {
                page = page.vertical_scroll_offset(120.0);
            }
            let page = super::scroll_hiding_small_bar(ui, page, "page", |ui| {
                ui.allocate_space(egui::vec2(60.0, 70.0));
                let list = super::scroll_hiding_small_bar(ui, egui::ScrollArea::vertical().max_height(100.0), "list", |ui| {
                    let row = ui.button("First row");
                    if ask.get() {
                        row.request_focus();
                    }
                    ui.allocate_space(egui::vec2(60.0, 240.0));
                    row.rect
                });
                ui.allocate_space(egui::vec2(60.0, 400.0));
                list.inner
            });
            out.set(page.inner_rect.top() - page.inner.top());
        });
        harness.run_steps(4);
        assert!(seen.get() > 0.0, "the page must start with the first row clipped");
        focus.set(true);
        harness.run_steps(30);
        assert!(seen.get() <= 0.5, "the page left the focused row clipped by {}", seen.get());
    }

    /// How far the last control of a column is out of the column's view, after `act`: nothing
    /// where it is whole in the view. The column is 200 tall with 12 to spare, its content is
    /// over it by `over`, and the last control is the last 20 points of the content.
    fn last_control_hidden(over: f32, act: impl FnOnce(&mut egui_kittest::Harness<'_>)) -> f32 {
        let seen = Rc::new(Cell::new((egui::Rect::NOTHING, egui::Rect::NOTHING)));
        let out = seen.clone();
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            let scroll = super::fitted_scroll(ui, "column", 200.0, 12.0, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let control = egui::vec2(60.0, 20.0);
                ui.add_sized(control, egui::Button::new("First"));
                ui.allocate_space(egui::vec2(60.0, 160.0 + over));
                ui.add_sized(control, egui::Button::new("Last")).rect
            });
            out.set((scroll.inner, scroll.inner_rect));
        });
        harness.run_steps(3);
        act(&mut harness);
        harness.run_steps(30);
        let (last, view) = seen.get();
        (view.top() - last.top()).max(last.bottom() - view.bottom()).max(0.0)
    }

    /// Content over the column by 20: more than the spare room, so it is not fitted, and little
    /// enough that the bar is hidden.
    const BAR_HIDDEN: f32 = 20.0;
    /// Content over the column by far more: it scrolls with its bar.
    const BAR_SHOWN: f32 = 300.0;

    /// Hiding the bar is not fitting: a column over by more than its spare room still has its
    /// last control out of view, and the wheel brings it in, with the bar hidden and with it shown.
    #[test]
    fn the_wheel_reaches_the_last_control_with_the_bar_hidden_or_shown() {
        let wheel = |harness: &mut egui_kittest::Harness<'_>| {
            harness.hover_at(egui::pos2(30.0, 100.0));
            harness.run_steps(1);
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -600.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            });
        };
        for over in [BAR_HIDDEN, BAR_SHOWN] {
            assert!(last_control_hidden(over, |_| {}) > 0.0, "over by {over}: the last control starts out of view");
            let hidden = last_control_hidden(over, wheel);
            assert!(hidden <= 0.5, "over by {over}: the wheel must bring the last control into view: {hidden} hidden");
        }
    }

    /// Tab to the last control scrolls it into view, with the bar hidden and with it shown: focus
    /// must not go to a control the column does not show.
    #[test]
    fn keyboard_focus_brings_the_last_control_into_view() {
        let tab_to_last = |harness: &mut egui_kittest::Harness<'_>| {
            harness.key_press(egui::Key::Tab);
            harness.run_steps(1);
            harness.key_press(egui::Key::Tab);
        };
        for over in [BAR_HIDDEN, BAR_SHOWN] {
            let hidden = last_control_hidden(over, tab_to_last);
            assert!(hidden <= 0.5, "over by {over}: the focused last control must be in view: {hidden} hidden");
        }
    }
}
