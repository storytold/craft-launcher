//! An app's details page: a card that pops up in the middle of the window over a dimmed grid, with
//! arrows to the next and previous app and a click anywhere outside it to close. Hand-written copy
//! and screenshots come from `core::details`; the live facts (version, date, download size, release
//! notes) from the app's latest GitHub release.

use artcraft_launcher_core::CraftApp;
use std::sync::Arc;

use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::Command;
use artcraft_launcher_core::status::AppStatus;
use egui::{Color32, CornerRadius, Id, Margin, Order, Rect, RichText, Sense, Stroke, Ui, emath::easing, pos2, vec2};

use crate::app::LauncherUi;
use crate::i18n::{current, tr_ctx};
use crate::model::AppEntry;
use crate::theme::{self, Tokens, rgb};
use crate::views::date_text;
use crate::widgets::{self, Glyph, Kind};

/// Screenshots are 8:5.
const SHOT_ASPECT: f32 = 0.625;
const PAD: f32 = theme::PAD;
/// As tall as the name, headline, "Like …" and version lines beside it, so the icon fills the row.
const ICON: f32 = 76.0;
/// The previous / next buttons over a picture.
const ARROW: f32 = 36.0;
const SLIDE_SECS: f32 = 0.22;
/// The width of the main button and its menu in the page's top, when the page is wide.
const ACTION_W: f32 = 300.0;
const PLATFORM_ICON_SIZE: f32 = 18.0;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailTab {
    #[default]
    Overview,
    Notes,
    Manage,
}

fn platform_icons(ui: &mut Ui, platforms: &str, t: &Tokens) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = PLATFORM_ICON_SIZE;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 3.0);
            for name in platforms.split(',').map(str::trim).filter(|name| !name.is_empty()) {
                if let Some(icon) = crate::icons::platform(name) {
                    let image =
                        egui::Image::new(icon).fit_to_exact_size(vec2(PLATFORM_ICON_SIZE, PLATFORM_ICON_SIZE)).tint(t.ink_strong).alt_text(name);
                    let response = ui.add(image);
                    let mut tooltip = egui::Tooltip::for_enabled(&response);
                    let frame = egui::Frame::popup(ui.style()).corner_radius(CornerRadius::ZERO).fill(t.bg).stroke(t.hairline());
                    tooltip.popup = tooltip.popup.align(egui::emath::RectAlign::TOP).frame(frame);
                    tooltip.show(|ui| ui.label(name));
                } else {
                    ui.label(RichText::new(name).size(14.0).color(t.ink_strong));
                }
            }
        });
    });
}

/// A details picture, as the backend has sent it.
pub(crate) enum Picture {
    /// Asked for, not here yet.
    Loading,
    Ready(Arc<[u8]>),
    /// Why it couldn't be had (offline, not published…).
    Failed(String),
}

impl Picture {
    pub(crate) fn from_result(result: Result<Vec<u8>, String>) -> Self {
        match result {
            // The backend already enforces the pixel budget; re-check here so bytes can never
            // reach egui's image loader (which allocates from the JPEG header) unvalidated.
            Ok(bytes) if artcraft_launcher_core::details::screenshot_within_budget(&bytes) => Self::Ready(bytes.into()),
            Ok(_) => Self::Failed("the picture's dimensions are too large".into()),
            Err(why) => Self::Failed(why),
        }
    }
}

impl LauncherUi {
    /// Asks the backend for the pictures of `app`'s page that we don't have. Pictures that failed
    /// earlier are asked for again: opening the page is the "try again".
    fn request_pictures(&mut self, app: &str) {
        let Some(details) = AppDetails::by_id(app) else { return };
        let mut missing = false;
        for shot in details.shots {
            let key = (details.id.to_string(), shot.key.to_string());
            if !matches!(self.pictures.get(&key), Some(Picture::Ready(_) | Picture::Loading)) {
                self.pictures.insert(key, Picture::Loading);
                missing = true;
            }
        }
        if missing {
            self.act_command(Command::FetchScreenshots { app: details.id.to_string() });
        }
    }

    /// Why the picture couldn't be had, if that is what happened to it.
    fn failure(&self, app: &str, key: &str) -> Option<String> {
        match self.pictures.get(&(app.to_string(), key.to_string())) {
            Some(Picture::Failed(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// The picture to draw, once it has arrived.
    fn picture_source(&self, app: &str, key: &str) -> Option<egui::ImageSource<'static>> {
        match self.pictures.get(&(app.to_string(), key.to_string())) {
            Some(Picture::Ready(bytes)) => Some(egui::ImageSource::Bytes {
                uri: format!("bytes://screenshots/{app}/{key}.jpg").into(),
                bytes: egui::load::Bytes::Shared(bytes.clone()),
            }),
            _ => None,
        }
    }

    /// Draws the drawer for `self.detail`, sliding in and out. Call it every frame, after the
    /// main panels, so it covers them.
    pub(crate) fn details_drawer(&mut self, ctx: &egui::Context) {
        if let Some(id) = &self.detail
            && self.detail_shown.as_ref() != Some(id)
        {
            self.detail_shown = Some(id.clone());
            self.detail_shot = 0;
            self.detail_tab = DetailTab::Overview;
            self.detail_zoom = false;
            let app = id.clone();
            self.request_pictures(&app);
        }
        // Asked every frame, even while closed, so the first opening starts from 0 and slides.
        let open = self.detail.is_some();
        let slide = if self.reduce_motion { 0.0 } else { SLIDE_SECS };
        let k = ctx.animate_bool_with_time_and_easing(Id::unique("details-slide"), open, slide, easing::cubic_out);
        let Some(id) = self.detail_shown.clone() else { return };
        let Some(details) = AppDetails::by_id(&id) else {
            self.detail = None;
            self.detail_catalog_navigation = false;
            self.detail_shown = None;
            return;
        };
        if k <= 0.0 && !open {
            self.detail_shown = None;
            return;
        }
        if self.entry(&id).is_none() {
            return;
        }
        // A dialog opened from the launcher header takes over from the enlarged picture.
        if !open || self.dialog.is_some() {
            self.detail_zoom = false;
        }
        self.details_keys(ctx, details, open);

        let t = Tokens::get(ctx);
        // Keep both the page and its hit-blocking backdrop below the launcher header.
        let area = crate::sheet::content_rect(ctx);
        let width = (area.width() - 32.0).clamp(320.0, 960.0).min(area.width());
        let height = (area.height() - 16.0).clamp(1.0, 712.0);
        let panel = Rect::from_center_size(area.center() + vec2(0.0, (1.0 - k) * 24.0), vec2(width, height));
        self.details_scrim(ctx, area, k, &t);
        self.details_page(ctx, details, &id, panel, k, &t);
        if self.detail_zoom && open {
            self.lightbox(ctx, details, &t);
        }
    }

    /// The card: the panel's chrome and the scrollable page inside it, at `panel`.
    fn details_page(&mut self, ctx: &egui::Context, details: &AppDetails, id: &str, panel: Rect, k: f32, t: &Tokens) {
        let entry = self.entry(id).cloned();
        let Some(entry) = entry else { return };
        let wide = panel.width() >= theme::PAGE_COLUMNS_FROM;
        let (previous, next) = self.neighbour_apps(id);
        egui::Area::new(Id::unique("details-drawer"))
            .order(Order::Foreground)
            .fixed_pos(panel.min)
            .constrain(false)
            .role(egui::Role::Dialog)
            .accessible_name(format!("{}: {}", tl!("App details"), entry.app.name))
            .show(ctx, |ui| {
                ui.set_min_size(panel.size());
                ui.set_max_size(panel.size());
                ui.set_opacity(k.clamp(0.0, 1.0));
                ui.set_clip_rect(ui.clip_rect().intersect(crate::sheet::content_rect(ctx)));
                let painter = ui.painter();
                painter.add(theme::shadow(t).as_shape(panel, CornerRadius::ZERO));
                painter.rect_filled(panel, CornerRadius::ZERO, t.surface);
                painter.rect_stroke(panel, CornerRadius::ZERO, Stroke::new(1.0, t.line_strong), egui::StrokeKind::Inside);

                // Keep the scroll area inside the border, including when its contents request extra width.
                let interior = panel.shrink(1.0);
                let clip = ui.clip_rect().intersect(interior);
                ui.scope_builder(egui::UiBuilder::new().max_rect(interior), |ui| {
                    ui.set_clip_rect(clip);
                    // One scroll position per app, so the next app opens at its top.
                    let page_visuals = crate::sheet::quiet_scroll(ui, t);
                    // Anchor the track to the drawer edge even when a child needs extra width.
                    // Reserve a gutter so the track never paints over the controls.
                    let scroll = &mut ui.spacing_mut().scroll;
                    scroll.floating = true;
                    scroll.floating_width = scroll.bar_width;
                    scroll.floating_allocated_width = scroll.bar_width + scroll.bar_inner_margin;
                    scroll.dormant_handle_opacity = 1.0;
                    scroll.active_handle_opacity = 1.0;
                    // No track behind the handle (the mockup shows the handle alone).
                    scroll.dormant_background_opacity = 0.0;
                    scroll.active_background_opacity = 0.0;
                    scroll.interact_background_opacity = 0.0;
                    let gutter = scroll.floating_allocated_width;
                    // Wide and tall: the header stays at the top and folds as the page scrolls
                    // under it (details_collapse.rs). Otherwise it scrolls away with the page.
                    let fixed = wide && interior.height() >= 480.0;
                    let scroll_id = ("details-scroll", id, self.detail_tab as u8);
                    // The id the scroll area files its state under: `id_salt` wraps the salt in an
                    // `IdSalt`, so loading by the bare tuple found nothing and the header never folded.
                    let state = egui::scroll_area::State::load(ctx, ui.make_persistent_id(egui::IdSalt::new(scroll_id)));
                    let offset = state.map_or(0.0, |s| s.clamped_offset().y);
                    let top = ui.cursor().top();
                    // Clear of the scroll bar, which the header is drawn over.
                    let header = Rect::from_min_size(pos2(interior.left(), top), vec2((interior.width() - gutter).max(1.0), 0.0));
                    let fold = fixed.then(|| crate::details_collapse::Fold::new(ui, header, offset, &entry, self.caps.manage_apps));
                    let footer = if fixed { crate::details_wide::FOOTER_H } else { 0.0 };
                    // The scroll area starts at the card's top in both layouts, so its bar runs
                    // from just under the top border.
                    egui::ScrollArea::vertical()
                        .id_salt(scroll_id)
                        .max_width(interior.width())
                        .max_height((interior.bottom() - top - footer).max(1.0))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            *ui.visuals_mut() = page_visuals;
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 8.0;
                            if let Some(fold) = &fold {
                                // Under the header the page neither shows nor takes the pointer.
                                let mut clip = ui.clip_rect();
                                clip.min.y = clip.min.y.max(top + fold.height);
                                ui.set_clip_rect(clip);
                                ui.add_space(fold.full);
                            } else {
                                self.details_hero(ui, &entry, details, t, (previous.as_deref(), next.as_deref()), wide);
                            }
                            egui::Frame::new().inner_margin(Margin::same(PAD as i8)).show(ui, |ui| {
                                use DetailTab::*;
                                let tabs = [(Overview, tl!("Overview")), (Notes, tl!("Release notes")), (Manage, tl!("Manage"))];
                                let tabs = tabs.map(|(tab, label)| (tab, widgets::Cell { label, tip: label, count: None }));
                                ui.horizontal_wrapped(|ui| {
                                    if crate::details_wide::mockup_layout(ui.ctx()) {
                                        // The mockup marks the chosen tab by its lighter fill alone.
                                        widgets::cells_filled(
                                            ui,
                                            &mut self.detail_tab,
                                            &tabs,
                                            &[vec2(104.0, 34.0), vec2(133.0, 34.0), vec2(93.0, 34.0)],
                                        );
                                    } else {
                                        widgets::cells(ui, &mut self.detail_tab, &tabs);
                                    }
                                });
                                ui.add_space(16.0);
                                match self.detail_tab {
                                    Overview => self.details_body(ui, &entry, details, wide, t),
                                    Notes => self.detail_release_history(ui, &entry),
                                    Manage => self.detail_management(ui, &entry),
                                }
                                if !fixed {
                                    link_buttons(ui, entry.app);
                                }
                            });
                        });
                    if fixed && crate::details_wide::mockup_layout(ctx) {
                        self.details_footer(ui, entry.app, t);
                    } else if fixed {
                        egui::Frame::new().inner_margin(Margin::symmetric(24, 12)).show(ui, |ui| link_buttons(ui, entry.app));
                    }
                    if let Some(fold) = &fold {
                        // Drawn after the page, so it lies above it.
                        self.folding_header(ui, fold, &entry, details, (previous.as_deref(), next.as_deref()), t);
                    }
                });
            });
    }

    fn detail_release_history(&mut self, ui: &mut Ui, entry: &AppEntry) {
        let id = entry.app.id;
        self.request_versions(id);
        let releases = match self.version_lists.get(id) {
            Some(Ok(releases)) if !releases.is_empty() => releases.as_slice(),
            Some(Err(error)) => {
                ui.label(error);
                return;
            }
            _ => entry.release().map(std::slice::from_ref).unwrap_or_default(),
        };
        // An app whose nightlies install separately (the Nightly page) lists only its own
        // releases here, as its version dropdown does: the published list holds both.
        let separate = entry.app.has_separate_nightly_channel();
        let shown: Vec<_> = releases.iter().filter(|r| !(separate && artcraft_launcher_core::release::separate_channel_nightly(r))).collect();
        if shown.is_empty() {
            ui.label(tl!("No release published yet"));
        }
        for release in shown {
            ui.heading(&release.tag);
            if let Some(at) = release.published_at {
                ui.label(date_text(at));
            }
            crate::notes::show_scaled(ui, &release.notes, 1.0);
            ui.separator();
        }
    }

    fn detail_management(&mut self, ui: &mut Ui, entry: &AppEntry) {
        let id = entry.app.id;
        // The wide header has no pin or ⋯ button (Jeremy's mockup, 03/12): they are here instead,
        // the menu with the website, repository and releases links too.
        if crate::details_wide::mockup_layout(ui.ctx()) {
            let status = entry.status(self.platform, self.caps.manage_apps);
            ui.horizontal(|ui| self.pin_and_menu(ui, entry, &status));
            ui.add_space(8.0);
        }
        if widgets::button(ui, tl!("Choose version"), Kind::Secondary, 0.0).clicked() {
            self.open_versions(id);
        }
        if let Some(install) = &entry.installed {
            ui.label(&install.location);
            if self.caps.manage_apps {
                let status = entry.status(self.platform, true);
                self.menu_open(ui, id);
                self.menu_installed(ui, entry, &status, self.caps.reveal_label);
            }
        }
    }

    /// The page below the hero: the story, pictures, features and release facts, in two columns
    /// when the card is wide (release facts under both when there are pictures to make columns)
    /// and stacked when it isn't.
    fn details_body(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, wide: bool, t: &Tokens) {
        ui.set_width(ui.available_width());
        if wide && crate::details_wide::mockup_layout(ui.ctx()) {
            self.wide_overview(ui, entry, details, t);
            ui.add_space(20.0);
            // A plain heading like the others on this layout, not the numbered eyebrow.
            ui.label(widgets::heading(tl!("Features"), 16.0, t.ink));
            feature_boxes(ui, details, entry.app, t);
            if !details.shots.is_empty() {
                self.gallery(ui, details, t, rgb(entry.app.color));
            }
            return;
        }
        let app_color = rgb(entry.app.color);
        if wide && details.shots.is_empty() {
            // No pictures to fill the left side: the story and features share it, and the
            // release facts take the right, so neither side is left empty.
            let gap = theme::COLUMN_GAP;
            let total = ui.available_width();
            let left_w = ((total - gap) * 0.58).floor();
            let right_w = total - gap - left_w;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for p in details.paragraphs() {
                        ui.add(egui::Label::new(RichText::new(tr_ctx(current(), details.id, p)).size(14.5).color(t.ink)).wrap());
                    }
                    ui.add_space(14.0);
                    features(ui, details, entry.app, t);
                });
                ui.vertical(|ui| {
                    ui.set_width(right_w);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    self.release_section(ui, entry, details, t, 2);
                });
            });
        } else if wide {
            let gap = theme::COLUMN_GAP;
            let total = ui.available_width();
            let left_w = ((total - gap) * 0.58).floor();
            let right_w = total - gap - left_w;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    self.gallery(ui, details, t, app_color);
                    ui.add_space(8.0);
                    for p in details.paragraphs() {
                        ui.add(egui::Label::new(RichText::new(tr_ctx(current(), details.id, p)).size(14.5).color(t.ink)).wrap());
                    }
                });
                ui.vertical(|ui| {
                    ui.set_width(right_w);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    features(ui, details, entry.app, t);
                });
            });
            // The release gets the full width under both columns, so neither column
            // is left with an empty tail: its facts sit in one row of four.
            ui.add_space(22.0);
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top() - 11.0, t.hairline());
            self.release_section(ui, entry, details, t, 4);
        } else {
            self.gallery(ui, details, t, app_color);
            ui.add_space(8.0);
            for p in details.paragraphs() {
                ui.add(egui::Label::new(RichText::new(tr_ctx(current(), details.id, p)).size(14.5).color(t.ink)).wrap());
            }
            ui.add_space(14.0);
            features(ui, details, entry.app, t);
            ui.add_space(14.0);
            self.release_section(ui, entry, details, t, 2);
        }
    }

    /// The apps before and after `id` in the order the grid shows them (wrapping round), among
    /// those that have a page.
    fn neighbour_apps(&self, id: &str) -> (Option<String>, Option<String>) {
        let ids: Vec<&str> = self.visible_ids().into_iter().filter(|i| AppDetails::by_id(i).is_some()).collect();
        if self.detail_catalog_navigation || !ids.contains(&id) {
            // The open app keeps its place in the catalog even when a filter now hides it (Hide
            // App while the drawer is open); only the apps offered as neighbours must be searchable.
            let catalog: Vec<&AppEntry> = self.entries.iter().filter(|e| AppDetails::by_id(e.app.id).is_some()).collect();
            let Some(at) = catalog.iter().position(|e| e.app.id == id) else { return (None, None) };
            let n = catalog.len();
            let eligible = catalog.iter().filter(|e| self.searchable(e)).count() + usize::from(!self.searchable(catalog[at]));
            if eligible < 2 {
                return (None, None);
            }
            let step = |forward: bool| {
                (1..n)
                    .map(|k| catalog[if forward { (at + k) % n } else { (at + n - k) % n }])
                    .find(|e| self.searchable(e))
                    .map(|e| e.app.id.to_string())
            };
            return (step(false), step(true));
        }
        let Some(at) = ids.iter().position(|i| *i == id) else { return (None, None) };
        if ids.len() < 2 {
            return (None, None);
        }
        let n = ids.len();
        let around = |i: usize| ids.get(i % n).map(|s| (*s).to_string());
        (around(at + n - 1), around(at + 1))
    }

    /// Esc closes the enlarged picture first, then the drawer; ← and → flip through the pictures.
    /// Nothing happens under a dialog, and the arrows leave a text field alone.
    fn details_keys(&mut self, ctx: &egui::Context, details: &AppDetails, open: bool) {
        if !open || self.dialog.is_some() {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.detail_zoom {
                self.detail_zoom = false;
            } else {
                self.detail = None;
                self.detail_catalog_navigation = false;
            }
        }
        let shots = details.shots.len();
        if shots > 1 && !ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.flip_shot(shots, true);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.flip_shot(shots, false);
            }
        }
    }

    /// Moves to the next (or previous) of `count` pictures, wrapping around.
    fn flip_shot(&mut self, count: usize, forward: bool) {
        if count < 2 {
            return;
        }
        let at = self.detail_shot.min(count - 1);
        self.detail_shot = if forward { (at + 1) % count } else { (at + count - 1) % count };
    }

    /// The page behind the drawer, dimmed (egui can't blur what is under a layer); a click on it closes the drawer.
    fn details_scrim(&mut self, ctx: &egui::Context, area: Rect, k: f32, t: &Tokens) {
        egui::Area::new(Id::unique("details-scrim")).order(Order::Middle).fixed_pos(area.min).constrain(false).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(area.size(), Sense::click());
            ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::scrim(t, k));
            if resp.on_hover_cursor(egui::CursorIcon::Default).clicked() {
                self.detail = None;
                self.detail_catalog_navigation = false;
            }
        });
    }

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
            let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 232.0), Sense::hover());
            ui.painter().rect_filled(area, CornerRadius::ZERO, t.surface);
            let close = Rect::from_min_size(area.right_top() + vec2(-172.0, 16.0), vec2(152.0, 36.0));
            let mut tools = ui.new_child(egui::UiBuilder::new().max_rect(close).layout(egui::Layout::left_to_right(egui::Align::Center)));
            self.hero_top_row(&mut tools, around, t, false);
            let icon = Rect::from_min_size(area.min + vec2(28.0, 52.0), vec2(76.0, 76.0));
            if let Some(image) = crate::icons::app_image(ui.ctx(), entry.app.id, true) {
                image.corner_radius(16).paint_at(ui, icon);
            }
            let identity = Rect::from_min_max(icon.right_top() + vec2(20.0, 0.0), area.right_bottom() - vec2(80.0, 85.0));
            let mut text = ui.new_child(egui::UiBuilder::new().max_rect(identity).layout(egui::Layout::top_down(egui::Align::Min)));
            widgets::wordmark(&mut text, entry.app, 24.0);
            text.label(tr_ctx(current(), entry.app.id, entry.app.tagline));
            text.small(crate::i18n::fmt(tl!("by {name}"), &[("name", entry.app.publisher)]));
            let action = Rect::from_min_size(area.right_bottom() - vec2(340.0, 76.0), vec2(312.0, 36.0));
            if entry.job.is_none() && entry.paused.is_none() {
                // Plain buttons at the right, 10 px apart, with no pin or ⋯ (they are in Manage).
                let action = action.with_min_x(area.left() + 28.0);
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

    /// The close button and the previous / next pair, right-aligned in the hero's top row.
    pub(crate) fn hero_top_row(&mut self, ui: &mut Ui, around: (Option<&str>, Option<&str>), t: &Tokens, folded: bool) {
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
        });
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
        ui.horizontal(|ui| {
            if let Some(icon) = crate::icons::app(app.id) {
                // Decorative: the wordmark beside it carries the app name.
                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(ICON, ICON)));
            }
            ui.add_space(8.0);
            // Beside the buttons when the page is wide: the text keeps what they leave.
            let text_w = if wide { (hero_w - ICON - 16.0 - ACTION_W - 24.0).max(200.0) } else { (hero_w - ICON - 16.0).max(40.0) };
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 5.0;
                ui.horizontal(|ui| {
                    widgets::wordmark(ui, app, theme::PAGE_TITLE);
                    if self.is_nightly_only(entry) {
                        widgets::badge(ui, tl!("Nightly only"), t.accent_ink);
                    }
                });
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
                    ui.allocate_ui_with_layout(vec2(ACTION_W, theme::CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        self.actions_in(ui, entry, status, ACTION_W, crate::views::Place::Details);
                    });
                });
            }
        });
    }

    /// The facts of the latest release in cells, then its notes.
    fn release_section(&self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, t: &Tokens, per_row: usize) {
        widgets::eyebrow(ui, "02", tl!("Latest release"));
        ui.add_space(4.0);
        let Some(r) = entry.release() else {
            let msg = if self.is_nightly_only(entry) { tl!("Available in Developer Builds") } else { tl!("No release published yet") };
            ui.label(RichText::new(msg).color(t.muted));
            return;
        };
        let size = self.platform.and_then(|p| {
            let stems: Vec<&str> = entry.app.stems().collect();
            pick_asset(r, &stems, p, p.default_kinds()).map(|(a, _)| widgets::human_bytes(a.size))
        });
        let version = r.version.as_ref().map_or_else(|| r.tag.clone(), |v| v.to_string());
        let released = r.published_at.map(date_text);
        let facts = [
            (tl!("Version"), Some(version.as_str()), false),
            (tl!("Released"), released.as_deref(), false),
            (tl!("Download"), size.as_deref(), false),
            (tl!("Platforms"), Some(details.platforms), true),
        ]
        .into_iter()
        .filter_map(|(label, value, platforms)| value.filter(|value| !value.trim().is_empty()).map(|value| (label, value, platforms)))
        .collect::<Vec<_>>();
        let per_row = per_row.min(facts.len().max(1));
        for pair in facts.chunks(per_row) {
            let boxes = ui.columns(per_row, |cols| {
                cols.iter_mut()
                    .zip(pair)
                    .map(|(col, (label, value, platforms))| {
                        egui::Frame::new()
                            .inner_margin(theme::BOX_MARGIN)
                            .show(col, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(32.0);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                widgets::hud(ui, label, t.faint);
                                if *platforms {
                                    platform_icons(ui, value, t);
                                } else {
                                    ui.add(egui::Label::new(RichText::new(*value).size(14.0).color(t.ink_strong)).wrap());
                                }
                            })
                            .response
                            .rect
                    })
                    .collect::<Vec<_>>()
            });
            // If a value wraps, extend the other outlines to the same bottom edge.
            let bottom = boxes.iter().map(Rect::bottom).fold(f32::NEG_INFINITY, f32::max);
            for mut rect in boxes {
                rect.max.y = bottom;
                ui.painter().rect_stroke(rect, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
            }
        }
        ui.add_space(4.0);
        widgets::eyebrow(ui, "03", tl!("What's Changed"));
        crate::notes::show_in_details(ui, &r.notes);
    }

    /// The current screenshot, large, below the header; ‹ › flip through them, a click or Esc closes it.
    fn lightbox(&mut self, ctx: &egui::Context, details: &AppDetails, t: &Tokens) {
        let count = details.shots.len();
        let at = self.detail_shot.min(count.saturating_sub(1));
        let Some(shot) = details.shots.get(at) else {
            self.detail_zoom = false;
            return;
        };
        let src = self.picture_source(details.id, shot.key);
        let failed = self.failure(details.id, shot.key);
        let full = crate::sheet::content_rect(ctx);
        egui::Area::new(Id::unique("details-lightbox"))
            .order(Order::Tooltip)
            .fixed_pos(full.min)
            .constrain(false)
            .role(egui::Role::Dialog)
            .accessible_name(format!("{}: {}", tl!("Enlarge picture"), CraftApp::by_id(details.id).map_or("", |app| app.name)))
            .show(ctx, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(full));
                let (rect, backdrop) = ui.allocate_exact_size(full.size(), Sense::click());
                ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::backdrop());
                // As large as the window allows, but no larger than 1400 points: the files are 1200 px wide.
                let room = rect.shrink2(vec2(112.0, 96.0));
                let w = room.width().min(room.height() / SHOT_ASPECT).clamp(1.0, 1400.0);
                let pic = Rect::from_center_size(rect.center(), vec2(w, w * SHOT_ASPECT));
                match src {
                    Some(src) => egui::Image::new(src).paint_at(ui, pic),
                    // Flipped to a picture that hasn't arrived: the same frame, saying so.
                    None => placeholder(ui, pic, Id::unique("lightbox-placeholder"), failed.as_deref(), t, true),
                }
                ui.painter().rect_stroke(pic, CornerRadius::ZERO, Stroke::new(1.0, theme::backdrop_ink(40)), egui::StrokeKind::Outside);
                let caption = if count > 1 { format!("{} · {}/{count}", shot.caption, at + 1) } else { shot.caption.to_string() };
                let ink = theme::backdrop_ink(190);
                let galley = widgets::hud_galley(ui, &caption, ink);
                let caption_at = pos2(rect.center().x - galley.size().x / 2.0, pic.bottom() + 14.0);
                ui.painter().galley(caption_at, galley, ink);

                if count > 1 {
                    let y = pic.center().y - ARROW / 2.0;
                    let prev = Rect::from_min_size(pos2(pic.left() - 16.0 - ARROW, y), vec2(ARROW, ARROW));
                    let next = Rect::from_min_size(pos2(pic.right() + 16.0, y), vec2(ARROW, ARROW));
                    if arrow_button(ui, prev, Id::unique("zoom-prev"), true, tl!("Previous picture (←)"), t) {
                        self.flip_shot(count, false);
                    }
                    if arrow_button(ui, next, Id::unique("zoom-next"), false, tl!("Next picture (→)"), t) {
                        self.flip_shot(count, true);
                    }
                }
                let close =
                    Rect::from_min_size(pos2(rect.right() - 16.0 - theme::CONTROL_H, rect.top() + 16.0), vec2(theme::CONTROL_H, theme::CONTROL_H));
                let mut done = backdrop.clicked();
                ui.scope_builder(egui::UiBuilder::new().max_rect(close), |ui| {
                    done |= widgets::glyph_button(ui, Glyph::Close, tl!("Close (Esc)")).clicked();
                });
                if done {
                    self.detail_zoom = false;
                }
            });
    }

    /// The lead screenshot, its caption, and a row of thumbnails to switch between them. A picture
    /// that hasn't arrived is a frame of the same size saying so, so nothing moves when it does.
    fn gallery(&mut self, ui: &mut Ui, details: &AppDetails, t: &Tokens, app_color: Color32) {
        let Some(&current) = details.shots.get(self.detail_shot).or(details.shots.first()) else { return };
        let w = ui.available_width();
        let (pic, enlarge) = match self.picture_source(details.id, current.key) {
            Some(lead) => {
                let image = ui.add(egui::Image::new(lead).fit_to_exact_size(vec2(w, w * SHOT_ASPECT)).sense(Sense::click()));
                image.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Enlarge picture")));
                let rect = image.rect;
                let enlarge = image.on_hover_cursor(egui::CursorIcon::ZoomIn).on_hover_text(tl!("Click to enlarge"));
                (rect, Some(enlarge))
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(vec2(w, w * SHOT_ASPECT), Sense::hover());
                let failed = self.failure(details.id, current.key);
                placeholder(ui, rect, Id::unique("lead-placeholder"), failed.as_deref(), t, false);
                (rect, None)
            }
        };
        ui.painter().rect_stroke(pic, CornerRadius::ZERO, t.hairline(), egui::StrokeKind::Inside);
        let count = details.shots.len();
        if count < 2 {
            if enlarge.is_some_and(|image| image.clicked()) {
                self.detail_zoom = true;
            }
            widgets::hud(ui, current.caption, t.faint);
            return;
        }
        // Previous and next, over the sides of the picture.
        let y = pic.center().y - ARROW / 2.0;
        let prev = Rect::from_min_size(pos2(pic.left() + 10.0, y), vec2(ARROW, ARROW));
        let next = Rect::from_min_size(pos2(pic.right() - 10.0 - ARROW, y), vec2(ARROW, ARROW));
        let previous = arrow_button(ui, prev, Id::unique("shot-prev"), true, tl!("Previous picture (←)"), t);
        let following = arrow_button(ui, next, Id::unique("shot-next"), false, tl!("Next picture (→)"), t);
        // The arrows overlay the clickable image. Give them precedence even if egui routes
        // a click to the image from the preceding frame (e.g. when its layout just changed).
        // Keyboard and accessibility activation of the image has no pointer position.
        if previous {
            self.flip_shot(count, false);
        } else if following {
            self.flip_shot(count, true);
        } else if let Some(image) = enlarge
            && image.clicked()
        {
            match image.interact_pointer_pos().filter(|_| image.clicked_by(egui::PointerButton::Primary)) {
                Some(pos) if prev.contains(pos) => self.flip_shot(count, false),
                Some(pos) if next.contains(pos) => self.flip_shot(count, true),
                _ => self.detail_zoom = true,
            }
        }
        widgets::hud(ui, &format!("{} · {}/{count}", current.caption, self.detail_shot.min(count - 1) + 1), t.faint);
        let gap = 8.0;
        let thumb_w = ((w - gap * (count as f32 - 1.0)) / count as f32).floor().max(1.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (i, shot) in details.shots.iter().enumerate() {
                let selected = i == self.detail_shot;
                let size = vec2(thumb_w, thumb_w * SHOT_ASPECT);
                let resp = match self.picture_source(details.id, shot.key) {
                    Some(src) => ui.add(egui::Image::new(src).fit_to_exact_size(size).sense(Sense::click())),
                    // Too small for words: a blank frame, still there to pick.
                    None => {
                        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                        ui.painter().rect_filled(rect, CornerRadius::ZERO, t.sunken);
                        resp
                    }
                };
                // The other pictures sit under a veil of the page's own background (a little lighter on hover):
                // they fade toward the page, not toward grey, in both themes.
                if !selected {
                    let veil = if resp.hovered() { 0.25 } else { 0.55 };
                    ui.painter().rect_filled(resp.rect, CornerRadius::ZERO, t.bg.gamma_multiply(veil));
                }
                let stroke = if selected { Stroke::new(2.0, app_color) } else { t.hairline() };
                ui.painter().rect_stroke(resp.rect, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, shot.caption));
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(shot.caption).clicked() {
                    self.detail_shot = i;
                }
            }
        });
    }
}

/// What stands in for a picture that isn't here: a frame of the picture's size saying why. `failed`
/// is the reason the picture couldn't be had; without one it is still on its way.
fn placeholder(ui: &mut Ui, rect: Rect, id: Id, failed: Option<&str>, t: &Tokens, over_backdrop: bool) {
    let text = if failed.is_some() { tl!("Pictures couldn't be loaded. Reopen this page to try again.") } else { tl!("Loading pictures…") };
    ui.painter().rect_filled(rect, CornerRadius::ZERO, if over_backdrop { theme::backdrop_panel() } else { t.sunken });
    let ink = if over_backdrop { theme::backdrop_ink(190) } else { t.faint };
    let galley = ui.painter().layout(text.to_string(), egui::FontId::proportional(13.5), ink, (rect.width() - 32.0).max(1.0));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, ink);
    let resp = ui.interact(rect, id, Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    if let Some(why) = failed {
        resp.on_hover_text(why);
    }
}

/// A square header-style button with a chevron: previous (`left`) or next app. True when clicked.
fn step_button(ui: &mut Ui, left: bool, tip: &str, t: &Tokens) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(theme::CONTROL_H, theme::CONTROL_H), Sense::click());
    let (fill, ink) = if resp.hovered() { (t.invert_bg, t.invert_fg) } else { (Color32::TRANSPARENT, t.muted) };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::ZERO, fill, t.hairline(), egui::StrokeKind::Inside);
    let (c, s) = (rect.center(), if left { -1.0 } else { 1.0 });
    painter.add(egui::Shape::line(
        vec![pos2(c.x - s * 3.0, c.y - 5.5), pos2(c.x + s * 3.0, c.y), pos2(c.x - s * 3.0, c.y + 5.5)],
        Stroke::new(1.75, ink),
    ));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

/// The app's links as a row of buttons each as wide as its label; the ↗ says each opens the
/// browser, like the links on the cards.
fn link_buttons(ui: &mut Ui, app: &CraftApp) {
    let links = [(tl!("Website"), app.website()), (tl!("GitHub"), app.repo_url()), (tl!("Releases"), app.releases_url())];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (label, url) in links {
            if widgets::button(ui, &format!("{label} ↗"), Kind::Secondary, 0.0).on_hover_text(url.as_str()).clicked() {
                widgets::open_external_link(ui.ctx(), &url);
            }
        }
    });
}

/// The numbered feature cells.
fn features(ui: &mut Ui, details: &AppDetails, app: &CraftApp, t: &Tokens) {
    widgets::eyebrow(ui, "01", tl!("Features"));
    ui.add_space(4.0);
    feature_boxes(ui, details, app, t);
}

/// The feature cells, one hairline box each.
fn feature_boxes(ui: &mut Ui, details: &AppDetails, app: &CraftApp, t: &Tokens) {
    for (i, f) in details.features.iter().enumerate() {
        egui::Frame::new().stroke(t.hairline()).inner_margin(theme::BOX_MARGIN).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                widgets::hud(ui, &format!("{:02}", i + 1), t.app_ink(app));
                ui.label(RichText::new(tr_ctx(current(), details.id, f.title)).size(15.0).family(theme::semibold()).color(t.ink_strong));
            });
            ui.add(egui::Label::new(RichText::new(tr_ctx(current(), details.id, f.text)).size(13.5).color(t.muted)).wrap());
        });
    }
}

/// A square button with a chevron, drawn over a picture: opaque enough to read on any image,
/// inverted on hover like the site's outlined buttons. True when clicked.
fn arrow_button(ui: &mut Ui, rect: Rect, id: Id, left: bool, tip: &str, t: &Tokens) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    let (fill, ink) = if resp.hovered() { (t.invert_bg, t.invert_fg) } else { (t.bg.gamma_multiply(0.92), t.ink) };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::ZERO, fill, Stroke::new(1.0, t.line_strong), egui::StrokeKind::Inside);
    let (c, s) = (rect.center(), if left { -1.0 } else { 1.0 });
    let points = vec![pos2(c.x - s * 3.5, c.y - 6.0), pos2(c.x + s * 3.5, c.y), pos2(c.x - s * 3.5, c.y + 6.0)];
    painter.add(egui::Shape::line(points, Stroke::new(1.75, ink)));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}
