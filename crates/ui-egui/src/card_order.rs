//! The user's own card order: the "Custom" sort, the drag mark on a card's left edge, and the lock.
//!
//! The Apps and Nightly pages share all of it (Jeremy, 05/12: the two pages share behaviour), and
//! one saved order, `Settings::card_order`. Pinning is separate: on the Apps page a pinned card
//! moves among the pinned cards (`Settings::pinned`), and every other card moves in this order.
//! With "Group apps not installed" on, a card on the Apps page trades places only with cards of
//! its own section (installed or not), since it is drawn in that section whatever the order says.
//!
//! Invariants:
//! - A move never drops an id from the order: ids not on screen keep their places.
//! - Moving a card under another sort first takes the order on screen as the custom order, so
//!   switching to Custom never reshuffles what the user was looking at.
//! - A locked order draws no mark and takes no drag, key or menu move.
//! - A dragged card is lifted: its slot shows an empty place, and the card follows the pointer
//!   as a ghost above the page. The other cards slide to their new slots. Drop targets are the
//!   slots, never the sliding cards, so a card in flight cannot take a drop twice. With reduced
//!   motion nothing slides.
//! - Every move works without a pointer: the mark is a focus stop that takes the arrow keys, and
//!   the card's menu has Move up and Move down.

use crate::controls::Controls as _;
use egui::{CornerRadius, Rect, Sense, Ui, vec2};

use crate::app::LauncherUi;
use crate::i18n::fmt;
use crate::settings::{Settings, SortKey};
use crate::theme::Tokens;

/// How long a card takes to slide to a new slot, and how long after a move cards may still slide
/// (longer than a slide, so one that starts at the last moment still finishes).
const SLIDE: f64 = 0.22;
const SETTLE: f64 = 0.4;

/// One card's slide: from where it was when its slot last changed, to that slot. Places are
/// relative to the page's top left, so scrolling moves neither end.
#[derive(Clone, Copy)]
struct Slide {
    from: egui::Vec2,
    to: egui::Vec2,
    start: f64,
    /// How solid the card was drawn when this slide began.
    from_opacity: f32,
    /// The card changes row. Flying it across the grid, over the cards between, read as rough
    /// (Jeremy, 05/12). Instead it leaves by its row's end and arrives by the other row's: a
    /// short slide this far along the row while it fades out, then the same in.
    wrap: Option<f32>,
    /// The card was last drawn as the dragged ghost: it flies straight to its slot when dropped.
    lifted: bool,
}

impl Slide {
    /// Where the card is at `now`, and how solid. A slide starts fast and eases into its slot,
    /// so a card that is sent somewhere new in mid-flight turns without a visible stop.
    fn at(&self, now: f64) -> (egui::Vec2, f32) {
        let t = ((now - self.start) / SLIDE).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return (self.to, 1.0);
        }
        let Some(reach) = self.wrap else {
            let eased = 1.0 - (1.0 - t).powi(3);
            return (self.from + (self.to - self.from) * eased, self.from_opacity + (1.0 - self.from_opacity) * eased);
        };
        // To a later row: out to the right, in from the left. To an earlier row: the reverse.
        let along = vec2(if self.to.y > self.from.y { reach } else { -reach }, 0.0);
        if t < 0.5 {
            let out = t * 2.0;
            (self.from + along * (out * out), self.from_opacity * (1.0 - out))
        } else {
            let inward = (t - 0.5) * 2.0;
            (self.to - along * (1.0 - inward).powi(3), inward)
        }
    }
}

/// Where to draw a card whose slot is at `to`, how solid, and whether it is still on its way.
/// With `animate` off the card is in its slot (or, `lifted`, under the pointer), and that place
/// is where a later slide starts from. `width` is the card's.
fn slide(ctx: &egui::Context, id: &str, to: egui::Vec2, width: f32, now: f64, animate: bool, lifted: bool) -> (egui::Vec2, f32, bool) {
    let key = egui::Id::unique(("card-slide", id));
    let rest = Slide { from: to, to, start: f64::NEG_INFINITY, from_opacity: 1.0, wrap: None, lifted };
    let mut state = if animate { ctx.data(|d| d.get_temp::<Slide>(key)).unwrap_or(rest) } else { rest };
    let moved = to - state.to;
    if moved.length() > 0.5 {
        // A new slot: carry on from where, and how solid, the card is drawn now.
        let (from, from_opacity) = state.at(now);
        let wrap = (!state.lifted && (to.y - from.y).abs() > 1.0).then_some(width * 0.5);
        state = Slide { from, to, start: now, from_opacity, wrap, lifted: false };
    } else {
        // The same slot, moved by a hair as the page was laid out again: no new slide.
        state.from += moved;
        state.to = to;
    }
    ctx.data_mut(|d| d.insert_temp(key, state));
    let (at, opacity) = state.at(now);
    let moving = at != to || opacity < 1.0;
    if moving {
        ctx.request_repaint();
    }
    (at, opacity, moving)
}

/// Where and how a card is drawn this frame: see [`LauncherUi::card_place`].
pub(crate) struct CardPlace {
    pub rect: Rect,
    /// The dragged card, drawn above the page.
    pub ghost: bool,
    pub opacity: f32,
}

impl CardPlace {
    /// Whether the card needs a `Ui` of its own ([`card_ui`]): it is lifted or not fully solid.
    pub(crate) fn own_ui(&self) -> bool {
        self.ghost || self.opacity < 1.0
    }
}

/// The `Ui` a card is drawn in, filling its place. A ghost is drawn above the page.
pub(crate) fn card_ui(ui: &mut Ui, id: &str, place: &CardPlace) -> Ui {
    let mut builder = egui::UiBuilder::new().id_salt(("card", id)).max_rect(place.rect).layout(egui::Layout::top_down(egui::Align::Min));
    if place.ghost {
        builder = builder.layer_id(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("card-ghost")));
    }
    let mut card = ui.new_child(builder);
    if place.own_ui() {
        // The ghost is solid: faded, the cards under it showed through its text.
        card.multiply_opacity(if place.ghost { 1.0 } else { place.opacity });
    }
    card
}

/// The width of a table row's mark slot.
pub(crate) const MARK_SLOT_W: f32 = 12.0;

/// A drag of a card that is not pinned: the card, and what Escape puts back.
pub(crate) struct Drag {
    id: &'static str,
    order: Vec<String>,
    sort: (SortKey, bool),
}

/// Where `id` sits in the custom order; an id the order does not hold sorts after those it does.
pub(crate) fn rank(order: &[String], id: &str) -> usize {
    order.iter().position(|o| o == id).unwrap_or(usize::MAX)
}

/// Makes `order` hold every id in `on_screen`. With `replace` the cards on screen come first, in
/// the order shown, and the ids `order` held that are not on screen follow; without it the order
/// is kept and only the missing ids are added at the end.
fn seed(order: &mut Vec<String>, on_screen: &[&str], replace: bool) {
    if replace {
        let rest: Vec<String> = order.drain(..).filter(|o| !on_screen.contains(&o.as_str())).collect();
        order.extend(on_screen.iter().map(|id| (*id).to_string()));
        order.extend(rest);
    } else {
        for id in on_screen {
            if !order.iter().any(|o| o == id) {
                order.push((*id).to_string());
            }
        }
    }
}

/// Moves `from` to just before or just after `target`. Nothing changes unless `order` holds both.
fn move_beside(order: &mut Vec<String>, from: &str, target: &str, before: bool) {
    if from == target || !order.iter().any(|o| o == target) {
        return;
    }
    let Some(at) = order.iter().position(|o| o == from) else { return };
    let item = order.remove(at);
    let to = order.iter().position(|o| o == target).map_or(order.len(), |i| if before { i } else { i + 1 });
    order.insert(to, item);
}

/// Where a card's mark sits: a narrow strip inside the card's left padding, half way down.
pub(crate) fn card_mark_zone(card: Rect) -> Rect {
    Rect::from_center_size(egui::pos2(card.left() + 10.0, card.center().y), vec2(16.0, 48.0))
}

impl LauncherUi {
    /// Whether `id` moves among the pinned cards (the Apps page) rather than in the custom order.
    fn moves_as_pinned(&self, id: &str) -> bool {
        !self.nightly.active && self.settings.is_pinned(id)
    }

    /// Whether `a` and `b` are in one section of the page, so they may trade places, as
    /// `catalog_sections` draws them: both pinned (installed or not), or neither and, with "Group
    /// apps not installed" on (Apps page), both installed or neither.
    fn same_section(&self, a: &str, b: &str) -> bool {
        let grouped = !self.nightly.active && self.settings.group_not_installed;
        match (self.moves_as_pinned(a), self.moves_as_pinned(b)) {
            (true, true) => true,
            (false, false) => !grouped || self.is_installed(a) == self.is_installed(b),
            _ => false,
        }
    }

    /// Whether the lock beside Sort holds the order still. The lock is drawn with the cards only
    /// (`views::sort_picker`), so it does not hold a table's pinned rows, which a user in Table
    /// view could not otherwise unlock (#1969).
    pub(crate) fn order_held(&self) -> bool {
        self.settings.order_locked() && self.settings.view == crate::settings::ViewMode::Grid
    }

    /// The card being dragged, pinned or not.
    fn dragged_card(&self) -> Option<&str> {
        self.order_dragging.as_ref().map(|drag| drag.id).or(self.pin_dragging.as_ref().map(|(id, _)| id.as_str()))
    }

    /// Where to draw the card whose place in the grid is `slot`, and whether it is the ghost.
    ///
    /// The dragged card follows the pointer, and its slot is painted here as an empty place. Any
    /// other card slides from where it was drawn to `slot` while a drag runs and for a moment
    /// after a move; otherwise it is drawn in `slot`. Places are kept relative to the page, so
    /// scrolling slides nothing. `ui` is the page's own `Ui`, the same for every card.
    pub(crate) fn card_place(&mut self, ui: &Ui, id: &str, slot: Rect) -> CardPlace {
        let now = ui.input(|i| i.time);
        if self.order_dragging.is_some() || self.pin_dragging.is_some() || self.order_moved_at == f64::INFINITY {
            self.order_moved_at = now;
        }
        let ghost = self.dragged_card() == Some(id);
        let sliding = !self.reduce_motion && now - self.order_moved_at <= SETTLE;
        let rect = if ghost {
            let t = Tokens::get(ui.ctx());
            ui.painter().rect(slot, CornerRadius::ZERO, t.sunken, t.hairline(), egui::StrokeKind::Inside);
            let rect = self.ghost_centre(ui, slot).map_or(slot, |centre| Rect::from_center_size(centre, slot.size()));
            // A strong outline marks the lifted card, on its own layer above the page.
            let lifted = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("card-ghost"));
            ui.ctx().layer_painter(lifted).rect_stroke(
                rect.expand(1.0),
                CornerRadius::ZERO,
                egui::Stroke::new(1.0, t.ink_strong),
                egui::StrokeKind::Outside,
            );
            rect
        } else {
            slot
        };
        // The ghost's place is recorded too, so the card slides into its slot when it is dropped.
        let origin = ui.min_rect().min;
        let at = rect.min - origin;
        let (place, opacity, moving) = slide(ui.ctx(), id, at, slot.width(), now, sliding && !ghost, ghost);
        if ghost || !moving {
            // At rest a card is drawn in its slot exactly, so nothing shifts when a slide ends.
            return CardPlace { rect, ghost, opacity: 1.0 };
        }
        // In flight the card keeps to whole pixels, so its border and text stay sharp.
        let pixels = ui.ctx().pixels_per_point();
        let place = vec2((place.x * pixels).round(), (place.y * pixels).round()) / pixels;
        CardPlace { rect: Rect::from_min_size(origin + place, slot.size()), ghost: false, opacity }
    }

    /// The custom order takes over from the sort in force, starting from the order on screen.
    fn adopt_custom_order(&mut self) {
        let on_screen = self.cards_on_screen.clone();
        let Settings { card_order, sort, sort_descending, .. } = &mut self.settings;
        seed(card_order, &on_screen, *sort != SortKey::Custom);
        (*sort, *sort_descending) = (SortKey::Custom, false);
    }

    /// The card `delta` places from `id` on screen, among the cards `id` may trade places with.
    fn order_neighbour(&self, id: &str, delta: isize) -> Option<&'static str> {
        let peers: Vec<&'static str> = self.cards_on_screen.iter().copied().filter(|c| self.same_section(c, id)).collect();
        let at = peers.iter().position(|c| *c == id)?;
        peers.get(at.checked_add_signed(delta)?).copied()
    }

    /// Moves `id` one place earlier (`delta = -1`) or later (`delta = 1`): what the arrow keys on
    /// its mark and the Move rows of its menu do.
    pub(crate) fn step_card(&mut self, id: &str, delta: isize) {
        if self.order_held() {
            return;
        }
        // The cards slide to their new places: `card_place` reads this as "moved just now".
        self.order_moved_at = f64::INFINITY;
        if self.moves_as_pinned(id) {
            let on_screen = self.cards_on_screen.clone();
            let slot = self.settings.pinned_neighbor(id, delta, |p| on_screen.contains(&p));
            if let Some(slot) = slot {
                self.settings.reorder_pinned_to(id, if delta < 0 { slot } else { slot + 1 });
            }
        } else if let Some(neighbour) = self.order_neighbour(id, delta) {
            self.adopt_custom_order();
            move_beside(&mut self.settings.card_order, id, neighbour, delta < 0);
        }
    }

    /// The Move up and Move down rows for a card that is not pinned. Returns whether it drew any.
    pub(crate) fn menu_order(&mut self, ui: &mut Ui, id: &str) -> bool {
        if self.order_held() || self.moves_as_pinned(id) {
            return false;
        }
        let mut drew = false;
        for (delta, label) in [(-1, tl!("Move up")), (1, tl!("Move down"))] {
            if self.order_neighbour(id, delta).is_some() {
                drew = true;
                if ui.action(label).clicked() {
                    self.step_card(id, delta);
                    ui.close();
                }
            }
        }
        drew
    }

    /// The drag mark: a short rule in `zone`. Dragging it moves the card; with keyboard focus the
    /// arrow keys move it one place. `name` is the app's name, for the mark's accessible name.
    pub(crate) fn order_mark(&mut self, ui: &Ui, zone: Rect, id: &'static str, name: &str) {
        if self.order_held() {
            return;
        }
        let t = Tokens::get(ui.ctx());
        // Named after the app, not its place, so keyboard focus follows the card when it moves.
        let resp = ui.interact(zone, egui::Id::unique(("order-mark", id)), Sense::click_and_drag());
        let dragging = self.dragged_card() == Some(id);
        let lit = dragging || resp.hovered() || resp.has_focus();
        let rule = Rect::from_center_size(zone.center(), vec2(2.0, (zone.height() - 8.0).min(24.0)));
        ui.painter().rect_filled(rule, CornerRadius::ZERO, if lit { t.ink_strong } else { t.muted });
        let tip = fmt(tl!("Reorder {name}"), &[("name", name)]);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
        if resp.has_focus() {
            crate::widgets::paint_focus_ring(ui, zone, &t);
            // The arrow keys move the card here, not the focus.
            let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(resp.id, arrows));
            let delta = ui.input(|i| {
                let pressed = |keys: [egui::Key; 2]| keys.into_iter().any(|key| i.key_pressed(key));
                if pressed([egui::Key::ArrowLeft, egui::Key::ArrowUp]) {
                    -1
                } else if pressed([egui::Key::ArrowRight, egui::Key::ArrowDown]) {
                    1
                } else {
                    0
                }
            });
            if delta != 0 {
                self.step_card(id, delta);
            }
        }
        // Only on the drag's first frame: see `order_drag_release` for where it ends.
        if resp.drag_started() {
            let pointer = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()));
            self.order_grab = pointer.map_or(egui::Vec2::ZERO, |pointer| pointer - zone.center());
            if self.moves_as_pinned(id) {
                self.pin_dragging = Some((id.to_string(), self.settings.pinned.clone()));
            } else {
                let (order, sort) = (self.settings.card_order.clone(), (self.settings.sort, self.settings.sort_descending));
                self.adopt_custom_order();
                self.order_dragging = Some(Drag { id, order, sort });
            }
        }
        if dragging {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::Grab);
    }

    /// A table row's mark, in a narrow slot of the row's own layout.
    pub(crate) fn order_mark_slot(&mut self, ui: &mut Ui, id: &'static str, name: &str) {
        let (zone, _) = ui.allocate_exact_size(vec2(MARK_SLOT_W, crate::density::table_control_h(ui)), Sense::hover());
        self.order_mark(ui, zone, id, name);
    }

    /// The middle of the ghost, for a grid whose slots are the size of `slot`. The pointer holds
    /// the ghost by its left edge, so the pointer itself says little about which slot the ghost
    /// is over: with it, a ghost covering the next card whole did not move that card
    /// (Jeremy's screenshot, 05/12).
    pub(crate) fn ghost_centre(&self, ui: &Ui, slot: Rect) -> Option<egui::Pos2> {
        let pointer = ui.input(|i| i.pointer.interact_pos())?;
        Some(pointer - self.order_grab + (slot.center() - card_mark_zone(slot).center()))
    }

    /// While a card is dragged, the slot the middle of the ghost is over gives up its place: its
    /// card moves to the side the dragged card came from. After that the ghost is over its own
    /// slot, so nothing flips back and forth. `viewport` is the part of the page on screen, so a
    /// card scrolled out of sight takes no drop.
    pub(crate) fn order_drop_target(&mut self, ui: &Ui, id: &str, rect: Rect, viewport: Rect) {
        let Some(from) = self.order_dragging.as_ref().map(|drag| drag.id) else { return };
        if from == id || !self.same_section(from, id) {
            return;
        }
        let Some(pos) = self.ghost_centre(ui, rect) else { return };
        if rect.contains(pos) && viewport.contains(pos) {
            let order = &mut self.settings.card_order;
            let before = rank(order, from) > rank(order, id);
            move_beside(order, from, id, before);
        }
    }

    /// Escape during a drag puts back the order and the sort the drag started from. Runs before
    /// the page's cards are drawn.
    ///
    /// A drag whose button came up while its page was not drawn (another page was opened in
    /// mid-drag) ended there, so it is dropped here before any slot can take a drop from it. The
    /// frame of a release on this page still has `primary_released`, so that drop works as before.
    pub(crate) fn order_drag_escape(&mut self, ui: &Ui) {
        if ui.input(|i| !i.pointer.primary_down() && !i.pointer.primary_released()) {
            self.order_dragging = None;
        }
        if self.order_dragging.is_some()
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some(drag) = self.order_dragging.take()
        {
            self.settings.card_order = drag.order;
            (self.settings.sort, self.settings.sort_descending) = drag.sort;
        }
    }

    /// A drag ends when the pointer is up. Runs after the page's cards are drawn, so the drop
    /// targets have seen the frame in which the button was released.
    pub(crate) fn order_drag_release(&mut self, ui: &Ui) {
        if !ui.input(|i| i.pointer.primary_down()) {
            self.order_dragging = None;
        }
    }

    /// The toolbar's lock, joined to Sort on both pages: locked, cards and pinned apps stay put.
    /// It is lit while the order is unlocked, the state that is not the default.
    pub(crate) fn order_lock_toggle(&mut self, ui: &mut Ui) {
        let locked = self.settings.order_locked();
        let tip = if locked { tl!("Unlock card order") } else { tl!("Lock card order") };
        if crate::bar::lock_toggle(ui, locked, tl!("Unlock card order"), tip).clicked() {
            self.settings.card_order_unlocked = locked;
            (self.order_dragging, self.pin_dragging) = (None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(order: &[String]) -> Vec<&str> {
        order.iter().map(String::as_str).collect()
    }

    fn order(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn a_move_puts_the_card_beside_its_target_and_keeps_every_other_id() {
        let mut o = order(&["a", "b", "c", "d"]);
        move_beside(&mut o, "d", "b", true);
        assert_eq!(ids(&o), ["a", "d", "b", "c"]);
        move_beside(&mut o, "a", "c", false);
        assert_eq!(ids(&o), ["d", "b", "c", "a"]);
        // An id the order does not hold, as source or as target, changes nothing.
        move_beside(&mut o, "x", "b", true);
        move_beside(&mut o, "b", "x", true);
        move_beside(&mut o, "b", "b", true);
        assert_eq!(ids(&o), ["d", "b", "c", "a"]);
    }

    #[test]
    fn taking_over_from_another_sort_keeps_the_screen_order_and_the_ids_off_screen() {
        let mut o = order(&["hidden", "b", "a"]);
        seed(&mut o, &["a", "b", "c"], true);
        assert_eq!(ids(&o), ["a", "b", "c", "hidden"]);
    }

    #[test]
    fn an_order_already_custom_only_gains_the_cards_it_did_not_hold() {
        let mut o = order(&["b", "hidden", "a"]);
        seed(&mut o, &["a", "b", "c"], false);
        assert_eq!(ids(&o), ["b", "hidden", "a", "c"]);
    }

    #[test]
    fn an_id_outside_the_order_sorts_after_those_inside() {
        let o = order(&["b", "a"]);
        let mut shown = vec!["new", "a", "b"];
        shown.sort_by_key(|id| rank(&o, id));
        assert_eq!(shown, ["b", "a", "new"]);
    }
}
