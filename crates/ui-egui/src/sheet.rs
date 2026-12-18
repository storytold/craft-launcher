//! The shape the launcher's large dialogs (Settings, release notes) share, so they sit
//! beside the app page as one family: a card that nearly fills the window, a header with a wash of
//! the brand colour under a 2 px rule, a body that scrolls (the bar in the brand colour), and
//! sections laid out in two columns once there is room.
//!
//! Invariants: every colour comes from [`Tokens`]; nothing here owns state; the card is never
//! larger than the window, and a window too narrow for two columns gets one.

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
                    ui.label(widgets::heading(title, theme::SHEET_TITLE, t.ink_strong));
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

/// A column that scrolls up and down in `height`, and takes up to `spare` more under it before it
/// offers a scroll bar: content that is over by less than the margin left under the column fits
/// in that margin, so no bar comes for a scroll of a few points (Jeremy, 18/12/2026). The content's
/// height is known from the frame before, so the column settles one frame after a change.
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
    let out = quiet_scroll_area(ui, egui::ScrollArea::vertical().max_height(room), salt, |ui| {
        page_start(ui);
        add_contents(ui)
    });
    ui.data_mut(|d| d.insert_temp(id, out.content_size.y));
    out
}

/// The most a column may be over its view and still show no scroll bar ([`quiet_scroll_area`]):
/// under half a row of a list.
const SMALL_OVERFLOW: f32 = 24.0;

/// Shows `scroll`, an up-and-down column named by `salt`, with no scroll bar while its content
/// is over the view by [`SMALL_OVERFLOW`] or less. Content that is real, and a little too tall,
/// has to scroll: the wheel, a drag and the keyboard still move it, but a bar for a few points
/// of travel is noise (Jeremy, 18/12/2026). The overflow is the frame before's.
pub(crate) fn quiet_scroll_area<R>(
    ui: &mut Ui,
    scroll: egui::ScrollArea,
    salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let id = ui.scope_id().with(("scroll-overflow", salt));
    let over = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let small = over > 0.0 && over <= SMALL_OVERFLOW;
    let bar = if small { egui::scroll_area::ScrollBarVisibility::AlwaysHidden } else { egui::scroll_area::ScrollBarVisibility::default() };
    let out = scroll.id_salt(salt).scroll_bar_visibility(bar).show(ui, add_contents);
    ui.data_mut(|d| d.insert_temp(id, out.content_size.y - out.inner_rect.height()));
    out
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
}
