//! The Classic card of the Apps grid (Customize > Cards > Card style, `CardLook::Classic`): the
//! arrangement the launcher's cards had before the design system (Jeremy, 18/12/2026, from a
//! picture of that card). Along the top, the version in the app's colour and a link to the app's
//! repository. Then the icon with the name, the publisher's badge and the tagline beside it, the
//! details page's headline and the date of the last release under it, and one row of actions at
//! the bottom: the main button, Pin and the "…" menu.
//!
//! A child of `views`: the card's click, surface, hover and drag mark are drawn by
//! `LauncherUi::card` before this, the same for both styles, and the buttons are the ones the
//! Modern card uses. Only where the parts sit differs.
//!
//! Invariants: every action a Modern card offers is here too (the main button, the menu, and Pin,
//! which a Modern card has in its menu). A Compact card (`CardStyle::minimal`) keeps the top
//! strip, the icon, the name and the actions, and drops the other texts.
//! The Nightly grid's Classic card is `nightly_classic`, arranged the same way.

use artcraft_launcher_core::details::AppDetails;
use egui::{Rect, RichText, Ui, pos2, vec2};

use super::{Place, out_of_reach_tip};
use crate::app::LauncherUi;
use crate::i18n::{current, fmt, tr_ctx};
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::widgets;

/// The strip along the top of the card.
const STRIP_H: f32 = crate::card_parts::CLASSIC_STRIP_H;

impl LauncherUi {
    /// The parts of a Classic card inside `rect`. `lit`: how far the hover has come in. `in_colour`:
    /// whether the app shows in its own colour (an app not installed is grey).
    pub(super) fn card_classic(&mut self, ui: &mut Ui, entry: &AppEntry, rect: Rect, icon_size: f32, lit: f32, in_colour: bool) {
        let (app, id) = (entry.app, entry.app.id);
        let status = &self.entry_status(entry);
        let t = Tokens::get(ui.ctx());
        let style = crate::card_style::CardStyle::get(ui.ctx());
        let content = rect.shrink2(vec2(20.0, 0.0));
        let part = |ui: &mut Ui, salt: &'static str, rect: Rect, layout: egui::Layout| {
            ui.new_child(egui::UiBuilder::new().id_salt((salt, id)).max_rect(rect).layout(layout))
        };
        let row = egui::Layout::left_to_right(egui::Align::Center);

        // The top strip: the version on the left, the repository on the right.
        let strip = Rect::from_min_size(content.left_top(), vec2(content.width(), STRIP_H));
        ui.painter().hline(rect.shrink2(vec2(1.0, 0.0)).x_range(), strip.bottom(), t.hairline());
        let mut top = part(ui, "classic-strip", strip, row);
        top.spacing_mut().interact_size.y = 0.0;
        let link = format!("{} ↗", tl!("GitHub"));
        let link_w = widgets::hud_galley(&top, &link, t.muted).size().x;
        if entry.installed.is_some() {
            self.updates_ignored_indicator(&mut top, id);
        }
        self.version_lock(&mut top, id);
        let behind = self.behind_latest(entry);
        let version = crate::card_parts::strip_version(entry, status, behind.as_deref());
        let ink = if in_colour { t.app_ink(app) } else { t.ink };
        let spans: Vec<_> = version.iter().map(|(text, highlighted)| (text.as_str(), if *highlighted { ink } else { t.muted })).collect();
        let room = (top.available_width() - link_w - 12.0).max(0.0);
        let shown = widgets::hud_elided_spans(&mut top, &spans, room);
        if let Some(tip) = out_of_reach_tip(self.out_of_reach(entry)) {
            shown.on_hover_text(tip);
        }
        top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Each card has this link, so its name says whose it is.
            let name = fmt(tl!("GitHub: {name}"), &[("name", app.name)]);
            widgets::hud_link(ui, tl!("GitHub"), &app.repo_url()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &name));
        });

        // The icon, and beside it the name with the publisher's badge over the tagline, the two
        // lines centred on the icon. A Compact card has the name alone there.
        let icon_rect = Rect::from_min_size(pos2(content.left() + 4.0, strip.bottom() + 16.0), egui::Vec2::splat(icon_size));
        if let Some(icon) = crate::icons::app_image(ui.ctx(), id, in_colour) {
            icon.corner_radius((icon_rect.width() * 0.21).round() as u8).paint_at(ui, style.icon(icon_rect, lit));
        }
        let icon = ui.interact(icon_rect, ui.scope_id().with(("card-icon", id)), egui::Sense::hover());
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, fmt(tl!("{name} icon"), &[("name", app.name)])));
        let by = fmt(tl!("By {name}"), &[("name", app.publisher)]);
        let top_down = egui::Layout::top_down(egui::Align::Min);
        let (beside, tagline_h) = crate::card_parts::classic_identity(ui, app, icon_rect, content.right(), &by, in_colour, |ui, rect| {
            part(ui, "classic-identity", rect, top_down)
        });

        let transfer = entry.job.is_some() || entry.paused.is_some();
        let action_h = if transfer { crate::density::control_h(ui) } else { crate::card_parts::card_action_h(ui) };
        let footer = Rect::from_min_size(content.left_bottom() + vec2(0.0, -16.0 - action_h), vec2(content.width(), action_h));

        // Under the icon: the details page's headline in the lines there is room for, then the
        // date of the last release.
        let under =
            Rect::from_min_max(pos2(content.left() + 4.0, icon_rect.bottom().max(beside.bottom()) + 14.0), pos2(content.right(), footer.top() - 8.0));
        if !style.minimal && under.height() >= tagline_h {
            let mut texts = part(ui, "classic-texts", under, egui::Layout::top_down(egui::Align::Min));
            texts.set_clip_rect(under.intersect(ui.clip_rect()));
            texts.spacing_mut().item_spacing.y = 6.0;
            texts.spacing_mut().interact_size.y = 0.0;
            let updated = crate::card_parts::last_updated(entry);
            let date_h = if updated.is_some() { tagline_h + 6.0 } else { 0.0 };
            if let Some(details) = AppDetails::by_id(id) {
                let rows = (((under.height() - date_h) / tagline_h) as usize).clamp(1, 12);
                crate::card_parts::blurb(&mut texts, tr_ctx(current(), details.id, details.headline), t.ink, rows);
            }
            if let Some(updated) = updated {
                texts.add(egui::Label::new(RichText::new(updated).size(12.0).color(t.faint)).selectable(false).truncate());
            }
        }

        // One row of actions: the main button, then Pin and the menu, each as wide as the row is tall.
        let mut actions = part(ui, "classic-actions", footer, row);
        actions.spacing_mut().item_spacing.x = 8.0;
        actions.spacing_mut().interact_size.y = action_h;
        if transfer {
            // As on a Modern card: no menu while a download runs or waits.
            self.actions_in(&mut actions, entry, status, footer.width(), Place::Card);
            return;
        }
        let side = crate::density::control_h(&actions).max(action_h);
        // Pin and the menu, with the gap before each.
        let keep = 2.0 * (side + 8.0);
        if status.is_installed() {
            let main = (footer.width() - keep).max(0.0);
            self.primary_button(&mut actions, entry, id, status, main, Place::Card);
        } else {
            // As on a Modern card: the downloads and the size before Install, or why there is none.
            self.info_then_primary(&mut actions, entry, id, status, action_h, keep);
        }
        // A hidden app is not pinned, as on a Modern card: its place stays empty so the row keeps its widths.
        if self.settings.hidden.contains(id) {
            actions.add_space(side);
        } else {
            self.pin_toggle_button(&mut actions, entry);
        }
        actions.spacing_mut().button_padding = egui::Vec2::splat(4.0);
        // The menu has the links a Modern card's has: the strip links only to the repository.
        self.menu_sized(&mut actions, entry, status, true, true, action_h);
    }
}
