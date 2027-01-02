//! Small building blocks in getartcraft.com's style: mono labels, square buttons, badges and
//! hairline cell groups.
//!
//! Upper-case text is drawn upper case but announced to screen readers as written.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::controls::Controls as _;
use egui::{Color32, CornerRadius, Galley, Rect, Response, RichText, Sense, Stroke, Ui, vec2};

use crate::app::TitleBar;
use crate::theme::{self, Tokens};
use crate::theme_shape as shape;
use crate::update_look::UpdateLook;

/// Whether the Georgian face in use draws Mtavruli (U+1C90–U+1CBF), the capitals Unicode maps
/// Georgian letters to. Set when the face loads; until then, and without one, Georgian stays as
/// written, since a face without them (DejaVu Sans, older Sylfaen) would draw boxes.
static GEORGIAN_CAPS: AtomicBool = AtomicBool::new(false);

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn set_georgian_caps(on: bool) {
    GEORGIAN_CAPS.store(on, Ordering::Relaxed);
}

/// `text` in upper case. Georgian goes to Mtavruli only when the face draws it.
fn upper(text: &str) -> String {
    upper_with(text, GEORGIAN_CAPS.load(Ordering::Relaxed))
}

/// [`upper`] with the face's Georgian capitals given rather than read from [`GEORGIAN_CAPS`].
fn upper_with(text: &str, georgian_caps: bool) -> String {
    text.chars().fold(String::with_capacity(text.len()), |mut out, c| {
        if !georgian_caps && ('\u{10d0}'..='\u{10ff}').contains(&c) {
            out.push(c);
        } else {
            out.extend(c.to_uppercase());
        }
        out
    })
}

/// `text` laid out upper case in `family`, `spacing` points between letters.
pub fn caps(ui: &Ui, text: &str, size: f32, family: egui::FontFamily, spacing: f32, color: Color32) -> Arc<Galley> {
    let format = egui::TextFormat { font_id: egui::FontId::new(size, family), color, extra_letter_spacing: spacing, ..Default::default() };
    ui.painter().layout_job(egui::text::LayoutJob::single_section(upper(text), format))
}

/// A `.hud-label`: 11 px Geist Mono, upper case, widely spaced.
pub fn hud_galley(ui: &Ui, text: &str, color: Color32) -> Arc<Galley> {
    let (family, spacing) = crate::card_type::label(ui);
    caps(ui, text, theme::HUD_SIZE, family, spacing, color)
}

/// Paints `galley` at the left of `rect`, centred vertically.
fn paint_left(ui: &Ui, rect: Rect, galley: Arc<Galley>, color: Color32) {
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley_with_override_text_color(pos, galley, color);
}

/// Paints `galley` centred in `rect`.
fn paint_centred(ui: &Ui, rect: Rect, galley: Arc<Galley>, color: Color32) {
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, color);
}

/// A mono label.
pub fn hud(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = hud_galley(ui, text, color);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    paint_left(ui, rect, galley, color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

/// A mono label cut to one line with "…" where it is wider than `max_width`; the full text shows
/// on hover and is what screen readers read.
pub fn hud_elided(ui: &mut Ui, text: &str, color: Color32, max_width: f32) -> Response {
    hud_elided_spans(ui, &[(text, color)], max_width)
}

/// [`hud_elided`] with each piece of the text in its own colour.
pub fn hud_elided_spans(ui: &mut Ui, spans: &[(&str, Color32)], max_width: f32) -> Response {
    let mut job = egui::text::LayoutJob::default();
    let (family, spacing) = crate::card_type::label(ui);
    for (text, color) in spans {
        let format = egui::TextFormat {
            font_id: egui::FontId::new(theme::HUD_SIZE, family.clone()),
            color: *color,
            extra_letter_spacing: spacing,
            ..Default::default()
        };
        job.append(&upper(text), 0.0, format);
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.min(ui.available_width()).max(0.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    // Each piece keeps the colour it was laid out with; nothing overrides it.
    let fallback = spans.first().map_or(Color32::PLACEHOLDER, |(_, c)| *c);
    ui.painter().galley(pos, galley, fallback);
    let text: String = spans.iter().map(|(t, _)| *t).collect();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    if elided { resp.on_hover_text(text) } else { resp }
}

/// "01 / Features": a section eyebrow, the index faint.
pub fn eyebrow(ui: &mut Ui, index: &str, label: &str) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        hud(ui, index, t.faint);
        hud(ui, " / ", t.faint);
        hud(ui, label, t.muted);
    });
}

/// A solid chip with a bold mono label: an app's number tab (the site's `AppTab`).
pub fn tag(ui: &mut Ui, text: &str, fill: Color32, ink: Color32) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = caps(ui, text, theme::HUD_SIZE, theme::mono_bold(), t.skin().hud_spacing, ink);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, shape::corner(t.shape.sm, rect), fill);
    paint_centred(ui, rect, galley, ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

/// A vertical hairline `height` tall: divides the header's cells.
pub fn rule(ui: &mut Ui, height: f32) {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, height), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), t.hairline());
}

/// The width a joined cell takes beyond its visible square: it overlaps the cell to its right by
/// this much, so the two share one hairline instead of drawing two side by side (INV-07).
pub(crate) const JOINED_OVERLAP: f32 = 1.0;

/// A square header cell with a 16 px icon and a hairline on its left; on hover it takes the control
/// hover fill (no inverted white). In the wide header (`height` 40) the Bell and Gear are joined
/// 36 × 36 cells: pass `joined_left` for a cell with another joined cell on its right, which then
/// overlaps it by [`JOINED_OVERLAP`] so the pair reads 72 × 36 with one divider. While `busy` it
/// shows a spinner and can't be clicked. A `selected` cell (its page or panel is open) is drawn as
/// a selected header tab and reads out as selected.
pub fn nav_icon(ui: &mut Ui, icon: egui::ImageSource<'static>, tip: &str, height: f32, busy: bool) -> Response {
    nav_icon_joined(ui, icon, tip, height, busy, false, false)
}

pub(crate) fn nav_icon_joined(
    ui: &mut Ui,
    icon: egui::ImageSource<'static>,
    tip: &str,
    height: f32,
    busy: bool,
    joined_left: bool,
    selected: bool,
) -> Response {
    let t = Tokens::get(ui.ctx());
    // Every header width keeps the shared square, so a narrower window doesn't fall back to bare dividers.
    if height >= 36.0 {
        // Joined: the shared icon square, as in the toolbar.
        if joined_left {
            ui.add_space(-JOINED_OVERLAP);
        }
        let tone = if selected { crate::buttons::Tone::Selected } else { crate::buttons::Tone::Raised };
        let resp = crate::buttons::square(ui, crate::buttons::Mark::Image(icon), tone, busy);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, !busy, selected, tip));
        return resp.on_hover_text(tip);
    }
    let (rect, resp) = ui.allocate_exact_size(vec2(height, height), if busy { Sense::hover() } else { Sense::click() });
    let p = ui.painter();
    let hovered = resp.hovered() && !busy;
    // Fill first, then the edge, so the hover fill never hides the divider.
    if selected {
        p.rect_filled(rect, CornerRadius::ZERO, t.segment_selected);
        p.rect_filled(rect.with_min_y(rect.bottom() - 2.0), CornerRadius::ZERO, t.accent);
    } else if hovered {
        p.rect_filled(rect, CornerRadius::ZERO, t.hover_on(t.top_bar));
    }
    p.vline(rect.left() + 0.5, rect.y_range(), t.hairline());
    if busy {
        paint_busy_spinner(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), t.muted);
    } else {
        let tint = if hovered || selected { t.ink_strong } else { t.muted };
        egui::Image::new(icon).tint(tint).paint_at(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)));
    }
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, !busy, selected, tip));
    let resp = resp.on_hover_text(tip);
    if busy { resp } else { resp.on_hover_cursor(egui::CursorIcon::PointingHand) }
}

/// How far in from the window's edges a custom title bar's window resizes ([`window_edges`]).
/// The title bar's own controls leave this band alone.
const RESIZE_EDGE: f32 = 5.0;
/// Width of one caption button, as Windows' own.
const CAPTION_W: f32 = 46.0;

/// How wide the resize band along the window's edges is right now: nothing while the window is
/// maximized or full screen, when `window_edges` offers no resizing and the edges are the screen's,
/// so the controls there reach all the way to the corner (#374).
fn resize_band(ctx: &egui::Context) -> f32 {
    let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
    if maximized || fullscreen { 0.0 } else { RESIZE_EDGE }
}

/// Custom title bars: dragging the header's empty space moves the window, and double-clicking it
/// maximizes or restores it. Call before drawing the header, so its controls stay on top.
pub fn title_bar_drag(ui: &mut Ui) {
    let r = ui.max_rect();
    let band = resize_band(ui.ctx());
    let rect = Rect::from_min_max(r.min + vec2(band, band), r.max - vec2(band, 0.0));
    let resp = ui.interact(rect, ui.scope_id().with("title-bar"), Sense::click_and_drag());
    // Each press moves the window at most once (`sent`). Where the release always arrives —
    // Windows, macOS, the web — egui's own `drag_started_by` says it and nothing else runs.
    // On Linux and the BSDs the window system never reports the release that ends a move
    // (rust-windowing/winit#2999, emilk/egui#7959): egui keeps the button pressed and its drag
    // bookkeeping never ends, so the next press is no press and every second drag attempt does
    // nothing (#1358). A held press from an earlier frame that moves over the bar is taken as
    // that next attempt's start, under three limits: it must have begun on the bar with the
    // primary button (a press belongs to the widget it started on — a card being dragged keeps
    // its drag — and `contains_pointer` cannot say whose the press is; a secondary press over
    // the bar arms nothing), never on a press's own frame, and only
    // once egui itself rules the press a drag rather than a click-sized wander
    // (`is_decidedly_dragging`). A fresh press re-arms everything, and so does a button egui
    // saw go up ([`let_the_button_go`] makes that happen the frame after a move starts).
    let pressed = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. })));
    let sent = egui::Id::unique("window-move-sent");
    if pressed || !ui.input(|i| i.pointer.primary_down()) {
        ui.ctx().data_mut(|d| d.remove::<bool>(sent));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let held_move = {
        let began = egui::Id::unique("window-move-began");
        let press = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => Some(*pos),
                _ => None,
            })
        });
        let (down, moved, decidedly) =
            ui.input(|i| (i.pointer.primary_down(), i.pointer.delta() != vec2(0.0, 0.0), i.pointer.is_decidedly_dragging()));
        if press.is_some() || !down {
            ui.ctx().data_mut(|d| {
                if press.is_some_and(|p| resp.rect.contains(p)) {
                    d.insert_temp(began, true);
                } else {
                    d.remove::<bool>(began);
                }
            });
        }
        ui.ctx().data_mut(|d| d.get_temp::<bool>(began).unwrap_or(false)) && press.is_none() && down && moved && decidedly && resp.contains_pointer()
    };
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let held_move = false;
    if window_drag_started(&resp) || held_move {
        start_window_move(ui);
    }
    if resp.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

/// The logo is also the Apps button. Keep clicks (including keyboard activation) separate
/// from window moves, and leave the system title bar in charge when it is present.
pub(crate) fn brand_home(ui: &mut Ui, cell: Rect, bar: TitleBar) -> Response {
    // Only the custom frame reserves the outer band for window_edges.
    let cell = if bar == TitleBar::Custom { cell.intersect(ui.ctx().content_rect().shrink(resize_band(ui.ctx()))) } else { cell };
    let draggable = bar != TitleBar::Native;
    let sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
    let home = ui.interact(cell, ui.scope_id().with("brand-home"), sense);
    if draggable && window_drag_started(&home) {
        start_window_move(ui);
    }
    home
}

// egui's interaction radius can award a drag to a nearby widget even when
// the press itself belonged to the resize band.
fn window_drag_started(response: &Response) -> bool {
    response.drag_started_by(egui::PointerButton::Primary)
        && response.ctx.input(|i| i.pointer.press_origin().is_some_and(|p| response.rect.contains(p)))
}

fn start_window_move(ui: &Ui) {
    // The title bar's held-press fallback and the logo can see the same gesture.
    let sent = egui::Id::unique("window-move-sent");
    if !ui.ctx().data_mut(|d| d.get_temp::<bool>(sent).unwrap_or(false)) {
        ui.ctx().data_mut(|d| d.insert_temp(sent, true));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        let_the_button_go(ui.ctx());
    }
}

/// On Linux and the BSDs the window system takes the pointer once a window move or resize
/// starts, and the button release that ends it never reaches the app
/// (rust-windowing/winit#2999, emilk/egui#7959): egui keeps the button pressed and its drag
/// bookkeeping never ends. The pointer is let go the moment the move starts, as though the
/// button had gone up, which is what makes the next press a fresh one — and the drag owner is
/// dropped with [`egui::Context::stop_dragging`], or the bar stays "the dragged widget" in egui's
/// interaction snapshot, no release ever ends that drag, and the next press's drag never
/// "starts": a press that leaves the bar before its wander window closes is then outside
/// `contains_pointer`, where even the held-press fallback cannot see it. The pointer's position
/// is unknown for a frame, which nothing here reads while the window is moving anyway. Where
/// the release does arrive — Windows, macOS, the web — there is nothing to put back.
#[cfg(all(unix, not(target_os = "macos")))]
fn let_the_button_go(ctx: &egui::Context) {
    ctx.input_mut(|i| i.pointer = egui::PointerState::default());
    ctx.stop_dragging();
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn let_the_button_go(_: &egui::Context) {}

/// A window button in a custom title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Minimize, maximize (or restore) and close, `height` tall, for a right-to-left layout: close
/// ends up at the right. Under a dialog egui ignores the header, so there they are drawn in a
/// layer above the dialog's backdrop, as a system title bar is: the first click on Close closes
/// the window, not the dialog (#853). The details drawer and lightbox start below the header.
pub(crate) fn window_buttons_width() -> f32 {
    3.0 * CAPTION_W + 1.0
}

pub fn window_buttons(ui: &mut Ui, height: f32) {
    let ctx = ui.ctx().clone();
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let (rect, _) = ui.allocate_exact_size(vec2(3.0 * CAPTION_W, height), Sense::hover());
    let mut row = egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center));
    let mut sense = Sense::click();
    if !ctx.memory(|m| m.is_above_modal_layer(ui.layer_id())) {
        row = row.layer_id(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("window-buttons")));
        // Pointer only: Tab stays in the dialog.
        sense = Sense::CLICK;
    }
    // The first frame after a restore hit-tests the maximized buttons, so an edge press can land on them.
    let inside = ctx.content_rect().shrink(resize_band(&ctx));
    let clicked = |resp: Response| resp.clicked() && resp.interact_pointer_pos().is_none_or(|p| inside.contains(p));
    ui.scope_builder(row, |ui| {
        if clicked(window_button(ui, WindowButton::Minimize, height, sense)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let size = if maximized { WindowButton::Restore } else { WindowButton::Maximize };
        if clicked(window_button(ui, size, height, sense)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if clicked(window_button(ui, WindowButton::Close, height, sense)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    });
    rule(ui, height);
}

/// Draws one caption button and returns its click response; the caller sends the viewport
/// command. Hit-testing excludes the top resize band (and, for close, the right-edge band) so
/// the window edges stay resizable; when maximized there is no band and close reaches the
/// corner.
fn window_button(ui: &mut Ui, button: WindowButton, height: f32, sense: Sense) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(CAPTION_W, height), Sense::hover());
    // Clickable below the resize band along the top (and, for close, the right edge); maximized,
    // there is no band and the close button takes the screen's corner, as Windows' own does.
    let band = resize_band(ui.ctx());
    let right = if button == WindowButton::Close { band } else { 0.0 };
    let hit = Rect::from_min_max(rect.min + vec2(0.0, band), rect.max - vec2(right, 0.0));
    let resp = ui.interact(hit, ui.scope_id().with(("window-button", button as u8)), sense);
    let (fill, ink) = match (button, resp.hovered()) {
        (WindowButton::Close, true) => (Color32::from_rgb(0xc4, 0x2b, 0x1c), Color32::WHITE),
        (_, true) => (t.line, t.ink_strong),
        (_, false) => (Color32::TRANSPARENT, t.muted_on(t.top_bar)),
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, fill);
    let c = rect.center();
    let stroke = Stroke::new(1.0, ink);
    let label = match button {
        WindowButton::Minimize => tl!("Minimize"),
        WindowButton::Maximize => tl!("Maximize"),
        WindowButton::Restore => tl!("Restore"),
        WindowButton::Close => tl!("Close"),
    };
    // Half the glyph's size: 10 px, like Windows' own caption buttons.
    let s = 5.0;
    match button {
        WindowButton::Minimize => {
            p.hline(c.x - s..=c.x + s, c.y, stroke);
        }
        WindowButton::Maximize => {
            p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * s, 2.0 * s)), CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
        }
        WindowButton::Restore => {
            // A window in front of another.
            let front = Rect::from_min_size(c + vec2(-s, -s + 2.0), vec2(2.0 * s - 2.0, 2.0 * s - 2.0));
            p.rect_stroke(front, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
            p.hline(c.x - s + 2.0..=c.x + s, c.y - s, stroke);
            p.vline(c.x + s, c.y - s..=c.y + s - 2.0, stroke);
        }
        WindowButton::Close => {
            p.line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
            p.line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
        }
    }
    // Inside the button: the window's edge leaves no room outside it.
    if resp.has_focus() {
        paint_focus_ring(ui, rect.shrink(3.0), &t);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp.on_hover_text(label)
}

/// Custom title bars: a hairline round the window, and resizing it from its edges and corners.
pub fn window_edges(ctx: &egui::Context) {
    use egui::CursorIcon as C;
    use egui::viewport::ResizeDirection as D;
    let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
    if maximized || fullscreen {
        return;
    }
    let t = Tokens::get(ctx);
    let r = ctx.content_rect();
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("window-border"))).rect_stroke(
        r,
        CornerRadius::ZERO,
        t.hairline(),
        egui::StrokeKind::Inside,
    );
    // Above every layer, so egui's click tolerance can't hand a resize's press to what's nearby (#571).
    let e = RESIZE_EDGE;
    let bands = [r.with_max_y(r.top() + e), r.with_min_y(r.bottom() - e), r.with_max_x(r.left() + e), r.with_min_x(r.right() - e)];
    for (edge, rect) in bands.into_iter().enumerate() {
        // The cursor changes direction near a corner even within the same edge widget.
        #[cfg(not(target_arch = "wasm32"))]
        craft_ui::runtime::pointer::follows_pointer(ctx, rect);
        egui::Area::new(egui::Id::unique(("window-edge", edge)))
            .order(egui::Order::Tooltip)
            .movable(false)
            .constrain(false)
            .fixed_pos(rect.min)
            .show(ctx, |ui| ui.allocate_response(rect.size(), egui::Sense::CLICK));
    }
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()).filter(|p| r.contains(*p)) else { return };
    let near = |d: f32| d < RESIZE_EDGE;
    // A corner takes a little of each edge next to it.
    let corner = |d: f32| d < 3.0 * RESIZE_EDGE;
    let (left, right, top, bottom) = (p.x - r.left(), r.right() - p.x, p.y - r.top(), r.bottom() - p.y);
    let hit = if (near(top) && corner(left)) || (near(left) && corner(top)) {
        Some((D::NorthWest, C::ResizeNorthWest))
    } else if (near(top) && corner(right)) || (near(right) && corner(top)) {
        Some((D::NorthEast, C::ResizeNorthEast))
    } else if (near(bottom) && corner(left)) || (near(left) && corner(bottom)) {
        Some((D::SouthWest, C::ResizeSouthWest))
    } else if (near(bottom) && corner(right)) || (near(right) && corner(bottom)) {
        Some((D::SouthEast, C::ResizeSouthEast))
    } else if near(top) {
        Some((D::North, C::ResizeNorth))
    } else if near(bottom) {
        Some((D::South, C::ResizeSouth))
    } else if near(left) {
        Some((D::West, C::ResizeWest))
    } else if near(right) {
        Some((D::East, C::ResizeEast))
    } else {
        None
    };
    if let Some((direction, cursor)) = hit {
        ctx.set_cursor_icon(cursor);
        // A press on the band is a resize; the frame after it starts, [`let_the_button_go`]
        // makes the next press a fresh one, so no second attempt is ever lost to the release
        // the window system never reports (#1358).
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            let_the_button_go(ctx);
        }
    }
}

/// Whether `url` may be handed to the system/browser opener.
///
/// Release assets, release pages and feed links all come from the network, so every external
/// opener goes through the same check as [`release::safe_web_link`](artcraft_launcher_core::release::safe_web_link).
/// The one intentional non-https target is the exact Discord app deep link, which the desktop
/// shell intercepts and opens through the system opener with a web fallback; arbitrary custom
/// schemes stay refused.
pub(crate) fn external_link_allowed(url: &str) -> bool {
    artcraft_launcher_core::release::safe_web_link(url) || url == artcraft_launcher_core::catalog::DISCORD_APP_URL
}

/// Opens a UI link only after [`external_link_allowed`]; anything else is logged and dropped.
pub(crate) fn open_external_link(ctx: &egui::Context, url: &str) {
    if external_link_allowed(url) {
        ctx.open_url(egui::OpenUrl::new_tab(url));
    } else {
        // Debug-format so control characters in a hostile URL cannot forge a log line.
        log::warn!("refusing to open unsafe URL: {url:?}");
    }
}

/// A mono link with an ↗: muted, ink on hover. Opens `url` in the browser.
pub fn hud_link(ui: &mut Ui, text: &str, url: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = hud_galley(ui, &format!("{text} ↗"), t.muted);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    paint_left(ui, rect, galley, if resp.hovered() { t.ink_strong } else { t.muted });
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
    let resp = resp.on_hover_text(url).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        open_external_link(ui.ctx(), url);
    }
    resp
}

/// The room a [`badge`] gives its text, left and right together.
const BADGE_PAD_X: f32 = 12.0;
/// The height of a [`badge`].
pub(crate) const BADGE_H: f32 = 20.0;

/// How wide [`badge`] draws `text`, for a row that must leave it room.
pub fn badge_width(ui: &Ui, text: &str) -> f32 {
    caps(ui, text, 10.0, crate::card_type::label(ui).0, 1.0, Color32::PLACEHOLDER).size().x + BADGE_PAD_X
}

/// A small square status badge: 10 px mono on the sunken surface, in `color`.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = caps(ui, text, 10.0, crate::card_type::label(ui).0, 1.0, color);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + BADGE_PAD_X, BADGE_H), Sense::hover());
    ui.painter().rect(rect, shape::corner(t.shape.sm, rect), t.sunken, t.hairline(), egui::StrokeKind::Inside);
    paint_centred(ui, rect, galley, color);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

/// Which of the site's button variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    TableAction,
    TableUpdate,
    /// Explicit opt-in action.
    Consent,
    /// Raised control surface.
    Primary,
    /// Installs an update, on a card and in the details page: as [`Kind::Primary`], or solid
    /// where the theme says so ([`UpdateLook`]).
    Update,
    /// Update all in the toolbar: as [`Kind::Toolbar`], or solid where the theme says so.
    ToolbarUpdate,
    /// A toolbar control joined to icon boxes (Update all beside refresh): the raised surface
    /// with the hairline those boxes have, not the strong border (Jeremy, 05/12).
    Toolbar,
    /// Card surface with a neutral border.
    Secondary,
    /// Destructive action with semantic text and hover colours.
    Danger,
}

/// A button's label, laid out: [`button`] paints it, [`button_width`] measures it.
/// [`theme::Skin`] sets its type: sentence-case Figtree, in every theme. On a Classic card it is
/// in that card's spaced capitals (`card_type`).
pub(crate) fn button_label(ui: &Ui, text: &str) -> Arc<Galley> {
    let t = Tokens::get(ui.ctx());
    if crate::card_type::is_classic(ui) {
        use crate::card_type::{BUTTON_SIZE, BUTTON_SPACING, button};
        return caps(ui, text, BUTTON_SIZE, button(), BUTTON_SPACING, t.ink);
    }
    let skin = t.skin();
    ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::new(skin.button_size, skin.button_family()), t.ink)
}

/// A button's width around its label: 16 px of padding each side, at least `minimum`.
fn button_width_of(label: &Galley, minimum: f32) -> f32 {
    (label.size().x + 32.0).max(minimum)
}

/// The natural width of a button, including its horizontal padding: what [`button`] takes.
pub fn button_width(ui: &Ui, text: &str, minimum: f32) -> f32 {
    button_width_of(&button_label(ui, text), minimum)
}

/// A square button with a mono upper-case label, at least `width` wide.
pub fn button(ui: &mut Ui, text: &str, kind: Kind, width: f32) -> Response {
    labelled_button(ui, text, text, kind, width)
}

/// [`button`], read out by assistive technology as `label` rather than its (shortened) `text`.
pub fn labelled_button(ui: &mut Ui, text: &str, label: &str, kind: Kind, width: f32) -> Response {
    sized_button(ui, text, label, kind, vec2(width, crate::density::control_h(ui).max(ui.spacing().interact_size.y)))
}

/// A button in a fixed-height catalog row, with the full label exposed to assistive technology.
pub(crate) fn sized_button(ui: &mut Ui, text: &str, label: &str, kind: Kind, minimum: egui::Vec2) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = button_label(ui, text);
    let size = vec2(button_width_of(&galley, minimum.x), minimum.y);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let hovered = resp.hovered() && enabled;
    let pressed = enabled && resp.is_pointer_button_down_on();
    let (fill, border, color) = button_look(&t, UpdateLook::get(ui.ctx()), kind, hovered, pressed);
    ui.painter().rect(rect, shape::corner(t.shape.button, rect), fill, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    shape::paint_bevel(ui.painter(), rect, t.shape.button, &t);
    paint_centred(ui, rect, galley, color);
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// What a button that installs an update lies on, by `kind`: the page for the toolbar's, and the
/// card surface for all others. A card, a row of the catalogue (it has no fill of its own under the
/// pointer), the details page and the theme preview are all filled with it, and only a card's
/// colour hover changes it: by no more than these two, whatever the app's colour.
pub(crate) fn update_surfaces(t: &Tokens, kind: Kind) -> [Color32; 2] {
    if kind == Kind::ToolbarUpdate { [t.bg; 2] } else { crate::card_style::washed_surfaces(t.surface) }
}

/// The look of a button of `kind`: fill, edge, text. `update`: the theme's look for the buttons
/// that install an update.
pub(crate) fn button_look(t: &Tokens, update: UpdateLook, kind: Kind, hovered: bool, pressed: bool) -> (Color32, Color32, Color32) {
    if matches!(kind, Kind::Update | Kind::TableUpdate | Kind::ToolbarUpdate)
        && let Some(look) = update.colours(t, &update_surfaces(t, kind), hovered, pressed)
    {
        return look;
    }
    match kind {
        Kind::Danger if hovered || pressed => (t.danger_hover, t.danger_border, crate::theme_map::readable(t.bad, t.danger_hover)),
        Kind::Danger => (t.surface, t.line_strong, crate::theme_map::readable(t.bad, t.surface)),
        _ if pressed => (t.pressed, t.accent, t.ink_on(t.pressed)),
        Kind::Consent | Kind::TableUpdate if hovered => (t.hover, t.hover_border, t.ink_on(t.hover)),
        _ if hovered => {
            let (rest, _, _) = button_look(t, update, kind, false, false);
            let fill = t.hover_on(rest);
            (fill, t.hover_border, t.ink_on(fill))
        }
        Kind::Consent => (t.consent_action, t.consent_action, Color32::WHITE),
        Kind::TableAction => (t.table_action, t.table_action_border, t.ink_on(t.table_action)),
        Kind::TableUpdate => (t.table_update, t.table_update_border, t.ink),
        Kind::Primary | Kind::Update => (t.control, t.line_strong, t.ink_on(t.control)),
        Kind::Toolbar | Kind::ToolbarUpdate => (t.control, t.line, t.ink_on(t.control)),
        Kind::Secondary => (t.surface, t.line_strong, t.ink_on(t.surface)),
    }
}

/// The house focus ring: 2 px, outside the control, with the theme's control corners (#1803, P0-4). It is drawn on a sublayer
/// kept just above the control's own layer, so a joined neighbour painted later (the Bell beside the
/// Gear, "Update all" beside refresh) can't cover the side it shares.
pub(crate) fn paint_focus(ui: &Ui, resp: &Response, t: &Tokens) {
    if resp.has_focus() {
        paint_focus_ring(ui, resp.rect, t);
    }
}

/// [`paint_focus`] around `rect`, for a control whose visible part is smaller than its hit area.
pub(crate) fn paint_focus_ring(ui: &Ui, rect: Rect, t: &Tokens) {
    let parent = ui.layer_id();
    let ring = egui::LayerId::new(parent.order, parent.id.with("focus-ring"));
    ui.ctx().set_sublayer(parent, ring);
    ui.painter().clone().with_layer_id(ring).rect_stroke(
        rect.expand(1.0),
        shape::corner(t.shape.control, rect),
        Stroke::new(2.0, t.focus),
        egui::StrokeKind::Outside,
    );
}

/// The gap between the halves of a [`split_button`]: a hairline of background, so a hovered
/// outlined half (which fills in) never runs into a solid neighbour.
const SPLIT_SEAM: f32 = 1.0;

/// One half of a [`split_button`]: the `label` assistive technology reads (the visible text is
/// the one [`split_fit`] chose), and its look.
pub struct Half<'a> {
    pub label: &'a str,
    pub kind: Kind,
    /// A disabled half is drawn faded and reports itself disabled; the other half still works.
    pub enabled: bool,
}

/// The labels of a side-by-side [`split_button`], and the width each half takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitFit<'a> {
    pub left: &'a str,
    pub right: &'a str,
    pub left_w: f32,
    pub right_w: f32,
    pub gap: f32,
}

/// How a [`split_button`] is laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Split<'a> {
    /// Side by side, left then right.
    Side(SplitFit<'a>),
    /// One above the other, each the full `width`: for labels too long to sit side by side (a
    /// language with long words in a narrow slot), where the place has the height to spare.
    Stacked { top: &'a str, bottom: &'a str, width: f32 },
}

/// The height of a [`Split::Stacked`] button: two buttons and the seam between them.
pub fn stacked_h(ui: &Ui) -> f32 {
    2.0 * crate::density::control_h(ui) + SPLIT_SEAM
}

/// Lays out a [`split_button`] within `width`: side by side when a pair of labels fits
/// ([`split_fit`]); else, where `can_stack`, stacked, with the first pair whose labels each fit the
/// width. `None` when neither fits, so the caller shows a single button instead.
pub fn split_layout<'a>(ui: &Ui, width: f32, lefts: &[&'a str], rights: &[&'a str], can_stack: bool) -> Option<Split<'a>> {
    if let Some(fit) = split_fit(ui, width, lefts, rights) {
        return Some(Split::Side(fit));
    }
    if !can_stack {
        return None;
    }
    let top = lefts.iter().copied().find(|l| button_width(ui, l, 0.0) <= width)?;
    let bottom = rights.iter().copied().find(|r| button_width(ui, r, 0.0) <= width)?;
    Some(Split::Stacked { top, bottom, width })
}

/// Picks the first pair of labels, longest first and the left one shortened last, that fits two
/// halves within `width`: equal halves when both labels fit half the room, else halves sized to
/// their labels with the room left over shared. `None` when even the shortest pair doesn't fit.
fn split_fit<'a>(ui: &Ui, width: f32, lefts: &[&'a str], rights: &[&'a str]) -> Option<SplitFit<'a>> {
    let room = width - SPLIT_SEAM;
    let half = room / 2.0;
    let rights: Vec<(&str, f32)> = rights.iter().map(|&r| (r, button_width(ui, r, 0.0))).collect();
    for &left in lefts {
        let lw = button_width(ui, left, 0.0);
        for &(right, rw) in &rights {
            let left_w = if lw.max(rw) <= half {
                half
            } else if lw + rw <= room {
                lw + (room - lw - rw) / 2.0
            } else {
                continue;
            };
            return Some(SplitFit { left, right, left_w, right_w: room - left_w, gap: SPLIT_SEAM });
        }
    }
    None
}

/// Two buttons as one control, laid out as [`split_layout`] chose: `left` first (on top when
/// stacked), which is also the keyboard order. Returns each half's response.
pub fn split_button(ui: &mut Ui, left: Half<'_>, right: Half<'_>, split: Split<'_>) -> (Response, Response) {
    ui.scope(|ui| match split {
        Split::Side(fit) => {
            ui.spacing_mut().item_spacing.x = fit.gap;
            let l = ui.add_enabled_ui(left.enabled, |ui| labelled_button(ui, fit.left, left.label, left.kind, fit.left_w)).inner;
            let r = ui.add_enabled_ui(right.enabled, |ui| labelled_button(ui, fit.right, right.label, right.kind, fit.right_w)).inner;
            (l, r)
        }
        // Its exact size, so the row centres the pair on its line like any other control (a plain
        // vertical group would start at the top of the row).
        Split::Stacked { top, bottom, width } => {
            ui.allocate_ui_with_layout(vec2(width, stacked_h(ui)), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = SPLIT_SEAM;
                let l = ui.add_enabled_ui(left.enabled, |ui| labelled_button(ui, top, left.label, left.kind, width)).inner;
                let r = ui.add_enabled_ui(right.enabled, |ui| labelled_button(ui, bottom, right.label, right.kind, width)).inner;
                (l, r)
            })
            .inner
        }
    })
    .inner
}

/// One option in a [`cells`] group.
pub struct Cell<'a> {
    pub label: &'a str,
    pub tip: &'a str,
    /// A count after the label, and the colour it takes when it isn't zero.
    pub count: Option<(usize, Option<Color32>)>,
}

/// Mutually exclusive options in a row of hairline cells (the site's share bar); the chosen one
/// is inverted. Returns whether the choice changed.
pub fn cells<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, Cell<'_>)]) -> bool {
    cells_apart(ui, value, options, 0.0)
}

/// Like [`cells`], but with `gap` between the options: with a gap each option has a hairline box
/// of its own instead of sharing one.
pub fn cells_apart<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, Cell<'_>)], gap: f32) -> bool {
    cells_with_focus(ui, value, options, gap, false, &[])
}

pub(crate) fn cells_with_focus<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, Cell<'_>)],
    gap: f32,
    focus_selected: bool,
    sizes: &[egui::Vec2],
) -> bool {
    cells_styled(ui, value, options, gap, focus_selected, sizes, true)
}

/// Like [`cells`] at fixed `sizes`, the chosen cell marked by its fill alone, with no accent
/// underline (the details card's tabs, Jeremy's mockup 03/12).
pub(crate) fn cells_filled<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, Cell<'_>)], sizes: &[egui::Vec2]) -> bool {
    cells_styled(ui, value, options, 0.0, false, sizes, false)
}

fn cells_styled<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, Cell<'_>)],
    gap: f32,
    focus_selected: bool,
    sizes: &[egui::Vec2],
    underline: bool,
) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut changed = false;
    // In a right-to-left parent the row fills from the right: keep the options' order.
    let rtl = ui.layout().prefer_right_to_left();
    let mut ordered: Vec<_> = options.iter().enumerate().collect();
    if rtl {
        ordered.reverse();
    }
    let mut rects = Vec::with_capacity(options.len());
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let count = ordered.len();
        for (painted, (index, (opt, cell))) in ordered.into_iter().enumerate() {
            // Apart, every cell rounds; joined, only the row's two ends do.
            let (start, end) = (painted == 0, painted + 1 == count);
            let (left, right) = if rtl { (end, start) } else { (start, end) };
            let ends = (gap > 0.0 || left, gap > 0.0 || right);
            let (rect, chosen) = paint_cell(ui, value, opt, cell, &t, (focus_selected, underline, ends), sizes.get(index).copied());
            changed |= chosen;
            rects.push(rect);
        }
    });
    // The hairlines: an outline each when apart; otherwise one outline and a rule between neighbours.
    if gap > 0.0 {
        for r in &rects {
            ui.painter().rect_stroke(*r, shape::corner(t.shape.control, *r), t.hairline(), egui::StrokeKind::Inside);
            shape::paint_bevel(ui.painter(), *r, t.shape.control, &t);
        }
    } else if let (Some(first), Some(last)) = (rects.first(), rects.last()) {
        let p = ui.painter();
        let row = first.union(*last);
        p.rect_stroke(row, shape::corner(t.shape.control, row), t.hairline(), egui::StrokeKind::Inside);
        shape::paint_bevel(p, row, t.shape.control, &t);
        let (top, bottom) = (first.top(), first.bottom());
        for r in rects.iter().skip(1) {
            let x = if rtl { r.right() } else { r.left() };
            p.vline(x, top..=bottom, t.hairline());
        }
    }
    changed
}

/// The room a cell of [`cells`] gives its label, left and right together.
fn cell_pad(ui: &Ui) -> f32 {
    if ui.ctx().content_rect().width() >= 1024.0 { 54.0 } else { 24.0 }
}

/// How wide [`cells`] draws joined options with these `labels` and no counts, for a wrapping row
/// that must keep them together.
pub(crate) fn cells_width(ui: &Ui, labels: &[&str]) -> f32 {
    labels.iter().map(|label| button_label(ui, label).size().x + cell_pad(ui)).sum()
}

/// Paints one cell: its label and count over a hairline box, and its hover/click behaviour.
/// Returns the cell's rect (for the row's hairlines) and whether the click chose it.
fn paint_cell<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    opt: &T,
    cell: &Cell<'_>,
    t: &Tokens,
    (focus_selected, underline, (left, right)): (bool, bool, (bool, bool)),
    minimum: Option<egui::Vec2>,
) -> (Rect, bool) {
    let mut changed = false;
    let on = *value == *opt;
    let label = if minimum.is_some() && !on {
        ui.painter().layout_no_wrap(cell.label.to_owned(), egui::FontId::proportional(theme::BUTTON_SIZE), t.muted)
    } else {
        button_label(ui, cell.label)
    };
    let count = cell.count.map(|(n, highlight)| {
        let c = if on { t.muted } else { highlight.filter(|_| n > 0).unwrap_or(t.faint) };
        (hud_galley(ui, &n.to_string(), c), c)
    });
    let content = label.size().x + count.as_ref().map_or(0.0, |(g, _)| g.size().x + 8.0);
    let size = if let Some(minimum) = minimum {
        vec2((content + 24.0).max(minimum.x), minimum.y)
    } else {
        vec2(content + cell_pad(ui), crate::density::control_h(ui))
    };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if on && focus_selected {
        resp.request_focus();
    }
    let hovered = resp.hovered();
    let (fill, ink) = match (on, hovered) {
        (true, _) => (t.segment_selected, t.ink_strong),
        (false, true) => (t.hover_on(t.sunken), t.ink_strong),
        (false, false) => (t.sunken, t.muted),
    };
    let round = shape::joined(t.shape.control, rect, left, right);
    ui.painter().rect_filled(rect, round, fill);
    if on && underline {
        shape::paint_underline(ui.painter(), rect, round, t.accent);
    }
    paint_focus(ui, &resp, t);
    let group_width = label.size().x + count.as_ref().map_or(0.0, |(g, _)| g.size().x + 8.0);
    let text_rect = Rect::from_center_size(rect.center(), vec2(group_width, rect.height()));
    let label_w = label.size().x;
    paint_left(ui, text_rect, label, ink);
    if let Some((g, c)) = count {
        paint_left(ui, text_rect.with_min_x(text_rect.left() + label_w + 8.0), g, c);
    }
    let name = match cell.count {
        Some((n, _)) => format!("{} {n}", cell.label),
        None => cell.label.to_string(),
    };
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &name));
    if resp.on_hover_text(cell.tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
        *value = *opt;
        changed = true;
    }
    (rect, changed)
}

/// Draw a busy spinner at roughly 30 Hz on GPU and at the software renderer's slower pace in
/// software mode, instead of letting `egui::Spinner` redraw the whole window on every display
/// refresh.
pub(crate) fn paint_busy_spinner(ui: &Ui, rect: Rect, color: Color32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let pace = crate::motion::tick(ui.ctx(), INDETERMINATE_FRAME);
    ui.ctx().request_repaint_after(pace);
    let time = ui.input(|i| i.time);
    let start = if pace > INDETERMINATE_FRAME {
        let steps = (time / pace.as_secs_f64()).floor();
        (steps * std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::TAU) as f32
    } else {
        (time * std::f64::consts::TAU).rem_euclid(std::f64::consts::TAU) as f32
    };
    let radius = (rect.height().min(rect.width()) * 0.5 - 2.0).max(0.0);
    const POINTS: usize = 24;
    let points =
        (0..=POINTS).map(|i| rect.center() + radius * egui::Vec2::angled(start + i as f32 / POINTS as f32 * 1.5 * std::f32::consts::PI)).collect();
    ui.painter().add(egui::Shape::line(points, Stroke::new(3.0, color)));
}

/// Standalone busy indicators retain the stock spinner's extent and accessibility role.
pub(crate) fn busy_spinner(ui: &mut Ui, size: Option<f32>, color: Option<Color32>) -> Response {
    let size = size.unwrap_or_else(|| ui.spacing().interact_size.y);
    let color = color.unwrap_or_else(|| ui.visuals().strong_text_color());
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, tl!("Loading…")));
    paint_busy_spinner(ui, rect, color);
    response
}

/// How often indeterminate busy indicators (progress bar without a percentage, busy spinner) move
/// on GPU: about 30 times a second, so they stay smooth without redrawing the whole window on
/// every display refresh.
const INDETERMINATE_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// A slim square progress bar with a caption above it.
pub fn progress(ui: &mut Ui, fraction: Option<f32>, caption: &str, color: Color32, width: f32) {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(width, crate::density::control_h(ui)), Sense::hover());
    let p = ui.painter();
    let bar = Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - 4.0), vec2(width, 4.0));
    p.rect_filled(bar, CornerRadius::ZERO, t.line);
    match fraction {
        Some(f) => {
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f.clamp(0.0, 1.0), bar.height())), CornerRadius::ZERO, color);
        }
        None => {
            // Keep the segment moving through the track boundary without resetting visibly.
            let width = bar.width();
            let segment_width = width * 0.3;
            let x = (ui.input(|i| i.time) * 0.8).fract() as f32 * width;
            for left in [x, x - width] {
                let seg = Rect::from_min_size(egui::pos2(bar.left() + left, bar.top()), vec2(segment_width, bar.height())).intersect(bar);
                if seg.is_positive() {
                    p.rect_filled(seg, CornerRadius::ZERO, color);
                }
            }
            ui.ctx().request_repaint_after(crate::motion::tick(ui.ctx(), INDETERMINATE_FRAME));
        }
    }
    p.text(egui::pos2(rect.left(), rect.top() + 9.0), egui::Align2::LEFT_CENTER, caption, egui::FontId::new(12.0, theme::medium()), t.muted);
    let resp = ui.interact(rect, ui.scope_id().with(("progress", caption)), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, caption));
}

pub fn human_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    const MB: f64 = 1024.0 * 1024.0;
    let n = n as f64;
    if n >= 1024.0 * MB {
        format!("{:.1} GB", n / (1024.0 * MB))
    } else if n >= MB {
        format!("{:.0} MB", n / MB)
    } else {
        format!("{:.0} KB", n / 1024.0)
    }
}

/// Formats a non-zero byte count with [`human_bytes`], treating `0` as an unpublished size.
pub fn known_bytes(n: u64) -> Option<String> {
    (n > 0).then(|| human_bytes(n))
}

/// Which drawn glyph a [`glyph_button`] shows (drawn, so no font needs the symbol).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Pause,
    /// A triangle pointing right: start again what Pause stopped.
    Play,
    Close,
    /// An exact version is locked until the user confirms unlocking it.
    Lock,
    /// An open padlock: the card order is free to change (the lock toggle, while off).
    LockOpen,
    /// Tabler outline pin: pin an unpinned app to the top.
    Pin,
    /// Tabler pin in a selected control: unpin a pinned app.
    PinFilled,
}

/// Paints one of the launcher's symbols with the painter, centred in `rect`.
///
/// These are shapes rather than font characters: the bundled Inter, Archivo and Geist Mono faces
/// have no refresh or lock symbol. The app enables egui's monochrome emoji fonts for arbitrary
/// release-note/feed text, but these fixed controls stay painter-drawn so their geometry and
/// accessible names do not depend on font selection.
pub fn paint_glyph(p: &egui::Painter, rect: Rect, glyph: Glyph, color: Color32) {
    p.extend(glyph_shapes(rect, glyph, color));
}

/// The shapes [`paint_glyph`] draws for `glyph`, centred in `rect`.
///
/// Separated from painting so a test can inspect the actual geometry: every shape must stay
/// inside the button it belongs to, at both control sizes.
fn glyph_shapes(rect: Rect, glyph: Glyph, color: Color32) -> Vec<egui::Shape> {
    let m = rect.center();
    match glyph {
        Glyph::Pause => [-3.0, 3.0]
            .into_iter()
            .map(|dx| egui::Shape::rect_filled(Rect::from_center_size(m + vec2(dx, 0.0), vec2(2.5, 10.0)), CornerRadius::ZERO, color))
            .collect(),
        Glyph::Play => {
            vec![egui::Shape::convex_polygon(vec![m + vec2(-3.5, -5.5), m + vec2(5.0, 0.0), m + vec2(-3.5, 5.5)], color, Stroke::NONE)]
        }
        Glyph::Close => {
            let s = 4.5;
            vec![
                egui::Shape::line_segment([m + vec2(-s, -s), m + vec2(s, s)], Stroke::new(1.5, color)),
                egui::Shape::line_segment([m + vec2(-s, s), m + vec2(s, -s)], Stroke::new(1.5, color)),
            ]
        }
        Glyph::Lock => {
            let stroke = Stroke::new(1.4, color);
            vec![
                egui::Shape::line(
                    vec![m + vec2(-3.0, -1.0), m + vec2(-3.0, -5.0), m + vec2(0.0, -6.0), m + vec2(3.0, -5.0), m + vec2(3.0, -1.0)],
                    stroke,
                ),
                egui::Shape::rect_stroke(
                    Rect::from_min_max(m + vec2(-5.0, -1.0), m + vec2(5.0, 6.0)),
                    CornerRadius::ZERO,
                    stroke,
                    egui::StrokeKind::Inside,
                ),
                egui::Shape::line_segment([m + vec2(0.0, 1.0), m + vec2(0.0, 3.5)], stroke),
            ]
        }
        Glyph::LockOpen => {
            // The closed lock's body, with the shackle lifted clear of it on the right.
            let stroke = Stroke::new(1.4, color);
            vec![
                egui::Shape::line(
                    vec![m + vec2(-3.0, -1.0), m + vec2(-3.0, -6.0), m + vec2(0.0, -7.0), m + vec2(3.0, -6.0), m + vec2(3.0, -4.0)],
                    stroke,
                ),
                egui::Shape::rect_stroke(
                    Rect::from_min_max(m + vec2(-5.0, -1.0), m + vec2(5.0, 6.0)),
                    CornerRadius::ZERO,
                    stroke,
                    egui::StrokeKind::Inside,
                ),
                egui::Shape::line_segment([m + vec2(0.0, 1.0), m + vec2(0.0, 3.5)], stroke),
            ]
        }
        Glyph::Pin | Glyph::PinFilled => {
            // Tabler's MIT-licensed pin, from the shared UI icon set (see ATTRIBUTION.md).
            // Keep its 24-unit geometry and round caps/joins.
            let scale = 16.0 / 24.0;
            let point = |x: f32, y: f32| m + vec2(x - 12.0, y - 12.0) * scale;
            let stroke = Stroke::new(2.0 * scale, color);
            let paths = [
                vec![
                    point(15.0, 4.5),
                    point(11.0, 8.5),
                    point(7.0, 10.0),
                    point(5.5, 11.5),
                    point(12.5, 18.5),
                    point(14.0, 17.0),
                    point(15.5, 13.0),
                    point(19.5, 9.0),
                ],
                vec![point(9.0, 15.0), point(4.5, 19.5)],
                vec![point(14.5, 4.0), point(20.0, 9.5)],
            ];
            let mut shapes = Vec::with_capacity(17);
            if glyph == Glyph::PinFilled {
                // The pinned state by shape, not only by colour: the head is solid. Fill is
                // convex-only and the head's outline is not, so it is filled as its neck and body.
                let [head, ..] = &paths;
                shapes.push(egui::Shape::convex_polygon(vec![head[0], head[1], head[6], head[7]], color, Stroke::NONE));
                shapes.push(egui::Shape::convex_polygon(head[1..7].to_vec(), color, Stroke::NONE));
            }
            for path in paths {
                shapes.extend(path.iter().map(|&center| egui::Shape::circle_filled(center, stroke.width / 2.0, color)));
                shapes.push(egui::Shape::line(path, stroke));
            }
            shapes
        }
    }
}

/// A small outlined square button with a drawn glyph; inverts on hover.
pub fn glyph_button(ui: &mut Ui, glyph: Glyph, tip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(crate::density::control_h(ui), crate::density::control_h(ui)), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let corner = shape::corner(t.shape.control, rect);
    if hovered {
        p.rect_filled(rect, corner, t.invert_bg);
    } else {
        p.rect_stroke(rect, corner, t.hairline(), egui::StrokeKind::Inside);
    }
    let c = if hovered { t.invert_fg } else { t.muted };
    paint_glyph(p, rect, glyph, c);
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Tabler pin toggle: a solid pin head marks the pinned state, with accent ink and border.
pub fn pin_button(ui: &mut Ui, pinned: bool, tip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(crate::density::control_h(ui), crate::density::control_h(ui)), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let corner = shape::corner(t.shape.control, rect);
    if hovered {
        p.rect_filled(rect, corner, t.invert_bg);
    } else if pinned {
        p.rect_stroke(rect, corner, Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    } else {
        p.rect_stroke(rect, corner, t.hairline(), egui::StrokeKind::Inside);
    }
    let c = if hovered {
        t.invert_fg
    } else if pinned {
        t.accent
    } else {
        t.muted
    };
    let glyph = if pinned { Glyph::PinFilled } else { Glyph::Pin };
    paint_glyph(p, rect, glyph, c);
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small glyph beside inline text, with the same accessible name and hover help as a tool button.
pub fn inline_glyph_button(ui: &mut Ui, glyph: Glyph, tip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, shape::corner(t.shape.control, rect), t.sunken);
    }
    paint_glyph(ui.painter(), rect, glyph, t.muted);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// An app menu's width, row height, text inset and padding above and below its rows.
const MENU_W: f32 = 250.0;
const MENU_ROW_H: f32 = 38.0;
const MENU_TEXT_X: f32 = 20.0;
const MENU_PAD_Y: f32 = 8.0;

/// The rule between groups in an app menu: the menu's full width, 8 px clear above and below.
pub fn menu_separator(ui: &mut Ui) {
    ui.menu_rule(2.0 * MENU_PAD_Y);
}

/// The "…" button that opens an app's menu: an outlined square like [`glyph_button`]. The visible
/// dots are not a name a screen reader can use, so the button is named after the app.
/// Returns the "…" button, so a dialog opened from the menu can give focus back to it.
pub fn more_menu<R>(ui: &mut Ui, app_name: &str, size: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> Response {
    let t = Tokens::get(ui.ctx());
    let in_table = size == crate::density::table_control_h(ui);
    let tint = if in_table { t.muted_on(t.table_action) } else { t.muted };
    let icon = egui::Image::new(egui::include_image!("../../../assets/ui-icons/ellipsis.svg")).fit_to_exact_size(vec2(16.0, 16.0)).tint(tint);
    let btn = egui::Button::image(icon).fill(Color32::TRANSPARENT).min_size(vec2(size, size));
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = size;
            ui.spacing_mut().button_padding = vec2(4.0, 4.0);
            let btn = if in_table { btn.fill(t.table_action).stroke(Stroke::new(1.0, t.table_action_border)) } else { btn };
            ui.add(btn)
        })
        .inner;
    menu_popup(&response, add_contents);
    #[cfg(not(target_arch = "wasm32"))]
    if ui.data(|d| d.get_temp::<String>(egui::Id::unique("preview-menu"))).as_deref() == Some(app_name) {
        ui.data_mut(|d| d.remove::<String>(egui::Id::unique("preview-menu")));
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
        ui.ctx().request_repaint();
    }
    response.accessible_name(crate::i18n::fmt(tl!("More actions for {name}"), &[("name", app_name)]))
}

/// The card menu's popup under `button`, which opens and closes it: the look every launcher
/// menu shares (the card "…" menu, the Nightly settings menu).
pub fn menu_popup<R>(button: &Response, add_contents: impl FnOnce(&mut Ui) -> R) {
    styled_menu(egui::Popup::menu(button).align(egui::RectAlign::BOTTOM_END).gap(4.0), &button.ctx, add_contents);
}

/// The same menu without a button: it opens where `target` is right-clicked, or at its top-left
/// corner on Shift+F10 while `target` has keyboard focus, so a pointer is never required.
/// `target` needs a click sense. With `primary`, a click or Enter on `target` opens and closes
/// the menu too: for a target that is a button with nothing else to do.
pub fn context_menu_popup<R>(target: &Response, primary: bool, add_contents: impl FnOnce(&mut Ui) -> R) {
    let ctx = &target.ctx;
    let at_id = egui::Popup::default_response_id(target).with("at");
    let keyboard = target.has_focus() && ctx.input(|i| i.modifiers.shift && i.key_pressed(egui::Key::F10));
    let primary = primary && target.clicked();
    let open = if target.secondary_clicked() || keyboard || primary {
        // Enter counts as a click with the pointer anywhere: only a pointer on the target places the menu.
        let pointer = target.interact_pointer_pos().filter(|at| !keyboard && target.rect.contains(*at));
        let at = pointer.unwrap_or(target.rect.left_top() + vec2(16.0, 16.0));
        ctx.data_mut(|d| d.insert_temp(at_id, at));
        Some(if primary { egui::SetOpenCommand::Toggle } else { egui::SetOpenCommand::Bool(true) })
    } else {
        None
    };
    let at = ctx.data(|d| d.get_temp::<egui::Pos2>(at_id)).unwrap_or(target.rect.left_top());
    // `Popup::menu` would also toggle on a primary click; only the right-click or key opens this.
    let popup = egui::Popup::menu(target).open_memory(open).anchor(at).align(egui::RectAlign::BOTTOM_START);
    styled_menu(popup, ctx, add_contents);
}

/// Lights the rows of the menu or dropdown list `ui` for the menu's own fill: egui has one hover
/// fill, the buttons'.
pub(crate) fn menu_rows(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let widgets = &mut ui.visuals_mut().widgets;
    for (state, fill) in [(&mut widgets.hovered, t.menu_item_hover), (&mut widgets.active, crate::theme_map::lit(t.pressed, t.popover))] {
        (state.bg_fill, state.weak_bg_fill) = (fill, fill);
    }
}

fn styled_menu<R>(popup: egui::Popup<'_>, ctx: &egui::Context, add_contents: impl FnOnce(&mut Ui) -> R) {
    let t = Tokens::get(ctx);
    // Jeremy's mockup (03/12): a card with a 1 px border (corners from the theme), 8 px above and below the rows,
    // full-width rows whose text starts 20 px in, and full-width rules between groups.
    let frame = egui::Frame::popup(&ctx.global_style())
        .fill(t.popover)
        .stroke(Stroke::new(1.0, t.line_strong))
        .corner_radius(shape::radius(t.shape.surface))
        .inner_margin(egui::Margin::symmetric(0, MENU_PAD_Y as i8));
    popup.frame(frame).show(|ui| {
        ui.set_min_width(MENU_W.min((ui.ctx().content_rect().width() - 16.0).max(1.0)));
        // Shorter windows keep the rows tighter, so the whole menu still fits.
        let row = if ui.ctx().content_rect().height() >= 800.0 { crate::density::row_h(ui, MENU_ROW_H) } else { crate::density::control_h(ui) - 6.0 };
        let s = ui.style_mut();
        s.spacing.interact_size.y = row;
        s.spacing.item_spacing.y = 0.0;
        s.spacing.button_padding = vec2(MENU_TEXT_X, 0.0);
        for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active] {
            w.corner_radius = CornerRadius::ZERO;
            w.expansion = 0.0;
            w.bg_stroke = Stroke::NONE;
        }
        menu_rows(ui);
        add_contents(ui)
    });
}

/// The filter popover under `button`, which opens and closes it. egui keeps one open popup per
/// viewport, so the popover keeps its own open state: a dropdown inside it opens without closing it,
/// and the click that picks a dropdown entry leaves it open. The dropdowns inside it are drawn with
/// [`filter_dropdown`]. Opening the popover closes any other open popup. A click outside the
/// popover and its open dropdown closes both, and the
/// popover is closed when it comes back after a pass in which its button was not drawn.
pub(crate) fn filter_popover(button: &Response, frame: Option<(egui::Frame, f32)>, add_contents: impl FnOnce(&mut Ui)) {
    let ctx = &button.ctx;
    let id = button.id.with("filter-popover");
    let pass = ctx.cumulative_pass_nr();
    let (mut open, drawn) = ctx.data(|d| d.get_temp::<(bool, u64)>(id)).unwrap_or((false, 0));
    if drawn + 1 < pass {
        open = false;
    }
    let was_open = open;
    if button.clicked() {
        open = !open;
        if open {
            egui::Popup::close_all(ctx);
        }
    }
    let dropdown_layer =
        |ctx: &egui::Context| ctx.data(|d| d.get_temp::<(egui::LayerId, u64)>(filter_dropdown_key())).filter(|(_, at)| at + 1 >= pass);
    let dropdown_open = was_open && dropdown_layer(ctx).is_some();
    let close_behavior = if dropdown_open { egui::PopupCloseBehavior::IgnoreClicks } else { egui::PopupCloseBehavior::CloseOnClickOutside };
    let list_open = dropdown_open && dropdown_layer(ctx).is_some_and(|(layer, _)| egui::Popup::is_id_open(ctx, layer.id));
    let mut popup = egui::Popup::menu(button).id(id).open_bool(&mut open).close_behavior(close_behavior);
    if let Some((frame, gap)) = frame {
        popup = popup.align(egui::RectAlign::BOTTOM_END).frame(frame).gap(gap);
    }
    let shown = popup.show(add_contents);
    if list_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = true;
    }
    if was_open
        && egui::Popup::is_any_open(ctx)
        && !dropdown_layer(ctx).is_some_and(|(layer, at)| at == pass && egui::Popup::is_id_open(ctx, layer.id))
    {
        open = false;
    }
    if dropdown_open && open && ctx.input(|i| i.pointer.any_click()) {
        let popover = shown.map(|shown| shown.response.layer_id);
        let dropdown = dropdown_layer(ctx).map(|(layer, _)| layer);
        let under = ctx.input(|i| i.pointer.interact_pos()).and_then(|pos| ctx.layer_id_at(pos));
        if under.is_none() || (under != popover && under != dropdown) {
            open = false;
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, (open, pass)));
}

fn filter_dropdown_key() -> egui::Id {
    egui::Id::unique("filter-popover-dropdown")
}

/// A dropdown inside a [`filter_popover`]: while its list is open, clicks in the list do not close
/// the popover. Escape closes only the list. Closing the list with Escape, or picking an entry with
/// the keyboard or an accessibility action, gives the keyboard focus back to the dropdown.
pub fn filter_dropdown(ui: &mut Ui, combo: egui::ComboBox, add_contents: impl FnOnce(&mut Ui) -> Response) -> egui::InnerResponse<Option<Response>> {
    let mut picked_without_pointer = false;
    let shown = combo.show_ui(ui, |ui| {
        let at = (ui.layer_id(), ui.ctx().cumulative_pass_nr());
        ui.data_mut(|d| d.insert_temp(filter_dropdown_key(), at));
        menu_rows(ui);
        let response = add_contents(ui);
        if response.clicked() {
            picked_without_pointer = !response.clicked_by(egui::PointerButton::Primary);
            ui.close();
        }
        response
    });
    let dismissed = shown.inner.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if picked_without_pointer || dismissed {
        shown.response.request_focus();
    }
    shown
}

/// One logo that opens a page: `name` picks the picture, `label` is what a screen reader says,
/// `tip` is the hover text.
pub struct IconLink<'a> {
    pub name: &'a str,
    pub label: String,
    pub tip: String,
    pub url: &'a str,
}

/// The width [`icon_links`] takes for `count` logos `size` wide.
pub fn icon_links_width(count: usize, size: f32) -> f32 {
    let n = count as f32;
    n * (size + 2.0 * crate::theme::ICON_LINK_PAD) + (n - 1.0).max(0.0) * crate::theme::ICON_LINK_GAP
}

/// A row of logo links, given in reading order; each is `size` wide, spaced by the theme's
/// `ICON_LINK_PAD` and `ICON_LINK_GAP` wherever the row is. In a right-to-left parent they still
/// read in the order given.
pub fn icon_links(ui: &mut Ui, size: f32, links: &[IconLink<'_>]) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = crate::theme::ICON_LINK_GAP;
        for link in links_in_order(ui, links) {
            icon_link(ui, size, link);
        }
    });
}

fn links_in_order<'l, 'a>(ui: &Ui, links: &'l [IconLink<'a>]) -> Vec<&'l IconLink<'a>> {
    if ui.layout().prefer_right_to_left() { links.iter().rev().collect() } else { links.iter().collect() }
}

/// Draws one social logo as a link: `Role::Link` with its label and tip, a pointer cursor, and
/// the safe external opener on click. An unknown social name draws nothing and returns without
/// a response.
fn icon_link(ui: &mut Ui, size: f32, link: &IconLink<'_>) {
    let Some(icon) = crate::icons::social(link.name) else { return };
    let t = Tokens::get(ui.ctx());
    let pad = crate::theme::ICON_LINK_PAD;
    let (rect, resp) = ui.allocate_exact_size(vec2(size + 2.0 * pad, size + 2.0 * pad), Sense::click());
    let color = if resp.hovered() { t.ink_strong } else { t.faint };
    egui::Image::new(icon).tint(color).paint_at(ui, rect.shrink(pad));
    paint_focus(ui, &resp, &t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &link.label));
    let resp = resp.on_hover_text(&link.tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        open_external_link(ui.ctx(), link.url);
    }
}

/// An app name with its Craft suffix in the app colour.
pub fn wordmark(ui: &mut Ui, app: &artcraft_launcher_core::CraftApp, size: f32) -> Response {
    wordmark_in(ui, app, size, true)
}

/// [`wordmark`], with "Craft" in the app's colour or, when `in_colour` is false, in grey.
pub fn wordmark_in(ui: &mut Ui, app: &artcraft_launcher_core::CraftApp, size: f32, in_colour: bool) -> Response {
    ui.add(crate::controls::Caption::new(wordmark_text(ui, app, size, in_colour)).selectable(false))
}

pub(crate) fn wordmark_text(ui: &Ui, app: &artcraft_launcher_core::CraftApp, size: f32, in_colour: bool) -> egui::text::LayoutJob {
    let t = Tokens::get(ui.ctx());
    let (prefix, craft) = app.name.strip_suffix("Craft").map_or((app.name, ""), |p| (p, "Craft"));
    let mut job = egui::text::LayoutJob::default();
    let (family, spacing) = match size {
        _ if crate::card_type::is_classic(ui) => crate::card_type::name(size),
        _ if size >= 17.0 => (theme::bold(), 0.0),
        _ => (theme::semibold(), 0.0),
    };
    let format =
        |color| egui::TextFormat { font_id: egui::FontId::new(size, family.clone()), color, extra_letter_spacing: spacing, ..Default::default() };
    job.append(prefix, 0.0, format(t.ink_strong));
    job.append(craft, 0.0, format(if in_colour { t.app_ink(app) } else { t.muted }));
    job
}

/// A heading in the display face, tracked in like the site's (`tracking-[-0.02em]`).
pub fn heading(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text).size(size).family(if size <= 16.0 { theme::semibold() } else { theme::display() }).color(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_click_opens_apps_but_only_a_custom_header_drag_moves_the_window() {
        let origin = egui::pos2(40.0, 20.0);
        let destination = egui::pos2(90.0, 20.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        for bar in [TitleBar::Custom, TitleBar::MacOs, TitleBar::Native] {
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx, None);
            let frame = |events: Vec<egui::Event>| {
                let mut clicked = false;
                let input = egui::RawInput { events, ..Default::default() };
                let out = ctx.run_ui(input, |ui| {
                    let cell = Rect::from_min_size(egui::Pos2::ZERO, vec2(160.0, 48.0));
                    clicked = brand_home(ui, cell, bar).clicked();
                });
                let moves = out
                    .viewport_output
                    .values()
                    .flat_map(|viewport| viewport.commands.iter())
                    .filter(|command| matches!(command, egui::ViewportCommand::StartDrag))
                    .count();
                out.drop_without_applying_deltas();
                (clicked, moves)
            };
            frame(vec![egui::Event::PointerMoved(origin)]);
            assert_eq!(frame(vec![button(origin, true)]), (false, 0));
            assert_eq!(frame(vec![button(origin, false)]), (true, 0));
            assert_eq!(frame(vec![button(origin, true)]), (false, 0));
            assert_eq!(frame(vec![egui::Event::PointerMoved(destination)]), (false, usize::from(bar != TitleBar::Native)));
            assert_eq!(frame(vec![button(destination, false)]), (false, 0));
        }
    }

    #[test]
    fn a_resize_over_the_logo_does_not_also_move_the_window() {
        for (y, maximized) in [(2.0, false), (8.0, false), (2.0, true)] {
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx, None);
            let origin = egui::pos2(40.0, y);
            let frame = |events| {
                let mut input =
                    egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
                input.viewports.entry(egui::ViewportId::ROOT).or_default().maximized = Some(maximized);
                let out = ctx.run_ui(input, |ui| {
                    title_bar_drag(ui);
                    brand_home(ui, Rect::from_min_size(egui::Pos2::ZERO, vec2(160.0, 48.0)), TitleBar::Custom);
                    window_edges(ui.ctx());
                });
                let mut resize = false;
                let mut moved = false;
                for cmd in out.viewport_output.values().flat_map(|v| &v.commands) {
                    resize |= matches!(cmd, egui::ViewportCommand::BeginResize(_));
                    moved |= matches!(cmd, egui::ViewportCommand::StartDrag);
                }
                out.drop_without_applying_deltas();
                (resize, moved)
            };
            frame(vec![egui::Event::PointerMoved(origin)]);
            let press = frame(vec![egui::Event::PointerButton {
                pos: origin,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            let pull = frame(vec![egui::Event::PointerMoved(egui::pos2(90.0, 20.0))]);
            let edge = y == 2.0 && !maximized;
            assert_eq!((press.0 || pull.0, press.1 || pull.1), (edge, !edge), "y={y}, maximized={maximized}");
        }
    }

    /// With solid Update buttons, those that install an update are filled and no other button
    /// changes. Outlined, they look like the buttons around them.
    #[test]
    fn only_the_buttons_that_install_an_update_are_solid() {
        let (solid, outlined) = (UpdateLook::Solid(None), UpdateLook::Outlined);
        for t in theme::Palette::ALL.into_iter().flat_map(|palette| [true, false].map(|dark| Tokens::of(palette, dark))) {
            let look = |update, kind| button_look(&t, update, kind, false, false);
            for kind in [Kind::Update, Kind::TableUpdate, Kind::ToolbarUpdate] {
                assert_eq!(look(solid, kind).0, t.invert_bg, "{kind:?}");
            }
            for kind in [Kind::Primary, Kind::Toolbar, Kind::Secondary, Kind::TableAction, Kind::Consent, Kind::Danger] {
                assert_eq!(look(solid, kind), look(outlined, kind), "{kind:?} is not an update");
            }
            assert_eq!(look(outlined, Kind::Update), look(outlined, Kind::Primary));
            assert_eq!(look(outlined, Kind::ToolbarUpdate), look(outlined, Kind::Toolbar));
            assert_eq!(look(outlined, Kind::TableUpdate).0, t.table_update);
        }
    }

    #[test]
    fn an_empty_cache_and_an_unpublished_size_are_different() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(known_bytes(0), None);
        assert_eq!(known_bytes(1024).as_deref(), Some("1 KB"));
    }

    /// The release that ends a window move is never delivered on Linux and the BSDs (#1358), so
    /// both drags below are left unreleased on purpose: each must still start its own move.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn every_title_bar_drag_attempt_starts_a_window_move() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, title_bar_drag);
            let commands = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            commands
        };
        let drag = |from: egui::Pos2, to: egui::Pos2| {
            frame(vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            frame(vec![egui::Event::PointerMoved(to)])
        };
        assert!(drag(egui::pos2(100.0, 20.0), egui::pos2(140.0, 24.0)), "the first drag starts a window move");
        assert!(drag(egui::pos2(300.0, 20.0), egui::pos2(340.0, 24.0)), "with the release never arriving, the next drag must still start one");
    }

    /// A press that began on the content below — a pinned app's card mid-drag, say — keeps its
    /// owner when the pointer crosses the bar: no window move starts, and the button is not
    /// taken from the widget that holds it.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_press_from_below_the_bar_keeps_its_owner() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let bar = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 40.0));
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar), title_bar_drag);
            });
            let moved = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            moved
        };
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(400.0, 300.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 20.0))]), "the bar may not take a press that began on the content below it");
        assert!(ctx.input(|i| i.pointer.primary_down()), "the widget that owns the press keeps its button");
    }

    /// After a move starts the bar stays the dragged widget in egui's books — the release that
    /// would end the drag never arrives (#1358) — and that stale owner swallows the next press:
    /// its drag never "starts". A second attempt pressed on the bar and out of it before the
    /// wander window closes — past `contains_pointer`, where the held-press fallback cannot see
    /// it — must still move the window.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_second_attempt_that_leaves_the_bar_quickly_still_moves_the_window() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let bar = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 40.0));
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar), title_bar_drag);
            });
            let moved = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            moved
        };
        // An empty frame first, so the bar is already in egui's widget rects when the first
        // press is hit-tested — in production the bar is painted every frame, and the first
        // drag must go through egui's own `drag_started_by`, which is what leaves the stale
        // owner behind.
        frame(vec![]);
        // The first move starts and the button is let go; the release never arrives (#1358).
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(100.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(frame(vec![egui::Event::PointerMoved(egui::pos2(140.0, 24.0))]), "the first drag starts a window move");
        // The second attempt is out of the bar in one step, beyond any click-sized wander.
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(300.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(
            frame(vec![egui::Event::PointerMoved(egui::pos2(500.0, 300.0))]),
            "a second attempt that leaves the bar quickly must still move the window"
        );
    }

    /// The held-press fallback is armed by a primary press on the bar and by nothing else: a
    /// secondary press over the bar while a primary content drag is under way — a card being
    /// dragged up over the header, say — must not arm it, or the next drag-sized movement would
    /// start a window move and, through [`let_the_button_go`], take the button and the drag from
    /// the content below. The content below is a real draggable widget here, as it is in the
    /// app: egui keeps the press its owner started, and only our own bookkeeping could go wrong.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_secondary_press_over_the_bar_does_not_steal_a_content_drag() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let bar = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 40.0));
        let content = egui::Rect::from_min_max(egui::pos2(0.0, 100.0), egui::pos2(800.0, 500.0));
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                ui.interact(content, egui::Id::unique("content"), egui::Sense::click_and_drag());
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar), title_bar_drag);
            });
            let moved = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            moved
        };
        let button = |pos: egui::Pos2, button: egui::PointerButton, pressed: bool| {
            vec![egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE }]
        };
        // A primary drag of the content below, held over the bar, keeps its owner.
        frame(vec![]);
        frame(button(egui::pos2(400.0, 300.0), egui::PointerButton::Primary, true));
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 20.0))]), "the bar may not take a press that began on the content below it");
        // A secondary press over the bar mid-drag must not arm the held-press fallback.
        frame(button(egui::pos2(400.0, 20.0), egui::PointerButton::Secondary, true));
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(450.0, 22.0))]), "a secondary press over the bar must not start a window move");
        assert!(ctx.input(|i| i.pointer.primary_down()), "the content drag keeps its button");
    }

    /// A click-sized wander while the button is held is a click — egui's own verdict, which the
    /// window buttons and the double-click rely on — and once the movement is drag-sized, the
    /// move still starts.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_click_sized_wander_over_the_bar_is_no_window_move() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, title_bar_drag);
            let moved = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            moved
        };
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(100.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(103.0, 21.0))]), "a click-sized wander is still a click");
        assert!(frame(vec![egui::Event::PointerMoved(egui::pos2(140.0, 24.0))]), "a drag-sized movement still starts a window move");
    }

    /// Each press moves the window at most once: the movements after the one that started it
    /// send nothing.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn only_the_first_movement_of_a_held_press_moves_the_window() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, title_bar_drag);
            let moved = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::StartDrag));
            out.drop_without_applying_deltas();
            moved
        };
        frame(vec![egui::Event::PointerButton {
            pos: egui::pos2(100.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(frame(vec![egui::Event::PointerMoved(egui::pos2(140.0, 24.0))]));
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(180.0, 28.0))]));
        assert!(!frame(vec![egui::Event::PointerMoved(egui::pos2(220.0, 32.0))]));
    }

    /// The same swallowed release ends a resize (#1358): both presses on the top edge below are
    /// left unreleased on purpose, and each must still start its own resize.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn every_edge_resize_attempt_starts_a_resize() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |_| {}).drop_without_applying_deltas();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = ctx.run_ui(input, |ctx| window_edges(ctx));
            let commands = out
                .viewport_output
                .values()
                .flat_map(|viewport| viewport.commands.iter())
                .any(|command| matches!(command, egui::ViewportCommand::BeginResize(_)));
            out.drop_without_applying_deltas();
            commands
        };
        let resize = |from: egui::Pos2, to: egui::Pos2| {
            let press = frame(vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            let pull = frame(vec![egui::Event::PointerMoved(to)]);
            press || pull
        };
        assert!(resize(egui::pos2(400.0, 2.0), egui::pos2(400.0, 20.0)), "the first press on the edge starts a resize");
        assert!(resize(egui::pos2(500.0, 2.0), egui::pos2(500.0, 22.0)), "with the release never arriving, the next press must still start one");
    }

    /// The drawn glyphs replace the old `⟳`-style text (which 0.37 no longer has a fallback font
    /// for). Their geometry is production code: every shape must stay inside the control, at both
    /// the tool-button and header-cell sizes, or a click target would draw outside its hit rect.
    #[test]
    fn every_painter_glyph_stays_inside_its_control() {
        for glyph in [Glyph::Pause, Glyph::Play, Glyph::Close, Glyph::Lock, Glyph::LockOpen, Glyph::Pin, Glyph::PinFilled] {
            for side in [20.0, crate::density::Density::COMPACT.control_h, crate::density::Density::COMFORTABLE.control_h, 48.0] {
                let rect = Rect::from_min_size(egui::pos2(100.0, 200.0), egui::vec2(side, side));
                let shapes = glyph_shapes(rect, glyph, Color32::WHITE);
                assert!(!shapes.is_empty(), "{glyph:?} draws nothing at {side} px");
                for shape in shapes {
                    let bounds = shape.visual_bounding_rect();
                    assert!(rect.expand(1.0).contains_rect(bounds), "{glyph:?} at {side} px draws outside its {rect:?}: {bounds:?}");
                }
            }
        }
    }

    /// A split button's labels always fit its halves, which fill the width less the seam; the
    /// left label keeps its version longest, and below the shortest pair there is no split at all.
    #[test]
    fn a_split_fits_its_width_and_steps_down_to_one_button() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
        let lefts = ["Open 0.4.1", "Open"];
        let rights = ["Update to 0.5.0", "Update"];
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let natural = |s: &str| button_width(ui, s, 0.0);
            let wide = split_fit(ui, 400.0, &lefts, &rights).expect("400 px fits the full labels");
            assert_eq!((wide.left, wide.right), (lefts[0], rights[0]));
            assert_eq!(wide.left_w, wide.right_w, "room for both: equal halves");

            let shortest = natural("Open") + natural("Update") + SPLIT_SEAM;
            for w in (0..=80).map(|i| 60.5 + i as f32 * 5.0) {
                let fit = split_fit(ui, w, &lefts, &rights);
                assert_eq!(fit.is_none(), w < shortest, "at {w} px (shortest pair {shortest} px): {fit:?}");
                if let Some(f) = fit {
                    assert!(natural(f.left) <= f.left_w + 0.01 && natural(f.right) <= f.right_w + 0.01, "at {w} px: {f:?}");
                    assert!((f.left_w + f.right_w + SPLIT_SEAM - w).abs() < 0.01, "at {w} px the halves fill the width: {f:?}");
                }
            }

            let tight = natural("Open 0.4.1") + natural("Update") + SPLIT_SEAM + 0.5;
            let f = split_fit(ui, tight, &lefts, &rights).expect("the version and the short update label fit");
            assert_eq!((f.left, f.right), ("Open 0.4.1", "Update"), "the update label shortens before Open loses its version");

            // Too narrow to sit side by side: stacked where the place allows, each label fitting.
            let narrow = shortest - 10.0;
            assert_eq!(split_layout(ui, narrow, &lefts, &rights, false), None);
            match split_layout(ui, narrow, &lefts, &rights, true) {
                Some(Split::Stacked { top, bottom, width }) => {
                    assert!(natural(top) <= width && natural(bottom) <= width, "{top} / {bottom} in {width}");
                    assert_eq!(top, "Open 0.4.1", "a stacked Open has the whole width for its version");
                }
                other => panic!("expected a stacked split, got {other:?}"),
            }
            assert!(matches!(split_layout(ui, 400.0, &lefts, &rights, true), Some(Split::Side(_))), "side by side when it fits");
            assert_eq!(split_layout(ui, 20.0, &lefts, &rights, true), None, "nothing fits 20 px");
        })
        .drop_without_applying_deltas();
    }

    /// The URLs the context has asked to open in its current output, for asserting that the opener
    /// was (or was not) reached.
    fn opened_urls(ctx: &egui::Context) -> Vec<String> {
        ctx.output(|out| {
            out.commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    /// Every external opener goes through `open_external_link`; a release asset URL carrying an
    /// opener metacharacter must never reach egui's open command, while a plain https release
    /// URL and the exact Discord app deep link still do.
    #[test]
    fn external_openers_refuse_hostile_urls() {
        let ctx = egui::Context::default();
        let release_asset = "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft-0.5.0-macos-universal.dmg";
        open_external_link(&ctx, release_asset);
        assert_eq!(opened_urls(&ctx), vec![release_asset.to_string()]);

        ctx.output_mut(|out| out.commands.clear());
        for hostile in [
            "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft.dmg|calc.exe",
            "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft.dmg&whoami",
            "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft.dmg`id`",
            "https://github.com/storytold/photocraft/releases/download/v0.5.0/photocraft.dmg\nnext",
            "https://user@evil.example/photocraft.dmg",
            "https:///path",
            "javascript:alert(1)",
            "file:///C:/Windows/System32/calc.exe",
            "ms-msdt:/id",
            "discord://-/invite/not-artcraft",
        ] {
            open_external_link(&ctx, hostile);
        }
        assert!(opened_urls(&ctx).is_empty(), "hostile URLs reached the opener: {:?}", opened_urls(&ctx));

        open_external_link(&ctx, artcraft_launcher_core::catalog::DISCORD_APP_URL);
        assert_eq!(opened_urls(&ctx), vec![artcraft_launcher_core::catalog::DISCORD_APP_URL.to_string()]);
    }

    /// Each glyph must be distinct geometry, not the same fallback shape for every variant.
    #[test]
    fn each_glyph_has_its_own_shapes() {
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(crate::density::Density::COMFORTABLE.control_h));
        let box_of = |glyph: Glyph| {
            let union = glyph_shapes(rect, glyph, Color32::WHITE)
                .into_iter()
                .map(|shape| shape.visual_bounding_rect())
                .reduce(|a, b| a.union(b))
                .expect("every glyph draws at least one shape");
            [union.min.x.to_bits(), union.min.y.to_bits(), union.max.x.to_bits(), union.max.y.to_bits()]
        };
        // PinFilled is outline vs fill of Pin — may differ by stroke width; treat Pin as the
        // representative and require every other glyph pair to differ.
        let distinct = [Glyph::Pause, Glyph::Close, Glyph::Lock, Glyph::LockOpen, Glyph::Pin];
        let bounds: Vec<_> = distinct.iter().map(|g| (*g, box_of(*g))).collect();
        for (i, (ga, a)) in bounds.iter().enumerate() {
            for (gb, b) in &bounds[i + 1..] {
                assert_ne!(a, b, "{ga:?} and {gb:?} share one bounding box");
            }
        }
        // PinFilled still draws (covered by every_painter_glyph_stays_inside_its_control).
        let _ = box_of(Glyph::PinFilled);
    }

    #[test]
    fn upper_keeps_georgian_unless_the_face_has_capitals() {
        // The capability is passed in: `GEORGIAN_CAPS` is shared with tests that load a face.
        assert_eq!(super::upper_with("Update all (2)", false), "UPDATE ALL (2)");
        assert_eq!(super::upper_with("ყველას განახლება (2) · ArtCraft", false), "ყველას განახლება (2) · ARTCRAFT");
        assert_eq!(super::upper_with("ყველას განახლება · ArtCraft", true), "ᲧᲕᲔᲚᲐᲡ ᲒᲐᲜᲐᲮᲚᲔᲑᲐ · ARTCRAFT");
    }

    /// The bar with no percentage keeps moving without asking for a redraw on every frame: the next
    /// redraw is due later than at once, and soon enough that the segment still moves. egui's first
    /// frames ask for a redraw at once on their own, so only the last frame counts.
    #[test]
    fn the_bar_without_a_percentage_moves_without_redrawing_every_frame() {
        let ctx = egui::Context::default();
        let mut delay = std::time::Duration::MAX;
        for time in [0.0, 0.1, 0.2, 0.3, 0.4] {
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| progress(ui, None, "Installing", Color32::WHITE, 200.0));
            output.textures_delta.clear();
            delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(delay, |v| v.repaint_delay);
        }
        assert!(!delay.is_zero(), "the bar asks for a redraw at once");
        assert!(delay < std::time::Duration::from_secs(1), "the bar stops moving: next redraw in {delay:?}");
    }

    /// Busy spinners keep animating without redrawing on every display refresh, and software
    /// rendering still paces them more slowly than GPU rendering.
    #[test]
    fn busy_spinner_paces_redraws_without_running_every_frame() {
        let spinner_delay = |software: bool| {
            let ctx = egui::Context::default();
            crate::motion::set_software(&ctx, software);
            let mut delay = std::time::Duration::MAX;
            for time in [0.0, 0.1, 0.2, 0.3, 0.4] {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 200.0))),
                    time: Some(time),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    busy_spinner(ui, Some(16.0), Some(Color32::WHITE));
                });
                output.textures_delta.clear();
                delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(delay, |v| v.repaint_delay);
            }
            delay
        };
        let gpu_delay = spinner_delay(false);
        let software_delay = spinner_delay(true);
        assert!(!gpu_delay.is_zero(), "spinner asks for a redraw at once on GPU");
        assert!(gpu_delay < software_delay, "software {software_delay:?} should be slower than GPU {gpu_delay:?}");
        assert!(software_delay < std::time::Duration::from_secs(1), "spinner stops moving in software mode: {software_delay:?}");
    }
}
