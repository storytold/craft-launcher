//! The top of the App Details card: the app's icon, name and headline, the close button and the
//! main action button. The wide card draws them on one row, so the header is only as tall as the
//! icon needs; narrower cards stack them. `details_collapse.rs` measures this hero and folds it.

use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::status::AppStatus;
use egui::{Color32, CornerRadius, Id, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::app::LauncherUi;
use crate::i18n::{current, tr_ctx};
use crate::model::AppEntry;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Glyph, Kind};

const PAD: f32 = theme::PAD;
/// The app icon's side.
const ICON: f32 = 76.0;
/// The room the main button and its menu get beside the name on a wide page.
const ACTION_W: f32 = 300.0;
/// The actions' room: `base`, and what the word on Cancel takes while `entry` has a job or a
/// paused download, so the progress bar and Resume keep their width.
fn action_w(ui: &Ui, entry: &AppEntry, base: f32) -> f32 {
    let cancel = entry.job.is_some() || entry.paused.is_some();
    if cancel { base + crate::views::Place::Details.cancel_extra(ui) } else { base }
}

/// The wide hero's height: the icon with 20 px above and below it.
pub(crate) const WIDE_HERO_H: f32 = ICON + 40.0;
/// The height of the wide hero's buttons' row, centred on the icon.
const WIDE_ROW_H: f32 = 36.0;

impl LauncherUi {
    /// The drawer's top: a wash of the app's colour under a 2 px rule, the close button, the name,
    /// version and main button, and the app's links.
    pub(crate) fn details_hero(
        &mut self,
        ui: &mut Ui,
        entry: &AppEntry,
        details: &AppDetails,
        t: &Tokens,
        around: (Option<&str>, Option<&str>),
        wide: bool,
    ) {
        let status = entry.status(self.platform, self.caps.manage_apps);
        if wide && ui.ctx().content_rect().width() >= 1200.0 {
            // One row: the icon and name at the left, the main button and the close button at the
            // right, all centred on the icon. Nothing is under the row, so the header is only as
            // tall as the icon and its padding (Jeremy, 05/12).
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), WIDE_HERO_H), Sense::hover());
            ui.painter().rect_filled(area, CornerRadius::ZERO, t.surface);
            let mid = area.top() + WIDE_HERO_H / 2.0;
            let row = |left: f32, right: f32| Rect::from_min_max(pos2(left, mid - WIDE_ROW_H / 2.0), pos2(right, mid + WIDE_ROW_H / 2.0));
            // The close button first, so it stays first in the tab order.
            let close = row(area.right() - 172.0, area.right() - 20.0);
            let mut tools = ui.new_child(egui::UiBuilder::new().max_rect(close).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let tools_left = self.hero_top_row(&mut tools, around, t, false).left();
            let icon = Rect::from_min_size(pos2(area.left() + 28.0, mid - ICON / 2.0), vec2(ICON, ICON));
            if let Some(image) = crate::icons::app_image(ui.ctx(), entry.app.id, true) {
                image.corner_radius(16).paint_at(ui, icon);
            }
            // The main button's place: left of the close button (and the arrows, when shown).
            let action = row(tools_left - 12.0 - action_w(ui, entry, 312.0), tools_left - 12.0);
            let identity =
                Rect::from_min_max(icon.right_top() + vec2(20.0, 0.0), pos2((action.left() - 20.0).max(icon.right() + 60.0), icon.bottom()));
            let mut text = ui.new_child(egui::UiBuilder::new().max_rect(identity).layout(egui::Layout::top_down(egui::Align::Min)));
            widgets::wordmark(&mut text, entry.app, 24.0);
            text.label(tr_ctx(current(), entry.app.id, entry.app.tagline));
            text.small(crate::i18n::fmt(tl!("by {name}"), &[("name", entry.app.publisher)]));
            if entry.job.is_none() && entry.paused.is_none() {
                // Plain buttons from the right, 10 px apart, with no pin or ⋯ (they are in Manage).
                let action = action.with_min_x(identity.left() + 200.0);
                let mut actions = ui.new_child(egui::UiBuilder::new().max_rect(action).layout(egui::Layout::right_to_left(egui::Align::Center)));
                self.hero_actions(&mut actions, entry, &status);
            } else {
                let mut actions = ui.new_child(egui::UiBuilder::new().max_rect(action).layout(egui::Layout::left_to_right(egui::Align::Center)));
                self.actions_in(&mut actions, entry, &status, action.width(), crate::views::Place::Details);
            }
            if let Some(f) = entry.transfer_progress() {
                ui.painter().rect_filled(
                    Rect::from_min_size(area.left_bottom() - vec2(0.0, 2.0), vec2(f * area.width(), 2.0)),
                    CornerRadius::ZERO,
                    t.transfer_active,
                );
            }
            ui.painter().hline(area.x_range(), area.bottom() - 0.5, t.hairline());
            return;
        }
        let hero = egui::Frame::new().fill(t.surface).inner_margin(Margin::same(PAD as i8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::hud(ui, tl!("App details"), t.faint);
                self.hero_top_row(ui, around, t, false);
            });
            self.hero_identity(ui, entry, details, &status, t, wide);
            ui.add_space(14.0);
            // The menu leaves out the links: they are the buttons right below.
            if !wide {
                let row_w = ui.available_width();
                ui.horizontal(|ui| self.actions_in(ui, entry, &status, row_w, crate::views::Place::Details));
            }
        });
        let r = hero.response.rect;
        ui.painter().hline(r.x_range(), r.bottom() - 0.5, t.hairline());
    }

    /// The wide header's buttons while the version chosen in the dropdown is not the installed
    /// copy, in a right-to-left `ui`: "Install version X" at the right and Open before it, like an
    /// update. Install is disabled, with the reason on hover, while it can't go ahead: a refused
    /// install must say why, not vanish. `by_name` asks the backend for `tag` itself, which is how
    /// it goes back to a latest release older than the installed copy.
    pub(crate) fn hero_chosen_install(&mut self, ui: &mut Ui, entry: &AppEntry, tag: &str, ready: bool, by_name: bool) {
        let id = entry.app.id;
        let version = artcraft_launcher_core::version::parse(tag).map_or_else(|| tag.to_owned(), |v| v.to_string());
        let label = crate::i18n::fmt(tl!("Install version {version}"), &[("version", &version)]);
        let resp = ui.add_enabled_ui(ready, |ui| widgets::button(ui, &label, Kind::Primary, 128.0)).inner;
        let why = self.version_refusal(entry, tag).unwrap_or_else(|| tl!("Checking…").to_string());
        if resp.on_disabled_hover_text(why).clicked() {
            if by_name {
                self.install_chosen(id, tag.to_owned(), None);
            } else {
                self.install_app(id);
            }
        }
        if widgets::button(ui, tl!("Open"), Kind::Secondary, 117.0).clicked() {
            self.launch_app(id);
        }
    }

    /// The close button and the previous / next pair, right-aligned in the hero's top row.
    /// Returns the rectangle the buttons take, so the caller can place what goes beside them.
    pub(crate) fn hero_top_row(&mut self, ui: &mut Ui, around: (Option<&str>, Option<&str>), t: &Tokens, folded: bool) -> Rect {
        // Right to left: next, then previous, so they read as a pair before the close.
        // The wide card has the close button alone (Jeremy's mockup, 03/12): no keyboard shortcut
        // moves between apps, so the arrows stay on narrower cards.
        let around = if crate::details_wide::mockup_layout(ui.ctx()) { (None, None) } else { around };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.details_close(ui, folded);
            if let (_, Some(next)) = around
                && step_button(ui, false, tl!("Next app"), t)
            {
                self.detail = Some(next.to_string());
            }
            if let (Some(previous), _) = around
                && step_button(ui, true, tl!("Previous app"), t)
            {
                self.detail = Some(previous.to_string());
            }
        })
        .response
        .rect
    }

    /// Remember each header's Close control so focus follows the interactive header.
    pub(crate) fn details_close(&mut self, ui: &mut Ui, folded: bool) {
        let close = widgets::glyph_button(ui, Glyph::Close, tl!("Close (Esc)"));
        let key = if folded { "details-bar-close" } else { "details-hero-close" };
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique(key), close.id));
        if close.clicked() {
            self.detail = None;
            self.detail_catalog_navigation = false;
        }
    }

    /// The icon, name, headline and version line, with the main action button beside them when
    /// the page is wide.
    fn hero_identity(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, status: &AppStatus, t: &Tokens, wide: bool) {
        let app = entry.app;
        let hero_w = ui.available_width();
        let action_w = action_w(ui, entry, ACTION_W);
        ui.horizontal(|ui| {
            if let Some(icon) = crate::icons::app(app.id) {
                // Decorative: the wordmark beside it carries the app name.
                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(ICON, ICON)));
            }
            ui.add_space(8.0);
            // Beside the buttons when the page is wide: the text keeps what they leave.
            let text_w = if wide { (hero_w - ICON - 16.0 - action_w - 24.0).max(200.0) } else { (hero_w - ICON - 16.0).max(40.0) };
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 5.0;
                widgets::wordmark(ui, app, theme::PAGE_TITLE);
                ui.add(egui::Label::new(RichText::new(tr_ctx(current(), details.id, details.headline)).size(15.0).color(t.ink)).wrap());
                // "Version 0.5.0 · Oct 8, 2026", or the installed-versus-latest line.
                let version = crate::views::version_line(entry, status);
                if !version.trim().is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(version).size(12.5).color(t.muted));
                        self.version_lock(ui, app.id);
                    });
                }
            });
            if wide {
                // The main button and its menu, at the right, level with the name.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.allocate_ui_with_layout(
                        vec2(action_w, crate::density::control_h(ui)),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            self.actions_in(ui, entry, status, action_w, crate::views::Place::Details);
                        },
                    );
                });
            }
        });
    }
}

/// A square header-style button with a chevron: previous (`left`) or next app. True when clicked.
pub(crate) fn step_button(ui: &mut Ui, left: bool, tip: &str, t: &Tokens) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(crate::density::control_h(ui), crate::density::control_h(ui)), Sense::click());
    let (fill, ink) = if resp.hovered() { (t.invert_bg, t.invert_fg) } else { (Color32::TRANSPARENT, t.muted) };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::ZERO, fill, t.hairline(), egui::StrokeKind::Inside);
    let (c, s) = (rect.center(), if left { -1.0 } else { 1.0 });
    painter.add(egui::Shape::line(
        vec![pos2(c.x - s * 3.0, c.y - 5.5), pos2(c.x + s * 3.0, c.y), pos2(c.x - s * 3.0, c.y + 5.5)],
        Stroke::new(1.75, ink),
    ));
    widgets::paint_focus(ui, &resp, t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}
