//! The header, toolbar, footer, the grid of cards and the table, laid out like the apps page on
//! getartcraft.com: hairline cells, mono labels and square controls.

use artcraft_launcher_core::catalog::AppKind;
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::{Command, InstallFailure, JobPhase};
use artcraft_launcher_core::status::AppStatus;
use artcraft_launcher_core::{PackageKind, time};
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui, vec2};

use crate::app::{Dialog, LauncherUi, Page, TitleBar};
use crate::i18n::{current, fmt, t, tn, tr_ctx};
use crate::model::{self, AppEntry};
use crate::settings::{Filter, SortKey, ViewMode};
use crate::theme::{self, Tokens, rgb, tint};
use crate::widgets::{self, Kind};

/// Prefix, word boundary, substring, then ordered subsequence. The query is normalized once by the caller.
pub(crate) fn search_rank(name: &str, query: &str) -> Option<u8> {
    let name = name.to_lowercase();
    if name.starts_with(query) {
        return Some(4);
    }
    if name.split_whitespace().any(|word| word.starts_with(query)) {
        return Some(3);
    }
    if name.contains(query) {
        return Some(2);
    }
    let mut chars = name.chars();
    query.chars().all(|ch| chars.by_ref().any(|candidate| candidate == ch)).then_some(1)
}

/// Translate a relative timestamp ("just now", "5 min ago", …) into the current language.
fn ago_text(secs: i64, now: i64) -> String {
    match time::ago_kind(secs, now) {
        time::TimeAgo::JustNow => t("just now").to_string(),
        time::TimeAgo::Minutes(n) => tn(n, "{n} min ago", "{n} min ago"),
        time::TimeAgo::Hours(n) => tn(n, "{n} h ago", "{n} h ago"),
        time::TimeAgo::Yesterday => t("yesterday").to_string(),
        time::TimeAgo::Days(n) => tn(n, "{n} day ago", "{n} days ago"),
        time::TimeAgo::Date(secs) => date_text(secs),
    }
}

/// `long`, or the first of `shorter` whose button fits `width` (the last one if none does): a
/// wider button would push the `⋯` menu beside it out of the row (#956). The table's version
/// column and the card's top strip show the version, so the shorter labels can leave it out.
fn fitted<'a>(ui: &Ui, long: &'a str, shorter: &[&'a str], width: f32) -> &'a str {
    std::iter::once(long)
        .chain(shorter.iter().copied())
        .find(|label| widgets::button_width(ui, label, 0.0) <= width)
        .or_else(|| shorter.last().copied())
        .unwrap_or(long)
}

/// The shorter labels of a retry's main button: `longer` (longest first), then a plain Retry, so
/// the button says Retry, as the card does, however little room it has.
fn retry_shorter(longer: &[&'static str]) -> Vec<&'static str> {
    longer.iter().copied().chain([tl!("Retry")]).collect()
}

/// Translate an absolute date ("Oct 8, 2026" → "8 окт. 2026") into the current language, on this
/// computer's calendar (`local_time`). Every date the launcher shows is written by this.
pub(crate) fn date_text(secs: i64) -> String {
    let (y, m, d) = crate::local_time::civil(secs);
    let month = tr_ctx(current(), "month", time::month_short_en(m));
    fmt(tl!("{month} {day}, {year}"), &[("month", month), ("day", &d.to_string()), ("year", &y.to_string())])
}

/// What the main button of an app does.
enum Primary {
    Install,
    /// The download is already here and only the install step is left, or the last try was
    /// stopped by a cause the card names. Carries the button's label, shorter ones for when it
    /// doesn't fit, and whether the download is kept.
    Retry(String, Vec<&'static str>, bool),
    Update(String),
    /// A pinned release only installs after the backend has checked that exact tag. `retry` is set
    /// when the last try was stopped by a cause the card names, and the button then says Retry.
    SelectedVersion {
        tag: String,
        checked: bool,
        retry: bool,
    },
    Open,
    Download(String),
    Unavailable(&'static str),
}

/// Where an app's actions are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// A grid card, at a fixed height.
    Card,
    /// A table row, which grows to stack an update's split where it can't sit side by side.
    Row,
    /// The details page, which shows the website and repository links as buttons of its own.
    Details,
}

impl Place {
    /// Whether the `⋯` menu holds the website, repository and releases links.
    fn links_in_menu(self) -> bool {
        self != Self::Details
    }

    /// Whether a pinned app can be reordered among siblings (grid card or table row; not the details drawer).
    fn allows_reorder(self) -> bool {
        self != Self::Details
    }
}

/// What an update's install half says: its full label, shorter ones for less room, and a tooltip.
struct UpdateLabels {
    label: String,
    shorter: Vec<&'static str>,
    tip: Option<&'static str>,
}

impl UpdateLabels {
    /// The labels when `primary` installs an update or retries one; `None` otherwise.
    fn of(primary: Primary) -> Option<Self> {
        match primary {
            Primary::Retry(label, shorter, kept) => {
                Some(Self { label, shorter, tip: kept.then_some(tl!("The download is still here. It's checked again, then installed.")) })
            }
            Primary::Update(v) => Some(Self { label: fmt(tl!("Update to {v}"), &[("v", &v)]), shorter: vec![tl!("Update")], tip: None }),
            _ => None,
        }
    }
}

/// The Open half beside a waiting update: its label, naming the installed version, and what it
/// does in full (its tooltip and accessible name). `None` unless an installed copy waits for an
/// update.
fn open_labels(entry: &AppEntry, status: &AppStatus) -> Option<(String, String)> {
    let (installed, latest) = (*status == AppStatus::UpdateAvailable).then(|| entry.installed_label().zip(entry.latest_label())).flatten()?;
    let open = fmt(tl!("Open {version}"), &[("version", &installed)]);
    let about = fmt(tl!("Open {installed} without updating. {latest} stays available."), &[("installed", &installed), ("latest", &latest)]);
    Some((open, about))
}

/// How Open (`open`, then plain "Open") and an update (`update`) share `main_w` in `place`: side
/// by side, stacked in a table row, or `None` for the update alone.
fn update_split<'a>(ui: &Ui, place: Place, main_w: f32, open: &'a str, update: &'a UpdateLabels) -> Option<widgets::Split<'a>> {
    let rights: Vec<&str> = std::iter::once(update.label.as_str()).chain(update.shorter.iter().copied()).collect();
    if place == Place::Card && wide_header(ui.ctx()) {
        let half = (main_w - 12.0) * 0.5;
        if let Some(&right) = rights.iter().find(|label| widgets::button_width(ui, label, 0.0) <= half)
            && widgets::button_width(ui, tl!("Open"), 0.0) <= half
        {
            return Some(widgets::Split::Side(widgets::SplitFit { left: tl!("Open"), right, left_w: half, right_w: half, gap: 12.0 }));
        }
    }
    widgets::split_layout(ui, main_w, &[open, tl!("Open")], &rights, place == Place::Row)
}

/// Why a newer release noted beside an installed copy isn't offered as an update: `newer` from
/// [`LauncherUi::out_of_reach`].
fn out_of_reach_tip(newer: Option<String>) -> Option<String> {
    Some(fmt(tl!("{latest} is out, but ArtCraft Launcher can't install it over this copy."), &[("latest", &newer?)]))
}

/// The width of the main button: what's left of `width` beside the square `⋯` menu.
fn main_width(ui: &Ui, width: f32) -> f32 {
    (width - theme::CONTROL_H - ui.spacing().item_spacing.x).max(120.0)
}

/// The width of a table row's actions, after a pinned row's grip.
const TABLE_ACTIONS_W: f32 = 204.0;
/// The height of a table row.
const TABLE_ROW_H: f32 = 54.0;

/// Height of the header bar (the site's nav).
pub(crate) const HEADER_H: f32 = 48.0;
pub(crate) fn wide_header(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() >= 1200.0
}

pub(crate) fn header_height(ctx: &egui::Context) -> f32 {
    if wide_header(ctx) { 62.0 } else { HEADER_H }
}

/// Height of the footer bar.
pub(crate) const FOOTER_H: f32 = 34.0;

pub(crate) const CARD_MIN_W: f32 = 320.0;
/// The app column's name and tagline sizes, to centre them on the icon.
const TITLE_SIZE: f32 = 16.0;
const TAGLINE_SIZE: f32 = 12.0;
/// Room macOS's traffic lights take at the left of the header.
const TRAFFIC_LIGHTS_W: f32 = 72.0;

impl LauncherUi {
    /// The header bar; with a custom or macOS title bar it is also the window's title bar.
    pub(crate) fn header(&mut self, ui: &mut Ui, bar: TitleBar) {
        let t = Tokens::get(ui.ctx());
        let h = header_height(ui.ctx());
        let wide = wide_header(ui.ctx());
        let channel_width = self.channel_navigation_width(ui);
        let logo_h = if wide { 16.5 } else { 14.0 };
        let logo = vec2(logo_h * crate::icons::ARTCRAFT_LOGO_ASPECT, logo_h);
        // The Settings gear and the announcements bell are each one h-wide cell.
        let right_inset = if bar == TitleBar::Custom {
            0.0
        } else {
            let width = ui.available_width();
            (width - crate::catalog_layout::CatalogLayout::new(width, self.settings.icon_size).rail) / 2.0
        };
        let reserved = right_inset
            + h
            + h
            + channel_width.unwrap_or(0.0)
            + theme::PAD
            + if bar == TitleBar::Custom { widgets::window_buttons_width() } else { 0.0 }
            + if bar == TitleBar::MacOs { TRAFFIC_LIGHTS_W } else { 0.0 };
        let compact_brand = channel_width.is_some() && logo.x + 40.0 + reserved > ui.available_width();
        if bar != TitleBar::Native {
            widgets::title_bar_drag(ui);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if bar == TitleBar::MacOs {
                ui.add_space(TRAFFIC_LIGHTS_W);
            }
            // The ArtCraft wordmark exactly as supplied, in its own cell.
            let (cell, _) = ui.allocate_exact_size(
                vec2(
                    if compact_brand {
                        h
                    } else if wide {
                        258.0
                    } else {
                        logo.x + 40.0
                    },
                    h,
                ),
                Sense::hover(),
            );
            if compact_brand {
                egui::Image::new(crate::icons::artcraft_mark())
                    .alt_text(tl!("ArtCraft"))
                    .paint_at(ui, Rect::from_center_size(cell.center(), vec2(28.0, 28.0)));
            } else {
                egui::Image::new(crate::icons::artcraft_logo(t.dark)).alt_text(tl!("ArtCraft")).paint_at(
                    ui,
                    Rect::from_center_size(if wide { egui::pos2(cell.left() + 40.0 + logo.x / 2.0, cell.center().y) } else { cell.center() }, logo),
                );
            }
            if wide {
                let home = ui.interact(cell, ui.scope_id().with("brand-home"), Sense::click());
                home.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("ArtCraft")));
                if home.has_focus() {
                    ui.painter().rect_stroke(cell.shrink(2.0), 0.0, Stroke::new(1.0, t.focus), egui::StrokeKind::Inside);
                }
                if home.clicked() {
                    self.set_page(Page::Apps);
                    self.nightly.active = false;
                    self.detail = None;
                    self.dialog = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(right_inset);
                if bar == TitleBar::Custom {
                    widgets::window_buttons(ui, h);
                    if wide {
                        ui.add_space(16.0);
                    }
                }
                let utility = if wide { 40.0 } else { h };
                if widgets::nav_icon(ui, crate::icons::settings(), tl!("Settings"), utility, false).clicked() {
                    self.dialog = Some(Dialog::Settings);
                }
                self.bell(ui, utility);
                if let Some(width) = channel_width.filter(|_| !wide) {
                    ui.add_space(theme::PAD / 2.0);
                    ui.allocate_ui_with_layout(vec2(width, h), egui::Layout::left_to_right(egui::Align::Center), |ui| self.channel_navigation(ui));
                    ui.add_space(theme::PAD / 2.0);
                }
                // The controls reserve their actual widths before the secondary text gets space.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if wide {
                        self.header_pages(ui, channel_width.is_some());
                        let gap = ((ui.available_width() - 480.0) * 0.5).max(12.0);
                        ui.add_space(gap);
                        self.apps_search(ui, (ui.available_width() - gap).clamp(0.0, 480.0));
                    } else if ui.available_width() >= 17.0 + widgets::hud_galley(ui, tl!("Craft App Suite"), t.muted).size().x {
                        widgets::rule(ui, h);
                        ui.add_space(16.0);
                        widgets::hud(ui, tl!("Craft App Suite"), t.muted);
                    }
                });
            });
        });
    }

    pub(crate) fn toolbar(&mut self, ui: &mut Ui) {
        if self.settings.filter == Filter::Hidden && self.settings.hidden.is_empty() {
            self.settings.filter = Filter::All;
        }
        let t = Tokens::get(ui.ctx());
        if self.dialog.is_none()
            && let Some(r) = self.launcher_update.clone()
        {
            self.launcher_update_banner(ui, &t, &r);
            ui.add_space(14.0);
        }
        let updates = self.entries.iter().filter(|entry| self.toolbar_update_candidate(entry)).count();
        let compact = self.toolbar_row(ui, &t, updates);
        if compact {
            self.toolbar_compact_row(ui, &t, updates);
        }
        if !wide_header(ui.ctx()) && self.page == Page::Apps && !self.settings.hide_community_apps {
            ui.add_space(8.0);
            ui.horizontal(|ui| self.origin_tabs(ui));
        }
    }

    fn origin_tabs(&mut self, ui: &mut Ui) {
        if !self.settings.hide_community_apps {
            let options = [(None, tl!("All apps")), (Some(AppKind::Official), tl!("ArtCraft")), (Some(AppKind::Community), tl!("Community"))];
            let cells = options.map(|(kind, label)| (kind, widgets::Cell { label, tip: label, count: None }));
            if wide_header(ui.ctx()) {
                widgets::cells_with_focus(ui, &mut self.origin_filter, &cells, 0.0, false, &[vec2(96.0, 36.0), vec2(80.0, 36.0), vec2(136.0, 36.0)]);
            } else {
                widgets::cells(ui, &mut self.origin_filter, &cells);
            }
        }
    }

    /// A banner over the toolbar when a newer ArtCraft Launcher release is known: either the
    /// update-in-place controls, or a plain link when this build can't update itself.
    fn launcher_update_banner(&mut self, ui: &mut Ui, t: &Tokens, r: &artcraft_launcher_core::Release) {
        egui::Frame::new()
            .fill(tint(t.accent, if t.dark { 0.10 } else { 0.07 }))
            .stroke(Stroke::new(1.0, tint(t.accent, 0.6)))
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::tag(ui, tl!("Update"), t.accent, Color32::WHITE);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(fmt(tl!("ArtCraft Launcher {version} is available."), &[("version", &r.version_label())]))
                            .family(theme::medium())
                            .color(t.ink_strong),
                    );
                    self.banner_actions(ui, t, r);
                });
            });
    }

    /// The banner's right side: the download's progress and cancel while it runs, otherwise the
    /// update (or download) buttons plus the release link.
    fn banner_actions(&mut self, ui: &mut Ui, t: &Tokens, r: &artcraft_launcher_core::Release) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(phase) = self.launcher_job {
                let (fraction, caption) = match phase {
                    JobPhase::Downloading { done, total } if total > 0 => (
                        Some(done as f32 / total as f32),
                        fmt(tl!("Downloading {done} of {total}"), &[("done", &widgets::human_bytes(done)), ("total", &widgets::human_bytes(total))]),
                    ),
                    JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. } => (None, tl!("Downloading…").to_string()),
                    JobPhase::Verifying => (None, tl!("Verifying…").to_string()),
                    JobPhase::Queued => (None, tl!("Waiting for another download…").to_string()),
                    JobPhase::Waiting => (None, tl!("Waiting for other installs…").to_string()),
                    JobPhase::Installing | JobPhase::Removing => (None, tl!("Installing, then restarting…").to_string()),
                };
                // Another app's install can hang on a password prompt: the wait can be called off.
                if phase == JobPhase::Waiting
                    && widgets::glyph_button(ui, widgets::Glyph::Close, tl!("Cancel update"))
                        .on_hover_text(tl!("Stop waiting; the update can be started again later"))
                        .clicked()
                {
                    self.act_command(Command::Cancel { app: artcraft_launcher_core::catalog::LAUNCHER_ID.to_string() });
                }
                widgets::progress(ui, fraction, &caption, t.accent, 220.0);
                return;
            }
            if widgets::glyph_button(ui, widgets::Glyph::Close, tl!("Dismiss")).clicked() {
                self.launcher_update = None;
            }
            if self.caps.self_update {
                if widgets::button(ui, tl!("Update and restart"), Kind::Primary, 0.0)
                    .on_hover_text(tl!("Downloads the new version, replaces this one and opens it again"))
                    .clicked()
                {
                    self.act_command(Command::UpdateLauncher);
                }
            } else {
                let url =
                    self.platform.and_then(|p| launcher_download(r, p, crate::settings::is_flatpak_sandbox())).unwrap_or_else(|| r.html_url.clone());
                if widgets::button(ui, tl!("Download"), Kind::Primary, 0.0).clicked() {
                    widgets::open_external_link(ui.ctx(), &url);
                }
            }
            ui.add_space(8.0);
            widgets::hud_link(ui, tl!("What's new"), &r.html_url);
        });
    }

    /// The toolbar's main row: the refresh button, the hidden-apps toggle, the view switch, the
    /// search field, and the sort picker / update-all button while there is room. Returns
    /// whether the window is narrow enough that a second row follows.
    fn toolbar_row(&mut self, ui: &mut Ui, t: &Tokens, updates: usize) -> bool {
        let mut compact = false;
        ui.horizontal(|ui| {
            let wide = wide_header(ui.ctx());
            if !wide {
                self.page_toggle(ui);
            }
            // The rest of the row works on the apps; the Fonts page has its own search.
            if self.page != Page::Apps {
                return;
            }
            if wide {
                self.origin_tabs(ui);
            } else {
                self.refresh_button(ui);
            }
            // Hiding an app is only undone from here, so the way back to the hidden ones stays
            // while there are any: a toggle, lit while the hidden apps are what the page shows.
            if !self.settings.hidden.is_empty() {
                let showing = self.settings.filter == Filter::Hidden;
                let label = format!("{} {}", tl!("Hidden Apps"), self.settings.hidden.len());
                if widgets::button(ui, &label, if showing { Kind::Primary } else { Kind::Secondary }, 0.0)
                    .on_hover_text(tl!("Apps you hid"))
                    .clicked()
                {
                    self.settings.filter = if showing { Filter::All } else { Filter::Hidden };
                }
            }
            compact = ui.available_width() < theme::TOOLBAR_COMPACT_BELOW;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Right to left: the view switch at the far right, then the search.
                if wide {
                    self.view_menu(ui);
                    ui.add_space((12.0 - ui.spacing().item_spacing.x).max(0.0));
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        self.refresh_button(ui);
                        if self.caps.manage_apps && updates > 0 {
                            self.update_all_button(ui, updates);
                        }
                    });
                } else {
                    crate::bar::view_toggle(ui, &mut self.settings.view, [tl!("Show apps as cards"), tl!("Show apps as a table")]);
                    ui.add_space(4.0);
                    self.apps_search(ui, 200.0);
                }
                if !wide && self.settings.view == ViewMode::Grid && !compact {
                    self.sort_picker(ui);
                    // The caption only where it fits beside the filters (longer in some languages).
                    let sort = tl!("Sort");
                    if widgets::hud_galley(ui, sort, t.faint).size().x + ui.spacing().item_spacing.x <= ui.available_width() {
                        widgets::hud(ui, sort, t.faint);
                    }
                }
                if !wide && !compact && self.caps.manage_apps && updates > 0 {
                    self.update_all_button(ui, updates);
                }
            });
        });
        compact
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        use crate::settings::IconSize;
        let size = vec2(36.0, 36.0);
        let t = Tokens::get(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        ui.painter().rect(rect, CornerRadius::ZERO, if response.hovered() { t.hover } else { t.control }, t.hairline(), egui::StrokeKind::Inside);
        let name = if self.settings.view == ViewMode::Table {
            "list"
        } else {
            match self.settings.icon_size {
                IconSize::Small => "grid-3x3",
                IconSize::Medium => "layout-grid",
                IconSize::Large => "square",
            }
        };
        if let Some(icon) = crate::icons::glyph(name) {
            egui::Image::new(icon).tint(t.ink).paint_at(ui, Rect::from_center_size(rect.center(), vec2(17.0, 17.0)));
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("View")));
        egui::Popup::menu(&response).show(|ui| {
            for (density, label) in [(IconSize::Small, tl!("Small")), (IconSize::Medium, tl!("Medium")), (IconSize::Large, tl!("Large"))] {
                if ui.selectable_label(self.settings.view == ViewMode::Grid && self.settings.icon_size == density, label).clicked() {
                    self.settings.icon_size = density;
                    self.settings.view = ViewMode::Grid;
                    ui.close();
                }
            }
            if ui.selectable_label(self.settings.view == ViewMode::Table, tl!("Table")).clicked() {
                self.settings.view = ViewMode::Table;
                ui.close();
            }
        });
    }

    fn apps_search(&mut self, ui: &mut Ui, width: f32) {
        let field_id = ui.make_persistent_id("apps-search");
        let can_search = self.detail.is_none() && self.dialog.is_none() && !self.nightly.consent_open && !self.bell_open;
        if can_search && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            ui.memory_mut(|m| m.request_focus(field_id));
            self.search_open = true;
        }
        // Read before the field is drawn: a single-line field gives up its focus on the Enter it handles.
        let field_had_focus = ui.memory(|m| m.has_focus(field_id));
        let global = wide_header(ui.ctx());
        let margin = if global { egui::Margin { left: 32, right: 54, top: 0, bottom: 0 } } else { egui::Margin::symmetric(10, 0) };
        let field = ui
            .add(
                egui::TextEdit::singleline(&mut self.search)
                    .id(field_id)
                    .hint_text(if global { tl!("Search apps, fonts, extensions") } else { tl!("Search apps") })
                    .desired_width(width)
                    .min_size(vec2(0.0, if global { 38.0 } else { theme::CONTROL_H }))
                    .align(egui::Align2::LEFT_CENTER)
                    .margin(margin),
            )
            .accessible_name(tl!("Search apps"));
        if global {
            let t = Tokens::get(ui.ctx());
            if let Some(icon) = crate::icons::glyph("search") {
                egui::Image::new(icon)
                    .tint(t.muted)
                    .paint_at(ui, egui::Rect::from_center_size(egui::pos2(field.rect.left() + 16.0, field.rect.center().y), vec2(14.0, 14.0)));
            }
            let shortcut = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K));
            ui.painter().text(
                field.rect.right_center() - vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                shortcut,
                egui::FontId::new(11.0, theme::medium()),
                t.muted,
            );
        }
        if global && (field.changed() || field.clicked()) {
            self.search_open = true;
        }
        if !can_search {
            self.search_open = false;
        }
        if !self.search_open || self.search.trim().is_empty() {
            return;
        }
        let query = self.search.trim().to_lowercase();
        let matches = self.search_app_matches(&query);
        #[derive(Clone)]
        enum Hit {
            App(&'static str),
            #[cfg(not(target_arch = "wasm32"))]
            Font(String),
            Extension(String),
        }
        let mut groups = vec![(
            tl!("Apps"),
            matches
                .into_iter()
                .take(4)
                .filter_map(|id| {
                    let entry = self.entry(id)?;
                    let description = tr_ctx(current(), id, entry.app.tagline).to_string();
                    Some((entry.app.name.to_owned(), description, Hit::App(id)))
                })
                .collect::<Vec<_>>(),
        )];
        if global {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let fonts = self.fonts.search(&query);
                groups.push((tl!("Fonts"), fonts.into_iter().map(|(name, description)| (name.clone(), description, Hit::Font(name))).collect()));
            }
            if !cfg!(target_arch = "wasm32") {
                self.extensions.load(ui.ctx(), self.backend.as_ref());
            }
            groups.push((
                tl!("Extensions"),
                self.extensions.search(&query).into_iter().map(|(name, description)| (name.clone(), description, Hit::Extension(name))).collect(),
            ));
        }
        let mut open = self.search_open;
        let hits: Vec<_> = groups.iter().flat_map(|(_, items)| items.iter()).collect();
        if field.changed() {
            self.search_index = 0;
        }
        self.search_index = self.search_index.min(hits.len().saturating_sub(1));
        // Enter opens the selected hit only from the search field; a focused hit row opens through
        // its own click, and a control outside the search keeps its own Enter.
        let mut selected = if field_had_focus && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            hits.get(self.search_index).map(|hit| hit.2.clone())
        } else {
            None
        };
        let mut ordinal = 0;
        egui::Popup::from_response(&field)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_START)
            .width(field.rect.width())
            .gap(4.0)
            .frame(egui::Frame::new().fill(Tokens::get(ui.ctx()).surface).stroke(Tokens::get(ui.ctx()).hairline()).inner_margin(8))
            .accessible_name(tl!("Search apps"))
            .show(|ui| {
                ui.set_min_width((field.rect.width() - 16.0).max(80.0));
                if global {
                    ui.label(fmt(tl!("Close matches for “{query}”"), &[("query", self.search.trim())]));
                    ui.separator();
                }
                if hits.is_empty() {
                    ui.label(tl!("No apps match"));
                }
                let mut rows = Vec::with_capacity(hits.len());
                for (label, items) in &groups {
                    if items.is_empty() {
                        continue;
                    }
                    if global {
                        ui.small(*label);
                    }
                    for (name, description, hit) in items {
                        let t = Tokens::get(ui.ctx());
                        let active = ordinal == self.search_index;
                        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), if global { 52.0 } else { 34.0 }), Sense::click());
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, name));
                        if active || r.hovered() {
                            ui.painter().rect_filled(rect, 0.0, if t.dark { t.action_menu } else { t.hover });
                            ui.painter().rect_filled(rect.with_max_x(rect.left() + 3.0), 0.0, t.accent);
                        }
                        let mut text_rect = rect.shrink2(vec2(14.0, 4.0));
                        if let Hit::App(id) = hit
                            && let Some(image) = crate::icons::app_image(ui.ctx(), id, true)
                        {
                            let icon = Rect::from_center_size(text_rect.left_center() + vec2(16.0, 0.0), vec2(32.0, 32.0));
                            image.corner_radius(7).paint_at(ui, icon);
                            text_rect.min.x += 42.0;
                        }
                        if global && active && text_rect.width() >= 220.0 {
                            let hint = format!("{} ↵", tl!("Open"));
                            let badge = ui.painter().layout_no_wrap(hint, egui::FontId::proportional(12.0), t.muted);
                            let x = text_rect.right() - badge.size().x;
                            ui.painter().galley(egui::pos2(x, rect.center().y - badge.size().y / 2.0), badge, t.muted);
                            text_rect.max.x = x - 12.0;
                        }
                        let mut text = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(egui::Layout::top_down(egui::Align::Min)));
                        text.spacing_mut().interact_size.y = 0.0;
                        text.spacing_mut().item_spacing.y = 1.0;
                        text.add(egui::Label::new(RichText::new(name).family(theme::semibold())).selectable(false).truncate());
                        if global && !description.is_empty() {
                            text.add(egui::Label::new(RichText::new(description).small().color(t.muted)).selectable(false).truncate());
                        }
                        if r.clicked() {
                            selected = Some(hit.clone());
                        }
                        rows.push(r);
                        ordinal += 1;
                    }
                }
                let focused_hit = rows.iter().position(|r| r.has_focus());
                if let Some(ordinal) = focused_hit {
                    // Tab moved the focus to this hit: the arrow keys continue from it.
                    self.search_index = ordinal;
                    self.search_focused = true;
                }
                // The selected hit takes the keyboard focus only on the frame an arrow key moves the
                // selection, so Tab can move the focus on afterward.
                let mut focus_hit = false;
                // Each arrow key press applies in the order it was pressed, with the same modifier rule
                // as `consume_key`. `enter_index` is the hit an Enter in this frame opens: the selection
                // after only the arrow keys pressed before that Enter.
                let (enter_index, moved) = ui.input(|i| {
                    let mut index = self.search_index;
                    let mut focused = self.search_focused;
                    let mut enter_index = None;
                    let mut moved = None;
                    for e in &i.events {
                        let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { continue };
                        match key {
                            egui::Key::Enter if enter_index.is_none() => enter_index = Some(index),
                            egui::Key::ArrowDown | egui::Key::ArrowUp if modifiers.matches_logically(egui::Modifiers::NONE) => {
                                index = if *key == egui::Key::ArrowUp {
                                    index.saturating_sub(1)
                                } else if focused {
                                    index.saturating_add(1).min(hits.len().saturating_sub(1))
                                } else {
                                    0
                                };
                                focused = true;
                                moved = Some(index);
                            }
                            _ => {}
                        }
                    }
                    (enter_index, moved)
                });
                if (field_had_focus || field.has_focus() || focused_hit.is_some())
                    && let Some(index) = moved
                {
                    ui.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                    });
                    self.search_index = index;
                    self.search_focused = true;
                    focus_hit = true;
                }
                // An Enter after an arrow key in the same frame opens the hit the arrow key selected,
                // not the one the rows above were drawn with.
                if focus_hit
                    && selected.is_some()
                    && let Some(index) = enter_index
                {
                    selected = hits.get(index).map(|hit| hit.2.clone());
                }
                if focus_hit && let Some(row) = rows.get(self.search_index) {
                    // egui read the arrow key as a focus move before it was consumed above.
                    ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    row.request_focus();
                    // The rows above were drawn with the old selection.
                    ui.ctx().request_repaint();
                }
                if global {
                    ui.separator();
                    ui.small(tl!("↑ ↓ Move   Enter Open   Esc Close"));
                }
            });
        self.search_open = open && selected.is_none();
        if !self.search_open {
            self.search_focused = false;
            self.search_index = 0;
        }
        if selected.is_some() {
            self.nightly.active = false;
        }
        match selected {
            Some(Hit::App(id)) => {
                self.set_page(Page::Apps);
                self.detail_catalog_navigation = !self.visible_ids().contains(&id);
                // An app outside the page's filters would leave the query hiding every card.
                if self.detail_catalog_navigation {
                    self.search.clear();
                }
                self.detail = Some(id.to_owned());
            }
            #[cfg(not(target_arch = "wasm32"))]
            Some(Hit::Font(name)) => {
                self.set_page(Page::Fonts);
                self.fonts.grid.query = name;
                self.fonts.grid.full_library = false;
            }
            Some(Hit::Extension(name)) => {
                self.set_page(Page::Extensions);
                self.extensions.installed_only = false;
                self.extensions.filter = name;
            }
            None => {}
        }
    }

    /// The toolbar's second row on narrow windows: the sort picker, then update-all.
    fn toolbar_compact_row(&mut self, ui: &mut Ui, t: &Tokens, updates: usize) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if self.settings.view == ViewMode::Grid {
                // "Sort" before the picker, as in the full-width row.
                widgets::hud(ui, tl!("Sort"), t.faint);
                self.sort_picker(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.caps.manage_apps && updates > 0 {
                    self.update_all_button(ui, updates);
                }
            });
        });
    }

    fn header_pages(&mut self, ui: &mut Ui, nightly_visible: bool) {
        let mut choices: Vec<_> = pages().into_iter().map(|(page, cell)| (Some(page), cell)).collect();
        if nightly_visible {
            choices.insert(1, (None, widgets::Cell { label: tl!("Nightly"), tip: tl!("Developer Builds"), count: None }));
        }
        let mut active = (!self.nightly.active).then_some(self.page);
        let widths = if nightly_visible { &[78.0, 85.0, 76.0, 110.0][..] } else { &[106.0, 89.0, 154.0][..] };
        let sizes: Vec<_> = widths.iter().map(|width| vec2(*width, 38.0)).collect();
        if widgets::cells_with_focus(ui, &mut active, &choices, 0.0, std::mem::take(&mut self.nightly.focus_tab), &sizes) {
            self.dialog = None;
            self.detail = None;
            self.detail_catalog_navigation = false;
            self.nightly.active = active.is_none();
            if let Some(page) = active {
                self.set_page(page);
            }
        }
    }

    /// The toggle between the launcher's pages, left out where there is only one (the web build).
    fn page_toggle(&mut self, ui: &mut Ui) {
        let pages = pages();
        if pages.len() > 1 {
            let mut page = self.page;
            if widgets::cells(ui, &mut page, &pages) {
                self.set_page(page);
            }
        }
    }

    /// The toolbar's check button. It queues a forced check through the UI action boundary and is
    /// disabled while `self.checking`; the backend receives the check only when this pass flushes.
    fn refresh_button(&mut self, ui: &mut Ui) {
        if crate::bar::refresh_button(ui, tl!("Check for updates"), self.checking).clicked() {
            self.check_now_from_ui();
        }
    }

    /// The grid's sort combo box. It writes the chosen key and direction directly (not through the
    /// action queue) and carries an accessible "Sort" name.
    fn sort_picker(&mut self, ui: &mut Ui) {
        let wide = wide_header(ui.ctx());
        let order = grid_sort_label(grid_sort_now(&self.settings));
        let caption = if wide { fmt(tl!("Sort available: {order}"), &[("order", order)]) } else { order.to_owned() };
        ui.scope(|ui| {
            if wide {
                let t = Tokens::get(ui.ctx());
                let inactive = &mut ui.visuals_mut().widgets.inactive;
                inactive.weak_bg_fill = t.sunken;
                inactive.bg_fill = t.sunken;
                ui.spacing_mut().interact_size.y = 32.0;
            }
            egui::ComboBox::from_id_salt("sort")
                .selected_text(RichText::new(caption).size(13.0))
                .width(if wide { 280.0 } else { 190.0 })
                .show_ui(ui, |ui| {
                    let current = grid_sort_now(&self.settings);
                    for choice in GRID_SORTS {
                        if ui.selectable_label(current == choice, grid_sort_label(choice)).clicked() {
                            self.settings.sort = choice.0;
                            self.settings.sort_descending = choice.1;
                        }
                    }
                })
                .response
                .accessible_name(tl!("Sort"));
        });
    }

    fn toolbar_update_candidate(&self, entry: &AppEntry) -> bool {
        self.in_filter(entry, Filter::Updates)
            && entry.job.is_none()
            && (self.settings.hide_community_apps || self.origin_filter.is_none_or(|kind| entry.app.kind == kind))
            && !(self.settings.hide_community_apps && entry.app.kind == AppKind::Community)
    }

    /// Update every eligible app; used in the compact and full-width toolbars. With batched
    /// updates on, one command installs them together: behind one permission prompt where the
    /// platform asks for one, instead of one prompt per app.
    fn update_all_button(&mut self, ui: &mut Ui, updates: usize) {
        let label = if updates == 1 { tl!("Update 1 app").to_string() } else { fmt(tl!("Update all ({count})"), &[("count", &updates.to_string())]) };
        let response = if wide_header(ui.ctx()) {
            // The button shows "Update all", so its accessible name starts with that caption.
            let name = fmt(tl!("Update all ({count})"), &[("count", &updates.to_string())]);
            widgets::sized_button(ui, tl!("Update all"), &name, Kind::Primary, vec2(104.0, 36.0))
        } else {
            widgets::button(ui, &label, Kind::Primary, 0.0)
        };
        if response.on_hover_text(label).clicked() {
            let ids: Vec<String> = self.entries.iter().filter(|e| self.toolbar_update_candidate(e)).map(|e| e.app.id.to_string()).collect();
            if self.settings.updates_batched() {
                self.act_command(Command::InstallAll { apps: ids });
            } else {
                for id in ids {
                    self.act_command(Command::Install { app: id });
                }
            }
        }
    }

    pub(crate) fn footer(&mut self, ui: &mut Ui) -> Option<egui::Response> {
        use artcraft_launcher_core::catalog::{GITHUB_URL, SOCIAL, WEBSITE_URL};
        // Every link is an icon, reading Website, GitHub, Discord, then the social accounts.
        let named =
            |name: &'static str, label: &str, url: &'static str| widgets::IconLink { name, label: label.to_string(), tip: label.to_string(), url };
        let mut links = vec![
            named("Website", tl!("Website"), WEBSITE_URL),
            named("GitHub", tl!("GitHub"), GITHUB_URL),
            widgets::IconLink {
                name: "Discord",
                label: tl!("Discord").to_string(),
                tip: tl!("Join the ArtCraft community on Discord").to_string(),
                url: self.discord_url,
            },
        ];
        links.extend(SOCIAL.iter().map(|(name, url)| widgets::IconLink {
            name,
            label: (*name).to_string(),
            tip: fmt(tl!("ArtCraft on {name}"), &[("name", name)]),
            url,
        }));
        let icon = 13.0;
        let spacing = ui.spacing().item_spacing.x;
        if self.nightly.active {
            return ui
                .horizontal(|ui| {
                    // Reserve the icons' full target widths, but give the left control first focus order.
                    let details_w = (ui.available_width() - widgets::icon_links_width(links.len(), icon) - spacing).max(0.0);
                    let trigger = ui
                        .allocate_ui_with_layout(vec2(details_w, ui.available_height()), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.set_min_width(details_w);
                            let trigger = self.nightly_check_details_trigger(ui);
                            self.nightly_check_summary(ui);
                            trigger
                        })
                        .inner;
                    widgets::icon_links(ui, icon, &links);
                    trigger
                })
                .inner;
        }
        let t = Tokens::get(ui.ctx());
        let now = self.backend.now();
        let status = if self.checking {
            tl!("Checking for updates…").to_string()
        } else if let Some(at) = self.settings.last_check {
            let ago = ago_text(at, now);
            match self.sources_label() {
                Some(using) => fmt(tl!("Checked {ago} · using {sources}"), &[("ago", &ago), ("sources", &using)]),
                None => fmt(tl!("Checked {ago}"), &[("ago", &ago)]),
            }
        } else {
            tl!("Not checked yet").to_string()
        };
        // The full notice, and a short one for a narrow window.
        // Saved answers stand in until then, whether GitHub refused or the launcher's own budget
        // held the request back (#713).
        let notice = self.rate_limited_until.filter(|u| *u > now).map(|until| {
            let (hour, minute) = crate::local_time::clock(until);
            let time = format!("{hour:02}:{minute:02}");
            let full = fmt(tl!("Next GitHub check at {time}"), &[("time", &time)]);
            let short = fmt(tl!("Next check at {time}"), &[("time", &time)]);
            (format!("· {full}"), format!("· {short}"))
        });
        // The icons on the right keep their size; the status on the left gets what is left and
        // is cut short with "…", never drawn under them.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::icon_links(ui, icon, &links);
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // While GitHub is rate limited, saying so matters more than when we last checked.
                let avail = ui.available_width();
                let text = |s: &str| RichText::new(s).size(12.0).color(t.warn);
                let width = |ui: &Ui, s: &str| {
                    egui::WidgetText::from(text(s)).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x
                        + spacing
                };
                // The short notice once the full one would leave the status under a third.
                let notice = notice.map(|(full, short)| {
                    let w = width(ui, &full);
                    if w <= avail * 0.7 { (full, None, w) } else { (short.clone(), Some(full), width(ui, &short)) }
                });
                let notice_w = notice.as_ref().map_or(0.0, |(_, _, w)| *w);
                widgets::hud_elided(ui, &status, t.faint, (avail - notice_w).max(avail * 0.3));
                if let Some((shown, full, _)) = notice {
                    let resp = ui.add(egui::Label::new(text(&shown)).truncate());
                    if let Some(full) = full {
                        resp.on_hover_text(full);
                    }
                }
            });
        });
        None
    }

    // ---- grid ----------------------------------------------------------------------------

    /// Pinned apps first (user order), then installed, then the rest under a "Not installed" header.
    pub(crate) fn grid(&mut self, ui: &mut Ui, ids: &[&'static str]) {
        let pinned_n = ids.iter().take_while(|id| self.settings.is_pinned(id)).count();
        let (pinned, rest) = ids.split_at(pinned_n);
        if !pinned.is_empty() {
            let t = Tokens::get(ui.ctx());
            widgets::hud(ui, tl!("Pinned"), t.faint);
            ui.add_space(12.0);
            self.grid_block(ui, pinned, false);
            if !rest.is_empty() {
                ui.add_space(28.0);
            }
        }
        let installed = rest.iter().take_while(|id| self.is_installed(id)).count();
        let (top, rest) = rest.split_at(installed);
        if !top.is_empty() {
            ui.label(widgets::heading(tl!("Installed"), 15.0, Tokens::get(ui.ctx()).ink));
            ui.add_space(12.0);
        }
        let mut installed = top.to_vec();
        if wide_header(ui.ctx()) {
            installed.sort_by_key(|id| self.entries.iter().position(|e| e.app.id == *id));
        }
        self.grid_block(ui, &installed, false);
        if !rest.is_empty() {
            let t = Tokens::get(ui.ctx());
            if !top.is_empty() || !wide_header(ui.ctx()) {
                ui.add_space(if wide_header(ui.ctx()) { 14.0 } else { 28.0 });
            }
            ui.horizontal(|ui| {
                ui.label(widgets::heading(tl!("Not installed"), 15.0, t.ink));
                if wide_header(ui.ctx()) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.sort_picker(ui));
                }
            });
            ui.add_space(12.0);
        }
        self.grid_block(ui, rest, self.origin_filter == Some(AppKind::Community) && self.search.is_empty());
        ui.add_space(24.0);
    }

    fn grid_block(&mut self, ui: &mut Ui, ids: &[&'static str], bridge: bool) {
        if ids.is_empty() && !bridge {
            return;
        }
        let width = ui.available_width();
        let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), self.settings.icon_size);
        let (cols, card_w) = layout.columns(width);
        let mut rows = ids.chunks(cols).peekable();
        while let Some(row) = rows.next() {
            let installed = row.iter().all(|id| self.is_installed(id));
            let height = match self.settings.icon_size {
                crate::settings::IconSize::Large => 196.0,
                _ if !installed => 176.0,
                crate::settings::IconSize::Small => 160.0,
                crate::settings::IconSize::Medium => 168.0,
            };
            let height = if wide_header(ui.ctx()) { height } else { height + 32.0 };
            let height = if self.settings.compact_density { height - 12.0 } else { height };
            let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            for (column, id) in row.iter().enumerate() {
                let min = area.min + vec2(column as f32 * (card_w + layout.gap), 0.0);
                self.card(ui, id, Rect::from_min_size(min, vec2(card_w, height)), layout.icon);
            }
            if rows.peek().is_none() && bridge && row.len() < cols {
                let min = area.min + vec2(row.len() as f32 * (card_w + layout.gap), 0.0);
                self.community_bridge(ui, Rect::from_min_size(min, vec2(card_w, height)));
            }
            if rows.peek().is_some() {
                ui.add_space((16.0 - ui.spacing().item_spacing.y).max(0.0));
            }
        }
        if bridge && ids.len().is_multiple_of(cols) {
            if !ids.is_empty() {
                ui.add_space(8.0);
            }
            let (area, _) = ui.allocate_exact_size(vec2(width, 176.0), Sense::hover());
            self.community_bridge(ui, Rect::from_min_size(area.min, vec2(card_w, 176.0)));
        }
    }

    pub(crate) fn community_bridge(&mut self, ui: &mut Ui, rect: Rect) {
        let t = Tokens::get(ui.ctx());
        let path = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
        ui.painter().extend(egui::Shape::dashed_line(&path, t.hairline(), 4.0, 4.0));
        let mut content = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(12.0)).layout(egui::Layout::top_down(egui::Align::Center)));
        content.add_space(16.0);
        if let Some(icon) = crate::icons::glyph("plus") {
            content.add(egui::Image::new(icon).tint(t.muted).fit_to_exact_size(vec2(20.0, 20.0)));
        }
        content.strong(tl!("Add a community app"));
        content.label(RichText::new(tl!("Browse community projects on craft.ing.")).size(12.0).color(t.muted));
        content.add_space(6.0);
        if widgets::button(&mut content, tl!("Open Extensions"), Kind::Secondary, 0.0).clicked() {
            self.set_page(Page::Extensions);
        }
    }

    fn card(&mut self, ui: &mut Ui, id: &str, rect: Rect, icon_size: f32) {
        let Some(entry) = self.entry(id).cloned() else { return };
        let app = entry.app;
        let content = rect.shrink2(vec2(20.0, 0.0));
        let t = Tokens::get(ui.ctx());
        let status = entry.status(self.platform, self.caps.manage_apps);
        self.pin_drop_target(ui, id, rect, ui.clip_rect(), PinDropAxis::Horizontal);
        let mut focused = false;
        if AppDetails::by_id(id).is_some() {
            let open = ui.interact(rect, ui.scope_id().with(("card-open", id)), Sense::click());
            focused = open.has_focus();
            open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, fmt(tl!("{name} details"), &[("name", app.name)])));
            if open.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.detail_catalog_navigation = false;
                self.detail = Some(id.to_string());
            }
        }
        let hover_time = if self.reduce_motion { 0.0 } else { ui.style().animation_time };
        let hover = ui.ctx().animate_bool_with_time(ui.scope_id().with(("card-hover", id)), ui.rect_contains_pointer(rect), hover_time);
        let border =
            if focused { Stroke::new(2.0, t.accent_ink) } else { Stroke::new(1.0, t.hairline().color.lerp_to_gamma(t.card_hover_border, hover)) };
        ui.painter().rect(rect, CornerRadius::ZERO, t.surface, border, egui::StrokeKind::Inside);
        Self::transfer_edge(ui.painter(), rect, &entry, &t);
        let icon_rect = Rect::from_min_size(rect.min + vec2(24.0, 24.0), vec2(icon_size, icon_size));
        if let Some(icon) = crate::icons::app_image(ui.ctx(), id, true) {
            icon.corner_radius((icon_size * 0.21).round() as u8).paint_at(ui, icon_rect);
        }
        let icon = ui.interact(icon_rect, ui.scope_id().with(("card-icon", id)), Sense::hover());
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, fmt(tl!("{name} icon"), &[("name", app.name)])));

        let info = Rect::from_min_max(icon_rect.right_top() + vec2(16.0, 0.0), rect.right_bottom() - vec2(52.0, 54.0));
        let mut identity =
            ui.new_child(egui::UiBuilder::new().id_salt(("identity", id)).max_rect(info).layout(egui::Layout::top_down(egui::Align::Min)));
        let compact = !wide_header(ui.ctx());
        identity.spacing_mut().item_spacing.y = if compact { 3.0 } else { 8.0 };
        identity.spacing_mut().interact_size.y = 0.0;
        widgets::wordmark(&mut identity, app, if icon_size > 76.0 { 17.0 } else { 16.0 });
        // What stopped the last try takes the place of the tagline until the next try, while the
        // main button retries it or a paused download's Resume tries it again.
        let blocked = self.shown_blocker(&entry, &status);
        let stopped = self.stopped(&entry, &status, blocked.is_some());
        if let Some((failure, again)) = blocked {
            crate::card_parts::blurb(&mut identity, &model::blocker_text(failure.blocker, app.name, again), t.ink, 1);
            blocker_details_label(&mut identity, model::blocker_details(failure), t.muted);
        } else {
            crate::card_parts::blurb(
                &mut identity,
                tr_ctx(current(), app.id, app.tagline),
                t.muted,
                if compact || entry.installed.is_some() { 1 } else { 2 },
            );
        }
        let byline = crate::card_parts::byline(app.publisher, &t);
        if !compact && entry.installed.is_some() {
            let meta_rect = Rect::from_min_size(
                egui::pos2(info.left(), (rect.top() + 80.0).min(rect.bottom() - 74.0).max(identity.min_rect().bottom() + 2.0)),
                vec2(content.right() - info.left(), 18.0),
            );
            let mut meta = ui.new_child(
                egui::UiBuilder::new().id_salt(("installed-meta", id)).max_rect(meta_rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            meta.spacing_mut().interact_size.y = 0.0;
            meta.add(egui::Label::new(byline).truncate());
            meta.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if entry.installed_without_stable_release() {
                    ui.small(tl!("No stable release"));
                } else if let Some(version) = entry.installed.as_ref().and_then(|copy| copy.version.as_ref()) {
                    ui.label(RichText::new(version.to_string()).size(12.0).color(t.app_ink(app)));
                    ui.label(RichText::new(format!("{} ·", tl!("Current Version"))).size(12.0).color(t.muted));
                }
                self.version_lock(ui, id);
            });
        } else {
            identity.add(egui::Label::new(byline).selectable(false).truncate());
            if compact || self.pinned_version(id).is_some() {
                let behind = self.behind_latest(&entry);
                let version = crate::card_parts::strip_version(&entry, &status, behind.as_deref());
                identity.horizontal(|ui| {
                    self.version_lock(ui, id);
                    let spans: Vec<_> =
                        version.iter().map(|(text, highlighted)| (text.as_str(), if *highlighted { t.app_ink(app) } else { t.muted })).collect();
                    let r = widgets::hud_elided_spans(ui, &spans, ui.available_width());
                    if let Some(tip) = out_of_reach_tip(self.out_of_reach(&entry)).or_else(|| crate::card_parts::last_updated(&entry)) {
                        r.on_hover_text(tip);
                    }
                });
            }
        }
        if compact {
            let top = Rect::from_min_size(rect.right_top() + vec2(-88.0, 8.0), vec2(78.0, theme::CONTROL_H));
            let mut link = ui
                .new_child(egui::UiBuilder::new().id_salt(("repository", id)).max_rect(top).layout(egui::Layout::right_to_left(egui::Align::Center)));
            widgets::hud_link(&mut link, tl!("GitHub"), &app.repo_url());
            let strip = Rect::from_min_size(content.left_bottom() + vec2(0.0, -78.0), vec2(content.width(), 20.0));
            let mut meta = ui
                .new_child(egui::UiBuilder::new().id_salt(("metadata", id)).max_rect(strip).layout(egui::Layout::left_to_right(egui::Align::Center)));
            // A stopped reinstall still gets a status, so it names the stop the card describes.
            if blocked.is_some() || !matches!(status, AppStatus::UpToDate | AppStatus::Installed) {
                let (label, _) = model::entry_status_text(&entry, &status, stopped, self.caps.manage_apps);
                meta.small(label);
            }
            if let Some((size, tip)) = self.card_size(&entry, &status) {
                meta.small(size).on_hover_text(tip);
            }
            if let Some(date) = crate::card_parts::last_updated(&entry) {
                meta.add(egui::Label::new(RichText::new(date).small()).truncate().selectable(false));
            }
        }
        let transfer = entry.job.is_some() || entry.paused.is_some();
        if !transfer && !compact {
            let menu_size = 32.0;
            let slot = Rect::from_min_size(content.right_top() + vec2(-menu_size, 11.0), egui::Vec2::splat(menu_size));
            let mut menu =
                ui.new_child(egui::UiBuilder::new().id_salt(("menu", id)).max_rect(slot).layout(egui::Layout::left_to_right(egui::Align::Center)));
            menu.spacing_mut().button_padding = egui::Vec2::splat(4.0);
            menu.spacing_mut().interact_size.y = menu_size;
            self.menu_sized(&mut menu, &entry, &status, true, true, menu_size);
        }
        let action_h = if compact || transfer { theme::CONTROL_H } else { 36.0 };
        let footer = Rect::from_min_size(content.left_bottom() + vec2(0.0, -16.0 - action_h), vec2(content.width(), action_h));
        let mut actions =
            ui.new_child(egui::UiBuilder::new().id_salt(("actions", id)).max_rect(footer).layout(egui::Layout::left_to_right(egui::Align::Center)));
        actions.spacing_mut().item_spacing.x = 8.0;
        actions.spacing_mut().interact_size.y = action_h;
        if transfer || compact {
            self.actions_in(&mut actions, &entry, &status, footer.width(), Place::Card);
        } else {
            if self.settings.is_pinned(id) {
                self.pin_grip(&mut actions, &entry);
            }
            if status.is_installed() {
                let width = actions.available_width();
                self.primary_button(&mut actions, &entry, id, &status, width, Place::Card);
            } else {
                actions.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.primary_button(ui, &entry, id, &status, 80.0, Place::Card);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let (message, _) = model::entry_status_text(&entry, &status, stopped, self.caps.manage_apps);
                        if let Some((size, tip)) = self.card_size(&entry, &status).filter(|_| blocked.is_none()) {
                            if let Some(icon) = crate::icons::glyph("download") {
                                ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(12.0, 12.0)).tint(t.muted));
                            }
                            ui.add(egui::Label::new(RichText::new(size).size(12.0).color(t.muted)).truncate().selectable(false)).on_hover_text(tip);
                        } else {
                            ui.add(egui::Label::new(RichText::new(message).size(12.0).color(t.muted)).truncate().selectable(false));
                        }
                    });
                });
            }
        }
    }

    fn transfer_edge(painter: &egui::Painter, rect: Rect, entry: &AppEntry, t: &Tokens) {
        use crate::model::TransferState;
        let edge = match entry.transfer_state() {
            TransferState::Downloading | TransferState::Installing => Some(t.transfer_active),
            TransferState::Paused => Some(t.transfer_paused),
            TransferState::Interrupted => Some(t.transfer_interrupted),
            TransferState::Available | TransferState::Ready => None,
        };
        if let Some(color) = edge {
            painter.rect_filled(rect.with_min_y(rect.bottom() - 2.0), CornerRadius::ZERO, t.line);
            let fraction = entry.transfer_progress().unwrap_or(1.0);
            let start = rect.left_bottom() - vec2(0.0, 2.0);
            painter.rect_filled(Rect::from_min_size(start, vec2(rect.width() * fraction, 2.0)), CornerRadius::ZERO, color);
        }
    }

    fn card_size(&self, entry: &AppEntry, status: &AppStatus) -> Option<(String, String)> {
        (entry.job.is_none()
            && entry.paused.is_none()
            && matches!(self.primary_action(entry, status), Primary::Install | Primary::Update(_) | Primary::Download(_)))
        .then(|| {
            let sizes = self.download_sizes(entry);
            if sizes.iter().any(|(_, size)| *size == 0) {
                return None;
            }
            let (_, bytes) = sizes.first()?;
            let (min, max) = sizes.iter().fold((*bytes, *bytes), |(min, max), (_, size)| (min.min(*size), max.max(*size)));
            let size =
                if min == max { widgets::human_bytes(min) } else { format!("{} – {}", widgets::human_bytes(min), widgets::human_bytes(max)) };
            let size = if let Some(count) = &entry.downloads_label {
                fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", &size)])
            } else {
                size
            };
            Some((size, Self::sizes_text(&sizes)))
        })
        .flatten()
    }

    // ---- table ---------------------------------------------------------------------------

    pub(crate) fn table(&mut self, ui: &mut Ui, ids: &[&'static str]) {
        if wide_header(ui.ctx()) {
            self.catalog_table(ui, ids);
            return;
        }
        use egui_extras::{Column, TableBuilder};
        let t = Tokens::get(ui.ctx());
        let now = self.backend.now();
        let mut sort_clicked = None;
        let (title_h, tagline_h) = ui
            .ctx()
            .fonts_mut(|f| (f.row_height(&egui::FontId::new(TITLE_SIZE, theme::display())), f.row_height(&egui::FontId::proportional(TAGLINE_SIZE))));
        // Rows are divided by hairlines across the whole table, drawn from the first cell and
        // clipped to the scroll area.
        let clip = ui.clip_rect();
        let span = ui.available_rect_before_wrap().x_range();
        let grip_w = self.grip_w(ui, ids);
        let pin_w = self.pin_slot_w(ui);

        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| {
            TableBuilder::new(ui)
                .striped(false)
                .vscroll(false)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::remainder().at_least(220.0).clip(true))
                .column(Column::exact(145.0))
                .column(Column::exact(134.0))
                .column(Column::exact(130.0))
                .column(Column::exact(104.0))
                .column(Column::exact(206.0 + grip_w + pin_w))
                .header(42.0, |header| self.table_header(header, &mut sort_clicked, &t, span, clip))
                .body(|body| self.table_rows(body, ids, &t, (title_h, tagline_h), now, (span, clip)));
        });
        if let Some(k) = sort_clicked {
            if self.settings.sort == k {
                self.settings.sort_descending = !self.settings.sort_descending;
            } else {
                self.settings.sort = k;
                self.settings.sort_descending = k.starts_descending();
            }
        }
    }

    fn catalog_table(&mut self, ui: &mut Ui, ids: &[&'static str]) {
        use egui_extras::{Column, TableBuilder};
        let t = Tokens::get(ui.ctx());
        for (installed, title) in [(true, tl!("Installed")), (false, tl!("Not installed"))] {
            let mut group: Vec<_> = ids.iter().copied().filter(|id| self.is_installed(id) == installed).collect();
            if group.is_empty() {
                continue;
            }
            if installed {
                group.sort_by_key(|id| {
                    (self.settings.pinned.iter().position(|p| p == id).unwrap_or(usize::MAX), self.entries.iter().position(|e| e.app.id == *id))
                });
            }
            ui.scope(|ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.horizontal(|ui| {
                    ui.label(widgets::heading(title, 15.0, t.ink));
                    if !installed {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.sort_picker(ui));
                    }
                });
            });
            ui.add_space(6.0);
            ui.push_id(("table-section", installed), |ui| {
                egui::Frame::new().fill(t.surface).stroke(Stroke::new(1.0, t.table_outline)).inner_margin(egui::Margin::symmetric(19, 0)).show(
                    ui,
                    |ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        let w = ui.available_width();
                        let left = ui.min_rect().left() - 19.0;
                        let right = left + w + 38.0;
                        let head = egui::Rect::from_min_size(egui::pos2(left, ui.cursor().top()), vec2(w + 38.0, 33.0));
                        ui.painter().rect_filled(head, 0.0, t.table_header);
                        let row_height = if self.settings.compact_density { 44.0 } else { TABLE_ROW_H };
                        let rows = group.len();
                        let open_w = widgets::button_width(ui, tl!("Open"), 76.0).max(widgets::button_width(ui, tl!("Install"), 76.0));
                        let update_w = widgets::button_width(ui, tl!("Update"), 132.0);
                        let pin_slot = theme::CONTROL_H + 8.0;
                        let grip_slot = if ids.iter().any(|id| self.settings.is_pinned(id)) { pin_slot } else { 0.0 };
                        let controls_w = update_w + open_w + 16.0 + theme::TABLE_CONTROL_H + pin_slot + grip_slot;
                        TableBuilder::new(ui)
                            .vscroll(false)
                            .striped(false)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::exact(w * (256.0 / 1320.0)).clip(true))
                            .column(Column::remainder().at_least(100.0).clip(true))
                            .column(Column::exact(w * (252.0 / 1320.0)).clip(true))
                            .column(Column::exact(w * (174.0 / 1320.0)).clip(true))
                            .column(Column::exact(controls_w))
                            .header(head.height(), |mut row| {
                                for label in [
                                    tl!("App"),
                                    tl!("Description"),
                                    tl!("Publisher"),
                                    if installed { tl!("Version") } else { tl!("Download") },
                                    tl!("Actions"),
                                ] {
                                    row.col(|ui| {
                                        if label == tl!("Actions") {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                widgets::hud(ui, label, t.table_heading())
                                            });
                                        } else {
                                            widgets::hud(ui, label, t.table_heading());
                                        }
                                    });
                                }
                            })
                            .body(|mut body| {
                                for &id in &group {
                                    let Some(entry) = self.entry(id).cloned() else {
                                        continue;
                                    };
                                    let status = entry.status(self.platform, self.caps.manage_apps);
                                    let action = self.primary_action(&entry, &status);
                                    let regular = entry.job.is_none()
                                        && entry.paused.is_none()
                                        && matches!(action, Primary::Open | Primary::Install | Primary::Update(_) | Primary::Unavailable(_));
                                    body.row(row_height, |mut row| {
                                        row.col(|ui| {
                                            // A row cannot move between sections, so only its own section takes it.
                                            let from_installed = self.pin_dragging.as_ref().is_some_and(|(from, _)| self.is_installed(from));
                                            if installed == from_installed {
                                                let row_rect = egui::Rect::from_x_y_ranges(left..=right, ui.max_rect().y_range());
                                                self.pin_drop_target(
                                                    ui,
                                                    id,
                                                    row_rect,
                                                    ui.clip_rect().with_min_x(left).with_max_x(right),
                                                    PinDropAxis::Vertical,
                                                );
                                            }
                                            if let Some(icon) = crate::icons::app_image(ui.ctx(), id, true) {
                                                ui.add(icon.fit_to_exact_size(vec2(32.0, 32.0)));
                                                ui.add_space(12.0);
                                            }
                                            if ui.add(egui::Button::new(widgets::wordmark_text(ui, entry.app, 15.0, true)).frame(false)).clicked() {
                                                self.detail_catalog_navigation = false;
                                                self.detail = Some(id.into());
                                            }
                                        });
                                        row.col(|ui| {
                                            ui.add(
                                                egui::Label::new(RichText::new(tr_ctx(current(), id, entry.app.tagline)).color(t.muted)).truncate(),
                                            );
                                        });
                                        row.col(|ui| {
                                            ui.label(fmt(tl!("by {name}"), &[("name", entry.app.publisher)]));
                                        });
                                        row.col(|ui| {
                                            if installed {
                                                self.table_version_cell(ui, &entry, &status, &t);
                                            } else if let Some((size, tip)) = self.card_size(&entry, &status) {
                                                ui.small(size).on_hover_text(tip);
                                            }
                                        });
                                        row.col(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            if regular {
                                                if self.settings.is_pinned(id) {
                                                    self.pin_grip(ui, &entry);
                                                } else {
                                                    ui.add_space(grip_slot);
                                                }
                                                if let Primary::Update(version) = &action {
                                                    let update = fmt(tl!("Update to {v}"), &[("v", version)]);
                                                    let text = fitted(ui, &update, &[tl!("Update")], update_w);
                                                    let response = widgets::sized_button(
                                                        ui,
                                                        text,
                                                        &update,
                                                        Kind::TableUpdate,
                                                        vec2(update_w, theme::TABLE_CONTROL_H),
                                                    );
                                                    if self.size_hint(response, &entry).clicked() {
                                                        self.install_app(id);
                                                    }
                                                } else {
                                                    let button_width = match action {
                                                        Primary::Unavailable(label) => widgets::button_width(ui, label, open_w),
                                                        _ => open_w,
                                                    };
                                                    ui.add_space((update_w + 8.0 + open_w - button_width).max(0.0));
                                                }
                                                if let Primary::Unavailable(label) = action {
                                                    ui.add_enabled_ui(false, |ui| {
                                                        widgets::sized_button(
                                                            ui,
                                                            label,
                                                            label,
                                                            Kind::TableAction,
                                                            vec2(open_w, theme::TABLE_CONTROL_H),
                                                        )
                                                    });
                                                } else {
                                                    let install = matches!(action, Primary::Install);
                                                    let label = if install { tl!("Install") } else { tl!("Open") };
                                                    let open_hint =
                                                        matches!(action, Primary::Update(_)).then(|| open_labels(&entry, &status)).flatten();
                                                    let full = open_hint.as_ref().map_or(label, |(_, hint)| hint.as_str());
                                                    let button = widgets::sized_button(
                                                        ui,
                                                        label,
                                                        full,
                                                        Kind::TableAction,
                                                        vec2(open_w, theme::TABLE_CONTROL_H),
                                                    );
                                                    let button = if open_hint.is_some() { button.on_hover_text(full) } else { button };
                                                    if install {
                                                        if self.size_hint(button, &entry).clicked() {
                                                            self.install_app(id);
                                                        }
                                                    } else if button.clicked() {
                                                        self.launch_app(id);
                                                    }
                                                }
                                                if self.settings.hidden.contains(id) {
                                                    ui.add_space(pin_slot);
                                                } else {
                                                    self.pin_toggle_button(ui, &entry);
                                                }
                                                self.menu_sized(ui, &entry, &status, true, true, theme::TABLE_CONTROL_H);
                                            } else {
                                                self.actions_in(ui, &entry, &status, ui.available_width(), Place::Row);
                                            }
                                        });
                                    });
                                }
                            });
                        // Draw in the table's parent so the first cell cannot clip the rules.
                        let rule = |bottom: f32, color| {
                            ui.painter().rect_filled(Rect::from_min_max(egui::pos2(left, bottom - 1.0), egui::pos2(right, bottom)), 0.0, color);
                        };
                        rule(head.bottom(), t.table_outline);
                        for (index, id) in group.into_iter().enumerate() {
                            let bottom = head.bottom() + (index + 1) as f32 * row_height;
                            if index + 1 < rows {
                                rule(bottom, t.table_divider);
                            }
                            if let Some(entry) = self.entry(id) {
                                let rect = Rect::from_min_max(egui::pos2(left, bottom - row_height), egui::pos2(right, bottom));
                                Self::transfer_edge(ui.painter(), rect, entry, &t);
                            }
                        }
                    },
                )
            });
            ui.add_space(7.0);
        }
    }

    /// The table's hairline under the row `ui` is drawing, across the table's full width.
    fn table_rule(ui: &Ui, t: &Tokens, span: egui::emath::Rangef, clip: egui::Rect) {
        let y = ui.max_rect().bottom() + ui.spacing().item_spacing.y / 2.0;
        ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(clip).hline(span, y, t.hairline());
    }

    /// ▲ / ▼ sort indicator next to a column header.
    fn draw_sort_arrow(p: &egui::Painter, c: egui::Pos2, down: bool, color: egui::Color32) {
        let (tip_y, base_y) = if down { (c.y + 3.0, c.y - 2.0) } else { (c.y - 3.0, c.y + 2.0) };
        let pts = vec![egui::pos2(c.x - 3.5, base_y), egui::pos2(c.x + 3.5, base_y), egui::pos2(c.x, tip_y)];
        p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    }

    /// Whether to draw an arrow for this column header (Some(down)), or None.
    fn header_sort_arrow(&self, k: SortKey, active: bool, hovered: bool) -> Option<bool> {
        if active {
            Some(self.settings.sort_descending)
        } else if hovered {
            Some(k.starts_descending())
        } else {
            None
        }
    }

    /// A single header cell: a sortable button (if a `SortKey` is given) or a plain label.
    fn table_header_cell(&self, ui: &mut Ui, key: Option<SortKey>, label: &str, t: &Tokens) -> Option<SortKey> {
        let Some(k) = key else {
            // A column that is not sorted still names itself.
            if !label.is_empty() {
                widgets::hud(ui, label, t.table_heading());
            }
            return None;
        };
        let active = k == self.settings.sort;
        let tip = if active { tl!("Click to reverse the order") } else { tl!("Click to sort by this column") };
        // Measure first so the whole header cell (label + arrow) is the target.
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let hovered = resp.hovered();
        let color = if active || hovered { t.ink_strong } else { t.table_heading() };
        let galley = widgets::hud_galley(ui, label, color);
        let text_pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
        let arrow_x = text_pos.x + galley.size().x + 4.0;
        let p = ui.painter();
        p.galley(text_pos, galley, color);
        // ▲ / ▼ for the active column; a faint hint on hover.
        if let Some(down) = self.header_sort_arrow(k, active, hovered) {
            let arrow_color = if active { t.accent_ink } else { t.faint };
            Self::draw_sort_arrow(p, egui::pos2(arrow_x + 4.0, rect.center().y), down, arrow_color);
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { Some(k) } else { None }
    }

    /// The header row: the four sortable column labels with their arrows, and the two that are
    /// plain.
    fn table_header(
        &self,
        mut header: egui_extras::TableRow<'_, '_>,
        sort_clicked: &mut Option<SortKey>,
        t: &Tokens,
        span: egui::emath::Rangef,
        clip: egui::Rect,
    ) {
        for (key, label) in [
            (Some(SortKey::Name), tl!("App")),
            (Some(SortKey::Status), tl!("Status")),
            (None, tr_ctx(current(), "column", "Version")),
            (Some(SortKey::Released), tr_ctx(current(), "column", "Released")),
            (None, tr_ctx(current(), "column", "Author")),
            (None, ""),
        ] {
            header.col(|ui| {
                if key == Some(SortKey::Name) {
                    Self::table_rule(ui, t, span, clip);
                }
                if let Some(k) = self.table_header_cell(ui, key, label, t) {
                    *sort_clicked = Some(k);
                }
            });
        }
    }

    /// The table's one row per app: the app (click to open its page), its status, the version,
    /// when it was released, who makes it, and its actions.
    fn table_rows(
        &mut self,
        mut body: egui_extras::TableBody<'_>,
        ids: &[&'static str],
        t: &Tokens,
        fonts: (f32, f32),
        now: i64,
        rule: (egui::emath::Rangef, egui::Rect),
    ) {
        let last = ids.len().saturating_sub(1);
        let grip_w = self.grip_w(body.ui_mut(), ids);
        let pin_w = self.pin_slot_w(body.ui_mut());
        for (i, id) in ids.iter().enumerate() {
            let Some(entry) = self.entry(id).cloned() else { continue };
            let status = entry.status(self.platform, self.caps.manage_apps);
            let row_h = self.table_row_h(body.ui_mut(), &entry, &status);
            body.row(row_h, |mut row| {
                row.col(|ui| self.table_app_cell(ui, &entry, id, i < last, t, (fonts.0, fonts.1, rule.0, rule.1)));
                row.col(|ui| self.table_status_cell(ui, &entry, &status, t));
                row.col(|ui| self.table_version_cell(ui, &entry, &status, t));
                row.col(|ui| self.table_released_cell(ui, &entry, now, t));
                row.col(|ui| {
                    ui.label(RichText::new(entry.app.publisher).color(t.muted));
                });
                // A pinned row's grip leads its actions; the other rows leave its room empty, so
                // every row's buttons stay in line. Every row also reserves the pin-toggle square.
                row.col(|ui| {
                    let action_w = TABLE_ACTIONS_W + pin_w;
                    if self.settings.is_pinned(id) {
                        self.actions_in(ui, &entry, &status, action_w + grip_w, Place::Row);
                    } else {
                        ui.add_space(grip_w);
                        self.actions_in(ui, &entry, &status, action_w, Place::Row);
                    }
                });
            });
        }
    }

    /// The app column: the rule, a click-to-open overlay (when the app has a details page — the
    /// guard is outside), the icon, and the name + tagline block. `rule` is whether a hairline
    /// goes under this row; `(title_h, tagline_h, span, clip)` carry the name block's metrics and
    /// the table's line width for the rule.
    fn table_app_cell(
        &mut self,
        ui: &mut Ui,
        entry: &AppEntry,
        id: &'static str,
        rule: bool,
        t: &Tokens,
        meta: (f32, f32, egui::emath::Rangef, egui::Rect),
    ) {
        let (title_h, tagline_h, span, clip) = meta;
        if rule {
            Self::table_rule(ui, t, span, clip);
        }
        let row_rect = ui.max_rect();
        // Full-row target (covers the grip column too); only this target reorders in the table.
        self.pin_drop_target(ui, id, Rect::from_x_y_ranges(span, row_rect.y_range()), clip, PinDropAxis::Vertical);
        // Clicking the app's cell opens its page (the content is added after, so it wins any hit).
        if AppDetails::by_id(id).is_some() {
            let open = ui.interact(row_rect, ui.scope_id().with(("row-open", id)), Sense::click());
            open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, fmt(tl!("{name} details"), &[("name", entry.app.name)])));
            if open.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.detail_catalog_navigation = false;
                self.detail = Some(id.to_string());
            }
        }
        let installed = entry.status(self.platform, self.caps.manage_apps).is_installed();
        if let Some(icon) = crate::icons::app_image(ui.ctx(), entry.app.id, installed) {
            // Decorative: the wordmark beside it carries the app name.
            ui.add(icon.fit_to_exact_size(vec2(38.0, 38.0)));
        }
        ui.add_space(4.0);
        ui.vertical(|ui| {
            const GAP: f32 = 2.0;
            ui.spacing_mut().item_spacing.y = GAP;
            // Name and tagline as one block, centred on the icon.
            let block = title_h + GAP + tagline_h;
            ui.add_space(((ui.available_height() - block) / 2.0).max(0.0));
            widgets::wordmark_in(ui, entry.app, TITLE_SIZE, installed);
            ui.add(egui::Label::new(RichText::new(tr_ctx(current(), entry.app.id, entry.app.tagline)).size(TAGLINE_SIZE).color(t.muted)).truncate());
        });
    }

    /// The status column: one badge, with the check failure (if any) in its tooltip.
    fn table_status_cell(&self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, t: &Tokens) {
        // Installed is all it says: being up to date is the absence of an update. A stopped
        // reinstall says so instead.
        let blocked = self.shown_blocker(entry, status);
        let (text, tone) = if *status == AppStatus::UpToDate && entry.job.is_none() && entry.paused.is_none() && blocked.is_none() {
            model::status_text(&AppStatus::Installed, self.caps.manage_apps)
        } else {
            model::entry_status_text(entry, status, self.stopped(entry, status, blocked.is_some()), self.caps.manage_apps)
        };
        // A badge with blocker details is a Tab stop, so the keyboard reaches its tooltip.
        let sense = if blocked.is_some() { egui::Sense::hover() | egui::Sense::FOCUSABLE } else { egui::Sense::hover() };
        let r = widgets::badge_sensing(ui, &text, widgets::tone_color(t, tone), sense);
        if let Some((failure, again)) = blocked {
            let cause = model::blocker_text(failure.blocker, entry.app.name, again);
            let details = model::blocker_details(failure);
            // Screen readers get the cause and details without hovering.
            let description = format!("{cause} {details}");
            ui.ctx().accesskit_node_builder(r.id, |node| node.set_description(description));
            details_tooltip(r, format!("{cause}\n{details}"));
        } else if let Some(f) = entry.failure() {
            r.on_hover_text(fmt(tl!("Couldn't check for updates: {f}"), &[("f", f)]));
        }
    }

    /// The version column: what is installed, in the app's colour, with an arrow to the new one when an update waits, or a quiet note of the newer release for a version kept on
    /// purpose; the latest, for an app not installed yet.
    fn table_version_cell(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, t: &Tokens) {
        if entry.installed_without_stable_release() {
            ui.small(tl!("No stable release"));
            self.version_lock(ui, entry.app.id);
            return;
        }
        let version_text = |text: String, color| RichText::new(text).color(color);
        let (first, second) = match (*status == AppStatus::UpdateAvailable).then(|| entry.installed_label().zip(entry.latest_label())).flatten() {
            Some((from, to)) => (version_text(from, t.app_ink(entry.app)), Some(version_text(format!(" → {to}"), t.muted))),
            None => match (entry.installed_label(), entry.latest_label()) {
                (Some(installed), _) => {
                    let note = self
                        .behind_latest(entry)
                        .map(|newer| version_text(format!(" · {}", fmt(tl!("latest {version}"), &[("version", &newer)])), t.faint));
                    (version_text(installed, t.app_ink(entry.app)), note)
                }
                (None, Some(latest)) => (version_text(latest, t.faint), None),
                (None, None) => (version_text("—".into(), t.faint), None),
            },
        };
        // One label in two colours, so it reads as one piece of text ("0.4.1 → 0.5.0").
        let style = ui.style().clone();
        let mut job = egui::text::LayoutJob::default();
        for part in std::iter::once(first).chain(second) {
            part.append_to(&mut job, &style, egui::FontSelection::Default, egui::Align::Center);
        }
        if self.pinned_version(entry.app.id).is_some() {
            job.wrap = egui::text::TextWrapping::truncate_at_width((ui.available_width() - 20.0 - ui.spacing().item_spacing.x).max(0.0));
        }
        let r = ui
            .horizontal(|ui| {
                let response = ui.label(job);
                self.version_lock(ui, entry.app.id);
                response
            })
            .inner;
        if let Some(tip) = out_of_reach_tip(self.out_of_reach(entry)) {
            r.on_hover_text(tip);
        }
    }

    /// The released column: the release date, or an em dash, with "how long ago" in its tooltip.
    fn table_released_cell(&self, ui: &mut Ui, entry: &AppEntry, now: i64, t: &Tokens) {
        let when = entry.release().and_then(|r| r.published_at);
        let r = ui.label(RichText::new(when.map_or_else(|| "—".into(), date_text)).color(t.muted));
        if let Some(w) = when {
            r.on_hover_text(ago_text(w, now));
        }
    }

    // ---- actions -------------------------------------------------------------------------

    /// What stopped the last try, and the button that tries it again, while no job runs: a paused
    /// download's Resume, which shows in place of the main button ([`Self::paused_actions`]), or
    /// else the main button when it retries. The card's text, the status badge and its tooltip
    /// name the cause only then, since they say which button to press.
    fn shown_blocker<'a>(&self, entry: &'a AppEntry, status: &AppStatus) -> Option<(&'a InstallFailure, model::TryAgain)> {
        let failure = entry.blocked.as_ref().filter(|_| entry.job.is_none())?;
        let id = entry.app.id;
        // Resume repeats the download on display, so it answers only a blocker from that download:
        // a named attempt's blocker for a named partial, an ordinary one for an ordinary partial.
        // While the card shows the paused download's actions, no other button retries a blocker.
        if entry.paused.is_some() && self.caps.manage_apps {
            let named_blocker = self.chosen_retry_allowed.contains_key(id);
            return (named_blocker == self.held_request_matches_shown_download(id)).then_some((failure, model::TryAgain::Resume));
        }
        let retry = match self.primary_action(entry, status) {
            Primary::Retry(..) => true,
            Primary::SelectedVersion { checked, retry, .. } => checked && retry,
            _ => false,
        };
        retry.then_some((failure, model::TryAgain::Retry))
    }

    /// What the status badge says stopped: a reinstall only when the try being retried is not a
    /// version chosen by name other than the installed one.
    fn stopped(&self, entry: &AppEntry, status: &AppStatus, blocked: bool) -> model::Stopped {
        if !blocked {
            return model::Stopped::No;
        }
        match self.primary_action(entry, status) {
            Primary::SelectedVersion { tag, .. }
                if artcraft_launcher_core::version::parse(&tag) != entry.installed.as_ref().and_then(|installed| installed.version.clone()) =>
            {
                model::Stopped::Other
            }
            _ => model::Stopped::Reinstall,
        }
    }

    /// The managed download's planned size, or all manual formats for the visitor's platform.
    /// Zero means the source didn't publish a size, not a one-kilobyte download.
    fn download_sizes(&self, entry: &AppEntry) -> Vec<(PackageKind, u64)> {
        if self.caps.manage_apps {
            return self.backend.download_size(entry.app.id).into_iter().collect();
        }
        let Some(platform) = self.platform else { return Vec::new() };
        let Some(release) = entry.release() else { return Vec::new() };
        let stems: Vec<_> = entry.app.stems().collect();
        platform
            .download_kinds()
            .iter()
            .filter_map(|kind| pick_asset(release, &stems, platform, &[*kind]).map(|(asset, kind)| (kind, asset.size)))
            .collect()
    }

    fn sizes_text(sizes: &[(PackageKind, u64)]) -> String {
        sizes
            .iter()
            .filter(|(_, size)| *size > 0)
            .map(|(kind, size)| format!("{} · {}", t(kind.label()), widgets::human_bytes(*size)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn size_hint(&self, response: egui::Response, entry: &AppEntry) -> egui::Response {
        let text = Self::sizes_text(&self.download_sizes(entry));
        if text.is_empty() { response } else { response.on_hover_text(text) }
    }

    fn primary_action(&self, entry: &AppEntry, status: &AppStatus) -> Primary {
        if self.is_nightly_only(entry) {
            return Primary::Unavailable(tl!("Nightly only"));
        }
        if !self.caps.manage_apps {
            let platform = self.platform;
            let url = entry.release().zip(platform).and_then(|(r, p)| {
                let stems: Vec<&str> = entry.app.stems().collect();
                pick_asset(r, &stems, p, p.download_kinds()).map(|(a, _)| a.url.clone())
            });
            return match (status, url) {
                (AppStatus::NoRelease, _) => Primary::Unavailable(tl!("Coming soon")),
                (AppStatus::Checking, _) => Primary::Unavailable(tl!("Checking…")),
                (_, Some(url)) => Primary::Download(url),
                (_, None) => Primary::Unavailable(tl!("Not available")),
            };
        }
        // Set when a named retry gives way to the update: the cause on record is that retry's.
        let mut named_failure = false;
        if let Some(Command::InstallChosen { tag, .. }) = self.chosen_installs.get(entry.app.id)
            && entry.job.is_none()
            && self.chosen_retry_allowed.contains_key(entry.app.id)
        {
            let checked = self.retry_version_installs(entry, tag);
            // A named retry the backend can't run gives way to an update that can.
            if checked || *status != AppStatus::UpdateAvailable {
                return Primary::SelectedVersion { tag: tag.clone(), checked, retry: true };
            }
            named_failure = true;
        }
        // Once the pinned version is the installed one, the normal statuses (Open) take over again.
        if let Some(artcraft_launcher_core::protocol::VersionTrack::Pinned(tag)) = self.settings.versions.get(entry.app.id)
            && entry.installed.as_ref().and_then(|i| i.version.as_ref()) != artcraft_launcher_core::version::parse(tag).as_ref()
        {
            // Checked by the backend, and an install of it would go ahead here.
            let checked = self.version_installs(entry, tag) == Some(true)
                && self.version_refusal(entry, tag).is_none()
                && !matches!(status, AppStatus::Checking | AppStatus::NoRelease | AppStatus::Unavailable);
            // A named cause makes the install a retry only while that install can go ahead.
            return Primary::SelectedVersion { tag: tag.clone(), checked, retry: checked && entry.blocked.is_some() };
        }
        // A kept download, or a named cause of the last failure, makes the next try a retry.
        let retry = entry.ready || (entry.blocked.is_some() && !named_failure);
        match status {
            AppStatus::Available if retry => Primary::Retry(tl!("Retry install").into(), retry_shorter(&[]), entry.ready),
            AppStatus::UpdateAvailable if retry => Primary::Retry(
                fmt(tl!("Retry update to {version}"), &[("version", &entry.latest_label().unwrap_or_default())]),
                retry_shorter(&[tl!("Retry update")]),
                entry.ready,
            ),
            // A reinstall stopped by a named cause is retried from the main button, as the card says;
            // Open stays in the menu.
            AppStatus::UpToDate if entry.blocked.is_some() && entry.installs_here(self.platform) => {
                Primary::Retry(tl!("Retry reinstall").into(), retry_shorter(&[]), entry.ready)
            }
            AppStatus::Available => Primary::Install,
            AppStatus::UpdateAvailable => Primary::Update(entry.latest_label().unwrap_or_default()),
            AppStatus::UpToDate | AppStatus::Installed => Primary::Open,
            AppStatus::Checking => Primary::Unavailable(tl!("Checking…")),
            AppStatus::NoRelease => Primary::Unavailable(tl!("Coming soon")),
            AppStatus::Unavailable => Primary::Unavailable(if entry.failure().is_some() { tl!("Offline") } else { tl!("Not available") }),
        }
    }

    /// A table row's height: taller where its update's Open and Update stack because they don't
    /// fit side by side (a language with long words). Mirrors [`Self::actions_in`]: a running or
    /// paused download shows its own controls instead.
    fn table_row_h(&self, ui: &Ui, entry: &AppEntry, status: &AppStatus) -> f32 {
        let busy = entry.job.is_some() || (entry.paused.is_some() && self.caps.manage_apps);
        let stacked = !busy
            && UpdateLabels::of(self.primary_action(entry, status)).zip(open_labels(entry, status)).is_some_and(|(update, (open, _))| {
                matches!(update_split(ui, Place::Row, main_width(ui, TABLE_ACTIONS_W), &open, &update), Some(widgets::Split::Stacked { .. }))
            });
        // The same space above and below as a row's single button has, halved.
        if stacked { widgets::STACKED_H + (TABLE_ROW_H - theme::CONTROL_H) / 2.0 } else { TABLE_ROW_H }
    }

    /// The main button and the `⋯` menu beside it. `place` is where the actions appear.
    /// Non-hidden apps get a pin toggle; when `place.allows_reorder()` is set, a pinned app's actions
    /// start with the reorder grip (grid/table only — the details drawer has no siblings to drop onto).
    /// The table widens its column by [`Self::grip_w`] for that leading grip.
    pub(crate) fn actions_in(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, mut width: f32, place: Place) {
        let id = entry.app.id.to_string();
        let gap = ui.spacing().item_spacing.x;
        let show_pin = !self.settings.hidden.contains(entry.app.id);
        let show_grip = place.allows_reorder() && self.settings.is_pinned(entry.app.id);
        // Leading grip (list only), then primary, pin toggle, menu — matches main's table layout.
        if show_grip {
            self.pin_grip(ui, entry);
            width -= theme::CONTROL_H + gap;
        }
        let squares = 1.0 + if show_pin { 1.0 } else { 0.0 };
        let main_w = (width - squares * (theme::CONTROL_H + gap)).max(120.0);
        if entry.job.is_some() {
            self.job_actions(ui, entry, &id, main_w, width);
            return;
        }
        if self.paused_actions(ui, entry, status, width, place.links_in_menu(), place.allows_reorder()) {
            return;
        }
        self.primary_button(ui, entry, &id, status, main_w, place);
        if show_pin {
            self.pin_toggle_button(ui, entry);
        }
        self.menu(ui, entry, status, place.links_in_menu(), place.allows_reorder());
    }

    /// The room a pin grip takes: one square and a gap while the list shows a pinned app (they come
    /// first), else none.
    fn grip_w(&self, ui: &Ui, ids: &[&'static str]) -> f32 {
        if ids.first().is_some_and(|id| self.settings.is_pinned(id)) { theme::CONTROL_H + ui.spacing().item_spacing.x } else { 0.0 }
    }

    /// Square + gap reserved for the pin toggle on every non-hidden table row.
    fn pin_slot_w(&self, ui: &Ui) -> f32 {
        theme::CONTROL_H + ui.spacing().item_spacing.x
    }

    /// Cancel an in-progress pin reorder (Escape), restoring the pinned order from drag start
    /// (live hover already mutated `settings.pinned`). Called from [`Self::ui`] before the
    /// empty-results branch so Escape still works when search/filter hides every app mid-drag.
    pub(crate) fn clear_pin_drag_on_escape(&mut self, ui: &Ui) {
        if self.pin_dragging.is_some()
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some((_, original)) = self.pin_dragging.take()
        {
            self.settings.pinned = original;
        }
    }

    /// Outline/filled bookmark: pin or unpin without opening the `…` menu. Named per app so
    /// many cards do not share one accessible label (same pattern as the reorder grip).
    fn pin_toggle_button(&mut self, ui: &mut Ui, entry: &AppEntry) {
        let id = entry.app.id;
        let pinned = self.settings.is_pinned(id);
        let tip =
            if pinned { fmt(tl!("Unpin {name}"), &[("name", entry.app.name)]) } else { fmt(tl!("Pin {name} to top"), &[("name", entry.app.name)]) };
        if widgets::pin_button(ui, pinned, &tip).clicked() {
            if pinned {
                self.settings.unpin_app(id);
                // Drop an in-progress reorder if its source is no longer pinned.
                if self.pin_dragging.as_ref().is_some_and(|(dragged, _)| dragged == id || !self.settings.is_pinned(dragged)) {
                    self.pin_dragging = None;
                }
            } else {
                self.settings.pin_app(id);
            }
        }
    }

    /// Drag handle that reorders this pinned app among the other pinned apps.
    fn pin_grip(&mut self, ui: &mut Ui, entry: &AppEntry) {
        let tip = fmt(tl!("Reorder {name}"), &[("name", entry.app.name)]);
        let resp = widgets::grip_button(ui, &tip);
        // Only latch on drag start: after a reorder, the same egui widget id can sit on a
        // different app's row, and `dragged()` would steal `pin_dragging` mid-gesture.
        // Do not clear on `drag_stopped` here — drop targets must see the release first;
        // `LauncherUi::ui` clears `pin_dragging` after the list once the pointer is up.
        if resp.drag_started() {
            self.pin_dragging = Some((entry.app.id.to_string(), self.settings.pinned.clone()));
        }
    }

    /// While a pin handle is dragged, hovering another pinned card/row moves the dragged app there.
    /// Grid uses the horizontal half; table uses the vertical half. One target per surface — the
    /// table's full-row target already covers the grip column, so the grip itself does not reorder.
    /// A release over a target still counts: `LauncherUi::ui` ends the drag after the list.
    fn pin_drop_target(&mut self, ui: &Ui, id: &str, rect: Rect, viewport: Rect, axis: PinDropAxis) {
        let Some((from, _)) = self.pin_dragging.as_ref() else {
            return;
        };
        let from = from.clone();
        if from == id || !self.settings.is_pinned(id) {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        // Layout includes clipped-off entries. Only the scroll viewport accepts drops; the
        // table passes its full viewport rather than the narrower first-column clip.
        if !rect.contains(pos) || !viewport.contains(pos) {
            return;
        }
        let Some(to_i) = self.settings.pinned.iter().position(|p| p == id) else {
            return;
        };
        let insert_before = match axis {
            PinDropAxis::Horizontal => pos.x < rect.center().x,
            PinDropAxis::Vertical => pos.y < rect.center().y,
        };
        let insertion_index = if insert_before { to_i } else { to_i.saturating_add(1) };
        self.settings.reorder_pinned_to(&from, insertion_index);
    }

    /// A running job's row: one progress bar, with pause and cancel while its download is under
    /// way, or only a cancel while the job waits for another app's installer.
    fn job_actions(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str, main_w: f32, width: f32) {
        let t = Tokens::get(ui.ctx());
        let gap = ui.spacing().item_spacing.x;
        let Some(phase) = entry.job else { return };
        // Two square buttons (pause, cancel) beside the bar while downloading.
        let bar_w = (width - 2.0 * (theme::CONTROL_H + gap) - 4.0).max(100.0);
        let short = bar_w < 200.0;
        let amount = |done: u64, total: u64| {
            if total > 0 {
                fmt(tl!("{done} of {total}"), &[("done", &widgets::human_bytes(done)), ("total", &widgets::human_bytes(total))])
            } else {
                widgets::human_bytes(done)
            }
        };
        let (fraction, caption, color) = match phase {
            JobPhase::Downloading { done, total } => {
                let f = (total > 0).then(|| done as f32 / total as f32);
                let pct = f.map(|f| format!(" · {:.0}%", f * 100.0)).unwrap_or_default();
                let caption = if bar_w < 150.0 {
                    match f {
                        Some(f) => fmt(tl!("{done} of {total}"), &[("done", &format!("{:.0}%", f * 100.0)), ("total", &widgets::human_bytes(total))]),
                        None => widgets::human_bytes(done),
                    }
                } else if short {
                    format!("{}{pct}", amount(done, total))
                } else {
                    format!("{} {}{pct}", tl!("Downloading"), amount(done, total))
                };
                (f, caption, rgb(entry.app.color))
            }
            JobPhase::Reconnecting { done, total } => {
                let f = (total > 0).then(|| done as f32 / total as f32);
                (f, if short { tl!("Reconnecting…").into() } else { format!("{} {}", tl!("Reconnecting…"), amount(done, total)) }, t.warn)
            }
            JobPhase::Verifying => (None, tl!("Verifying checksum…").into(), rgb(entry.app.color)),
            JobPhase::Queued => (None, tl!("Waiting for another download…").into(), rgb(entry.app.color)),
            JobPhase::Waiting => (None, tl!("Waiting for another app…").into(), rgb(entry.app.color)),
            JobPhase::Installing => (None, tl!("Installing…").into(), rgb(entry.app.color)),
            JobPhase::Removing => (None, tl!("Removing…").into(), rgb(entry.app.color)),
        };
        let downloading = matches!(phase, JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. });
        // A job waiting for its download or for the installer hasn't started it yet, so it can
        // still be called off.
        let waiting = matches!(phase, JobPhase::Queued | JobPhase::Waiting);
        // Waiting has one square button beside the bar, like the menu otherwise.
        widgets::progress(ui, fraction, &caption, color, if downloading { bar_w } else { main_w });
        if downloading && widgets::glyph_button(ui, widgets::Glyph::Pause, tl!("Pause download")).clicked() {
            self.act_command(Command::Pause { app: id.to_string() });
        }
        if (downloading || waiting)
            && widgets::glyph_button(ui, widgets::Glyph::Close, if waiting { tl!("Cancel") } else { tl!("Cancel download") }).clicked()
        {
            self.act_command(Command::Cancel { app: id.to_string() });
        }
    }

    /// A paused download's row (where the launcher manages installs here): resume, then discard
    /// and the `⋯` menu — two squares and a main button. Returns `false` otherwise, so the main
    /// button shows instead.
    fn paused_actions(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, width: f32, links_in_menu: bool, allow_reorder: bool) -> bool {
        let gap = ui.spacing().item_spacing.x;
        let Some(p) = entry.paused else { return false };
        if !self.caps.manage_apps {
            return false;
        }
        let id = entry.app.id;
        let pct = if p.total > 0 { format!(" · {:.0}%", p.done as f32 / p.total as f32 * 100.0) } else { String::new() };
        // Resume, discard, pin toggle (unless hidden), and the menu. The reorder grip — if any —
        // was already drawn and subtracted by `actions_in`; do not reserve or draw it again.
        let show_pin = !self.settings.hidden.contains(entry.app.id);
        let squares = 2.0 + if show_pin { 1.0 } else { 0.0 };
        let resume_w = (width - squares * (theme::CONTROL_H + gap)).max(90.0);
        // Narrow (the table): just tl!("Resume"); the tooltip says how far it got.
        let label = match resume_w {
            _ if entry.interrupted => tl!("Retry").to_owned(),
            w if w < 150.0 => tl!("Resume").to_string(),
            w if w < 220.0 => format!("{}{pct}", tl!("Resume")),
            _ => format!("{}{pct}", tl!("Resume download")),
        };
        // Until the backend answers a Discard, Resume could reuse the file being deleted.
        let discarding = self.discarding.contains_key(id);
        let resp = ui.add_enabled_ui(!discarding, |ui| widgets::button(ui, &label, Kind::Primary, resume_w)).inner;
        let tip = if p.total > 0 {
            fmt(tl!("{done} of {total} downloaded"), &[("done", &widgets::human_bytes(p.done)), ("total", &widgets::human_bytes(p.total))])
        } else {
            fmt(tl!("{done} downloaded"), &[("done", &widgets::human_bytes(p.done))])
        };
        if resp.on_hover_text(tip).clicked() && !discarding {
            self.resume_app(id);
        }
        if widgets::glyph_button(ui, widgets::Glyph::Close, tl!("Discard download")).clicked() {
            // The download this card shows, not one the backend reported after it.
            self.discard_shown_download(id, p.id);
        }
        if show_pin {
            self.pin_toggle_button(ui, entry);
        }
        self.menu(ui, entry, status, links_in_menu, allow_reorder);
        true
    }

    /// What the main button does: open, install/update, retry, plain download, or nothing.
    fn primary_button(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str, status: &AppStatus, main_w: f32, place: Place) {
        match self.primary_action(entry, status) {
            Primary::Install => {
                if self.size_hint(widgets::button(ui, tl!("Install"), Kind::Primary, main_w), entry).clicked() {
                    self.install_app(id);
                }
            }
            update @ (Primary::Retry(..) | Primary::Update(_)) => {
                if let Some(labels) = UpdateLabels::of(update) {
                    self.update_button(ui, entry, status, &labels, main_w, place);
                }
            }
            Primary::SelectedVersion { tag, checked, retry } if entry.installed.is_some() => {
                self.chosen_beside_open(ui, entry, &tag, checked, retry, main_w);
            }
            Primary::SelectedVersion { tag, checked, retry } => {
                let label =
                    fmt(if retry { tl!("Retry install of version {version}") } else { tl!("Install version {version}") }, &[("version", &tag)]);
                let resp = ui.add_enabled_ui(checked, |ui| widgets::button(ui, &label, Kind::Primary, main_w)).inner;
                let resp = match self.version_refusal(entry, &tag) {
                    Some(why) => resp.on_disabled_hover_text(why),
                    None => resp,
                };
                let resp = if checked { self.size_hint(resp, entry) } else { resp };
                if resp.clicked() {
                    self.retry_chosen(id, &tag);
                }
            }
            Primary::Open => {
                if widgets::button(ui, tl!("Open"), Kind::Secondary, main_w).clicked() {
                    self.launch_app(id);
                }
            }
            Primary::Download(url) => {
                let label = match self.platform {
                    Some(p) => fmt(tl!("Download for {os}"), &[("os", p.os.label())]),
                    None => tl!("Download").into(),
                };
                if self.size_hint(widgets::button(ui, &label, Kind::Primary, main_w), entry).clicked() {
                    widgets::open_external_link(ui.ctx(), &url);
                }
            }
            Primary::Unavailable(label) => {
                ui.add_enabled_ui(false, |ui| widgets::button(ui, label, Kind::Secondary, main_w));
            }
        }
    }

    /// A chosen version that isn't the installed copy: Open stays the main action, with "Install
    /// version X" beside it, as for an update, disabled with the reason on hover while it can't go
    /// ahead (#1616). Where the two don't fit side by side, an install that would go ahead shows
    /// alone, as an update does, and one that wouldn't leaves Open alone: a refused install never
    /// takes the place of Open. Open is in the `⋯` menu either way.
    fn chosen_beside_open(&mut self, ui: &mut Ui, entry: &AppEntry, tag: &str, checked: bool, retry: bool, main_w: f32) {
        let id = entry.app.id;
        let install = fmt(if retry { tl!("Retry install of version {version}") } else { tl!("Install version {version}") }, &[("version", tag)]);
        let short = if retry { tl!("Retry") } else { tl!("Install") };
        let open = entry.installed_label().map_or_else(|| tl!("Open").to_string(), |v| fmt(tl!("Open {version}"), &[("version", &v)]));
        let why = self.version_refusal(entry, tag);
        let explain = |resp: egui::Response| match &why {
            Some(why) => resp.on_disabled_hover_text(why),
            None => resp,
        };
        if let Some(split) = widgets::split_layout(ui, main_w, &[&open, tl!("Open")], &[&install, short], false) {
            let (opened, installed) = widgets::split_button(
                ui,
                widgets::Half { label: &open, kind: Kind::Secondary, enabled: true },
                widgets::Half { label: &install, kind: Kind::Primary, enabled: checked },
                split,
            );
            if opened.clicked() {
                self.launch_app(id);
            }
            let installed = explain(installed);
            if checked && self.size_hint(installed, entry).clicked() {
                self.retry_chosen(id, tag);
            }
        } else if checked {
            let resp = widgets::labelled_button(ui, fitted(ui, &install, &[short], main_w), &install, Kind::Primary, main_w);
            if self.size_hint(resp, entry).clicked() {
                self.retry_chosen(id, tag);
            }
        } else if widgets::labelled_button(ui, fitted(ui, &open, &[tl!("Open")], main_w), &open, Kind::Secondary, main_w).clicked() {
            self.launch_app(id);
        }
    }

    /// The button that installs an update (`update`). While the update waits, an installed copy
    /// can still be opened as it is: an Open half, naming its version where there's room, sits
    /// before the update half, or above it in a table row too narrow for both side by side. Where
    /// they don't fit at all, the update button shows alone and Open stays in the `⋯` menu.
    fn update_button(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, update: &UpdateLabels, main_w: f32, place: Place) {
        let id = entry.app.id;
        if let Some((open, about)) = open_labels(entry, status)
            && let Some(split) = update_split(ui, place, main_w, &open, update)
        {
            let (open, install) = widgets::split_button(
                ui,
                widgets::Half { label: &about, kind: Kind::Secondary, enabled: true },
                widgets::Half { label: &update.label, kind: Kind::Primary, enabled: true },
                split,
            );
            if open.on_hover_text(&about).clicked() {
                self.launch_app(id);
            }
            let install = match update.tip {
                Some(tip) => install.on_hover_text(tip),
                None => install,
            };
            if self.size_hint(install, entry).clicked() {
                self.install_app(id);
            }
            return;
        }
        // Shortened to fit, it is still read out in full.
        let resp = widgets::labelled_button(ui, fitted(ui, &update.label, &update.shorter, main_w), &update.label, Kind::Primary, main_w);
        let resp = match update.tip {
            Some(tip) => resp.on_hover_text(tip),
            None => resp,
        };
        if self.size_hint(resp, entry).clicked() {
            self.install_app(id);
        }
    }

    /// The card's "…" menu. Backend commands are queued at the action boundary; dialog, settings and
    /// external-link actions happen inline. "Download again" appears
    /// only for a kept download in a ready available/update state and waits for deletion before installing;
    /// `links` adds the website/repository/releases rows, which the details drawer omits because it
    /// shows them as buttons.
    fn menu(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, links: bool, allow_reorder: bool) {
        self.menu_sized(ui, entry, status, links, allow_reorder, theme::CONTROL_H);
    }

    fn menu_sized(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, links: bool, allow_reorder: bool, size: f32) {
        let id = entry.app.id.to_string();
        let manage = self.caps.manage_apps;
        let reveal = self.caps.reveal_label;
        widgets::more_menu(ui, entry.app.name, size, |ui| {
            let installed = manage && status.is_installed();
            if installed {
                self.menu_open(ui, &id);
            }
            if entry.release().is_some() && ui.button(tl!("Release notes")).clicked() {
                self.dialog = Some(Dialog::Notes(id.clone()));
                ui.close();
            }
            if ui.button(tl!("Choose version")).clicked() {
                self.open_versions(&id);
                ui.close();
            }
            self.menu_pin(ui, entry, &id, allow_reorder);
            // Only where Install would download: an up-to-date app would be reinstalled.
            let can_download_again =
                manage && entry.ready && entry.paused.is_none() && matches!(status, AppStatus::Available | AppStatus::UpdateAvailable);
            if can_download_again && ui.button(tl!("Download again")).clicked() {
                self.download_again(&id, entry.ready_id);
                ui.close();
            }
            if installed {
                self.menu_installed(ui, entry, status, reveal);
            }
            if !manage {
                self.menu_downloads(ui, entry);
            }
            // The drawer shows the links as buttons, so its menu leaves them out (but keeps Hide).
            if links {
                ui.separator();
                let link = |ui: &mut Ui, label: &str, url: String| {
                    if ui.button(label).clicked() {
                        widgets::open_external_link(ui.ctx(), &url);
                        ui.close();
                    }
                };
                link(ui, tl!("Website"), entry.app.website());
                link(ui, tl!("GitHub repository"), entry.app.repo_url());
                link(ui, tl!("All releases"), entry.app.releases_url());
            }
            self.menu_hide(ui, entry, &id);
        });
    }

    /// Pin — or unpin — the app at the top of the list. Hidden apps are not offered Pin to top
    /// (they can still Unpin if somehow still pinned). Move up/down only where reordering is
    /// allowed (grid/table), same rule as the drag grip.
    fn menu_pin(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str, allow_reorder: bool) {
        ui.separator();
        let pinned = self.settings.is_pinned(entry.app.id);
        let hidden = self.settings.hidden.contains(entry.app.id);
        if pinned {
            if ui.button(tl!("Unpin")).clicked() {
                self.settings.unpin_app(id);
                ui.close();
            }
            if allow_reorder {
                // Neighbors must be on screen under the current search/filter — catalog presence alone
                // would let Move skip over a filtered pin with no visible change.
                let visible: std::collections::HashSet<&str> = self.visible_ids().into_iter().collect();
                let known = |pid: &str| visible.contains(pid);
                // Up: into the slot before the neighbour above; down: into the slot after the one below.
                let up = self.settings.pinned_neighbor(id, -1, known);
                let down = self.settings.pinned_neighbor(id, 1, known).map(|j| j + 1);
                for (slot, label) in [(up, tl!("Move up")), (down, tl!("Move down"))] {
                    if let Some(slot) = slot
                        && ui.button(label).clicked()
                    {
                        self.settings.reorder_pinned_to(id, slot);
                        ui.close();
                    }
                }
            }
        } else if !hidden && ui.button(tl!("Pin to top")).clicked() {
            self.settings.pin_app(id);
            ui.close();
        }
    }

    pub(crate) fn menu_open(&mut self, ui: &mut Ui, id: &str) {
        if ui.button(tl!("Open")).clicked() {
            self.launch_app(id);
            ui.close();
        }
    }

    /// Installed-copy commands shared by the actions menu and details drawer.
    pub(crate) fn menu_installed(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, reveal: &'static str) {
        let id = entry.app.id;
        if ui.button(tl!("Launch options…")).clicked() {
            let flags = self.settings.launch_flags.get(id).cloned().unwrap_or_default();
            self.dialog = Some(Dialog::LaunchFlags { app: id.to_string(), flags });
            ui.close();
        }
        if ui.button(t(reveal)).clicked() {
            self.act_command(Command::Reveal { app: id.to_string() });
            ui.close();
        }
        if self.caps.desktop_shortcuts && ui.button(tl!("Add desktop shortcut")).clicked() {
            self.act_command(Command::CreateDesktopShortcut { app: id.to_string() });
            ui.close();
        }
        if *status == AppStatus::UpToDate && entry.installs_here(self.platform) && ui.button(tl!("Reinstall")).clicked() {
            self.install_app(id);
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new(tl!("Uninstall…")).color(Tokens::get(ui.ctx()).bad)).clicked() {
            self.dialog = Some(Dialog::ConfirmUninstall(id.to_string()));
            ui.close();
        }
    }

    /// Where the system manages installs: a plain-download item per format this platform can
    /// have that the app publishes. Nothing shows when the app has nothing this platform wants.
    fn menu_downloads(&self, ui: &mut Ui, entry: &AppEntry) {
        let Some(r) = entry.release() else { return };
        let Some(p) = self.platform else { return };
        let stems: Vec<&str> = entry.app.stems().collect();
        let options: Vec<(String, String)> = p
            .download_kinds()
            .iter()
            .filter_map(|k| {
                pick_asset(r, &stems, p, &[*k])
                    .map(|(a, _)| (format!("{} · {}", crate::i18n::t(k.label()), widgets::human_bytes(a.size)), a.url.clone()))
            })
            .collect();
        if !options.is_empty() {
            ui.separator();
            for (label, url) in options {
                if ui.button(label).clicked() {
                    widgets::open_external_link(ui.ctx(), &url);
                    ui.close();
                }
            }
        }
    }

    /// Hide — or unhide — the app, keeping the Hidden filter sane when the hidden set empties.
    /// Hiding also clears a pin so a hidden app cannot float back into the main list.
    fn menu_hide(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str) {
        ui.separator();
        let hidden = self.settings.hidden.contains(entry.app.id);
        if ui.button(if hidden { tl!("Unhide App") } else { tl!("Hide App") }).clicked() {
            if hidden {
                self.settings.hidden.remove(entry.app.id);
                if self.settings.hidden.is_empty() && self.settings.filter == Filter::Hidden {
                    self.settings.filter = Filter::All;
                }
            } else {
                self.settings.unpin_app(id);
                self.settings.hidden.insert(id.to_string());
            }
            ui.close();
        }
    }
}

/// Which half of a pin drop target decides insert-before vs insert-after.
#[derive(Clone, Copy, Debug)]
enum PinDropAxis {
    /// Grid cards: left/right of the card.
    Horizontal,
    /// Table rows: above/below the row midline.
    Vertical,
}

/// The pages the toolbar's toggle offers, in order: the Craft App Suite, then Fonts (desktop only).
fn pages() -> Vec<(Page, widgets::Cell<'static>)> {
    let mut pages = vec![(Page::Apps, widgets::Cell { label: tl!("Apps"), tip: tl!("Craft App Suite"), count: None })];
    if cfg!(not(target_arch = "wasm32")) {
        pages.push((Page::Fonts, widgets::Cell { label: tl!("Fonts"), tip: tl!("Fonts for every Craft app"), count: None }));
    }
    pages.push((Page::Extensions, widgets::Cell { label: tl!("Extensions"), tip: tl!("Extensions"), count: None }));
    pages
}

/// What the grid's sort dropdown offers: the order and, for names, which way. The installed apps
/// always sit above the rest.
const GRID_SORTS: [(SortKey, bool); 4] = [(SortKey::Name, false), (SortKey::Name, true), (SortKey::Released, true), (SortKey::Frequent, true)];

/// Which of [`GRID_SORTS`] the settings come to. Anything else (the old suite order, a table
/// column) reads as Name, A to Z.
pub(crate) fn grid_sort_now(s: &crate::settings::Settings) -> (SortKey, bool) {
    match s.sort {
        SortKey::Name => (SortKey::Name, s.sort_descending),
        SortKey::Released => (SortKey::Released, true),
        SortKey::Frequent => (SortKey::Frequent, true),
        _ => (SortKey::Name, false),
    }
}

fn grid_sort_label((key, descending): (SortKey, bool)) -> &'static str {
    match (key, descending) {
        (SortKey::Released, _) => tl!("Recently updated"),
        (SortKey::Frequent, _) => tl!("Frequently used"),
        (_, true) => tl!("Name (Z–A)"),
        _ => tl!("Name (A–Z)"),
    }
}

/// "0.4.1 installed → 0.5.0 released · Oct 8, 2026" and friends.
pub(crate) fn version_line(e: &AppEntry, status: &AppStatus) -> String {
    let released = e.release().and_then(|r| r.published_at).map(|at| format!(" · {}", date_text(at))).unwrap_or_default();
    let inst_ver = e.installed.as_ref().and_then(|i| i.version.as_ref().map(ToString::to_string));
    let latest = e.latest_label();
    match (status, inst_ver.as_deref(), latest.as_deref()) {
        (AppStatus::UpdateAvailable, Some(i), Some(l)) => {
            format!("{}{released}", fmt(tl!("{version} installed → {latest} released"), &[("version", i), ("latest", l)]))
        }
        (AppStatus::UpToDate, Some(i), _) => format!("{}{released}", fmt(tl!("Version {version}"), &[("version", i)])),
        (_, Some(i), Some(l)) => fmt(tl!("{installed} installed · latest {latest}"), &[("installed", i), ("latest", l)]),
        (_, None, Some(l)) if e.installed.is_some() => fmt(tl!("Installed · latest {latest}"), &[("latest", l)]),
        (_, Some(i), None) => fmt(tl!("Version {version} installed"), &[("version", i)]),
        (_, None, None) if e.installed.is_some() => tl!("Installed").to_string(),
        (_, None, Some(l)) => format!("{}{released}", fmt(tl!("Version {latest}"), &[("latest", l)])),
        (AppStatus::NoRelease, None, None) if e.app.has_separate_nightly_channel() => tl!("Available in Developer Builds").to_string(),
        (AppStatus::NoRelease, None, None) => tl!("No release published yet").to_string(),
        _ => " ".to_string(),
    }
}

/// The launcher's own download for this platform. `flatpak` is whether this copy runs as a
/// Flatpak; such a copy's download stays the `.flatpak` bundle — offering it an AppImage (or a
/// `.deb`) would point at replacing the sandboxed install with a different one.
pub(crate) fn launcher_download(r: &artcraft_launcher_core::Release, p: artcraft_launcher_core::Platform, flatpak: bool) -> Option<String> {
    launcher_asset(r, p, flatpak).map(|a| a.url.clone())
}

/// The asset behind [`launcher_download`].
pub(crate) fn launcher_asset(
    r: &artcraft_launcher_core::Release,
    p: artcraft_launcher_core::Platform,
    flatpak: bool,
) -> Option<&artcraft_launcher_core::release::Asset> {
    use artcraft_launcher_core::PackageKind;
    let kinds: &[PackageKind] = match p.os {
        artcraft_launcher_core::Os::Linux if flatpak => &[PackageKind::Flatpak],
        artcraft_launcher_core::Os::Linux => &[PackageKind::AppImage, PackageKind::Deb],
        _ => p.default_kinds(),
    };
    pick_asset(r, &[artcraft_launcher_core::catalog::LAUNCHER_ID], p, kinds).map(|(a, _)| a)
}

/// Shows `text` under `response` on hover, and makes it a Tab stop that shows the same text while
/// it has the keyboard focus. `response` must sense [`egui::Sense::FOCUSABLE`] from its first
/// registration: egui drops the focus of an id also registered without it.
fn details_tooltip(response: egui::Response, text: String) -> egui::Response {
    if response.has_focus() {
        response.show_tooltip_text(text);
        response
    } else {
        response.on_hover_text(text)
    }
}

/// The one-line details of what stopped an update. The line is cut to the card's width, so the
/// full text is in the tooltip, which the keyboard reaches too: the line is a Tab stop.
fn blocker_details_label(ui: &mut egui::Ui, details: String, color: egui::Color32) -> egui::Response {
    let label = egui::Label::new(RichText::new(&details).size(12.0).color(color))
        .truncate()
        .show_tooltip_when_elided(false)
        .sense(egui::Sense::hover() | egui::Sense::FOCUSABLE);
    details_tooltip(ui.add(label), details)
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::catalog::LAUNCHER_ID;
    use artcraft_launcher_core::{Arch, Asset, Platform, Release};

    fn release() -> Release {
        let asset = |name: &str| Asset { name: name.into(), size: 0, url: format!("https://dl.example/{name}"), sha256: None };
        Release {
            tag: "v0.4.1".into(),
            version: None,
            name: "ArtCraft Launcher v0.4.1".into(),
            published_at: None,
            html_url: "https://github.com/storytold/craft-launcher/releases/tag/v0.4.1".into(),
            notes: String::new(),
            prerelease: false,
            assets: vec![
                asset(&format!("{LAUNCHER_ID}-0.4.1-linux-x86_64.flatpak")),
                asset(&format!("{LAUNCHER_ID}-0.4.1-linux-x86_64.AppImage")),
                asset(&format!("{LAUNCHER_ID}-0.4.1-linux-x86_64.deb")),
            ],
        }
    }

    fn platform() -> Platform {
        Platform { os: artcraft_launcher_core::Os::Linux, arch: Arch::X64 }
    }

    /// A backend that manages apps and ignores every command.
    struct Managing;
    impl artcraft_launcher_core::protocol::Backend for Managing {
        fn send(&mut self, _: Command) {}
        fn poll(&mut self) -> Vec<artcraft_launcher_core::protocol::Event> {
            Vec::new()
        }
        fn capabilities(&self) -> artcraft_launcher_core::protocol::Capabilities {
            artcraft_launcher_core::protocol::Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            Some(platform())
        }
        fn now(&self) -> i64 {
            0
        }
    }

    #[test]
    fn a_named_retry_that_cannot_run_leaves_the_update_on_the_button() {
        use artcraft_launcher_core::protocol::LatestRelease;
        let settings = crate::settings::Settings { language: "en".into(), notify: false, ..Default::default() };
        let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(Managing), settings);
        let id = "photocraft";
        let entry = ui.entries.iter_mut().find(|e| e.app.id == id).unwrap();
        entry.detected = true;
        entry.installable = Some(true);
        entry.installed = Some(artcraft_launcher_core::Installed {
            version: artcraft_launcher_core::version::parse("0.5.0"),
            source: artcraft_launcher_core::InstallSource::Msi,
            location: String::new(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        });
        entry.latest = Some(LatestRelease::Found(Release {
            tag: "v0.6.0".into(),
            version: artcraft_launcher_core::version::parse("0.6.0"),
            ..Default::default()
        }));
        ui.chosen_installs.insert(id.into(), Command::InstallChosen { app: id.into(), tag: "v0.4.0".into(), fallback: None });
        ui.chosen_retry_allowed.insert(id.into(), Some(false));
        let entry = ui.entries.iter().find(|e| e.app.id == id).unwrap().clone();
        let status = entry.status(Some(platform()), true);
        assert_eq!(status, AppStatus::UpdateAvailable);
        assert!(matches!(ui.primary_action(&entry, &status), Primary::Update(_)), "a disabled named retry hides the update");

        // The named retry's failure stays with it: the update is not offered as a retry of it.
        use artcraft_launcher_core::protocol::{Blocker, InstallFailure};
        let mut entry = entry;
        entry.blocked = Some(InstallFailure { blocker: Blocker::AppOpen, details: "v0.4.0".into() });
        assert!(matches!(ui.primary_action(&entry, &status), Primary::Update(_)), "the named failure made the update a retry");
        assert!(ui.shown_blocker(&entry, &status).is_none(), "the card shows the named failure beside the update");
    }

    #[test]
    fn a_named_blocker_does_not_name_resume_for_an_ordinary_paused_download() {
        use artcraft_launcher_core::protocol::{Blocker, InstallFailure, PausedDownload};
        let settings = crate::settings::Settings { language: "en".into(), notify: false, ..Default::default() };
        let mut ui = LauncherUi::new(&egui::Context::default(), Box::new(Managing), settings);
        let id = "photocraft";
        let paused = Some(PausedDownload { done: 7, total: 64, id: 3 });
        // A request by name is held and its attempt was blocked; then an ordinary download paused.
        ui.install_chosen(id, "v0.4.0".into(), None);
        ui.chosen_retry_allowed.insert(id.into(), Some(true));
        ui.handle(artcraft_launcher_core::protocol::Event::Paused { app: id.into(), download: paused, chosen: None });
        assert!(ui.chosen_installs.contains_key(id), "the request by name is still held");
        let mut entry = ui.entries.iter().find(|e| e.app.id == id).unwrap().clone();
        entry.paused = paused;
        entry.blocked = Some(InstallFailure { blocker: Blocker::AppOpen, details: "v0.4.0".into() });
        let status = entry.status(Some(platform()), true);
        assert!(!ui.held_request_matches_shown_download(id));
        assert!(ui.shown_blocker(&entry, &status).is_none(), "Resume was named for a blocker from another download");

        // The same blocker from an ordinary attempt names Resume.
        ui.chosen_retry_allowed.remove(id);
        assert!(matches!(ui.shown_blocker(&entry, &status), Some((_, model::TryAgain::Resume))));
    }

    #[test]
    fn the_blocker_details_line_shows_its_full_text_on_hover() {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let details = "1603 \u{b7} C:\\Temp\\installer.log".to_string();
        let mut open = false;
        for frame in 0..4 {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::PointerMoved(egui::pos2(20.0, 10.0)));
            ctx.run_ui(input, |ui| {
                let response = blocker_details_label(ui, details.clone(), egui::Color32::GRAY);
                if frame == 3 {
                    open = response.is_tooltip_open();
                }
            })
            .drop_without_applying_deltas();
        }
        assert!(open, "hovering the details line must open a tooltip");
    }

    #[test]
    fn the_table_blocker_badge_takes_the_keyboard_focus() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let setup = |ctx: &egui::Context| crate::theme::install_fonts(ctx, None);
        let mut harness = egui_kittest::Harness::builder().with_context_setup(setup).build_ui_state(
            |ui, focused: &mut bool| {
                let _ = ui.button("Before");
                let sense = egui::Sense::hover() | egui::Sense::FOCUSABLE;
                let badge = widgets::badge_sensing(ui, "Couldn't install", egui::Color32::GRAY, sense);
                *focused = details_tooltip(badge, "1603 \u{b7} C:\\Temp\\installer.log".into()).has_focus();
            },
            false,
        );
        harness.run_steps(2);
        harness.get_by_label("Before").focus();
        harness.run_steps(2);
        assert!(harness.get_by_label("Before").accesskit_node().is_focused());
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        assert!(*harness.state(), "Tab must reach the badge that holds the blocker details");
    }

    #[test]
    fn the_blocker_details_line_takes_the_keyboard_focus() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let setup = |ctx: &egui::Context| crate::theme::install_fonts(ctx, None);
        let mut harness = egui_kittest::Harness::builder().with_context_setup(setup).build_ui_state(
            |ui, focused: &mut bool| {
                let _ = ui.button("Before");
                *focused = blocker_details_label(ui, "1603 \u{b7} C:\\Temp\\installer.log".into(), egui::Color32::GRAY).has_focus();
            },
            false,
        );
        harness.run_steps(2);
        harness.get_by_label("Before").focus();
        harness.run_steps(2);
        assert!(harness.get_by_label("Before").accesskit_node().is_focused());
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        assert!(*harness.state(), "Tab must reach the details line");
    }

    #[test]
    fn a_cut_off_details_line_shows_its_full_text_once() {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let details = format!("1603 \u{b7} {}", "C:\\Temp\\installer\\".repeat(20));
        let mut copies = 0;
        for frame in 0..4 {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::PointerMoved(egui::pos2(20.0, 10.0)));
            let output = ctx.run_ui(input, |ui| {
                ui.set_max_width(120.0);
                blocker_details_label(ui, details.clone(), egui::Color32::GRAY);
            });
            if frame == 3 {
                copies = output
                    .shapes
                    .iter()
                    .filter(|clipped| matches!(&clipped.shape, egui::Shape::Text(text) if !text.galley.elided && text.galley.job.text == details))
                    .count();
            }
            output.drop_without_applying_deltas();
        }
        assert_eq!(copies, 1, "the tooltip of a cut-off line must hold one copy of the text");
    }

    /// A retry with too little room for any of its labels still says Retry, as the card tells the
    /// person to press, and never falls back to a plain Install, Update or Reinstall.
    #[test]
    fn a_retry_with_no_room_still_says_retry() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, None);
        let mut shown = Vec::new();
        // Fonts installed in a pass take effect in the next one.
        ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for shorter in [retry_shorter(&[]), retry_shorter(&[tl!("Retry update")])] {
                shown.push(fitted(ui, "Retry update to 0.12.0", &shorter, 0.0));
            }
            // With room, the longest label that fits is still chosen first.
            shown.push(fitted(ui, "Retry update to 0.12.0", &retry_shorter(&[tl!("Retry update")]), 10_000.0));
        })
        .drop_without_applying_deltas();
        assert_eq!(shown, ["Retry", "Retry", "Retry update to 0.12.0"]);
    }

    #[test]
    fn a_flatpak_copy_of_the_launcher_gets_the_bundle() {
        let url = launcher_download(&release(), platform(), true).unwrap();
        assert_eq!(url, format!("https://dl.example/{LAUNCHER_ID}-0.4.1-linux-x86_64.flatpak"));
    }

    #[test]
    fn a_plain_linux_copy_still_gets_the_appimage() {
        let url = launcher_download(&release(), platform(), false).unwrap();
        assert_eq!(url, format!("https://dl.example/{LAUNCHER_ID}-0.4.1-linux-x86_64.AppImage"));
    }
}
