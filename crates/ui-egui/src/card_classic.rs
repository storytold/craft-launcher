//! The Classic card of the Apps grid (Customize > Cards > Card style, `CardLook::Classic`): the
//! arrangement the launcher's cards had before the design system (Jeremy, 18/12/2026, from a
//! picture of that card). Along the top, the version in the app's colour and a link to the app's
//! repository. Then the icon with the name, the publisher's badge and the tagline beside it. Under
//! it a badge where the app needs attention, the download's size, the details page's headline and
//! the date of the last release. One row of actions is at the bottom: the main button, Pin and the
//! "…" menu. Its sizes and type are those of v0.20.9 (`card_parts`, `card_type`; Jeremy,
//! 22/12/2026).
//!
//! A child of `views`: the card's click, surface, hover and drag mark are drawn by
//! `LauncherUi::card` before this, the same for both styles, and the buttons are the ones the
//! Modern card uses. Only where the parts sit differs.
//!
//! Invariants: every action a Modern card offers is here too (the main button, the menu, and Pin,
//! which a Modern card has in its menu). A Compact card (`CardStyle::minimal`) keeps the top
//! strip, the icon, the name and the actions, and drops the other texts.
//! The Nightly grid's Classic card is `nightly_classic`, arranged the same way.

use artcraft_launcher_core::AppStatus;
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::protocol::JobPhase;
use egui::{Rect, RichText, Ui, pos2, vec2};

use super::{Place, Primary, out_of_reach_tip};
use crate::app::LauncherUi;
use crate::card_parts::{CLASSIC_ICON_TOP, CLASSIC_PAD, CLASSIC_TEXT_GAP, CLASSIC_TEXTS_CLEAR, CLASSIC_TEXTS_TOP, classic_icon};
use crate::i18n::{current, fmt, tr_ctx};
use crate::model::{self, AppEntry, Tone};
use crate::theme::Tokens;
use crate::{card_type, widgets};

/// The strip along the top of the card.
const STRIP_H: f32 = crate::card_parts::CLASSIC_STRIP_H;

impl LauncherUi {
    /// The parts of a Classic card inside `rect`. `lit`: how far the hover has come in. `in_colour`:
    /// whether the app shows in its own colour (an app not installed is grey).
    pub(super) fn card_classic(&mut self, ui: &mut Ui, entry: &AppEntry, rect: Rect, icon_size: f32, lit: f32, in_colour: bool) {
        let (app, id) = (entry.app, entry.app.id);
        let ui = &mut ui.new_child(card_type::mark(egui::UiBuilder::new().id_salt(("classic-card", id)).max_rect(rect), true));
        let status = &entry.status(self.platform, self.caps.manage_apps);
        let t = Tokens::get(ui.ctx());
        let style = crate::card_style::CardStyle::get(ui.ctx());
        let content = rect.shrink2(vec2(CLASSIC_PAD, 0.0));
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
        let icon_rect = Rect::from_min_size(pos2(content.left(), strip.bottom() + CLASSIC_ICON_TOP), egui::Vec2::splat(classic_icon(icon_size)));
        if let Some(icon) = crate::icons::app_image(ui.ctx(), id, in_colour) {
            icon.corner_radius((icon_rect.width() * 0.21).round() as u8).paint_at(ui, style.icon(icon_rect, lit));
        }
        let icon = ui.interact(icon_rect, ui.scope_id().with(("card-icon", id)), egui::Sense::hover());
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, fmt(tl!("{name} icon"), &[("name", app.name)])));
        let by = fmt(tl!("By {name}"), &[("name", app.publisher)]);
        let top_down = egui::Layout::top_down(egui::Align::Min);
        let (beside, _) = crate::card_parts::classic_identity(ui, app, icon_rect, content.right(), &by, in_colour, |ui, rect| {
            part(ui, "classic-identity", rect, top_down)
        });

        let transfer = entry.job.is_some() || entry.paused.is_some();
        let action_h = crate::density::control_h(ui);
        let footer = Rect::from_min_size(content.left_bottom() + vec2(0.0, -CLASSIC_PAD - action_h), vec2(content.width(), action_h));

        // Under the icon, down to the actions.
        let under = Rect::from_min_max(
            pos2(content.left(), icon_rect.bottom().max(beside.bottom()) + CLASSIC_TEXTS_TOP),
            pos2(content.right(), footer.top() - CLASSIC_TEXTS_CLEAR),
        );
        let mut action_and_tip = None;
        if !style.minimal && under.is_positive() {
            let mut texts = part(ui, "classic-texts", under, top_down);
            texts.set_clip_rect(under.intersect(ui.clip_rect()));
            let action = self.primary_action(entry, status);
            let size_tip = self.classic_texts(&mut texts, entry, status, &action, under);
            action_and_tip = Some((action, size_tip));
        }

        // One row of actions: the main button, Quit while the app runs, then Pin and the menu, each
        // as wide as the row is tall.
        let mut actions = part(ui, "classic-actions", footer, row);
        actions.spacing_mut().item_spacing.x = 8.0;
        actions.spacing_mut().interact_size.y = action_h;
        if transfer {
            // As on a Modern card: no menu while a download runs or waits.
            self.actions_in(&mut actions, entry, status, footer.width(), Place::Card);
            return;
        }
        let side = action_h;
        // Pin and the menu, with the gap before each. What a Modern card says before Install is in
        // the texts above, so the button has the rest of the row; a Compact card has no texts, so
        // there it stays in the row.
        let keep = 2.0 * (side + 8.0);
        if style.minimal && !status.is_installed() {
            self.info_then_primary(&mut actions, entry, id, status, action_h, keep);
        } else {
            let quit_w = if entry.can_quit() { side + 8.0 } else { 0.0 };
            let main = (footer.width() - keep - quit_w).max(0.0);
            match action_and_tip {
                Some((action, size_tip)) => {
                    self.primary_button_with(&mut actions, entry, id, status, (action, size_tip.as_deref()), (main, Place::Card))
                }
                None => self.primary_button(&mut actions, entry, id, status, main, Place::Card),
            }
        }
        self.quit_button(&mut actions, entry, side);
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

    /// The texts of a Classic card, inside `under`: a badge where the app needs attention, what is
    /// known of the download, the details page's headline in the lines there is room for, and the
    /// date of the last release. Returns any computed size hover text so the card's primary button
    /// can reuse it without rescanning release assets.
    fn classic_texts(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, action: &Primary, under: Rect) -> Option<String> {
        let t = Tokens::get(ui.ctx());
        let small = egui::FontId::new(card_type::SMALL, card_type::body(ui));
        ui.spacing_mut().item_spacing.y = CLASSIC_TEXT_GAP;
        ui.spacing_mut().interact_size.y = 0.0;
        // Up to date needs no badge, and Install says that an app is there to install
        // (Jeremy, 05/12). An app that only has a download page says so with its button.
        let plain = matches!(status, AppStatus::UpToDate | AppStatus::Installed | AppStatus::Available)
            || (*status == AppStatus::Unavailable && matches!(action, Primary::Download(_)));
        // A job says what it is doing in the row of actions. The badge names only a download, which
        // has words of its own there; in any other phase it would still say what the app was before,
        // such as "Available to install" over "Installing…".
        let badged = match entry.job {
            Some(JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. }) => true,
            Some(_) => false,
            None => entry.paused.is_some() || !plain,
        };
        if badged {
            let (text, tone) = model::entry_status_text(entry, status, self.caps.manage_apps);
            let badge = widgets::badge(ui, &text, tone_ink(&t, tone));
            if let Some(failure) = entry.failure() {
                badge.on_hover_text(fmt(tl!("Couldn't check for updates: {f}"), &[("f", failure)]));
            }
        }
        // The lifetime total is for choosing an app, so it is on cards not installed only.
        let total = entry.downloads.filter(|_| !status.is_installed()).map(crate::card_parts::downloads_text);
        let (card_size, size_tip) = self.card_size_and_tip(entry, action);
        let (size, tip) = card_size.map_or((None, None), |(size, tip)| (Some(size), Some(tip)));
        // With a download count of its own the size says what it is already ("48k downloads · 120 MB").
        let size = size.map(|size| if entry.downloads_label.is_some() { size } else { fmt(tl!("Download size: {size}"), &[("size", &size)]) });
        let download = total.into_iter().chain(size).collect::<Vec<_>>().join(" · ");
        if !download.is_empty() {
            let line = ui.add(crate::controls::Caption::new(RichText::new(download).font(small.clone()).color(t.muted)).selectable(false).truncate());
            if let Some(tip) = tip {
                line.on_hover_text(tip);
            }
        }
        let updated = crate::card_parts::last_updated(entry);
        let line_h = crate::card_parts::classic_line_h(ui);
        if let Some(details) = AppDetails::by_id(entry.app.id) {
            let date_h = if updated.is_some() { line_h + CLASSIC_TEXT_GAP } else { 0.0 };
            let rows = (((under.bottom() - ui.cursor().top() - date_h) / line_h) as usize).clamp(1, 12);
            crate::card_parts::blurb(ui, tr_ctx(current(), details.id, details.headline), t.muted, rows);
        }
        if let Some(updated) = updated {
            ui.add(crate::controls::Caption::new(RichText::new(updated).font(small).color(t.faint)).selectable(false).truncate());
        }
        size_tip
    }
}

/// The colour of a status badge.
fn tone_ink(t: &Tokens, tone: Tone) -> egui::Color32 {
    match tone {
        Tone::Good => t.good,
        Tone::Warn => t.warn,
        Tone::Neutral => t.muted,
        Tone::Info => t.accent_ink,
        Tone::Faint => t.faint,
    }
}
