//! The stage at the top of the Discover storefront: craft.ing's featured listings as cover cards
//! on an arc (`orbit`), the chosen one in front, with what it is and what a listing can do. On a
//! wide stage those words stand on the left and the cards on the right, in one row (`about`); on
//! a narrower one they are a row under the cards (`foot`). The stage turns to the next listing by
//! itself every few seconds (`turn` holds which listing leads and when it turns).
//!
//! Ways to turn it: the Previous and Next buttons, the ticks under the cards (one per listing,
//! the arrow keys move along them), a press on a card beside the front one, and a drag across
//! the cards with the pointer. A press on the front card opens its details, as View details does.
//! The drag and the cards are for the pointer only (a card is not in the Tab order); the buttons
//! and the ticks do the same by keyboard.
//!
//! Invariants: the stage only reads listings; it changes which listing leads (`Stage`) and which
//! listing's details are open (`detail`). It does not turn by itself while the pointer is over
//! it, while keyboard focus is inside it, or while paused. Under reduced motion (egui's animation
//! time is zero, see `motion::apply`) it never turns by itself and a turn lands at once. The name
//! of the listing in front is a polite live region while the stage is not turning by itself, so a
//! turn the user makes is announced and the turns nobody asked for are not.
use artcraft_launcher_core::extensions::Listing;
use egui::{Rect, Ui, pos2, vec2};

use super::orbit::{self, Orbit};
use super::parts;
use super::thumbs::Thumbs;
use super::turn::{EVERY, Stage};
use crate::theme::Tokens;
use crate::widgets;

/// The most listings the stage turns through.
pub(super) const MOST: usize = 6;
/// The room over the cards, and under them where the ticks stand.
const ABOVE: f32 = 22.0;
const BELOW: f32 = 34.0;
/// The height of the row under the cards, at Comfortable density.
const ROW_H: f32 = 64.0;
/// From this stage width the words stand beside the cards, not under them.
const SIDE_FROM: f32 = 1280.0;

/// What the parts of the stage draw from.
struct Scene<'a> {
    picks: &'a [&'a Listing],
    t: &'a Tokens,
    thumbs: &'a Thumbs,
    now: f64,
    /// Reduced motion.
    still: bool,
    /// The stage is not turning by itself now: a turn is the user's, and is announced.
    quiet: bool,
}

/// The stage for `picks`. Nothing is drawn without a pick.
pub(super) fn stage(ui: &mut Ui, picks: &[&Listing], t: &Tokens, thumbs: &Thumbs, state: &mut Stage, detail: &mut Option<(String, String)>) {
    let picks = &picks[..picks.len().min(MOST)];
    if picks.is_empty() {
        return;
    }
    let count = picks.len();
    let still = ui.style().animation_time <= 0.0;
    // Timed repaints make stable_dt predict a display frame. Use the elapsed
    // interval for paced glides, bounded after long sleeps.
    let (now, dt) = ui.input(|i| (i.time, i.unstable_dt.clamp(0.0, 0.25)));
    if !state.started {
        // The cards sweep in by one place when the page first shows them.
        state.started = true;
        state.turned = now;
        state.pos = state.at as f32 - if still || count < 2 { 0.0 } else { 1.0 };
    }
    let gliding = state.held.is_none() && state.glide(dt, count, still);
    let scene = Scene { picks, t, thumbs, now, still, quiet: still || state.paused || state.attended };
    let frame = crate::boxes::surface(t).inner_margin(0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let width = ui.available_width();
        // The words' share of a wide stage. The cards keep the rest, on the right.
        let side = if width >= SIDE_FROM { (width * 0.34).clamp(400.0, 560.0).round() } else { 0.0 };
        let card = Orbit::card_for(width - side);
        let (row, _) = ui.allocate_exact_size(vec2(width, ABOVE + card.y + orbit::FOOT + BELOW), egui::Sense::hover());
        let band = row.with_min_x(row.left() + side);
        if side > 0.0 {
            about(ui, row.with_max_x(band.left()), &scene, state, detail);
        }
        let orbit = Orbit { centre: pos2(band.center().x, band.top() + ABOVE + (card.y + orbit::FOOT) / 2.0), card };
        cards(ui, band, &orbit, &scene, state, detail);
        if count > 1 {
            ticks(ui, band, &scene, state);
        }
        if side <= 0.0 {
            crate::boxes::rule(ui);
            foot(ui, &scene, state, detail);
        }
    });
    // Someone looking at the stage, or working in it, is not turned away from what they chose.
    let rect = frame.response.rect;
    if !ui.is_rect_visible(rect) || ui.input(|i| i.viewport().focused == Some(false)) {
        state.attended = true;
        state.turned = now;
        return;
    }
    if gliding {
        ui.ctx().request_repaint_after(crate::motion::tick(ui.ctx(), std::time::Duration::from_millis(33)));
    }
    let was_attended = state.attended;
    let focus = ui.memory(|memory| memory.focused()).and_then(|id| ui.ctx().read_response(id));
    state.attended = ui.rect_contains_pointer(rect) || focus.is_some_and(|focus| rect.contains(focus.rect.center()));
    if state.attended || was_attended {
        state.turned = now;
    }
    if state.due(now, count, still) {
        state.turn_to(state.at + 1, now);
        ui.ctx().request_repaint();
    } else if !still && !state.paused && !state.attended && count > 1 {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((EVERY - (now - state.turned)).max(0.0)));
    }
}

/// The cards on the arc inside `band`, the furthest first so the front one lies on top. A card
/// answers the pointer only: the ticks and the row under the cards do the same by keyboard. It is
/// still a named button for a screen reader: the front one opens its listing's details, and one
/// beside it, named for its listing, brings that listing to the front.
fn cards(ui: &mut Ui, band: Rect, orbit: &Orbit, scene: &Scene<'_>, state: &mut Stage, detail: &mut Option<(String, String)>) {
    let t = scene.t;
    let count = scene.picks.len() as i64;
    let base = state.pos.round() as i64;
    let reach = if count > 1 { orbit::REACH } else { 0 };
    let mut places: Vec<i64> = (base - reach..=base + reach).collect();
    places.sort_by(|a, b| (*b as f32 - state.pos).abs().total_cmp(&(*a as f32 - state.pos).abs()));
    let painter = ui.painter().with_clip_rect(band);
    // A drag anywhere on the cards turns the stage with the pointer. It lies under the cards, so a
    // press on a card is still the card's.
    let pull = ui.interact(band, ui.scope_id().with("extension-stage-drag"), egui::Sense::DRAG);
    if count > 1 && pull.dragged() {
        state.drag(-pull.drag_delta().x / orbit.pitch().max(1.0), scene.now);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        ui.ctx().request_repaint();
    } else if state.held.is_some() {
        state.let_go(scene.now);
        ui.ctx().request_repaint();
    }
    let mut pressed = None;
    for place in places {
        let d = place as f32 - state.pos;
        let alpha = orbit::alpha(d);
        if alpha <= 0.0 {
            continue;
        }
        let Some(item) = scene.picks.get(place.rem_euclid(count) as usize).copied() else {
            continue;
        };
        let id = ui.scope_id().with(("extension-stage-card", place - base));
        let bounds = orbit.bounds(d).intersect(band);
        let response = ui.interact(bounds, id, egui::Sense::CLICK);
        let front = place == state.at;
        response.widget_info(|| {
            let name = if front { format!("{} · {}", item.name, tl!("View details")) } else { item.name.clone() };
            egui::WidgetInfo::selected(egui::Role::Button, true, front, name)
        });
        let edge = if front {
            egui::Stroke::new(1.0, t.accent)
        } else if response.hovered() {
            egui::Stroke::new(1.0, t.line_strong)
        } else {
            t.hairline()
        };
        let texture = scene.thumbs.cover_texture(ui, item, orbit.card, ui.is_rect_visible(bounds));
        orbit.paint(&painter, d, &orbit::Face { texture, fill: t.context_surface, edge, rule: t.hairline(), alpha });
        let (cover, foot) = orbit.flat(d);
        if texture.is_none() {
            // No cover, or not arrived yet: the listing's tile stands in, drawn flat.
            let inside = cover.shrink(1.0);
            let mut flat = ui.new_child(egui::UiBuilder::new().max_rect(inside));
            flat.set_clip_rect(band.intersect(inside));
            scene.thumbs.cover(&mut flat, item, inside, t);
            painter.rect_filled(inside, 0.0, t.surface.gamma_multiply(1.0 - alpha));
        }
        let scale = cover.height() / orbit.card.y;
        let inset = 14.0 * scale;
        let words = painter.with_clip_rect(band.intersect(foot.shrink2(vec2(inset, 0.0))));
        let font = egui::FontId::new(crate::theme::BUTTON_SIZE * scale, crate::theme::semibold());
        // Only the card in front is named: the words fade out with the foot as a card leaves the
        // front place and are gone one place away, so the side cards are pictures alone.
        let near = alpha * orbit::near(d);
        if near > 0.0 {
            let name = words.layout_no_wrap(item.name.clone(), font, t.ink_strong.gamma_multiply(near));
            let kind = widgets::hud_galley(ui, &parts::eyebrow(item), t.muted.gamma_multiply(near));
            if name.size().x + kind.size().x + 3.0 * inset <= foot.width() {
                words.galley(pos2(foot.right() - inset - kind.size().x, foot.center().y - kind.size().y / 2.0), kind, t.muted);
            }
            words.galley(pos2(foot.left() + inset, foot.center().y - name.size().y / 2.0), name, t.ink_strong);
        }
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            pressed = Some((place, item));
        }
    }
    match pressed {
        Some((place, item)) if place == state.at => *detail = Some((item.namespace.handle.clone(), item.path_slug.clone())),
        Some((place, _)) => state.turn_to(place, scene.now),
        None => {}
    }
}

/// One tick per pick, centred under the cards. The tick of the listing in front is thicker and in
/// the accent colour. Pressing a tick turns the stage to its listing; with the focus on a tick,
/// the left and right arrow keys turn the stage and take the focus along.
fn ticks(ui: &mut Ui, band: Rect, scene: &Scene<'_>, state: &mut Stage) {
    const CELL: egui::Vec2 = vec2(32.0, 20.0);
    let t = scene.t;
    let count = scene.picks.len();
    let root = ui.scope_id();
    let left = band.center().x - CELL.x * count as f32 / 2.0;
    let top = band.bottom() - (BELOW + CELL.y) / 2.0;
    // The tick an arrow key moves to. The focus goes there after every tick is drawn: moved
    // inside the loop, the next tick would have the focus in the same frame and answer the same
    // key press again.
    let mut stepped = None;
    for (index, item) in scene.picks.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(left + index as f32 * CELL.x, top), CELL);
        let response = ui.interact(rect, root.with(("extension-stage", index)), egui::Sense::click());
        let selected = index == state.lead(count);
        let name = format!("{} · {}", tl!("Featured"), item.name);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
        let ink = match (selected, response.hovered()) {
            (true, _) => t.accent,
            (false, true) => t.ink_strong,
            (false, false) => t.muted,
        };
        ui.painter().rect_filled(Rect::from_center_size(rect.center(), vec2(CELL.x - 8.0, if selected { 4.0 } else { 2.0 })), 0.0, ink);
        widgets::paint_focus(ui, &response, t);
        let chosen = response.clicked().then_some(index);
        if response.has_focus() {
            // The arrow keys turn the stage here, not the focus.
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
            let step = ui.input(|i| i64::from(i.key_pressed(egui::Key::ArrowRight)) - i64::from(i.key_pressed(egui::Key::ArrowLeft)));
            if step != 0 {
                stepped = Some((index as i64 + step).rem_euclid(count as i64) as usize);
            }
        }
        if let Some(index) = chosen {
            state.choose(index, count, scene.now);
        }
        response.on_hover_text(&item.name).on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(next) = stepped {
        ui.memory_mut(|memory| memory.request_focus(root.with(("extension-stage", next))));
        state.choose(next, count, scene.now);
    }
}

/// Previous, Pause and Next. Nothing is drawn for one listing.
fn turners(ui: &mut Ui, scene: &Scene<'_>, state: &mut Stage) {
    if scene.picks.len() < 2 {
        return;
    }
    let about = tl!("Featured");
    if crate::details_hero::step_button(ui, true, &format!("{} · {about}", tl!("Previous")), scene.t) {
        state.turn_to(state.at - 1, scene.now);
    }
    // Nothing turns by itself under reduced motion, so there is nothing to pause.
    if !scene.still {
        let (glyph, word) = if state.paused { (widgets::Glyph::Play, tl!("Resume")) } else { (widgets::Glyph::Pause, tl!("Pause")) };
        if widgets::glyph_button(ui, glyph, &format!("{word} · {about}")).clicked() {
            state.paused = !state.paused;
            state.turned = scene.now;
        }
    }
    if crate::details_hero::step_button(ui, false, &format!("{} · {about}", tl!("Next")), scene.t) {
        state.turn_to(state.at + 1, scene.now);
    }
}

/// The line over a listing's name: why it is on the stage and its kind, in at most `width`, then
/// who vouches for it and what it works with.
fn eyebrow(ui: &mut Ui, item: &Listing, t: &Tokens, width: f32) {
    let lead = if item.details.featured { tl!("Featured") } else { tl!("Top rated") };
    let eyebrow = parts::eyebrow(item);
    let eyebrow = if eyebrow.is_empty() { lead.to_owned() } else { format!("{lead} · {eyebrow}") };
    widgets::hud_elided(ui, &eyebrow, t.accent_ink, width);
    parts::trust_badge(ui, item, t);
    parts::hosts(ui, item, 16.0);
}

/// The name of the listing in front, `size` high, on one line.
fn name(ui: &mut Ui, item: &Listing, size: f32, scene: &Scene<'_>) {
    let response = ui.add(crate::controls::Caption::new(egui::RichText::new(&item.name).size(size).strong().color(scene.t.ink_strong)).truncate());
    if scene.quiet {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
}

/// The two things a listing can do: open its page on craft.ing, when it has one, and View details.
fn actions(ui: &mut Ui, item: &Listing, detail: &mut Option<(String, String)>) {
    if let Some(url) = item.project_page()
        && widgets::labelled_button(ui, "craft.ing ↗", &format!("craft.ing ↗ · {}", item.name), widgets::Kind::Primary, 120.0).clicked()
    {
        widgets::open_external_link(ui.ctx(), &url);
    }
    if widgets::button(ui, tl!("View details"), widgets::Kind::Secondary, 120.0).clicked() {
        *detail = Some((item.namespace.handle.clone(), item.path_slug.clone()));
    }
}

/// The words beside the cards on a wide stage, inside `area`: what the listing in front is, with
/// a larger name and more of its summary than the row has room for, then as many of its facts
/// (the details dialog's, two to a row) and its tags as the stage's height holds, over what it
/// can do and Previous, Pause and Next.
fn about(ui: &mut Ui, area: Rect, scene: &Scene<'_>, state: &mut Stage, detail: &mut Option<(String, String)>) {
    let t = scene.t;
    let Some(item) = scene.picks.get(state.lead(scene.picks.len())).copied() else {
        return;
    };
    let inside = area.shrink2(vec2(28.0, 24.0));
    let control = crate::density::control_h(ui);
    let strip = inside.with_min_y(inside.bottom() - control);
    let above = inside.with_max_y(strip.top() - 12.0);
    let part = |salt: &'static str, rect: Rect, layout: egui::Layout| egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout);
    let mut words = ui.new_child(part("extension-stage-words", above, egui::Layout::top_down(egui::Align::Min)));
    // A long summary on a low stage stops short of the controls under it.
    words.set_clip_rect(words.clip_rect().intersect(above));
    words.spacing_mut().item_spacing = vec2(8.0, 6.0);
    words.horizontal(|ui| eyebrow(ui, item, t, (above.width() - 180.0).max(80.0)));
    name(&mut words, item, crate::theme::SHEET_TITLE, scene);
    words.add(crate::controls::Caption::new(crate::card_parts::byline(&item.namespace.display_name, t)).truncate());
    words.add_space(4.0);
    crate::card_parts::blurb(&mut words, &item.summary, t.muted, 3);
    words.add_space(10.0);
    // Whole rows only: a fact the stage has no height for is left to the details dialog.
    const FACT_ROW: f32 = 44.0;
    for pair in super::detail::facts(item, true).chunks(2) {
        if words.available_height() < FACT_ROW {
            break;
        }
        super::detail::fact_pair(&mut words, item, t, pair);
        words.add_space(6.0);
    }
    if words.available_height() >= 28.0 && item.tags().next().is_some() {
        words.add_space(4.0);
        words.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for tag in item.tags() {
                widgets::badge(ui, tag, t.muted);
            }
        });
    }
    let across = egui::Layout::left_to_right(egui::Align::Center);
    let mut acts = ui.new_child(part("extension-stage-actions", strip, across));
    acts.spacing_mut().item_spacing.x = 8.0;
    actions(&mut acts, item, detail);
    // Previous, Pause and Next end at the words' right edge.
    let buttons = if scene.still { 2.0 } else { 3.0 };
    let mut turn = ui.new_child(part("extension-stage-turners", strip.with_min_x(strip.right() - buttons * (control + 8.0) + 8.0), across));
    turn.spacing_mut().item_spacing.x = 8.0;
    turners(&mut turn, scene, state);
}

/// The row under the cards on a narrower stage: Previous, Pause and Next, then what the listing
/// in front is (its kind, who vouches for it, its name, publisher and summary) and the two things
/// it can do.
fn foot(ui: &mut Ui, scene: &Scene<'_>, state: &mut Stage, detail: &mut Option<(String, String)>) {
    let t = scene.t;
    let count = scene.picks.len();
    let Some(item) = scene.picks.get(state.lead(count)).copied() else {
        return;
    };
    egui::Frame::new().inner_margin(egui::Margin::symmetric(20, 12)).show(ui, |ui| {
        let across = egui::Layout::left_to_right(egui::Align::Center);
        let row_h = crate::density::row_h(ui, ROW_H);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), row_h), across, |ui| {
            ui.set_min_height(row_h);
            ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
            if count > 1 {
                turners(ui, scene, state);
                ui.add_space(12.0);
            }
            let site = if item.project_page().is_some() { widgets::button_width(ui, "craft.ing ↗", 120.0) + 10.0 } else { 0.0 };
            let text_width = (ui.available_width() - site - widgets::button_width(ui, tl!("View details"), 120.0) - 24.0).max(160.0);
            ui.vertical(|ui| {
                ui.set_width(text_width);
                ui.horizontal(|ui| eyebrow(ui, item, t, (text_width - 180.0).max(80.0)));
                ui.horizontal(|ui| {
                    name(ui, item, 20.0, scene);
                    ui.add(crate::controls::Caption::new(crate::card_parts::byline(&item.namespace.display_name, t)).truncate());
                });
                ui.add(crate::controls::Caption::new(egui::RichText::new(&item.summary).color(t.muted)).truncate());
            });
            ui.add_space(16.0);
            actions(ui, item, detail);
        });
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use artcraft_launcher_core::extensions::{Listing, Publisher};
    use egui::{Event, Pos2, RawInput, Rect, ViewportId, pos2, vec2};

    use super::super::thumbs::Thumbs;
    use super::super::turn::{EVERY, Stage};
    use super::stage;
    use crate::theme::Tokens;

    fn picks() -> Vec<Listing> {
        ["Alpha", "Beta", "Gamma"]
            .into_iter()
            .map(|name| Listing {
                details: Default::default(),
                name: name.into(),
                summary: format!("{name} summary"),
                namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
                path_slug: name.to_lowercase(),
                compatibility: Vec::new(),
            })
            .collect()
    }

    struct FrameSpec {
        time: f64,
        focused: Option<bool>,
        clip: Option<Rect>,
        events: Vec<Event>,
    }

    fn run_stage(ctx: &egui::Context, items: &[Listing], state: &mut Stage, spec: FrameSpec) -> (Rect, Duration) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
            time: Some(spec.time),
            events: spec.events,
            ..Default::default()
        };
        input.viewports.entry(ViewportId::ROOT).or_default().focused = spec.focused;
        let refs: Vec<&Listing> = items.iter().collect();
        let thumbs = Thumbs::default();
        let mut detail = None;
        let mut rect = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(clip) = spec.clip {
                ui.set_clip_rect(clip);
            }
            let t = Tokens::get(ui.ctx());
            rect = ui.scope(|ui| stage(ui, &refs, &t, &thumbs, state, &mut detail)).response.rect;
        });
        output.textures_delta.clear();
        let delay = output.viewport_output.get(&ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay);
        (rect, delay)
    }

    /// Runs enough initial frames for egui's startup passes and the initial sweep-in glide to settle.
    fn settle(ctx: &egui::Context, items: &[Listing], state: &mut Stage, focused: Option<bool>) -> (Rect, Duration) {
        let mut last = (Rect::NOTHING, Duration::MAX);
        for step in 0..=12 {
            let time = f64::from(step) * 0.1;
            last = run_stage(ctx, items, state, FrameSpec { time, focused, clip: None, events: Vec::new() });
        }
        last
    }

    #[test]
    fn offscreen_stage_does_not_auto_advance_or_schedule_repaints() {
        let ctx = egui::Context::default();
        let items = picks();
        let mut state = Stage::default();
        let (rect, visible_delay) = settle(&ctx, &items, &mut state, Some(true));
        assert!(visible_delay < Duration::MAX, "visible stage should schedule its next auto-turn");
        assert_eq!(state.at, 0);

        let offscreen = Rect::from_min_size(pos2(0.0, rect.bottom() + 200.0), vec2(1440.0, 200.0));
        assert!(!offscreen.intersects(rect));
        let mut delay = Duration::ZERO;
        for time in [2.0, 2.2, 2.5, 2.5 + EVERY + 2.0] {
            (_, delay) = run_stage(&ctx, &items, &mut state, FrameSpec { time, focused: Some(true), clip: Some(offscreen), events: Vec::new() });
        }
        assert_eq!(delay, Duration::MAX, "off-screen stage must not schedule auto-turn repaints: {delay:?}");
        assert_eq!(state.at, 0, "off-screen stage must not auto-advance");

        // Even mid-glide, an off-screen stage must not keep requesting repaints.
        state.pos = -0.5;
        let (_, glide_delay) =
            run_stage(&ctx, &items, &mut state, FrameSpec { time: 12.0, focused: Some(true), clip: Some(offscreen), events: Vec::new() });
        assert_eq!(glide_delay, Duration::MAX, "off-screen gliding stage must not schedule repaints: {glide_delay:?}");
    }

    #[test]
    fn unfocused_window_pauses_auto_advance_and_stops_repaints() {
        let ctx = egui::Context::default();
        let items = picks();
        let mut state = Stage::default();
        let (_, focused_delay) = settle(&ctx, &items, &mut state, Some(true));
        assert!(focused_delay < Duration::MAX);
        assert_eq!(state.at, 0);

        let mut delay = Duration::ZERO;
        for time in [2.0, 2.2, 2.5, 2.5 + EVERY + 2.0] {
            (_, delay) = run_stage(&ctx, &items, &mut state, FrameSpec { time, focused: Some(false), clip: None, events: Vec::new() });
        }
        assert_eq!(delay, Duration::MAX, "unfocused window must not schedule auto-turn repaints: {delay:?}");
        assert_eq!(state.at, 0, "unfocused window must pause auto-advance");

        // Regaining focus resumes the countdown without jumping on the first frame back.
        let (_, resumed_delay) = run_stage(&ctx, &items, &mut state, FrameSpec { time: 12.0, focused: Some(true), clip: None, events: Vec::new() });
        assert_eq!(state.at, 0, "regaining focus should start a fresh interval before turning");
        assert!(resumed_delay < Duration::MAX, "focused window should resume auto-turn scheduling");

        run_stage(&ctx, &items, &mut state, FrameSpec { time: 12.0 + EVERY + 0.5, focused: Some(true), clip: None, events: Vec::new() });
        assert_ne!(state.at, 0, "focused window should auto-advance after the interval");

        // Headless frames report `focused: None` and are treated as focused.
        let headless_ctx = egui::Context::default();
        let mut headless_state = Stage::default();
        settle(&headless_ctx, &items, &mut headless_state, None);
        run_stage(&headless_ctx, &items, &mut headless_state, FrameSpec { time: EVERY + 1.0, focused: None, clip: None, events: Vec::new() });
        assert_ne!(headless_state.at, 0, "headless `focused: None` must still auto-advance");
    }

    #[test]
    fn attended_stage_does_not_schedule_auto_turn_repaints() {
        let ctx = egui::Context::default();
        let items = picks();
        let mut state = Stage::default();
        let (rect, idle_delay) = settle(&ctx, &items, &mut state, Some(true));
        assert!(idle_delay < Duration::MAX);

        // Hover over the stage and let egui's pointer hover transition finish.
        run_stage(
            &ctx,
            &items,
            &mut state,
            FrameSpec { time: 2.0, focused: Some(true), clip: None, events: vec![Event::PointerMoved(rect.center())] },
        );
        let mut delay = Duration::ZERO;
        for time in [2.3, 2.6, 2.6 + EVERY + 2.0] {
            (_, delay) = run_stage(&ctx, &items, &mut state, FrameSpec { time, focused: Some(true), clip: None, events: Vec::new() });
        }
        assert!(state.attended, "pointer over the stage should mark it attended");
        assert_eq!(state.at, 0, "attended stage must not auto-advance");
        assert_eq!(delay, Duration::MAX, "attended stage must not schedule redundant auto-turn repaints: {delay:?}");

        // Moving the pointer off the stage re-arms auto-advance cleanly.
        let outside = pos2(rect.right() + 50.0, rect.bottom() + 50.0);
        let (_, left_delay) = run_stage(
            &ctx,
            &items,
            &mut state,
            FrameSpec { time: 12.0, focused: Some(true), clip: None, events: vec![Event::PointerMoved(outside)] },
        );
        assert!(!state.attended);
        assert_eq!(state.at, 0, "leaving the stage should start a fresh interval before turning");
        assert!(left_delay < Duration::MAX, "leaving the stage should resume auto-turn scheduling");
    }

    #[test]
    fn glide_repaints_are_paced_and_slower_in_software_mode() {
        let glide_delay = |software: bool| {
            let ctx = egui::Context::default();
            crate::motion::set_software(&ctx, software);
            let items = picks();
            let mut state = Stage::default();
            settle(&ctx, &items, &mut state, Some(true));
            state.turn_to(1, 1.5);
            let (_, delay) = run_stage(&ctx, &items, &mut state, FrameSpec { time: 1.55, focused: Some(true), clip: None, events: Vec::new() });
            delay
        };
        let gpu_delay = glide_delay(false);
        let software_delay = glide_delay(true);
        assert!(!gpu_delay.is_zero(), "glide must not request bare immediate repaints on GPU");
        assert!(gpu_delay < software_delay, "software glide pace {software_delay:?} should be slower than GPU {gpu_delay:?}");
        assert!(software_delay < Duration::from_secs(1), "glide must still progress in software mode: {software_delay:?}");
    }
}
