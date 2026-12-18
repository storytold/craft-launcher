//! The Classic card of the Nightly grid (`CardLook::Classic`), arranged as the Classic card of
//! Apps is (`card_classic`), so a theme with Classic cards has them on both pages (Jeremy,
//! 18/12/2026). Along the top, the build where an Apps card has its version, with the build's id
//! in the app's colour, and a link to the app's repository. Then the icon with the name, a badge
//! and the tagline beside it, the details page's headline under it, and one row of actions at the
//! bottom: Open, Update or Install, then the "…" menu.
//!
//! A child of `nightly`: the card's focus, right-click menu and drag are `nightly_card`'s, the
//! same for both styles, and the buttons and the menu's rows are the ones the Modern card uses.
//! Only where the parts sit differs.
//!
//! Invariants: every action a Modern Nightly card offers is here too. A Compact card
//! (`CardStyle::minimal`) keeps the strip, the icon, the name and the actions, and drops the
//! other texts. A card with a job running shows its progress in the action row, with no menu.

use artcraft_launcher_core::details::AppDetails;
use egui::{Rect, RichText, Ui, pos2, vec2};

use super::{Footer, build_line, build_line_width, nightly_job_progress};
use crate::app::LauncherUi;
use crate::i18n::{current, fmt, tr_ctx};
use crate::model::AppEntry;
use crate::theme::{self, Tokens};
use crate::widgets;

/// The strip along the top of the card, the name's size, and the gap between the name and the
/// tagline under it: the Classic Apps card's.
const STRIP_H: f32 = crate::card_parts::CLASSIC_STRIP_H;
const NAME_SIZE: f32 = 20.0;
const LINES_GAP: f32 = 4.0;

/// Where a card is drawn: its rectangle, its icon's size, and how far the hover has come in.
pub(super) struct At {
    pub(super) rect: Rect,
    pub(super) icon_size: f32,
    pub(super) lit: f32,
}

impl LauncherUi {
    /// The parts of a Classic Nightly card. `blocked`: its build cannot be installed.
    /// `nightly_only`: the app has no stable release.
    pub(super) fn nightly_card_classic(&mut self, ui: &mut Ui, entry: &AppEntry, footer: &Footer, at: At, blocked: bool, nightly_only: bool) {
        let At { rect, icon_size, lit } = at;
        let (app, id) = (entry.app, entry.app.id);
        let t = Tokens::get(ui.ctx());
        let style = crate::card_style::CardStyle::get(ui.ctx());
        let content = rect.shrink2(vec2(20.0, 0.0));
        let part = |ui: &mut Ui, salt: &'static str, rect: Rect, layout: egui::Layout| {
            ui.new_child(egui::UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout))
        };
        let row = egui::Layout::left_to_right(egui::Align::Center);

        // The top strip: the build on the left, the repository on the right.
        let strip = Rect::from_min_size(content.left_top(), vec2(content.width(), STRIP_H));
        ui.painter().hline(rect.shrink2(vec2(1.0, 0.0)).x_range(), strip.bottom(), t.hairline());
        let mut top = part(ui, "classic-strip", strip, row);
        top.spacing_mut().interact_size.y = 0.0;
        let link_w = widgets::hud_galley(&top, &format!("{} ↗", tl!("GitHub")), t.muted).size().x;
        if !footer.meta.is_empty() {
            let room = (top.available_width() - link_w - 12.0).max(0.0);
            let width = build_line_width(&top, footer, &t).min(room);
            build_line(&mut top, footer, &t, vec2(width, 18.0), Some(t.app_ink(app)));
        }
        top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Each card has this link, so its name says whose it is.
            let name = fmt(tl!("GitHub: {name}"), &[("name", app.name)]);
            widgets::hud_link(ui, tl!("GitHub"), &app.repo_url()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &name));
        });

        // The icon, and beside it the name with its badge over the tagline, the two lines centred
        // on the icon. A Compact card has the name alone there.
        let icon_rect = Rect::from_min_size(pos2(content.left() + 4.0, strip.bottom() + 16.0), egui::Vec2::splat(icon_size));
        let mut icon = part(ui, "classic-icon", style.icon(icon_rect, lit), egui::Layout::top_down(egui::Align::Min));
        crate::icons::nightly_icon(&mut icon, id, app.name, icon_rect.width());
        let name_h = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::new(NAME_SIZE, theme::bold())));
        let tagline_h = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(13.0)));
        let block = if style.minimal { name_h } else { name_h + LINES_GAP + tagline_h };
        let beside = Rect::from_min_max(
            pos2(icon_rect.right() + 14.0, (icon_rect.center().y - block / 2.0).max(icon_rect.top())),
            pos2(content.right(), icon_rect.bottom().max(icon_rect.top() + block)),
        );
        let mut identity = part(ui, "classic-identity", beside, egui::Layout::top_down(egui::Align::Min));
        identity.spacing_mut().item_spacing.y = LINES_GAP;
        identity.spacing_mut().interact_size.y = 0.0;
        identity.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // An app with no stable release says so where an Apps card names the publisher.
            let by = if nightly_only { tl!("Nightly only").to_owned() } else { fmt(tl!("By {name}"), &[("name", app.publisher)]) };
            let badge = if style.minimal { 0.0 } else { widgets::badge_width(ui, &by) + ui.spacing().item_spacing.x };
            let text = widgets::wordmark_text(ui, app, NAME_SIZE, true);
            let wide = ui.painter().layout_job(text.clone()).size().x.ceil();
            let name = vec2(wide.min((ui.available_width() - badge).max(0.0)), name_h);
            ui.allocate_ui_with_layout(name, row, |ui| ui.add(egui::Label::new(text).selectable(false).truncate()));
            if !style.minimal {
                widgets::badge(ui, &by, t.accent_ink);
            }
        });
        if !style.minimal {
            let tagline = tr_ctx(current(), id, app.tagline);
            identity.add(egui::Label::new(RichText::new(tagline).size(13.0).color(t.muted)).selectable(false).truncate());
        }

        let action_h = if entry.job.is_some() { crate::density::control_h(ui) } else { crate::card_parts::card_action_h(ui) };
        let footer_rect = Rect::from_min_size(content.left_bottom() + vec2(0.0, -16.0 - action_h), vec2(content.width(), action_h));

        // Under the icon: the details page's headline in the lines there is room for.
        let under = Rect::from_min_max(
            pos2(content.left() + 4.0, icon_rect.bottom().max(beside.bottom()) + 14.0),
            pos2(content.right(), footer_rect.top() - 8.0),
        );
        if !style.minimal
            && under.height() >= tagline_h
            && let Some(details) = AppDetails::by_id(id)
        {
            let mut texts = part(ui, "classic-texts", under, egui::Layout::top_down(egui::Align::Min));
            texts.set_clip_rect(under.intersect(ui.clip_rect()));
            texts.spacing_mut().interact_size.y = 0.0;
            let rows = ((under.height() / tagline_h) as usize).clamp(1, 12);
            crate::card_parts::blurb(&mut texts, tr_ctx(current(), details.id, details.headline), t.ink, rows);
        }

        // One row of actions: the buttons, then the menu, as wide as the row is tall.
        let mut actions = part(ui, "classic-actions", footer_rect, row);
        actions.spacing_mut().item_spacing.x = 8.0;
        actions.spacing_mut().interact_size.y = action_h;
        if let Some(phase) = entry.job {
            // As on a Modern card: no menu while a job runs.
            let (fraction, caption) = nightly_job_progress(phase);
            crate::widgets::progress(&mut actions, fraction, &caption, t.accent, footer_rect.width());
            return;
        }
        let side = crate::density::control_h(&actions).max(action_h);
        let main = (footer_rect.width() - side - 8.0).max(0.0);
        let (installed, offer_install) = (footer.installed, footer.can_install);
        if installed {
            let width = if offer_install { (main - 8.0) * 0.5 } else { main };
            self.nightly_actions(&mut actions, entry, offer_install, true, tl!("Update"), width);
        } else if offer_install {
            self.nightly_actions(&mut actions, entry, true, false, tl!("Install"), main);
        } else {
            let said = if blocked { tl!("This build can’t be installed.") } else { "" };
            let label = egui::Label::new(RichText::new(said).size(12.0).color(t.muted)).truncate();
            actions.allocate_ui_with_layout(vec2(main, action_h), row, |ui| ui.add(label));
        }
        actions.spacing_mut().button_padding = egui::Vec2::splat(4.0);
        let mut uninstall = false;
        let button = widgets::more_menu(&mut actions, app.name, side, |ui| uninstall = self.nightly_menu_items(ui, entry));
        if uninstall {
            self.nightly_uninstall_prompt(id, button.id);
        }
    }
}
