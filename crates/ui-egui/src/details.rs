//! An app's details page: a card that pops up in the middle of the window over a dimmed grid, with
//! arrows to the next and previous app and a click anywhere outside it to close. Hand-written copy
//! and screenshots come from `core::details`; the live facts (version, date, download size, release
//! notes) from the app's latest GitHub release.

use crate::controls::Controls as _;
use std::collections::HashMap;
use std::sync::Arc;

use artcraft_launcher_core::CraftApp;

use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::Command;
use egui::{CornerRadius, Id, Margin, Order, Rect, RichText, Sense, Stroke, Ui, emath::easing, pos2, vec2};

use crate::app::LauncherUi;
use crate::i18n::{current, tr_ctx};
use crate::model::AppEntry;
use crate::theme::{self, Tokens};
use crate::views::date_text;
use crate::widgets::{self, Glyph, Kind};

/// Screenshots are 8:5.
pub(crate) const SHOT_ASPECT: f32 = 0.625;
const PAD: f32 = theme::PAD;
/// The room between the header's rule and the tabs.
const TABS_TOP: i8 = 12;
/// The previous / next buttons over a picture.
const ARROW: f32 = 36.0;
const SLIDE_SECS: f32 = 0.22;
const PLATFORM_ICON_SIZE: f32 = 18.0;
/// Keep nearby releases laid out while scrolling with a pointer.
const RELEASE_HISTORY_OVERSCAN_Y: f32 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct ReleaseHistoryLayoutKey {
    width: f32,
    body_size: f32,
    heading_size: f32,
    item_spacing_y: f32,
    interact_size: egui::Vec2,
    button_padding: egui::Vec2,
    indent: f32,
    notes_zoom: f32,
    pixels_per_point: f32,
    text_percent: u16,
    lang: &'static str,
    releases_fingerprint: u64,
}

#[derive(Clone, Default)]
struct ReleaseHistoryHeights {
    key: Option<ReleaseHistoryLayoutKey>,
    heights: Vec<Option<f32>>,
}

fn release_history_fingerprint(shown: &[&artcraft_launcher_core::release::Release]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    shown.len().hash(&mut hasher);
    for release in shown {
        release.tag.hash(&mut hasher);
        release.published_at.hash(&mut hasher);
        release.notes.hash(&mut hasher);
    }
    hasher.finish()
}

fn release_history_layout_key(ui: &Ui, notes_zoom: f32, shown: &[&artcraft_launcher_core::release::Release]) -> ReleaseHistoryLayoutKey {
    ReleaseHistoryLayoutKey {
        width: ui.available_width(),
        body_size: egui::TextStyle::Body.resolve(ui.style()).size,
        heading_size: egui::TextStyle::Heading.resolve(ui.style()).size,
        item_spacing_y: ui.spacing().item_spacing.y,
        interact_size: ui.spacing().interact_size,
        button_padding: ui.spacing().button_padding,
        indent: ui.spacing().indent,
        notes_zoom,
        pixels_per_point: ui.ctx().pixels_per_point(),
        text_percent: ui.ctx().data(|d| d.get_temp::<u16>(Id::unique("launcher-text-size"))).unwrap_or(100),
        lang: current().code(),
        releases_fingerprint: release_history_fingerprint(shown),
    }
}

fn release_history_heights_id(app_id: &str) -> Id {
    Id::unique(("details-release-history-heights", app_id))
}

fn render_release_section(ui: &mut Ui, idx: usize, release: &artcraft_launcher_core::release::Release, width: f32) -> Option<f32> {
    let section = ui.push_id((idx, &release.tag), |ui| {
        ui.set_width(width);
        // Keep the document heading's true position for AccessKit, even far above or below
        // the viewport. Craft captions clamp those bounds to the edge of the scroll area.
        ui.heading(&release.tag);
        if let Some(at) = release.published_at {
            ui.caption(date_text(at));
        }
        let stable = crate::notes::show_scaled(ui, &release.notes, 1.0);
        ui.rule();
        stable
    });
    let height = section.response.rect.height();
    (section.inner && height.is_finite() && height >= 0.0).then_some(height)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailTab {
    #[default]
    Overview,
    /// The app's pictures. Offered only when the app has some.
    Gallery,
    Notes,
    Manage,
}

/// The platforms named in `platforms` (comma separated), each as its icon with its name as the
/// tooltip, or as text when it has no icon. Shared with the Extensions page.
pub(crate) fn platform_icons(ui: &mut Ui, platforms: &str, t: &Tokens) {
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
                    tooltip.show(|ui| ui.caption(name));
                } else {
                    ui.caption(RichText::new(name).size(14.0).color(t.ink_strong));
                }
            }
        });
    });
}

/// A details picture, as the backend has sent it.
pub(crate) enum Picture {
    /// Asked for, not here yet.
    Loading,
    Ready {
        /// Pre-formatted `bytes://screenshots/{app}/{key}.jpg` URI passed to egui and forgotten on eviction.
        uri: String,
        bytes: Arc<[u8]>,
    },
    /// Why it couldn't be had (offline, not published…).
    Failed(String),
}

impl Picture {
    pub(crate) fn from_result(app: &str, key: &str, result: Result<Vec<u8>, String>) -> Self {
        match result {
            // The backend already enforces the pixel budget; re-check here so bytes can never
            // reach egui's image loader (which allocates from the JPEG header) unvalidated.
            Ok(bytes) if artcraft_launcher_core::details::screenshot_within_budget(&bytes) => {
                Self::Ready { uri: format!("bytes://screenshots/{app}/{key}.jpg"), bytes: bytes.into() }
            }
            Ok(_) => Self::Failed("the picture's dimensions are too large".into()),
            Err(why) => Self::Failed(why),
        }
    }
}

/// Cache a single completed Details gallery and preserve partial replies until their batch ends.
///
/// Forgetting egui's loaded images when Details closes or switches apps frees decoded RGBA buffers
/// and GPU textures while keeping the single most-recently-viewed app's compressed bytes so
/// immediately reopening the same page does not re-fetch them.
#[derive(Default)]
pub(crate) struct AppPictures {
    app: Option<String>,
    shots: HashMap<String, Picture>,
    // Both backends coalesce duplicate requests. Keep in-flight bytes until every key has
    // answered so returning to an app mid-fetch can still display the shots already sent.
    pending: HashMap<String, HashMap<String, Picture>>,
}

impl AppPictures {
    /// Forgets every uploaded screenshot in `ctx` while keeping the compressed bytes here.
    pub(crate) fn forget_textures(&self, ctx: &egui::Context) {
        for picture in self.shots.values() {
            if let Picture::Ready { uri, .. } = picture {
                ctx.forget_image(uri);
            }
        }
    }

    /// Evicts any cached screenshots belonging to another app, forgetting their egui images first.
    pub(crate) fn keep_only(&mut self, ctx: &egui::Context, app: Option<&str>) {
        if self.app.as_deref() == app {
            return;
        }
        self.forget_textures(ctx);
        if let Some(previous) = self.app.take()
            && self.shots.values().any(|shot| matches!(shot, Picture::Loading))
        {
            self.pending.insert(previous, std::mem::take(&mut self.shots));
        }
        self.shots = app.and_then(|id| self.pending.remove(id)).unwrap_or_default();
        self.app = app.map(str::to_owned);
    }

    /// Clears every cached screenshot and forgets its egui image.
    pub(crate) fn clear(&mut self, ctx: &egui::Context) {
        self.keep_only(ctx, None);
    }

    /// Stores an arriving screenshot if it still belongs to the active/retained app.
    pub(crate) fn receive(&mut self, app: &str, key: String, result: Result<Vec<u8>, String>) {
        let active = self.app.as_deref() == Some(app);
        let shots = if active {
            &mut self.shots
        } else if let Some(shots) = self.pending.get_mut(app) {
            shots
        } else {
            return;
        };
        // Retrying a failed picture fetches every key. Keep already loaded pictures and
        // their URI ownership even if a repeat download fails.
        if let Some(slot @ Picture::Loading) = shots.get_mut(&key) {
            *slot = Picture::from_result(app, &key, result);
        }
        if !active && !shots.values().any(|shot| matches!(shot, Picture::Loading)) {
            self.pending.remove(app);
        }
    }

    fn get(&self, app: &str, key: &str) -> Option<&Picture> {
        (self.app.as_deref() == Some(app)).then(|| self.shots.get(key)).flatten()
    }

    /// Evicts any other app, marks missing or failed shots of `details` as loading, and returns
    /// whether the backend needs to fetch them.
    fn prepare(&mut self, ctx: &egui::Context, details: &AppDetails) -> bool {
        if details.shots.is_empty() {
            self.clear(ctx);
            return false;
        }
        self.keep_only(ctx, Some(details.id));
        if self.shots.values().any(|shot| matches!(shot, Picture::Loading)) {
            return false;
        }
        let mut missing = false;
        for shot in details.shots {
            if !matches!(self.shots.get(shot.key), Some(Picture::Ready { .. } | Picture::Loading)) {
                self.shots.insert(shot.key.to_string(), Picture::Loading);
                missing = true;
            }
        }
        missing
    }
}

impl LauncherUi {
    /// Asks the backend for the pictures of `app`'s page that we don't have, evicting any previous
    /// app's screenshots first. Pictures that failed earlier are asked for again: opening the page
    /// is the "try again".
    fn request_pictures(&mut self, ctx: &egui::Context, app: &str) {
        let Some(details) = AppDetails::by_id(app) else {
            self.pictures.clear(ctx);
            return;
        };
        if self.pictures.prepare(ctx, details) {
            self.act_command(Command::FetchScreenshots { app: details.id.to_string() });
        }
    }

    /// Why the picture couldn't be had, if that is what happened to it.
    pub(crate) fn failure(&self, app: &str, key: &str) -> Option<&str> {
        match self.pictures.get(app, key) {
            Some(Picture::Failed(why)) => Some(why.as_str()),
            _ => None,
        }
    }

    /// The picture to draw, once it has arrived.
    pub(crate) fn picture_source(&self, app: &str, key: &str) -> Option<egui::ImageSource<'static>> {
        match self.pictures.get(app, key) {
            Some(Picture::Ready { uri, bytes }) => {
                Some(egui::ImageSource::Bytes { uri: uri.clone().into(), bytes: egui::load::Bytes::Shared(bytes.clone()) })
            }
            _ => None,
        }
    }

    /// Draws the drawer for `self.detail`, sliding in and out. Call it every frame, after the
    /// main panels, so it covers them.
    pub(crate) fn details_drawer(&mut self, ctx: &egui::Context) {
        self.revert_left_preview();
        if let Some(id) = &self.detail
            && self.detail_shown.as_ref() != Some(id)
        {
            self.detail_shown = Some(id.clone());
            self.detail_shot = 0;
            self.detail_tab = DetailTab::Overview;
            self.detail_zoom = false;
            let app = id.clone();
            self.request_pictures(ctx, &app);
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
            self.pictures.clear(ctx);
            return;
        };
        if k <= 0.0 && !open {
            self.detail_shown = None;
            self.pictures.forget_textures(ctx);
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
        // One size on every tab, so the card never changes shape under the pointer: large enough
        // for the pictures, short of filling the window.
        let width = (area.width() - 32.0).clamp(320.0, 1120.0).min(area.width());
        let height = (area.height() - 16.0).clamp(1.0, 800.0);
        let panel = Rect::from_center_size(area.center() + vec2(0.0, (1.0 - k) * 24.0), vec2(width, height));
        self.details_scrim(ctx, area, k, &t);
        self.details_page(ctx, details, &id, panel, k, &t);
        if self.detail_zoom && open {
            self.lightbox(ctx, details, &t);
        }
    }

    /// The card: the panel's chrome and the scrollable page inside it, at `panel`.
    fn details_page(&mut self, ctx: &egui::Context, details: &AppDetails, id: &str, panel: Rect, k: f32, t: &Tokens) {
        let Some(entry) = self.entry_arc(id) else { return };
        let wide = panel.width() >= theme::PAGE_COLUMNS_FROM;
        // Wide mockup layout discards previous/next arrows (`hero_top_row`, `wide_compact_bar`),
        // so skip computing neighbours there.
        let (previous, next) = if crate::details_wide::mockup_layout(ctx) { (None, None) } else { self.neighbour_apps(id) };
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
                            // Less room above the tabs than at the sides: the header's rule is right above.
                            egui::Frame::new().inner_margin(Margin { top: TABS_TOP, ..Margin::same(PAD as i8) }).show(ui, |ui| {
                                use DetailTab::*;
                                // The pictures have a tab of their own beside Overview, so the Overview
                                // reads without scrolling past them. An app with none has no such tab.
                                let has_pictures = !details.shots.is_empty();
                                if self.detail_tab == Gallery && !has_pictures {
                                    self.detail_tab = Overview;
                                }
                                let mut tabs = vec![(Overview, tl!("Overview"), 104.0)];
                                if has_pictures {
                                    tabs.push((Gallery, tl!("Gallery"), 93.0));
                                }
                                tabs.extend([(Notes, tl!("Release notes"), 133.0), (Manage, tl!("Manage"), 93.0)]);
                                let sizes: Vec<_> = tabs.iter().map(|&(_, _, width)| vec2(width, 34.0)).collect();
                                let tabs: Vec<_> =
                                    tabs.into_iter().map(|(tab, label, _)| (tab, widgets::Cell { label, tip: label, count: None })).collect();
                                ui.horizontal_wrapped(|ui| {
                                    if crate::details_wide::mockup_layout(ui.ctx()) {
                                        // The mockup marks the chosen tab by its lighter fill alone.
                                        widgets::cells_filled(ui, &mut self.detail_tab, &tabs, &sizes);
                                    } else {
                                        widgets::cells(ui, &mut self.detail_tab, &tabs);
                                    }
                                });
                                ui.add_space(16.0);
                                match self.detail_tab {
                                    Overview => self.details_body(ui, &entry, details, wide, t),
                                    Gallery => self.gallery(ui, details, t),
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
                ui.caption(error);
                return;
            }
            _ => entry.release().map(std::slice::from_ref).unwrap_or_default(),
        };
        // An app whose nightlies install separately (the Nightly page) lists only its own
        // releases here, as its version dropdown does: the published list holds both.
        let separate = entry.app.has_separate_nightly_channel();
        let shown: Vec<_> = releases.iter().filter(|r| !(separate && artcraft_launcher_core::release::separate_channel_nightly(r))).collect();
        if shown.is_empty() {
            ui.caption(tl!("No release published yet"));
            return;
        }
        let available_width = ui.available_width().max(0.0);
        let layout_key = release_history_layout_key(ui, self.notes_zoom, &shown);
        let cache_id = release_history_heights_id(id);
        let mut heights = ui.ctx().data_mut(|d| {
            let state = d.get_temp_mut_or_default::<ReleaseHistoryHeights>(cache_id);
            if state.key != Some(layout_key) || state.heights.len() != shown.len() {
                state.key = Some(layout_key);
                state.heights.clear();
                state.heights.resize(shown.len(), None);
            }
            std::mem::take(&mut state.heights)
        });
        // Keep every link and fold in the accessibility tree and in egui's focus order
        // during keyboard navigation, including the first Tab from an unfocused window.
        let can_skip = ui.ctx().with_accesskit_parents(|_| ()).is_none()
            && ui.memory(|memory| memory.focused().is_none())
            && !ui.input(|input| input.raw.events.iter().any(|e| matches!(e, egui::Event::Key { .. })));
        let clip = ui.clip_rect();
        let visible_min = clip.min.y - RELEASE_HISTORY_OVERSCAN_Y;
        let visible_max = clip.max.y + RELEASE_HISTORY_OVERSCAN_Y;
        for (idx, release) in shown.iter().enumerate() {
            let y_min = ui.cursor().top();
            if can_skip
                && let Some(height) = heights.get(idx).copied().flatten()
                && (y_min + height < visible_min || y_min > visible_max)
            {
                ui.allocate_space(vec2(available_width, height));
                continue;
            }
            // A fold click or animation clears the old height until the new one settles.
            heights[idx] = render_release_section(ui, idx, release, available_width);
        }
        ui.ctx().data_mut(|d| {
            let state = d.get_temp_mut_or_default::<ReleaseHistoryHeights>(cache_id);
            if state.key == Some(layout_key) {
                state.heights = heights;
            }
        });
    }

    /// The Overview tab: the story, features and release facts, in two columns when the card is
    /// wide and stacked when it isn't. The pictures are on the Gallery tab.
    fn details_body(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, wide: bool, t: &Tokens) {
        ui.set_width(ui.available_width());
        if wide && crate::details_wide::mockup_layout(ui.ctx()) {
            self.wide_overview(ui, entry, details, t);
            ui.add_space(20.0);
            // A plain heading like the others on this layout, not the numbered eyebrow.
            ui.caption(widgets::heading(tl!("Features"), 16.0, t.ink));
            feature_boxes(ui, details, entry.app, t);
            return;
        }
        if wide {
            // The story and features share the left, and the release facts take the right, so
            // neither side is left empty.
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
                        ui.add(crate::controls::Caption::new(RichText::new(tr_ctx(current(), details.id, p)).size(14.5).color(t.ink)).wrap());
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
        } else {
            for p in details.paragraphs() {
                ui.add(crate::controls::Caption::new(RichText::new(tr_ctx(current(), details.id, p)).size(14.5).color(t.ink)).wrap());
            }
            ui.add_space(14.0);
            features(ui, details, entry.app, t);
            ui.add_space(14.0);
            self.release_section(ui, entry, details, t, 2);
        }
    }

    /// The apps before and after `id` in the order the grid shows them (wrapping round), among
    /// those that have a page.
    fn neighbour_apps(&mut self, id: &str) -> (Option<String>, Option<String>) {
        if !self.detail_catalog_navigation {
            let ids: Vec<&str> = self.cached_visible_ids().iter().copied().filter(|i| AppDetails::by_id(i).is_some()).collect();
            if let Some(at) = ids.iter().position(|i| *i == id) {
                if ids.len() < 2 {
                    return (None, None);
                }
                let n = ids.len();
                let around = |i: usize| ids.get(i % n).map(|s| (*s).to_string());
                return (around(at + n - 1), around(at + 1));
            }
        }
        // The open app keeps its place in the catalog even when a filter now hides it (Hide
        // App while the drawer is open); only the apps offered as neighbours must be searchable.
        let catalog: Vec<&AppEntry> = self.entries.iter().map(std::sync::Arc::as_ref).filter(|e| AppDetails::by_id(e.app.id).is_some()).collect();
        let Some(at) = catalog.iter().position(|e| e.app.id == id) else { return (None, None) };
        let n = catalog.len();
        let eligible = catalog.iter().filter(|e| self.searchable(e)).count() + usize::from(!self.searchable(catalog[at]));
        if eligible < 2 {
            return (None, None);
        }
        let step = |forward: bool| {
            (1..n).map(|k| catalog[if forward { (at + k) % n } else { (at + n - k) % n }]).find(|e| self.searchable(e)).map(|e| e.app.id.to_string())
        };
        (step(false), step(true))
    }

    /// Esc closes the enlarged picture first, then the drawer; ← and → flip through the pictures.
    /// Nothing happens under a dialog, and the arrows leave a text field alone.
    fn details_keys(&mut self, ctx: &egui::Context, details: &AppDetails, open: bool) {
        if !open || self.dialog.is_some() {
            return;
        }
        if !self.popup_open_before && !egui::Popup::is_any_open(ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.detail_zoom {
                self.close_lightbox(ctx);
            } else {
                self.detail = None;
                self.detail_catalog_navigation = false;
            }
        }
        let shots = details.shots.len();
        // The arrows flip pictures only while one is enlarged; the Gallery tab shows them all.
        if self.detail_zoom && shots > 1 && !ctx.text_edit_focused() {
            // The arrows are the pictures' here, so they don't also move the focus off the
            // enlarged picture's buttons.
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.set_focus_lock_filter(id, ARROWS_FLIP));
            }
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

    /// The facts of the latest release in cells, then its notes.
    fn release_section(&self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, t: &Tokens, per_row: usize) {
        widgets::eyebrow(ui, "02", tl!("Latest release"));
        ui.add_space(4.0);
        let Some(r) = entry.release() else {
            let msg = if self.is_nightly_only(entry) { tl!("Available in Developer Builds") } else { tl!("No release published yet") };
            ui.caption(RichText::new(msg).color(t.muted));
            return;
        };
        let size = self
            .backend
            .download_size(entry.app.id)
            .map(|(_, bytes)| bytes)
            .or_else(|| {
                self.platform.and_then(|p| {
                    let stems: Vec<&str> = entry.app.stems().collect();
                    pick_asset(r, &stems, p, p.default_kinds()).map(|(a, _)| a.size)
                })
            })
            .and_then(widgets::known_bytes);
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
            // A last row with fewer facts shares the width among those it has, so no row ends in a hole.
            let boxes = ui.columns(pair.len(), |cols| {
                cols.iter_mut()
                    .zip(pair)
                    .map(|(col, (label, value, platforms))| {
                        egui::Frame::new()
                            .inner_margin(crate::density::box_margin(col))
                            .show(col, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height(32.0);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                widgets::hud(ui, label, t.faint);
                                if *platforms {
                                    platform_icons(ui, value, t);
                                } else {
                                    ui.add(crate::controls::Caption::new(RichText::new(*value).size(14.0).color(t.ink_strong)).wrap());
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
        let full = crate::sheet::content_rect(ctx);
        egui::Area::new(Id::unique("details-lightbox"))
            .order(Order::Tooltip)
            .fixed_pos(full.min)
            .constrain(false)
            .role(egui::Role::Dialog)
            .accessible_name(format!("{}: {}", tl!("Enlarge picture"), CraftApp::by_id(details.id).map_or("", |app| app.name)))
            .show(ctx, |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(full));
                // Pointer only: the Close button is the keyboard's way out, so Tab skips the backdrop.
                let (rect, backdrop) = ui.allocate_exact_size(full.size(), Sense::CLICK);
                ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::backdrop());
                // As large as the window allows, but no larger than 1400 points: the files are 1200 px wide.
                let room = rect.shrink2(vec2(112.0, 96.0));
                let w = room.width().min(room.height() / SHOT_ASPECT).clamp(1.0, 1400.0);
                let pic = Rect::from_center_size(rect.center(), vec2(w, w * SHOT_ASPECT));
                match self.picture_source(details.id, shot.key) {
                    Some(src) => egui::Image::new(src).paint_at(ui, pic),
                    // Flipped to a picture that hasn't arrived: the same frame, saying so.
                    None => placeholder(ui, pic, Id::unique("lightbox-placeholder"), self.failure(details.id, shot.key), t, true),
                }
                ui.painter().rect_stroke(pic, CornerRadius::ZERO, Stroke::new(1.0, theme::backdrop_ink(40)), egui::StrokeKind::Outside);
                let text = tr_ctx(current(), details.id, shot.caption);
                let caption = if count > 1 { format!("{text} · {}/{count}", at + 1) } else { text.to_owned() };
                let ink = theme::backdrop_ink(190);
                let galley = widgets::hud_galley(ui, &caption, ink);
                let caption_at = pos2(rect.center().x - galley.size().x / 2.0, pic.bottom() + 14.0);
                // The caption is drawn, so it is named here: it is the only place that says which
                // picture is showing, now that the Gallery behind shows them all at once.
                let named = ui.interact(Rect::from_min_size(caption_at, galley.size()), Id::unique("lightbox-caption"), Sense::hover());
                named.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &caption));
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
                let close = Rect::from_min_size(
                    pos2(rect.right() - 16.0 - crate::density::control_h(ui), rect.top() + 16.0),
                    vec2(crate::density::control_h(ui), crate::density::control_h(ui)),
                );
                let mut done = backdrop.clicked();
                ui.scope_builder(egui::UiBuilder::new().max_rect(close), |ui| {
                    let close = widgets::glyph_button(ui, Glyph::Close, tl!("Close (Esc)"));
                    // Opened, the picture takes the keyboard focus, like a dialog.
                    if std::mem::take(&mut self.detail_zoom_focus) {
                        ui.memory_mut(|m| m.request_focus_with_filter(close.id, ARROWS_FLIP));
                    }
                    done |= close.clicked();
                });
                if done {
                    self.close_lightbox(ctx);
                }
            });
    }

    /// Closes the enlarged picture and gives the focus back to the gallery tile that opened it.
    fn close_lightbox(&mut self, ctx: &egui::Context) {
        self.detail_zoom = false;
        self.detail_zoom_focus = false;
        if let Some(from) = self.detail_zoom_from.take() {
            ctx.memory_mut(|m| m.request_focus(from));
        }
    }
}

/// What stands in for a picture that isn't here: a frame of the picture's size saying why. `failed`
/// is the reason the picture couldn't be had; without one it is still on its way.
pub(crate) fn placeholder(ui: &mut Ui, rect: Rect, id: Id, failed: Option<&str>, t: &Tokens, over_backdrop: bool) {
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
        egui::Frame::new().stroke(t.hairline()).inner_margin(crate::density::box_margin(ui)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                widgets::hud(ui, &format!("{:02}", i + 1), t.app_ink(app));
                ui.caption(RichText::new(tr_ctx(current(), details.id, f.title)).size(15.0).family(theme::semibold()).color(t.ink_strong));
            });
            ui.add(crate::controls::Caption::new(RichText::new(tr_ctx(current(), details.id, f.text)).size(13.5).color(t.muted)).wrap());
        });
    }
}

/// While a picture is enlarged, ← and → flip through the pictures instead of moving the focus.
const ARROWS_FLIP: egui::EventFilter = egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: false, escape: false };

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
    widgets::paint_focus(ui, &resp, t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
    use artcraft_launcher_core::release::Release;
    use artcraft_launcher_core::version;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::app::Host;
    use crate::settings::Settings;

    struct NoHost;
    impl Host for NoHost {}

    struct IdleBackend;
    impl Backend for IdleBackend {
        fn send(&mut self, _command: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            1_760_000_000
        }
    }

    fn make_release(index: usize, extra_bullets: bool) -> Release {
        let tag = format!("v0.{index}.0");
        let mut notes = format!(
            "## What's Changed\n\
* Improve **rendering** for release `{index}` with [details](https://example.org/r/{index}) by @dev in https://github.com/storytold/photocraft/pull/{index}\n\
* Second change with enough prose to wrap across narrower widths cleanly for release {index}\n"
        );
        if extra_bullets {
            for b in 3..=10 {
                notes.push_str(&format!("* Additional bullet {b} in release {index}\n"));
            }
        }
        Release {
            tag: tag.clone(),
            version: version::parse(&tag),
            published_at: Some(1_750_000_000 + index as i64 * 86_400),
            notes,
            ..Default::default()
        }
    }

    fn release_history_harness(count: usize) -> egui_kittest::Harness<'static, Option<LauncherUi>> {
        let releases: Vec<Release> = (1..=count).rev().map(|i| make_release(i, i == count)).collect();
        let mut harness =
            egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1200.0, 800.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    let launcher = state.get_or_insert_with(|| {
                        let settings = Settings { language: "en".into(), notify: false, ..Settings::default() };
                        let mut launcher = LauncherUi::new(ui.ctx(), Box::new(IdleBackend), settings);
                        launcher.reduce_motion = true;
                        launcher.version_lists.insert("photocraft".into(), Ok(releases.clone()));
                        launcher.detail = Some("photocraft".into());
                        launcher.detail_shown = Some("photocraft".into());
                        launcher.detail_tab = DetailTab::Notes;
                        launcher
                    });
                    launcher.ui(ui, &mut NoHost);
                },
                None,
            );
        harness.run_steps(6);
        harness
    }

    #[test]
    fn pointer_scroll_skips_distant_releases_until_an_equal_length_edit_changes_layout() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        let mut launcher = LauncherUi::new(&ctx, Box::new(IdleBackend), Settings::default());
        let entry = launcher.entry_arc("photocraft").expect("PhotoCraft");
        let mut releases: Vec<_> = (1..=20).map(|index| make_release(index, false)).collect();
        releases[19].notes = "a ".repeat(512);
        let draw = |launcher: &mut LauncherUi, scroll_y: f32| {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 240.0))), ..Default::default() };
            ctx.run_ui(input, |ui| {
                ui.set_clip_rect(ui.clip_rect().translate(vec2(0.0, scroll_y)));
                launcher.detail_release_history(ui, &entry);
            })
            .drop_without_applying_deltas();
            crate::notes::take_cached_notes(&ctx)
        };
        launcher.version_lists.insert("photocraft".into(), Ok(releases.clone()));
        let first = draw(&mut launcher, 0.0);
        let next = draw(&mut launcher, 0.0);
        assert!(!next.is_empty() && next.len() < first.len());
        assert!(!next.iter().any(|text| **text == releases[19].notes));
        let cache = release_history_heights_id("photocraft");
        let state = ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache)).expect("measurements");
        let offset = state.heights[..19].iter().flatten().sum::<f32>() + 19.0 * state.key.expect("layout").item_spacing_y;
        let bottom = draw(&mut launcher, offset);
        assert!(!bottom.iter().any(|text| **text == releases[0].notes));
        assert!(bottom.iter().any(|text| **text == releases[19].notes));

        releases[19].notes.replace_range(100..200, &"a\n".repeat(50));
        launcher.version_lists.insert("photocraft".into(), Ok(releases.clone()));
        let changed = draw(&mut launcher, 0.0);
        assert!(changed.iter().any(|text| **text == releases[19].notes));
    }

    #[test]
    fn accessible_release_history_handles_scroll_width_and_zoom() {
        let count = 40;
        let mut h = release_history_harness(count);
        let cache_id = release_history_heights_id("photocraft");

        // AccessKit must retain even the off-screen headings and links.
        let initial = h.ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).expect("release heights cached");
        assert_eq!(initial.heights.len(), count);
        assert!(initial.heights.iter().all(Option::is_some), "every release height should be measured");
        assert!(h.query_by_label("v0.40.0").is_some(), "top release must render");
        // The dialog is an accessibility group without bounds. Its egui area owns the frame.
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "App details: PhotoCraft");
        let panel = h.ctx.memory(|memory| memory.area_rect(Id::unique("details-drawer"))).expect("details drawer");
        assert!(dialog.get_by_label("v0.1.0").rect().top() > panel.bottom());
        assert!(dialog.get_by_label("#1").rect().top() > panel.bottom());
        h.check_accessibility();

        // Expanding "Show N more changes" on a visible release keeps its stable ID and updates its
        // cached section height immediately.
        let before_expand = initial.heights[0].expect("top release height");
        h.get_by_label("Show 4 more changes").click();
        h.run_steps(16);
        assert!(h.query_by_label_contains("Additional bullet 10 in release 40").is_some(), "expanded bullets must render");
        let after_expand =
            h.ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).and_then(|s| s.heights[0]).expect("expanded height recorded");
        assert!(after_expand > before_expand + 20.0, "expanding folded notes must grow the cached height: {before_expand} -> {after_expand}");

        // Scrolling down brings the bottom release into view while retaining the first heading in the tree.
        h.hover_at(panel.center());
        for _ in 0..35 {
            h.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: vec2(0.0, -400.0),
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Unknown,
            });
            h.step();
        }
        h.run_steps(4);
        assert!(h.query_by_label("v0.1.0").is_some(), "bottom release must render after scrolling down");
        assert!(h.get_by_label("v0.40.0").rect().bottom() < panel.top());
        assert!(h.get_by_label("v0.1.0").rect().intersects(panel));
        h.check_accessibility();

        // Changing available width invalidates the layout key and re-measures every release cleanly.
        let key_before_resize = h.ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).and_then(|s| s.key).expect("key before resize");
        h.set_size(vec2(720.0, 800.0));
        h.run_steps(4);
        let after_resize = h.ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).expect("state after resize");
        assert_ne!(after_resize.key, Some(key_before_resize), "narrowing the drawer must invalidate cached layout key");
        assert!(after_resize.heights.iter().all(Option::is_some), "all releases re-measure after width change");
        assert!(h.query_by_label("v0.1.0").is_some(), "visible release stays rendered after width change");

        // Changing notes_zoom also invalidates the cached layout key cleanly.
        let key_before_zoom = after_resize.key;
        h.state_mut().as_mut().expect("launcher state").notes_zoom = 1.25;
        h.run_steps(4);
        let after_zoom = h.ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).expect("state after zoom");
        assert_ne!(after_zoom.key, key_before_zoom, "changing notes_zoom must invalidate cached layout key");
        assert!(after_zoom.heights.iter().all(Option::is_some), "all releases re-measure after zoom change");
        assert!(h.query_by_label("v0.1.0").is_some(), "visible release stays rendered after zoom change");

        let ctx = h.ctx.clone();
        let launcher = h.state_mut().as_mut().expect("launcher state");
        launcher.settings.text_scale_pct = Some(125);
        launcher.apply_text_scale(&ctx);
        h.run_steps(4);
        let after_scale = ctx.data(|d| d.get_temp::<ReleaseHistoryHeights>(cache_id)).expect("text scale change");
        assert_ne!(after_scale.key, after_zoom.key, "the font adjustments must invalidate the measured heights");
    }

    /// Handwritten test JPEG header within the screenshot pixel budget (2×2 SOF0).
    fn valid_jpeg() -> Vec<u8> {
        vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x11, 0x08, // SOF0, len 17, 8-bit
            0x00, 0x02, // height = 2
            0x00, 0x02, // width = 2
            0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x00, 0x03, 0x11, 0x00, // components
            0xFF, 0xD9, // EOI
        ]
    }

    #[test]
    fn returning_to_an_inflight_gallery_reuses_completed_shots_and_releases_finished_batches() {
        let ctx = egui::Context::default();
        let photo = AppDetails::by_id("photocraft").unwrap();
        let lead = photo.shots[0].key;
        assert!(photo.shots.len() > 1);
        let mut pictures = AppPictures::default();
        assert!(pictures.prepare(&ctx, photo));
        pictures.receive(photo.id, lead.into(), Ok(valid_jpeg()));
        pictures.clear(&ctx);
        assert!(!pictures.prepare(&ctx, photo));
        assert!(matches!(pictures.get(photo.id, lead), Some(Picture::Ready { .. })));
        for shot in &photo.shots[1..] {
            pictures.receive(photo.id, shot.key.into(), Err("offline".into()));
        }
        assert!(pictures.prepare(&ctx, photo));
        pictures.receive(photo.id, lead.into(), Err("offline".into()));
        assert!(matches!(pictures.get(photo.id, lead), Some(Picture::Ready { .. })));
        pictures.clear(&ctx);
        for shot in &photo.shots[1..] {
            pictures.receive(photo.id, shot.key.into(), Ok(valid_jpeg()));
        }
        assert!(pictures.pending.is_empty());
        assert!(pictures.prepare(&ctx, photo));
    }

    #[test]
    fn switching_apps_evicts_previous_screenshots_and_forgets_their_uris() {
        let ctx = egui::Context::default();
        let photo = AppDetails::by_id("photocraft").unwrap();
        let vector = AppDetails::by_id("vectorcraft").unwrap();
        let empty = AppDetails { id: "empty", shots: &[], ..*photo };
        let photo_key = photo.shots[0].key;
        let vector_key = vector.shots[0].key;

        let mut pictures = AppPictures::default();
        assert!(pictures.prepare(&ctx, photo));
        pictures.receive(photo.id, photo_key.into(), Ok(valid_jpeg()));

        let Picture::Ready { uri: photo_uri, bytes } = pictures.get(photo.id, photo_key).unwrap() else {
            panic!("expected photo screenshot to be ready");
        };
        let photo_uri = photo_uri.clone();
        assert_eq!(photo_uri, format!("bytes://screenshots/{}/{photo_key}.jpg", photo.id));
        ctx.include_bytes(photo_uri.clone(), egui::load::Bytes::Shared(bytes.clone()));
        assert!(ctx.try_load_bytes(&photo_uri).is_ok(), "bytes should be registered before eviction");

        // Closing forgets egui's cached image/texture while keeping compressed bytes for quick reopen.
        pictures.forget_textures(&ctx);
        assert!(ctx.try_load_bytes(&photo_uri).is_err(), "closing must forget the screenshot URI in egui");
        assert!(pictures.get(photo.id, photo_key).is_some(), "reopening the same app reuses compressed bytes");

        // Re-registering as if reopened, then switching to another app evicts the first app completely.
        ctx.include_bytes(photo_uri.clone(), egui::load::Bytes::Shared(valid_jpeg().into()));
        assert!(ctx.try_load_bytes(&photo_uri).is_ok());
        assert!(pictures.prepare(&ctx, vector));
        assert!(ctx.try_load_bytes(&photo_uri).is_err(), "switching apps must forget previous app URIs in egui");
        assert!(pictures.get(photo.id, photo_key).is_none(), "previous app entries must be evicted");

        // Late arrivals for an evicted app must be ignored so memory stays bounded.
        pictures.receive(photo.id, photo_key.into(), Ok(valid_jpeg()));
        assert!(pictures.get(photo.id, photo_key).is_none());

        // Switching to an app with no screenshots evicts the previous app cleanly without requesting any.
        pictures.receive(vector.id, vector_key.into(), Ok(valid_jpeg()));
        assert!(pictures.get(vector.id, vector_key).is_some());
        assert!(!pictures.prepare(&ctx, &empty));
        assert!(pictures.get(vector.id, vector_key).is_none());
    }
}
