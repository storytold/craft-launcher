//! The top of the App Details card: the app's icon, name and headline, the close button and the
//! main action button. The wide card draws them on one row, so the header is only as tall as the
//! icon needs; narrower cards stack them. `details_collapse.rs` measures this hero and folds it.

use crate::controls::Controls as _;
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::status::AppStatus;
use egui::{Color32, CornerRadius, Id, Margin, Rect, RichText, Sense, Stroke, Ui, lerp, pos2, vec2};

use crate::app::LauncherUi;
use crate::details_collapse::{COLLAPSE_PX, COMPACT_BAR_H, Fold, collapse_progress};
use crate::i18n::{current, tr_ctx};
use crate::model::AppEntry;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Glyph, Kind};

const PAD: f32 = theme::PAD;
/// The app icon's side.
pub(crate) const ICON: f32 = 76.0;
/// The room the main button and its menu get beside the name on a wide page.
const ACTION_W: f32 = 300.0;
/// The wide hero's height: the icon with 20 px above and below it.
pub(crate) const WIDE_HERO_H: f32 = ICON + 40.0;
/// Keep the expanded height independent of the current scroll position.
pub(crate) fn stacked_height(ui: &Ui, entry: &AppEntry) -> f32 {
    let key = Id::unique(("details-identity-height", entry.app.id));
    let identity = ui.ctx().data(|d| d.get_temp::<f32>(key)).unwrap_or(ICON);
    2.0 * PAD + crate::density::control_h(ui) + ui.spacing().item_spacing.y + identity + 14.0
}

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
        if wide {
            // A short window scrolls the same expanded header away with the page.
            let fold = Fold::new(ui, ui.available_rect_before_wrap(), 0.0, entry, self.caps.manage_apps);
            ui.allocate_space(vec2(ui.available_width(), fold.full));
            self.folding_header(ui, &fold, entry, details, around, t);
            return;
        }
        let status = entry.status(self.platform, self.caps.manage_apps);
        let hero = egui::Frame::new().fill(t.surface).inner_margin(Margin::same(PAD as i8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::hud(ui, tl!("App details"), t.faint);
                self.hero_top_row(ui, around, t);
            });
            self.hero_identity(ui, entry, details, &status, t);
            ui.add_space(14.0);
            // The menu leaves out the links: they are the buttons right below.
            let row_w = ui.available_width();
            ui.horizontal(|ui| self.actions_in(ui, entry, &status, row_w, crate::views::Place::Details));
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
    fn hero_top_row(&mut self, ui: &mut Ui, around: (Option<&str>, Option<&str>), t: &Tokens) {
        // Right to left: next, then previous, so they read as a pair before the close.
        // The wide card has the close button alone (Jeremy's mockup, 03/12): no keyboard shortcut
        // moves between apps, so the arrows stay on narrower cards.
        let around = if crate::details_wide::mockup_layout(ui.ctx()) { (None, None) } else { around };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.details_close(ui);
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
        });
    }

    pub(crate) fn details_close(&mut self, ui: &mut Ui) {
        let close = widgets::glyph_button(ui, Glyph::Close, tl!("Close (Esc)"));
        if close.clicked() {
            self.detail = None;
            self.detail_catalog_navigation = false;
        }
    }

    /// Move the name into the top row as the description fades. Only then can the
    /// actions widen into the space it leaves. Keep the controls in a stable tab order.
    pub(crate) fn stacked_header(
        &mut self,
        ui: &mut Ui,
        entry: &AppEntry,
        details: &AppDetails,
        around: (Option<&str>, Option<&str>),
        t: &Tokens,
        fold: &Fold,
    ) {
        let offset = fold.full - fold.height;
        let p = collapse_progress(offset);
        let status = entry.status(self.platform, self.caps.manage_apps);
        let area = ui.max_rect().shrink(lerp(PAD..=16.0, p));
        let h = crate::density::control_h(ui);
        let gap = ui.spacing().item_spacing.y;
        let row = area.with_max_y(area.top() + h);
        let horizontal = egui::Layout::left_to_right(egui::Align::Center);
        let mut tools = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(horizontal));
        self.hero_top_row(&mut tools, around, t);

        let extra = (1.0 - 2.0 * p).max(0.0);
        let y = lerp(row.bottom() + gap..=row.center().y - 11.0, p);
        let x = area.left() + (ICON + 16.0) * (1.0 - p);
        let identity = Rect::from_min_max(pos2(x, y), area.right_bottom() - vec2(ACTION_W + 24.0, 0.0));
        let mut text = ui.new_child(egui::UiBuilder::new().max_rect(identity).layout(egui::Layout::top_down(egui::Align::Min)));
        text.spacing_mut().item_spacing.y = 5.0;
        widgets::wordmark(&mut text, entry.app, lerp(theme::PAGE_TITLE..=18.0, p));
        if extra > 0.0 {
            text.multiply_opacity(extra);
            self.hero_description(&mut text, entry, details, &status, t);
            if let Some(icon) = crate::icons::app(entry.app.id) {
                let size = ICON * (1.0 - p);
                egui::Image::new(icon).paint_at(&text, Rect::from_min_size(pos2(area.left(), y), vec2(size, size)));
            }
        }
        if p == 0.0 {
            let measured = text.min_rect().height().max(ICON);
            let key = Id::unique(("details-identity-height", entry.app.id));
            if (ui.ctx().data(|d| d.get_temp::<f32>(key)).unwrap_or(ICON) - measured).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(key, measured));
                ui.ctx().request_repaint();
            }
        }
        let width = egui::remap_clamp(offset, COLLAPSE_PX / 2.0..=fold.full - COMPACT_BAR_H, ACTION_W..=area.width());
        let top = row.bottom() + gap + (ICON - h) * 0.5 * (1.0 - p);
        let actions = Rect::from_min_size(pos2(area.right() - width, top), vec2(width, h));
        let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(actions).layout(horizontal));
        self.actions_in(&mut buttons, entry, &status, width, crate::views::Place::Details);
        if p < 0.25 {
            let mut caption = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(horizontal));
            caption.multiply_opacity(1.0 - p * 4.0);
            widgets::hud(&mut caption, tl!("App details"), t.faint);
        }
    }

    fn hero_description(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, status: &AppStatus, t: &Tokens) {
        ui.add(crate::controls::Caption::new(RichText::new(tr_ctx(current(), details.id, details.headline)).size(15.0).color(t.ink)).wrap());
        let version = crate::views::version_line(entry, status);
        if !version.trim().is_empty() {
            ui.horizontal(|ui| {
                ui.caption(RichText::new(version).size(12.5).color(t.muted));
                self.version_lock(ui, entry.app.id);
            });
        }
    }

    /// The icon and description above the actions on a small card.
    fn hero_identity(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, status: &AppStatus, t: &Tokens) {
        let app = entry.app;
        let hero_w = ui.available_width();
        ui.horizontal(|ui| {
            if let Some(icon) = crate::icons::app(app.id) {
                // Decorative: the wordmark beside it carries the app name.
                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(ICON, ICON)));
            }
            ui.add_space(8.0);
            let text_w = (hero_w - ICON - 16.0).max(40.0);
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 5.0;
                widgets::wordmark(ui, app, theme::PAGE_TITLE);
                self.hero_description(ui, entry, details, status, t);
            });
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
