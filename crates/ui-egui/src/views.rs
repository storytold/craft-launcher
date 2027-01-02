//! The header, toolbar, footer, the grid of cards and the table, laid out like the apps page on
//! getartcraft.com: hairline cells, mono labels and square controls.

use crate::controls::Controls as _;
use artcraft_launcher_core::catalog::AppKind;
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::{Command, JobPhase};
use artcraft_launcher_core::status::AppStatus;
use artcraft_launcher_core::{PackageKind, time};
use egui::{Color32, CornerRadius, Rect, RichText, Sense, Stroke, Ui, vec2};

use crate::app::{Dialog, LauncherUi, Page, TitleBar};
use crate::i18n::{current, fmt, t, tn, tr_ctx};
use crate::model::{self, AppEntry};
use crate::search_scope::{self, Scope};
use crate::settings::{Filter, SortKey, ViewMode};
use crate::theme::{self, Tokens, rgb, tint};
use crate::widgets::{self, Kind};

/// The height of one result row in the search popup.
const SEARCH_ROW_H: f32 = 52.0;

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
pub(crate) fn ago_text(secs: i64, now: i64) -> String {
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

/// Translate an absolute date ("Oct 8, 2026" → "8 окт. 2026") into the current language, on this
/// computer's calendar (`local_time`). Every date the launcher shows is written by this.
pub(crate) fn date_text(secs: i64) -> String {
    let (y, m, d) = crate::local_time::civil(secs);
    civil_date_text(y, m, d)
}

/// A calendar day written like every other date in the launcher. For days that are not instants,
/// such as a nightly build's date, which must not move with the time zone.
pub(crate) fn civil_date_text(y: i64, m: u32, d: u32) -> String {
    let month = tr_ctx(current(), "month", time::month_short_en(m));
    fmt(tl!("{month} {day}, {year}"), &[("month", month), ("day", &d.to_string()), ("year", &y.to_string())])
}

/// What the main button of an app does.
enum Primary {
    Install,
    /// The download is already here; only the install step is left. Carries the button's label
    /// and shorter ones for when it doesn't fit.
    Retry(String, Vec<&'static str>),
    Update(String),
    /// A pinned release only installs after the backend has checked that exact tag.
    SelectedVersion {
        tag: String,
        checked: bool,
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
            Primary::Retry(label, shorter) => {
                Some(Self { label, shorter, tip: Some(tl!("The download is still here. It's checked again, then installed.")) })
            }
            Primary::Update(v) => Some(Self { label: fmt(tl!("Update to {v}"), &[("v", &v)]), shorter: vec![tl!("Update")], tip: None }),
            _ => None,
        }
    }
}

/// The look of the button `UpdateLabels` names. Solid in the Classic theme only where it installs
/// an update: Retry install, for an app that is not installed yet, is a first install.
fn update_kind(status: &AppStatus) -> Kind {
    if *status == AppStatus::UpdateAvailable { Kind::Update } else { Kind::Primary }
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
    if place == Place::Card {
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

/// The height of a table row.
const TABLE_ROW_H: f32 = crate::table::ROW_H;

/// Height of the redesigned top header bar.
pub(crate) const HEADER_H: f32 = 62.0;

pub(crate) fn header_height(_ctx: &egui::Context) -> f32 {
    HEADER_H
}

/// Height of the footer bar.
pub(crate) const FOOTER_H: f32 = 34.0;

/// Room macOS's traffic lights take at the left of the header.
const TRAFFIC_LIGHTS_W: f32 = 72.0;
/// Minimum inline width needed to keep global search inside the top header bar.
const MIN_HEADER_SEARCH_W: f32 = 200.0;

fn header_page_choices(nightly_visible: bool, extensions: bool) -> Vec<(Option<Page>, widgets::Cell<'static>)> {
    let mut choices: Vec<_> = pages(extensions).into_iter().map(|(page, cell)| (Some(page), cell)).collect();
    if nightly_visible {
        choices.insert(1, (None, widgets::Cell { label: tl!("Nightly"), tip: tl!("Developer Builds"), count: None }));
    }
    choices
}

/// How far the header is into its wide layout: 0 at 1024 points and below, 1 from 1200, linear
/// between, so the brand column and tab widths ease in instead of jumping at one width.
fn header_wide_ramp(width: f32) -> f32 {
    ((width - 1024.0) / (1200.0 - 1024.0)).clamp(0.0, 1.0)
}

/// Each tab's size; `ramp` ([`header_wide_ramp`]) scales the wide layout's minimum widths, which
/// never go below the label's own width plus padding ([`header_pages_width`]).
fn header_page_sizes(choices: &[(Option<Page>, widgets::Cell<'static>)], nightly_visible: bool, ramp: f32) -> Vec<egui::Vec2> {
    choices
        .iter()
        .map(|(page, _)| {
            let min_w = ramp
                * match (page, nightly_visible) {
                    (Some(Page::Apps), true) => 78.0,
                    (None, true) => 85.0,
                    (Some(Page::Fonts), true) => 76.0,
                    (Some(Page::Extensions), true) => 110.0,
                    (Some(Page::Apps), false) => 106.0,
                    (Some(Page::Fonts), false) => 89.0,
                    (Some(Page::Extensions), false) => 154.0,
                    (None, false) => 85.0,
                };
            vec2(min_w, 38.0)
        })
        .collect()
}

fn header_pages_width(ui: &Ui, choices: &[(Option<Page>, widgets::Cell<'static>)], sizes: &[egui::Vec2]) -> f32 {
    choices
        .iter()
        .zip(sizes)
        .map(|((_, cell), min)| {
            let text_w = widgets::button_label(ui, cell.label).size().x;
            (text_w + 24.0).max(min.x)
        })
        .sum()
}

impl LauncherUi {
    /// The header bar; with a custom or macOS title bar it is also the window's title bar.
    /// Returns whether global search fit inline in the header (false means the caller renders
    /// global search in a full-width row below the header).
    pub(crate) fn header(&mut self, ui: &mut Ui, bar: TitleBar) -> bool {
        let t = Tokens::get(ui.ctx());
        let h = HEADER_H;
        let width = ui.available_width();
        let wide_desktop = width >= 1200.0;
        let nightly_visible = self.nightly_tab_visible();
        let choices = header_page_choices(nightly_visible, self.flags.extensions);
        let ramp = header_wide_ramp(width);
        let tab_sizes = header_page_sizes(&choices, nightly_visible, ramp);
        let tabs_w = header_pages_width(ui, &choices, &tab_sizes);
        let logo_style = self.theme_layout_shown().logo;
        let logo = crate::brand::size(logo_style, false);
        let side_pad: f32 = if bar == TitleBar::MacOs {
            8.0
        } else if width >= 1024.0 {
            40.0
        } else if width >= 768.0 {
            24.0
        } else {
            16.0
        };
        let right_inset = if bar == TitleBar::Custom {
            0.0
        } else {
            (width - crate::catalog_layout::CatalogLayout::new(width, self.settings.icon_size).rail) / 2.0
        };
        let utility = 40.0;
        let win_gap = 8.0 + 8.0 * ramp;
        let utility_w = 36.0 * 2.0 - widgets::JOINED_OVERLAP;
        let right_w = right_inset + utility_w + if bar == TitleBar::Custom { widgets::window_buttons_width() + win_gap } else { 0.0 };
        let mac_w = if bar == TitleBar::MacOs { TRAFFIC_LIGHTS_W } else { 0.0 };
        // The logo's inset and the brand column grow with `ramp` to the wide layout's 40 and 258.
        let logo_pad = side_pad + (40.0 - side_pad).max(0.0) * ramp;
        let narrow_brand_w = side_pad + logo.x + 16.0;
        let full_brand_w = narrow_brand_w + (258.0 - narrow_brand_w).max(0.0) * ramp;
        let compact_brand = !wide_desktop && mac_w + full_brand_w + tabs_w + 12.0 + right_w > width;
        let brand_w = if compact_brand { 48.0 } else { full_brand_w };
        if bar != TitleBar::Native {
            widgets::title_bar_drag(ui);
        }
        let mut header_has_search = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if bar == TitleBar::MacOs {
                ui.add_space(TRAFFIC_LIGHTS_W);
            }
            // The ArtCraft wordmark (or compact mark when narrow) in its own clickable home cell.
            let (cell, _) = ui.allocate_exact_size(vec2(brand_w, h), Sense::hover());
            let logo_rect = if compact_brand {
                Rect::from_center_size(cell.center(), crate::brand::size(logo_style, true))
            } else {
                let logo_center = egui::pos2(cell.left() + logo_pad + logo.x / 2.0, cell.center().y);
                Rect::from_center_size(logo_center, logo)
            };
            crate::brand::paint(ui, logo_style, compact_brand, logo_rect, &t);
            let home = ui.interact(cell, ui.scope_id().with("brand-home"), Sense::click());
            home.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("ArtCraft")));
            if home.has_focus() {
                widgets::paint_focus_ring(ui, logo_rect.expand(4.0), &t);
            }
            if home.clicked() {
                self.set_page(Page::Apps);
                self.nightly.active = false;
                self.detail = None;
                self.dialog = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(right_inset);
                if bar == TitleBar::Custom {
                    widgets::window_buttons(ui, h);
                    ui.add_space(win_gap);
                }
                let in_settings = matches!(self.dialog, Some(Dialog::Settings));
                if widgets::nav_icon_joined(ui, crate::icons::settings(), tl!("Settings"), utility, false, false, in_settings).clicked() {
                    self.dialog = Some(Dialog::Settings);
                }
                self.bell(ui, utility);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.available_width() + 0.5 < tabs_w {
                        self.header_page_menu(ui, &choices);
                    } else {
                        self.header_pages(ui, &choices, &tab_sizes);
                    }
                    let remaining = ui.available_width();
                    let gap = ((remaining - 480.0) * 0.5).max(12.0);
                    // The same gap on its right, so the field never runs up against the bell.
                    let field_width = (remaining - 2.0 * gap).min(480.0);
                    if field_width >= MIN_HEADER_SEARCH_W {
                        ui.add_space(gap);
                        self.apps_search(ui, field_width);
                        header_has_search = true;
                    }
                });
            });
        });
        header_has_search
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
        let compact = self.toolbar_row(ui, updates);
        if compact || ui.ctx().content_rect().width() < 1200.0 {
            self.toolbar_compact_row(ui, updates, compact);
        }
    }

    fn origin_tabs(&mut self, ui: &mut Ui) {
        if !self.settings.hide_community_apps {
            let options = [(None, tl!("All apps")), (Some(AppKind::Official), tl!("ArtCraft")), (Some(AppKind::Community), tl!("Community"))];
            let cells = options.map(|(kind, label)| (kind, widgets::Cell { label, tip: label, count: None }));
            let sizes = if ui.available_width() >= 680.0 { [96.0, 80.0, 136.0] } else { [0.0; 3] }.map(|width| vec2(width, crate::bar::h(ui)));
            widgets::cells_with_focus(ui, &mut self.origin_filter, &cells, 0.0, false, &sizes);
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
                    ui.caption(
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
                    JobPhase::Installing | JobPhase::Removing | JobPhase::Moving => (None, tl!("Installing, then restarting…").to_string()),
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

    /// The Apps toolbar's main row: origin tabs, optional hidden-apps toggle, update-all/refresh
    /// pair, and the view switcher. Returns whether Update all moves to a compact second row.
    fn toolbar_row(&mut self, ui: &mut Ui, updates: usize) -> bool {
        let mut compact = false;
        ui.horizontal(|ui| {
            if self.page != Page::Apps {
                return;
            }
            self.origin_tabs(ui);
            if self.settings.view == ViewMode::Grid && ui.ctx().content_rect().width() >= 1200.0 {
                ui.add_space(12.0);
                self.sort_picker(ui);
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
            let show_update = self.caps.manage_apps && updates > 0;
            // View (36) + gap (12) + Refresh (36), plus the measured localized Update all
            // caption and an allowance for the layout spacing.
            let update_width = widgets::button_width(ui, tl!("Update all"), 104.0);
            compact = show_update && ui.available_width() < 92.0 + update_width;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.view_menu(ui);
                ui.add_space((12.0 - ui.spacing().item_spacing.x).max(0.0));
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    self.refresh_button(ui);
                    if show_update && !compact {
                        ui.add_space(-widgets::JOINED_OVERLAP);
                        self.update_all_button(ui, updates);
                    }
                });
            });
        });
        compact
    }

    pub(crate) fn view_menu(&mut self, ui: &mut Ui) {
        use crate::settings::IconSize;
        let name = if self.settings.view == ViewMode::Table {
            "list"
        } else {
            match self.settings.icon_size {
                IconSize::Small => "grid-3x3",
                IconSize::Medium => "layout-grid",
                IconSize::Large => "square",
            }
        };
        // One click moves to the next view (#1803, decision 4); the tooltip names this one and the next.
        let label = |view: ViewMode, size: IconSize| match (view, size) {
            (ViewMode::Table, _) => tl!("Table"),
            (_, IconSize::Small) => tl!("Small"),
            (_, IconSize::Medium) => tl!("Medium"),
            (_, IconSize::Large) => tl!("Large"),
        };
        let current = label(self.settings.view, self.settings.icon_size);
        let (next_view, next_size) = crate::settings::next_view(self.settings.view, self.settings.icon_size);
        let response = crate::bar::view_button(ui, name, current, label(next_view, next_size));
        if response.clicked() {
            self.settings.view = next_view;
            self.settings.icon_size = next_size;
        }
        // Right-click still offers every view directly, for anyone who wants one without cycling. It
        // is drawn like the toolbar's Sort dropdown: an egui ComboBox list, which opens with the
        // app's own style (`StyleModifier::default()`) rather than egui's compact menu style.
        let open = if response.secondary_clicked() {
            Some(egui::SetOpenCommand::Bool(true))
        } else if response.clicked() {
            Some(egui::SetOpenCommand::Bool(false))
        } else {
            None
        };
        egui::Popup::menu(&response)
            .open_memory(open)
            .align(egui::RectAlign::BOTTOM_END)
            .style(egui::style::StyleModifier::default())
            .width(200.0)
            .show(|ui| {
                widgets::menu_rows(ui);
                ui.set_min_width(ui.available_width());
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for (density, name) in [(IconSize::Small, tl!("Small")), (IconSize::Medium, tl!("Medium")), (IconSize::Large, tl!("Large"))] {
                    if ui.choice(self.settings.view == ViewMode::Grid && self.settings.icon_size == density, name).clicked() {
                        self.settings.icon_size = density;
                        self.settings.view = ViewMode::Grid;
                        ui.close();
                    }
                }
                if ui.choice(self.settings.view == ViewMode::Table, tl!("Table")).clicked() {
                    self.settings.view = ViewMode::Table;
                    ui.close();
                }
            });
    }

    pub(crate) fn apps_search(&mut self, ui: &mut Ui, width: f32) {
        // The field moves between header and page body as the window narrows.
        let field_id = egui::Id::unique("apps-search");
        // Any modal in front (a dialog, the details drawer, a Nightly prompt, Extension Details)
        // keeps the shortcut and the results away from the page behind it. Settings is a page in
        // the window, not a modal, so the search works there and a result leaves it.
        let can_search = self.detail.is_none()
            && self.dialog.as_ref().is_none_or(|d| matches!(d, Dialog::Settings))
            && !self.nightly.consent_open
            && !self.nightly.uninstall_open()
            && !(self.page == Page::Extensions && self.extensions.detail_open())
            && !self.bell_open;
        if can_search && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            ui.memory_mut(|m| m.request_focus(field_id));
            self.search_open = true;
        }
        // Read before the field is drawn: a single-line field gives up its focus on the Enter it handles.
        let field_had_focus = ui.memory(|m| m.has_focus(field_id));
        let show_shortcut = width >= 220.0;
        let margin = egui::Margin { left: 32, right: if show_shortcut { 54 } else { 10 }, top: 0, bottom: 0 };
        let search_hint = if self.flags.extensions {
            tl!("Search apps, fonts, extensions")
        } else if cfg!(not(target_arch = "wasm32")) {
            tl!("Search apps, fonts")
        } else {
            tl!("Search apps")
        };
        let field = ui
            .add(
                egui::TextEdit::singleline(&mut self.search)
                    .id(field_id)
                    .hint_text(search_hint)
                    .desired_width(width)
                    .min_size(vec2(0.0, 38.0))
                    .align(egui::Align2::LEFT_CENTER)
                    .margin(margin),
            )
            .accessible_name(tl!("Search apps"));
        let t = Tokens::get(ui.ctx());
        if let Some(icon) = crate::icons::glyph("search") {
            egui::Image::new(icon)
                .tint(t.muted)
                .paint_at(ui, egui::Rect::from_center_size(egui::pos2(field.rect.left() + 16.0, field.rect.center().y), vec2(14.0, 14.0)));
        }
        if show_shortcut {
            let shortcut = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K));
            ui.painter().text(
                field.rect.right_center() - vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                shortcut,
                egui::FontId::new(11.0, theme::medium()),
                t.muted,
            );
        }
        if field.changed() || field.clicked() {
            self.search_open = true;
        }
        if !can_search {
            self.search_open = false;
        }
        let shown_id = field_id.with("results-shown");
        let rows_id = field_id.with("results-rows");
        // Keyboard focus that moves past the field and its results (Tab from the last row) hides the
        // results until focus returns to the field, so they stop handling Enter and the arrow keys.
        let layer_id = field_id.with("results-layer");
        let focus_left = {
            let rows = ui.data(|d| d.get_temp::<Vec<egui::Id>>(rows_id).unwrap_or_default());
            let popup = ui.data(|d| d.get_temp::<egui::LayerId>(layer_id));
            // A scope cell is in the popup too: focus on anything drawn in the popup's layer stays.
            let in_popup = |id: egui::Id| popup.is_some() && ui.ctx().read_response(id).map(|r| r.layer_id) == popup;
            ui.memory(|m| m.focused()).is_some_and(|id| id != field_id && !rows.contains(&id) && !in_popup(id))
        };
        if !self.search_open || focus_left {
            ui.data_mut(|d| d.insert_temp(shown_id, false));
            return;
        }
        let shown_before = ui.data(|d| d.get_temp::<bool>(shown_id).unwrap_or(false));
        let available = search_scope::available(self.flags.extensions);
        let (scope, query) = search_scope::split(&self.search, &available);
        let query = query.to_lowercase();
        // An empty field opens the popup for its scope buttons and lists nothing until there is a
        // query or a scope.
        let listing = scope.is_some() || !query.is_empty();
        let wanted = |section: Scope| listing && scope.is_none_or(|scope| scope == section);
        let heading = if query.is_empty() {
            scope.map_or_else(String::new, |scope| scope.label().to_owned())
        } else {
            fmt(tl!("Close matches for “{query}”"), &[("query", search_scope::split(&self.search, &available).1)])
        };
        let matches = if wanted(Scope::Apps) { self.search_app_matches(&query) } else { Vec::new() };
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
                .take(Scope::Apps.limit(scope, 4))
                .filter_map(|id| {
                    let entry = self.entry(id)?;
                    let description = tr_ctx(current(), id, entry.app.tagline).to_string();
                    Some((entry.app.name.to_owned(), description, Hit::App(id)))
                })
                .collect::<Vec<_>>(),
        )];
        #[cfg(not(target_arch = "wasm32"))]
        {
            if wanted(Scope::Fonts) {
                let fonts = self.fonts.search(ui.ctx(), &query, Scope::Fonts.limit(scope, 3));
                groups.push((tl!("Fonts"), fonts.into_iter().map(|(name, description)| (name.clone(), description, Hit::Font(name))).collect()));
            }
        }
        if self.flags.extensions && wanted(Scope::Extensions) {
            if !cfg!(target_arch = "wasm32") {
                self.extensions.load(ui.ctx(), self.backend.as_ref());
            }
            groups.push((
                tl!("Extensions"),
                self.extensions
                    .search(&query, Scope::Extensions.limit(scope, 3))
                    .into_iter()
                    .map(|(name, description)| (name.clone(), description, Hit::Extension(name)))
                    .collect(),
            ));
        }
        // A scope button pressed this frame: the scope it leaves the query with.
        let mut scope_pressed = None;
        // The pointer pressed a scope button, which took the keyboard from the field even when
        // the scope was already on.
        let mut scope_clicked = false;
        let mut retry_catalog = false;
        let mut popup_layer = None;
        // The popup's own node in the accessibility tree: the outermost `Ui` of its layer.
        let mut popup_node = None;
        let mut open = self.search_open;
        let hits: Vec<_> = groups.iter().flat_map(|(_, items)| items.iter()).collect();
        // While the fonts are still being read, nothing found is not yet "no match". A scope that
        // leaves the fonts out does not wait for them.
        #[cfg(not(target_arch = "wasm32"))]
        let pending = wanted(Scope::Fonts) && self.loading_fonts();
        #[cfg(target_arch = "wasm32")]
        let pending = false;
        // The same goes for the extension catalogue while its pages arrive, the first and the
        // later ones. A catalogue that could not be read, or was read only in part, is not "no
        // match" either: the results say why, with Retry.
        let catalog_wanted = self.flags.extensions && wanted(Scope::Extensions);
        let pending = pending || (catalog_wanted && self.extensions.more_pending());
        let catalog_error = self.extensions.load_error().or_else(|| self.extensions.part_failure()).filter(|_| catalog_wanted).map(str::to_owned);
        if field.changed() {
            self.search_index = 0;
        }
        self.search_index = self.search_index.min(hits.len().saturating_sub(1));
        // Focus that returns to the field (Cmd+K or a click) ends row navigation, so the next Down
        // starts from the highlighted row.
        if field.has_focus() {
            self.search_focused = false;
        }
        // A new query or a reopened popup starts the results at the top.
        let restart = field.changed() || !shown_before;
        // Enter opens the selected hit only from the search field; a focused hit row opens through
        // its own click, and a control outside the search keeps its own Enter.
        let field_enter = field_had_focus && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut selected = None;
        let mut ordinal = 0;
        let mut row_ids = Vec::new();
        // The rows scroll inside the room between the field and the window's bottom edge, less the
        // popup's gap, frame margins and (on the wide header) its heading.
        // That height is the popup's own, measured on the frame before; the sum stands in on the
        // first frame.
        let chrome_id = field_id.with("results-chrome");
        let chrome = ui.data(|d| d.get_temp::<f32>(chrome_id)).unwrap_or(4.0 + 16.0 + 8.0 + 64.0 + crate::density::control_h(ui));
        let mut rows_shown = 0.0;
        // At most six rows show at once, with the section headings that sit above them; the rest
        // scroll.
        let gap = ui.spacing().item_spacing.y;
        let (headings, _) = groups
            .iter()
            .filter(|(_, items)| !items.is_empty())
            .fold((0.0, 0), |(headings, rows), (_, items)| if rows < 6 { (headings + 1.0, rows + items.len()) } else { (headings, rows) });
        let six_rows = 6.0 * (SEARCH_ROW_H + gap) + headings * (ui.text_style_height(&egui::TextStyle::Small) + gap) - gap;
        let rows_height = (ui.ctx().content_rect().bottom() - field.rect.bottom() - chrome).max(60.0).min(six_rows);
        let popup = egui::Popup::from_response(&field)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_START)
            .width(field.rect.width())
            .gap(4.0)
            .frame(crate::boxes::surface(&Tokens::get(ui.ctx())).inner_margin(8))
            .accessible_name(tl!("Search apps"))
            .show(|ui| {
                ui.set_min_width((field.rect.width() - 16.0).max(80.0));
                // The scope bar: the house joined cells, All first. Choosing a cell scopes the query
                // to that section; All searches every section again.
                popup_layer = Some(ui.layer_id());
                popup_node = ui.stack().iter().last().map(|outermost| outermost.unique_id);
                let mut choice = scope;
                let tips: Vec<String> = available.iter().map(|section| format!("{}:", section.keyword())).collect();
                let mut cells = vec![(None, widgets::Cell { label: tl!("All"), tip: tl!("All"), count: None })];
                cells.extend(
                    available.iter().zip(&tips).map(|(section, tip)| (Some(*section), widgets::Cell { label: section.label(), tip, count: None })),
                );
                let sizes = vec![vec2(0.0, crate::density::control_h(ui)); cells.len()];
                let bar = ui.horizontal(|ui| {
                    if widgets::cells_with_focus(ui, &mut choice, &cells, 0.0, false, &sizes) {
                        scope_pressed = Some(choice);
                    }
                });
                // A press on the cell that is already on changes no scope, so the cells do not report
                // it: by pointer it is a click inside the bar, by keyboard Enter or Space on a cell.
                let on_cell = ui
                    .memory(|m| m.focused())
                    .and_then(|id| ui.ctx().read_response(id))
                    .is_some_and(|focused| Some(focused.layer_id) == popup_layer && bar.response.rect.contains_rect(focused.rect));
                scope_clicked = ui.input(|i| {
                    (i.pointer.primary_clicked() && i.pointer.interact_pos().is_some_and(|pos| bar.response.rect.contains(pos)))
                        || (on_cell && (i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)))
                });
                if listing {
                    ui.add_space(6.0);
                    ui.add(crate::controls::Caption::new(RichText::new(heading.as_str()).color(Tokens::get(ui.ctx()).muted)).truncate());
                }
                ui.rule();
                let waiting = pending && hits.is_empty();
                // The keyboard stays in the field while the results change under it, so each
                // outcome is a live region: a screen reader says it without the focus moving.
                let live = |ui: &Ui, said: &egui::Response| {
                    ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(egui::accesskit::Live::Polite));
                };
                if listing && waiting {
                    crate::widgets::busy_spinner(ui, None, None);
                } else if listing && hits.is_empty() && (scope != Some(Scope::Extensions) || catalog_error.is_none()) {
                    // The mixed list did search the apps, so it still says none of them match.
                    let said = ui.caption(search_scope::none_found(scope));
                    live(ui, &said);
                }
                // A catalogue that could not be read shows above the other sections' results too,
                // so a list without Extensions says why.
                if let Some(message) = catalog_error.as_ref().filter(|_| listing && !waiting) {
                    let said = ui.caption(RichText::new(message).color(Tokens::get(ui.ctx()).muted));
                    live(ui, &said);
                    retry_catalog = widgets::button(ui, tl!("Retry"), widgets::Kind::Secondary, 0.0).clicked();
                }
                // Loading and the count of results have no text on screen: a node with no size
                // says them. It takes no room, so the rows stay where they were.
                let status = if !listing {
                    None
                } else if waiting {
                    Some(tl!("Loading…").to_owned())
                } else if hits.is_empty() {
                    None
                } else {
                    Some(fmt(tl!("Results: {count}"), &[("count", &hits.len().to_string())]))
                };
                if let Some(status) = status {
                    let said = ui.interact(Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO), field_id.with("results-status"), Sense::hover());
                    said.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
                    live(ui, &said);
                }
                let mut results = egui::ScrollArea::vertical()
                    .id_salt("apps-search-results")
                    .min_scrolled_height(rows_height)
                    .max_height(rows_height)
                    .auto_shrink([false, true]);
                if restart {
                    results = results.vertical_scroll_offset(0.0);
                }
                let rows_out = results.show(ui, |ui| {
                    let mut rows = Vec::with_capacity(hits.len());
                    let mut in_view = Vec::with_capacity(hits.len());
                    // The highlighted hit when Enter in the field would open it, with whether it is in view.
                    let mut field_target = None;
                    for (label, items) in &groups {
                        if items.is_empty() {
                            continue;
                        }
                        ui.small(*label);
                        for (name, description, hit) in items {
                            let t = Tokens::get(ui.ctx());
                            let active = ordinal == self.search_index;
                            // A row is known by its hit, not its place: font hits arrive after the
                            // others, and the keyboard focus must stay on the hit it was on.
                            let kind = match hit {
                                Hit::App(_) => 0_u8,
                                #[cfg(not(target_arch = "wasm32"))]
                                Hit::Font(_) => 1,
                                Hit::Extension(_) => 2,
                            };
                            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), SEARCH_ROW_H));
                            let r = ui.interact(rect, ui.scope_id().with(("search-hit", kind, name, description)), Sense::click());
                            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, name));
                            if active || r.hovered() {
                                ui.painter().rect_filled(rect, 0.0, crate::theme_map::lit(if t.dark { t.action_menu } else { t.hover }, t.surface));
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
                            if active && text_rect.width() >= 220.0 {
                                let hint = tl!("Open").to_owned();
                                let badge = ui.painter().layout_no_wrap(hint, egui::FontId::proportional(12.0), t.muted);
                                let x = text_rect.right() - badge.size().x;
                                ui.painter().galley(egui::pos2(x, rect.center().y - badge.size().y / 2.0), badge, t.muted);
                                text_rect.max.x = x - 12.0;
                            }
                            let mut text = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(egui::Layout::top_down(egui::Align::Min)));
                            text.spacing_mut().interact_size.y = 0.0;
                            text.spacing_mut().item_spacing.y = 1.0;
                            text.add(crate::controls::Caption::new(RichText::new(name).family(theme::semibold())).selectable(false).truncate());
                            if !description.is_empty() {
                                text.add(
                                    crate::controls::Caption::new(RichText::new(description).small().color(t.muted)).selectable(false).truncate(),
                                );
                            }
                            if r.gained_focus() {
                                r.scroll_to_me(None);
                            }
                            // Allow a pixel of rounding between the scrolled rows and the clip edge.
                            let visible = ui.clip_rect().expand(1.0).contains_rect(rect);
                            if active && field_enter {
                                field_target = Some((hit.clone(), visible, r.clone()));
                            }
                            if r.clicked() {
                                // Enter or Space on a focused row that was scrolled out of view reveals it first.
                                let key = ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
                                if visible || !key {
                                    selected = Some(hit.clone());
                                } else {
                                    r.scroll_to_me(None);
                                }
                            }
                            rows.push(r);
                            in_view.push(visible);
                            ordinal += 1;
                        }
                    }
                    row_ids.extend(rows.iter().map(|r| r.id));
                    if let Some((hit, visible, r)) = field_target {
                        if visible {
                            selected = Some(hit);
                        } else {
                            r.scroll_to_me(None);
                            // Focus goes back to the field, so the next Enter opens the revealed row.
                            ui.memory_mut(|m| m.request_focus(field_id));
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
                    // after only the arrow keys pressed before that Enter. The first Down from the field
                    // focuses the highlighted hit.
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
                                        index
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
                    // A hit still scrolled out of view is revealed first. The Enter counts even when the
                    // previously focused hit was out of view and so produced no click.
                    if focus_hit && let Some(index) = enter_index {
                        selected = if in_view.get(index).copied().unwrap_or(true) {
                            hits.get(index).map(|hit| hit.2.clone())
                        } else {
                            if let Some(row) = rows.get(index) {
                                row.scroll_to_me(None);
                            }
                            None
                        };
                    }
                    if focus_hit && let Some(row) = rows.get(self.search_index) {
                        // egui read the arrow key as a focus move before it was consumed above.
                        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                        row.request_focus();
                        row.scroll_to_me(None);
                        // The rows above were drawn with the old selection.
                        ui.ctx().request_repaint();
                    }
                });
                // `inner_rect` is the viewport before it shrinks to a short list, so the content's own
                // height bounds it.
                rows_shown = rows_out.content_size.y.min(rows_out.inner_rect.height());
            });
        if let Some(popup) = popup {
            // egui names the popup's node and leaves it without a place: say where it is.
            if let Some(node) = popup_node {
                let rect = popup.response.rect;
                ui.ctx().accesskit_node_builder(node, |node| {
                    node.set_bounds(egui::accesskit::Rect {
                        x0: rect.min.x.into(),
                        y0: rect.min.y.into(),
                        x1: rect.max.x.into(),
                        y1: rect.max.y.into(),
                    });
                });
            }
            // Everything in the popup but the rows, and its gap under the field.
            let measured = 4.0 + popup.response.rect.height() - rows_shown;
            if (measured - chrome).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(chrome_id, measured));
                ui.ctx().request_repaint();
            }
        }
        self.search_open = open && selected.is_none();
        if let Some(scope) = scope_pressed {
            // The button writes the scope into the field, where typing continues after it.
            self.search = search_scope::with_scope(&self.search, scope, &available);
            self.search_index = 0;
            self.search_focused = false;
            ui.memory_mut(|m| m.request_focus(field_id));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field_id) {
                let end = egui::text::CCursor::new(self.search.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), field_id);
            }
            ui.ctx().request_repaint();
        } else if scope_clicked || retry_catalog {
            // Typing goes on in the field after a press that changed no scope, and after Retry.
            ui.memory_mut(|m| m.request_focus(field_id));
        }
        if retry_catalog {
            // The next frame's search asks for the first page again.
            self.extensions.retry();
            ui.ctx().request_repaint();
        }
        ui.data_mut(|d| {
            // A new scope is a new query: the results start at the top again.
            d.insert_temp(shown_id, self.search_open && scope_pressed.is_none());
            d.insert_temp(rows_id, row_ids);
            if let Some(layer) = popup_layer {
                d.insert_temp(layer_id, layer);
            }
        });
        if !self.search_open {
            self.search_focused = false;
            self.search_index = 0;
        }
        if selected.is_some() {
            self.nightly.active = false;
            // Only Settings can be open here (`can_search`); the result's page replaces it.
            self.dialog = None;
        }
        match selected {
            Some(Hit::App(id)) => {
                self.set_page(Page::Apps);
                self.detail_catalog_navigation = !self.cached_visible_ids().contains(&id);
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
            }
            Some(Hit::Extension(name)) if self.flags.extensions => {
                self.set_page(Page::Extensions);
                self.extensions.tab = crate::extensions::Tab::Discover;
                self.extensions.filter = name;
            }
            Some(Hit::Extension(_)) | None => {}
        }
    }

    /// The second row places Sort on narrow windows, or Update all when crowded.
    fn toolbar_compact_row(&mut self, ui: &mut Ui, updates: usize, compact: bool) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            // Grid only, as on the main row: Table view sorts by its column headers at every
            // width, and this picker has no caption for the Description or Publisher column.
            if self.settings.view == ViewMode::Grid && ui.ctx().content_rect().width() < 1200.0 {
                self.sort_picker(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if compact && self.caps.manage_apps && updates > 0 {
                    self.update_all_button(ui, updates);
                }
            });
        });
    }

    /// The header tab to mark as selected: `Some(None)` is Nightly, and `None` is no tab at all,
    /// while Settings covers the pages and its own Gear is the selected control.
    fn header_tab(&self) -> Option<Option<Page>> {
        let in_settings = matches!(self.dialog, Some(Dialog::Settings));
        (!in_settings).then_some((!self.nightly.active).then_some(self.page))
    }

    fn header_pages(&mut self, ui: &mut Ui, choices: &[(Option<Page>, widgets::Cell<'static>)], sizes: &[egui::Vec2]) {
        let mut active = self.header_tab();
        let focus = std::mem::take(&mut self.nightly.focus_tab);
        let tabs: Vec<_> =
            choices.iter().map(|(page, cell)| (Some(*page), widgets::Cell { label: cell.label, tip: cell.tip, count: cell.count })).collect();
        let row = ui.scope(|ui| widgets::cells_with_focus(ui, &mut active, &tabs, 0.0, focus, sizes));
        if let (true, Some(page)) = (row.inner, active) {
            self.open_header_page(page);
        }
    }

    /// In windows too narrow for the measured tabs, keep every destination reachable from a menu.
    fn header_page_menu(&mut self, ui: &mut Ui, choices: &[(Option<Page>, widgets::Cell<'static>)]) {
        let Some(icon) = crate::icons::glyph("list") else { return };
        let response = widgets::nav_icon(ui, icon, tl!("Browse…"), 36.0, false);
        if std::mem::take(&mut self.nightly.focus_tab) {
            response.request_focus();
        }
        let active = self.header_tab();
        egui::Popup::menu(&response).show(|ui| {
            widgets::menu_rows(ui);
            for (page, cell) in choices {
                if ui.choice(active == Some(*page), cell.label).clicked() {
                    self.open_header_page(*page);
                    ui.close();
                }
            }
        });
    }

    pub(crate) fn open_header_page(&mut self, active: Option<Page>) {
        if self.theme_leave_guard().is_some() && !self.suite.is_saving() {
            self.theme_build.asking = Some(crate::theme_builder::Next::Header(active));
            return;
        }
        self.show_header_page(active);
    }

    pub(crate) fn show_header_page(&mut self, active: Option<Page>) {
        self.dialog = None;
        self.detail = None;
        self.detail_catalog_navigation = false;
        self.nightly.active = active.is_none();
        if let Some(page) = active {
            self.set_page(page);
        }
    }

    /// The toolbar's check button. It queues a forced check through the UI action boundary and is
    /// disabled while `self.checking`; the backend receives the check only when this pass flushes.
    fn refresh_button(&mut self, ui: &mut Ui) {
        if crate::bar::refresh_button(ui, tl!("Check for updates"), self.checking).clicked() {
            self.check_now_from_ui();
        }
    }

    /// The sort combo box for card views; the table sorts through its headers. It shows the order in force (Jeremy, 03/12:
    /// choosing one changes the button to it), wide enough for the longest order so it never jumps;
    /// its accessible name starts with the visible order, which is also its value. It writes the chosen key and
    /// direction directly (not through the action queue).
    pub(crate) fn sort_picker(&mut self, ui: &mut Ui) {
        let wide = ui.ctx().content_rect().width() >= 1200.0;
        // The Nightly page has no column headers, so it only ever takes one of this picker's orders.
        let current = if self.nightly.active { crate::nightly_sort::choice(&self.settings) } else { effective_sort(&self.settings) };
        let order = grid_sort_label(current);
        let choices = GRID_SORTS.iter();
        ui.scope(|ui| {
            if wide {
                crate::bar::dropdown_style(ui);
            } else {
                crate::theme::text_on_controls(ui);
            }
            // Room for the chevron and the button's padding beside the longest order.
            let labels: Vec<String> = choices.clone().map(|&choice| grid_sort_label(choice)).collect();
            let width = crate::bar::dropdown_width(ui, labels.iter().map(String::as_str));
            let response = crate::controls::Picker::from_id_salt("sort")
                .selected_text(RichText::new(order.as_str()).size(13.0))
                .width(width.max(SORT_W))
                .show_ui(ui, |ui| {
                    widgets::menu_rows(ui);
                    // The list is wider than the button: its rows keep to one line.
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    for &choice in choices {
                        if ui.choice(current == choice, grid_sort_label(choice)).clicked() {
                            self.settings.sort = choice.0;
                            self.settings.sort_descending = choice.1;
                            ui.close();
                        }
                    }
                })
                .response;
            let name = format!("{order}, {}", tl!("Sort"));
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &name);
                info.current_text_value = Some(order.to_owned());
                info
            });
            response.accessible_name(&name).on_hover_text(order);
        });
        // The card order's lock, joined to the Sort box as one control; not in the list view,
        // where no card can be dragged (Jeremy, 05/12).
        if self.settings.view == ViewMode::Grid {
            ui.add_space(-ui.spacing().item_spacing.x - widgets::JOINED_OVERLAP);
            self.order_lock_toggle(ui);
        }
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
        if crate::bar::update_all_button(ui, updates).clicked() {
            // An app whose version is only being looked at is not updated to that version unasked.
            let ids: Vec<String> = self
                .entries
                .iter()
                .filter(|e| self.toolbar_update_candidate(e) && !self.previewing(e.app.id))
                .map(|e| e.app.id.to_string())
                .collect();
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
                    let resp = ui.add(crate::controls::Caption::new(text(&shown)).truncate());
                    if let Some(full) = full {
                        resp.on_hover_text(full);
                    }
                }
            });
        });
        None
    }

    // ---- grid ----------------------------------------------------------------------------

    /// Pinned apps first (user order), then every other app in one block in the chosen order,
    /// installed or not (Jeremy, 03/12: no separate "Not installed" section). With "Group apps
    /// not installed" on (Settings > Appearance), those apps follow under a heading of their own.
    pub(crate) fn grid(&mut self, ui: &mut Ui, ids: &[&'static str]) {
        let [pinned, installed, missing] = self.catalog_sections(ids);
        // The card only leads to the Extensions page, so it shows where that page does (`EXTENSIONS`).
        // It ends the last section after Pinned.
        let bridge = self.flags.extensions && self.origin_filter == Some(AppKind::Community) && self.search.is_empty();
        let t = Tokens::get(ui.ctx());
        let sections = [
            (Some(tl!("Pinned")), pinned, false),
            (None, installed, bridge && missing.is_empty()),
            (Some(tl!("Not installed")), missing, bridge && !missing.is_empty()),
        ];
        let mut first = true;
        for (heading, ids, bridge) in sections {
            if ids.is_empty() && !bridge {
                continue;
            }
            if !first {
                ui.add_space(28.0);
            }
            first = false;
            if let Some(heading) = heading {
                widgets::hud(ui, heading, t.muted);
                ui.add_space(12.0);
            }
            self.grid_block(ui, ids, bridge);
        }
        crate::sheet::end_space(ui, 24.0);
    }

    fn grid_block(&mut self, ui: &mut Ui, ids: &[&'static str], bridge: bool) {
        if ids.is_empty() && !bridge {
            return;
        }
        let width = ui.available_width();
        let layout = crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), self.settings.icon_size).for_cards(ui.ctx());
        let (cols, card_w) = layout.columns(width);
        let mut rows = ids.chunks(cols).peekable();
        while let Some(row) = rows.next() {
            let height = crate::card_parts::card_row_height(ui, self.settings.icon_size, card_w, cols);
            let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            for (column, id) in row.iter().enumerate() {
                let min = area.min + vec2(column as f32 * (card_w + layout.gap), 0.0);
                let slot = Rect::from_min_size(min, vec2(card_w, height));
                // The slot takes the drop; the card itself may be sliding or lifted (`card_order`).
                let viewport = ui.clip_rect();
                self.pin_drop_target(ui, id, slot, viewport, PinDropAxis::Horizontal);
                self.order_drop_target(ui, id, slot, viewport);
                let place = self.card_place(ui, id, slot);
                // Always the card's own `Ui`, as on Nightly: its scope names the card's click,
                // focus and menu, which must stay the same when a slide starts or ends.
                let mut own = crate::card_order::card_ui(ui, id, &place);
                self.card(&mut own, id, place.rect, layout.icon);
            }
            if rows.peek().is_none() && bridge && row.len() < cols {
                let min = area.min + vec2(row.len() as f32 * (card_w + layout.gap), 0.0);
                self.community_bridge(ui, Rect::from_min_size(min, vec2(card_w, height)));
            }
            if rows.peek().is_some() {
                ui.add_space(crate::card_parts::card_row_space(ui));
            }
        }
        if bridge && ids.len().is_multiple_of(cols) {
            if !ids.is_empty() {
                ui.add_space(8.0);
            }
            let height = crate::card_parts::card_row_height(ui, self.settings.icon_size, card_w, cols);
            let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            self.community_bridge(ui, Rect::from_min_size(area.min, vec2(card_w, height)));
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
        let Some(entry) = self.entry_arc(id) else { return };
        let app = entry.app;
        // Shared with the Nightly page's cards, so the two pages' cards keep one layout.
        let own_h = crate::card_parts::card_own_height(ui, self.settings.icon_size);
        let geometry = crate::card_parts::CardGeometry::shaped(rect, icon_size, true, own_h);
        let content = geometry.content;
        let t = Tokens::get(ui.ctx());
        let status = entry.status(self.platform, self.caps.manage_apps);
        // An app not installed is greyed out: its icon, name and version lose the app's colour.
        // Its Install button keeps its look (Jeremy, 15/12).
        let style = crate::card_style::CardStyle::get(ui.ctx());
        let in_colour = status.is_installed() || style.colours_card(ui, rect);
        let version_ink = if in_colour { t.app_ink(app) } else { t.ink };
        // The whole card takes clicks: a click opens the details where the app has them, and a
        // right-click (or Shift+F10 with the card focused) opens the same menu as the "…" button,
        // so either way reaches it (Jeremy, 05/12). The buttons drawn later lie above the card.
        let has_details = AppDetails::by_id(id).is_some();
        // As for the "…" button: no menu while a download runs or waits. A card without details
        // has nothing else to open, so for that time it is no button: it takes no click and no
        // focus, and nothing announces an action that would do nothing.
        let menu = entry.job.is_none() && entry.paused.is_none();
        let acts = has_details || menu;
        let open = ui.interact(rect, ui.scope_id().with(("card-open", id)), if acts { Sense::click() } else { Sense::hover() });
        let focused = open.has_focus();
        let card_name = fmt(if has_details { tl!("{name} details") } else { tl!("More actions for {name}") }, &[("name", app.name)]);
        if acts {
            open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &card_name));
        }
        let open = if has_details { open.on_hover_cursor(egui::CursorIcon::PointingHand) } else { open };
        if has_details && open.clicked() {
            self.detail_catalog_navigation = false;
            self.detail = Some(id.to_string());
        }
        // A card without details is a button named for the menu, so a click or Enter on it opens
        // the menu as well.
        if menu {
            widgets::context_menu_popup(&open, !has_details, |ui| self.menu_items(ui, &entry, &status, true, true));
        }
        // The shared card surface: its edge lights on hover and takes the accent on focus.
        let lit = crate::card_parts::hover(ui, rect, ("card-hover", id));
        crate::card_parts::surface(ui, rect, lit, focused);
        // Color on hover (Settings > Appearance > Layout): the app's colour over the surface.
        style.paint_hover(ui, rect, t.app_ink(app), lit);
        // The drag mark on the card's left edge, above the card's own click (Jeremy, 05/12).
        self.order_mark(ui, crate::card_order::card_mark_zone(rect), app.id, app.name);
        // Card style: the Classic card arranges the same parts its own way (`card_classic`).
        if style.look == crate::card_style::CardLook::Classic {
            self.card_classic(ui, &entry, rect, icon_size, lit, in_colour);
            return;
        }
        // No transfer edge on cards: the card's own progress bar already shows the transfer, and a
        // second bar along the bottom said the same thing twice (Jeremy, 03/12). Table rows keep it.
        let icon_rect = style.icon(geometry.icon, lit);
        if let Some(icon) = crate::icons::app_image(ui.ctx(), id, in_colour) {
            icon.corner_radius((icon_rect.width() * 0.21).round() as u8).paint_at(ui, icon_rect);
        }
        let icon = ui.interact(icon_rect, ui.scope_id().with(("card-icon", id)), Sense::hover());
        icon.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, fmt(tl!("{name} icon"), &[("name", app.name)])));

        // A minimal card has its name centred on the icon (`CardGeometry::identity`).
        let (info, layout) = geometry.identity(style.minimal);
        let mut identity = ui.new_child(egui::UiBuilder::new().id_salt(("identity", id)).max_rect(info).layout(layout));
        identity.spacing_mut().item_spacing.y = 8.0;
        identity.spacing_mut().interact_size.y = 0.0;
        if style.minimal {
            // One line, cut short: a name that ran on would leave the card or cover the "…" button.
            let name = widgets::wordmark_text(&identity, app, geometry.name_size(), in_colour);
            identity.add(crate::controls::Caption::new(name).selectable(false).truncate());
        } else {
            widgets::wordmark_in(&mut identity, app, geometry.name_size(), in_colour);
        }
        // The same lines of description and the publisher's line at one place on every card,
        // installed or not, so every card has the same height and spacing (`card_row_height`).
        // A minimal card (`CardStyle::minimal`) stops at the name: no description, no publisher's line.
        if !style.minimal {
            crate::card_parts::description(&mut identity, app, t.muted, geometry.blurb_rows());
            let byline = crate::card_parts::byline(app.publisher, &t);
            let meta_rect = geometry.meta(identity.min_rect().bottom());
            let mut meta = ui.new_child(
                egui::UiBuilder::new().id_salt(("card-meta", id)).max_rect(meta_rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            meta.spacing_mut().interact_size.y = 0.0;
            meta.add(crate::controls::Caption::new(byline).selectable(false).truncate());
            if entry.installed.is_some() {
                meta.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if entry.installed_without_stable_release() {
                        ui.small(tl!("No stable release"));
                    } else if let Some(version) = entry.installed.as_ref().and_then(|copy| copy.version.as_ref()) {
                        if let Some(newer) = self.out_of_reach(&entry) {
                            let style = ui.style().clone();
                            let mut job = egui::text::LayoutJob::default();
                            RichText::new(version.to_string()).size(12.0).color(version_ink).append_to(
                                &mut job,
                                &style,
                                egui::FontSelection::Default,
                                egui::Align::Center,
                            );
                            RichText::new(format!(" · {}", fmt(tl!("latest {version}"), &[("version", &newer)])))
                                .size(12.0)
                                .color(t.muted)
                                .append_to(&mut job, &style, egui::FontSelection::Default, egui::Align::Center);
                            let resp = ui.caption(job);
                            if let Some(tip) = out_of_reach_tip(Some(newer)) {
                                resp.on_hover_text(tip);
                            }
                        } else {
                            crate::card_parts::version_note(ui, tl!("Current Version"), &version.to_string(), version_ink, t.muted);
                        }
                    }
                    self.version_lock(ui, id);
                });
            } else if self.pinned_version(id).is_some() {
                // A version chosen for an app not installed yet: on the right, where an installed
                // card shows its version.
                let behind = self.behind_latest(&entry);
                let version = crate::card_parts::strip_version(&entry, &status, behind.as_deref());
                meta.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let spans: Vec<_> =
                        version.iter().map(|(text, highlighted)| (text.as_str(), if *highlighted { version_ink } else { t.muted })).collect();
                    let r = widgets::hud_elided_spans(ui, &spans, (ui.available_width() - 24.0).max(0.0));
                    if let Some(tip) = out_of_reach_tip(self.out_of_reach(&entry)).or_else(|| crate::card_parts::last_updated(&entry)) {
                        r.on_hover_text(tip);
                    }
                    self.version_lock(ui, id);
                });
            } else if let Some(latest) = entry.latest_label() {
                // Not installed: the version Install would fetch, written like an installed card's
                // "Current Version" (Jeremy, 05/12). Nothing when no release is known.
                meta.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::card_parts::version_note(ui, tl!("Available Version"), &latest, version_ink, t.muted);
                });
            }
        }
        let transfer = entry.job.is_some() || entry.paused.is_some();
        if !transfer {
            let menu_size = 32.0;
            let slot = Rect::from_min_size(content.right_top() + vec2(-menu_size, 11.0), egui::Vec2::splat(menu_size));
            let mut menu =
                ui.new_child(egui::UiBuilder::new().id_salt(("menu", id)).max_rect(slot).layout(egui::Layout::left_to_right(egui::Align::Center)));
            menu.spacing_mut().button_padding = egui::Vec2::splat(4.0);
            menu.spacing_mut().interact_size.y = menu_size;
            self.menu_sized(&mut menu, &entry, &status, true, true, menu_size);
        }
        let action_h = if transfer { crate::density::control_h(ui) } else { crate::card_parts::card_action_h(ui) };
        let footer = geometry.actions(action_h);
        let mut actions =
            ui.new_child(egui::UiBuilder::new().id_salt(("actions", id)).max_rect(footer).layout(egui::Layout::left_to_right(egui::Align::Center)));
        actions.spacing_mut().item_spacing.x = 8.0;
        actions.spacing_mut().interact_size.y = action_h;
        if transfer {
            self.actions_in(&mut actions, &entry, &status, footer.width(), Place::Card);
        } else {
            if status.is_installed() {
                let quit_w = if entry.can_quit() { action_h + actions.spacing().item_spacing.x } else { 0.0 };
                let width = actions.available_width() - quit_w;
                self.primary_button(&mut actions, &entry, id, &status, width, Place::Card);
                self.quit_button(&mut actions, &entry, action_h);
            } else {
                self.info_then_primary(&mut actions, &entry, id, &status, action_h, 0.0);
            }
        }
    }

    /// The main button of a card whose app is not installed, after what is known of the download:
    /// the lifetime total and the size, or why there is nothing to install. `keep`: the width left
    /// free after the button, for what a card draws there (a Classic card's Pin and menu).
    fn info_then_primary(&mut self, actions: &mut Ui, entry: &AppEntry, id: &str, status: &AppStatus, action_h: f32, keep: f32) {
        let t = Tokens::get(actions.ctx());
        // Compute the primary action and download size once per card and pass them to the info
        // label, least-width calculation, and primary button.
        let action = self.primary_action(entry, status);
        // The lifetime total helps someone choose an app, so it sits with the download
        // size on cards not yet installed, and stands alone when no size is known.
        // "Available to install" is gone: the Install button already says it
        // (Jeremy, 05/12).
        let (size, size_tip) = self.card_size_and_tip(entry, &action);
        let total = entry.downloads.map(crate::card_parts::downloads_text);
        let icon = (size.is_some() || total.is_some()).then(|| crate::icons::glyph("download")).flatten();
        let (text, tip) = match (total, size) {
            (Some(total), Some((size, tip))) => (format!("{total} · {size}"), Some(tip)),
            (None, Some((size, tip))) => (size, Some(tip)),
            (Some(total), None) => (total, None),
            (None, None) if *status == AppStatus::Unavailable && matches!(action, Primary::Download(_)) => (String::new(), None),
            (None, None) if *status != AppStatus::Available => (model::entry_status_text(entry, status, self.caps.manage_apps).0, None),
            (None, None) => (String::new(), None),
        };
        // The info takes the width of its text and the button takes the rest of the row, so
        // the button grows when less is known about the download and shrinks when more is
        // (Jeremy, 05/12). The text is cut short only to keep the button at its least width.
        if !text.is_empty() {
            let gap = actions.spacing().item_spacing.x;
            let icon_w = if icon.is_some() { 12.0 + gap } else { 0.0 };
            let text_w = actions.painter().layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), t.muted).size().x.ceil();
            let least = self.primary_least_width(actions, &action);
            let info = vec2((icon_w + text_w).min((actions.available_width() - keep - gap - least).floor().max(0.0)), action_h);
            actions.allocate_ui_with_layout(info, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_size(info);
                if let Some(icon) = icon {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(12.0, 12.0)).tint(t.muted));
                }
                let label = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(t.muted)).truncate().selectable(false));
                if let Some(tip) = tip {
                    label.on_hover_text(tip);
                }
            });
        }
        let width = (actions.available_width() - keep).max(0.0);
        self.primary_button_with(actions, entry, id, status, (action, size_tip.as_deref()), (width, Place::Card));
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

    /// Download size label + tooltip for a card, plus the button hover tooltip (`sizes_text`)
    /// derived from the same `download_sizes` lookup so callers never scan release assets twice.
    fn card_size_and_tip(&self, entry: &AppEntry, action: &Primary) -> (Option<(String, String)>, Option<String>) {
        if !(entry.job.is_none() && entry.paused.is_none() && matches!(action, Primary::Install | Primary::Update(_) | Primary::Download(_))) {
            return (None, None);
        }
        let sizes = self.download_sizes(entry);
        let tip = Self::sizes_text(&sizes);
        let card = Self::format_card_size(entry, &sizes, &tip);
        (card, Some(tip))
    }

    fn format_card_size(entry: &AppEntry, sizes: &[(PackageKind, u64)], tip: &str) -> Option<(String, String)> {
        if sizes.iter().any(|(_, size)| *size == 0) {
            return None;
        }
        let (_, bytes) = sizes.first()?;
        let (min, max) = sizes.iter().fold((*bytes, *bytes), |(min, max), (_, size)| (min.min(*size), max.max(*size)));
        let size = if min == max { widgets::human_bytes(min) } else { format!("{} – {}", widgets::human_bytes(min), widgets::human_bytes(max)) };
        let size = if let Some(count) = &entry.downloads_label {
            fmt(tl!("{count} downloads · {size}"), &[("count", count), ("size", &size)])
        } else {
            size
        };
        Some((size, tip.to_owned()))
    }

    // ---- table ---------------------------------------------------------------------------

    /// One table, installed or not, in the order `visible_ids` gives (Jeremy, 03/12: no separate
    /// "Not installed" section; clickable data headers choose the order). With "Group apps not
    /// installed" on, those apps follow in a second table under their own heading, as in the grid.
    pub(crate) fn table(&mut self, ui: &mut Ui, ids: &[&'static str]) {
        let [pinned, installed, missing] = self.catalog_sections(ids);
        let top = &ids[..pinned.len() + installed.len()];
        self.catalog_table(ui, ids, top, "table-section");
        if !missing.is_empty() {
            if !top.is_empty() {
                // The grid's gap between sections, less the space the table above ends with.
                ui.add_space(28.0 - 7.0);
            }
            widgets::hud(ui, tl!("Not installed"), Tokens::get(ui.ctx()).muted);
            ui.add_space(12.0);
            self.catalog_table(ui, ids, missing, "table-section-not-installed");
        }
    }

    /// A table of the rows `group`. Its columns are sized for every row on the page (`all`), so
    /// the two tables of a grouped page line up.
    fn catalog_table(&mut self, ui: &mut Ui, all: &[&'static str], group: &[&'static str], salt: &str) {
        use egui_extras::{Column, TableBuilder};
        let t = Tokens::get(ui.ctx());
        {
            let group = group.to_vec();
            if group.is_empty() {
                return;
            }
            ui.push_id(salt, |ui| {
                // The frame, heading row and dividers every table shares (`table.rs`).
                let side = f32::from(crate::table::SIDE);
                crate::table::frame(ui, crate::table::SIDE, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let avail_w = ui.available_width();
                    let row_height = crate::density::row_h(ui, TABLE_ROW_H);
                    let rows = group.len();
                    let open_w = widgets::button_width(ui, tl!("Open"), 76.0).max(widgets::button_width(ui, tl!("Install"), 76.0));
                    let update_w = widgets::button_width(ui, tl!("Update"), 132.0);
                    let pin_slot = crate::density::control_h(ui) + 8.0;
                    // Room for the stop button on every row, so the columns line up whether an app runs or not.
                    let quit_slot = if self.caps.manage_apps { crate::density::table_control_h(ui) + 8.0 } else { 0.0 };
                    // A pinned row leads its actions with the drag mark, unless the lock holds the order (`order_held`).
                    let marks = !self.order_held() && all.iter().any(|id| self.settings.is_pinned(id));
                    let grip_slot = if marks { crate::card_order::MARK_SLOT_W + 8.0 } else { 0.0 };
                    // Whole points, so no column edge falls between pixels (button widths follow the text).
                    let controls_w = (update_w + open_w + 16.0 + crate::density::table_control_h(ui) + pin_slot + quit_slot + grip_slot).ceil();
                    let show_description = avail_w >= 920.0;
                    let show_publisher = avail_w >= 740.0;
                    let app_w = (avail_w * (256.0 / 1320.0)).max(180.0).round();
                    let publisher_w = if show_publisher { (avail_w * (252.0 / 1320.0)).max(140.0).round() } else { 0.0 };
                    let version_w = (avail_w * (174.0 / 1320.0)).max(118.0).round();
                    let min_w = app_w + if show_description { 100.0 } else { 0.0 } + publisher_w + version_w + controls_w;
                    let w = avail_w.max(min_w);
                    ui.set_min_width(w);
                    let left = ui.min_rect().left() - side;
                    let right = left + w + 2.0 * side;
                    let head = egui::Rect::from_min_size(egui::pos2(left, ui.cursor().top()), vec2(w + 2.0 * side, crate::table::HEADER_H));
                    crate::table::header_band(ui, head);
                    let mut builder =
                        TableBuilder::new(ui).vscroll(false).striped(false).cell_layout(egui::Layout::left_to_right(egui::Align::Center));
                    let mut headers = Vec::with_capacity(5);
                    if show_description {
                        builder = builder.column(Column::exact(app_w).clip(true)).column(Column::remainder().at_least(100.0).clip(true));
                        headers.push((tl!("App"), Some(SortKey::Name)));
                        headers.push((tl!("Description"), Some(SortKey::Description)));
                    } else {
                        builder = builder.column(Column::remainder().at_least(app_w).clip(true));
                        headers.push((tl!("App"), Some(SortKey::Name)));
                    }
                    if show_publisher {
                        builder = builder.column(Column::exact(publisher_w).clip(true));
                        headers.push((tl!("Publisher"), Some(SortKey::Publisher)));
                    }
                    builder = builder.column(Column::exact(version_w).clip(true)).column(Column::exact(controls_w));
                    headers.push((tl!("Version"), Some(SortKey::Installed)));
                    headers.push((tl!("Actions"), None));
                    builder
                        .header(head.height(), |mut row| {
                            for (label, key) in headers {
                                row.col(|ui| {
                                    if let Some(key) = key {
                                        let (current, descending) = effective_sort(&self.settings);
                                        let direction = (current == key).then_some(descending);
                                        let response = crate::catalog_sort::header(ui, label, direction);
                                        if response.clicked() {
                                            self.settings.sort = key;
                                            self.settings.sort_descending = direction.map_or(key.starts_descending(), |d| !d);
                                        }
                                        if key == SortKey::Installed {
                                            response.on_hover_text(tl!("Installed version"));
                                        }
                                    } else {
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| crate::table::heading(ui, label));
                                    }
                                });
                            }
                        })
                        .body(|mut body| {
                            for &id in &group {
                                let Some(entry) = self.entry_arc(id) else {
                                    continue;
                                };
                                let status = entry.status(self.platform, self.caps.manage_apps);
                                let action = self.primary_action(&entry, &status);
                                let (card_size, size_tip) =
                                    if status.is_installed() { (None, None) } else { self.card_size_and_tip(&entry, &action) };
                                let regular = entry.job.is_none()
                                    && entry.paused.is_none()
                                    && matches!(action, Primary::Open | Primary::Install | Primary::Update(_) | Primary::Unavailable(_));
                                body.row(row_height, |mut row| {
                                    row.col(|ui| {
                                        let row_rect = egui::Rect::from_x_y_ranges(left..=right, ui.max_rect().y_range());
                                        self.pin_drop_target(
                                            ui,
                                            id,
                                            row_rect,
                                            ui.clip_rect().with_min_x(left).with_max_x(right),
                                            PinDropAxis::Vertical,
                                        );
                                        if AppDetails::by_id(id).is_some() {
                                            let open = ui.interact(ui.max_rect(), ui.scope_id().with(("row-open", id)), Sense::click());
                                            open.widget_info(|| {
                                                egui::WidgetInfo::labeled(
                                                    egui::Role::Button,
                                                    true,
                                                    fmt(tl!("{name} details"), &[("name", entry.app.name)]),
                                                )
                                            });
                                            if open.has_focus() {
                                                ui.painter().rect_stroke(
                                                    open.rect.shrink(1.0),
                                                    CornerRadius::ZERO,
                                                    Stroke::new(2.0, t.accent_ink),
                                                    egui::StrokeKind::Inside,
                                                );
                                            }
                                            if open.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                                self.detail_catalog_navigation = false;
                                                self.detail = Some(id.to_string());
                                            }
                                        }
                                        if let Some(icon) = crate::icons::app_image(ui.ctx(), id, status.is_installed()) {
                                            ui.add(icon.fit_to_exact_size(vec2(32.0, 32.0)));
                                            ui.add_space(12.0);
                                        }
                                        ui.add(
                                            crate::controls::Caption::new(widgets::wordmark_text(ui, entry.app, 15.0, status.is_installed()))
                                                .selectable(false),
                                        );
                                    });
                                    if show_description {
                                        row.col(|ui| {
                                            // Stop short of the Publisher column, so a cut line reads apart from it.
                                            ui.set_max_width((ui.available_width() - 32.0).max(0.0));
                                            ui.add(
                                                crate::controls::Caption::new(RichText::new(tr_ctx(current(), id, entry.app.tagline)).color(t.muted))
                                                    .truncate(),
                                            );
                                        });
                                    }
                                    if show_publisher {
                                        row.col(|ui| {
                                            ui.caption(fmt(tl!("by {name}"), &[("name", entry.app.publisher)]));
                                        });
                                    }
                                    row.col(|ui| {
                                        // An app not installed shows its download size here.
                                        if status.is_installed() {
                                            self.table_version_cell(ui, &entry, &status, &t);
                                        } else if let Some((size, tip)) = card_size {
                                            ui.small(size).on_hover_text(tip);
                                        }
                                    });
                                    row.col(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if regular {
                                            if marks && self.settings.is_pinned(id) {
                                                self.order_mark_slot(ui, id, entry.app.name);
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
                                                    vec2(update_w, crate::density::table_control_h(ui)),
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
                                                        vec2(open_w, crate::density::table_control_h(ui)),
                                                    )
                                                });
                                            } else {
                                                let install = matches!(action, Primary::Install);
                                                let label = if install { tl!("Install") } else { tl!("Open") };
                                                let open_hint = matches!(action, Primary::Update(_)).then(|| open_labels(&entry, &status)).flatten();
                                                let full = open_hint.as_ref().map_or(label, |(_, hint)| hint.as_str());
                                                let button = widgets::sized_button(
                                                    ui,
                                                    label,
                                                    full,
                                                    Kind::TableAction,
                                                    vec2(open_w, crate::density::table_control_h(ui)),
                                                );
                                                let button = if open_hint.is_some() { button.on_hover_text(full) } else { button };
                                                if install {
                                                    if self.size_hint_with(button, &entry, size_tip.as_deref()).clicked() {
                                                        self.install_app(id);
                                                    }
                                                } else if button.clicked() {
                                                    self.launch_app(id);
                                                }
                                            }
                                            self.quit_button(ui, &entry, crate::density::table_control_h(ui));
                                            if !entry.can_quit() && quit_slot > 0.0 {
                                                ui.add_space(quit_slot);
                                            }
                                            if self.settings.hidden.contains(id) {
                                                ui.add_space(pin_slot);
                                            } else {
                                                self.pin_toggle_button(ui, &entry);
                                            }
                                            self.menu_sized(ui, &entry, &status, true, true, crate::density::table_control_h(ui));
                                        } else {
                                            self.actions_in(ui, &entry, &status, ui.available_width(), Place::Row);
                                        }
                                    });
                                });
                            }
                        });
                    // Drawn in the table's parent so the first cell cannot clip the rules.
                    for (index, id) in group.into_iter().enumerate() {
                        let bottom = head.bottom() + (index + 1) as f32 * row_height;
                        if index + 1 < rows {
                            crate::table::rule(ui, left..=right, bottom);
                        }
                        if let Some(entry) = self.entry(id) {
                            let rect = Rect::from_min_max(egui::pos2(left, bottom - row_height), egui::pos2(right, bottom));
                            Self::transfer_edge(ui.painter(), rect, entry, &t);
                        }
                    }
                })
            });
            ui.add_space(7.0);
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
                let response = ui.caption(job);
                self.version_lock(ui, entry.app.id);
                response
            })
            .inner;
        if let Some(tip) = out_of_reach_tip(self.out_of_reach(entry)) {
            r.on_hover_text(tip);
        }
    }

    // ---- actions -------------------------------------------------------------------------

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

    fn size_hint_with(&self, response: egui::Response, entry: &AppEntry, tip: Option<&str>) -> egui::Response {
        match tip {
            Some("") => response,
            Some(text) => response.on_hover_text(text),
            None => self.size_hint(response, entry),
        }
    }

    fn primary_action(&self, entry: &AppEntry, status: &AppStatus) -> Primary {
        if entry.app.has_separate_nightly_channel() && *status == AppStatus::NoRelease {
            return Primary::Unavailable(tl!("Nightly only"));
        }
        if !self.caps.manage_apps {
            let url = entry.release().and_then(|r| {
                let Some(p) = self.platform else { return self.backend.manual_download_page(r) };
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
        // Once the pinned version is the installed one, the normal statuses (Open) take over again.
        if let artcraft_launcher_core::protocol::VersionTrack::Pinned(tag) = &self.version_track(entry.app.id)
            && entry.installed.as_ref().and_then(|i| i.version.as_ref()) != artcraft_launcher_core::version::parse(tag).as_ref()
        {
            // Checked by the backend, and an install of it would go ahead here.
            let checked = self.version_installs(entry, tag) == Some(true)
                && self.version_refusal(entry, tag).is_none()
                && !matches!(status, AppStatus::Checking | AppStatus::NoRelease | AppStatus::Unavailable);
            return Primary::SelectedVersion { tag: tag.clone(), checked };
        }
        match status {
            AppStatus::Available if entry.ready => Primary::Retry(tl!("Retry install").into(), vec![tl!("Install")]),
            AppStatus::UpdateAvailable if entry.ready => Primary::Retry(
                fmt(tl!("Retry update to {version}"), &[("version", &entry.latest_label().unwrap_or_default())]),
                vec![tl!("Retry update"), tl!("Update")],
            ),
            AppStatus::Available => Primary::Install,
            AppStatus::UpdateAvailable => Primary::Update(entry.latest_label().unwrap_or_default()),
            AppStatus::UpToDate | AppStatus::Installed => Primary::Open,
            AppStatus::Checking => Primary::Unavailable(tl!("Checking…")),
            AppStatus::NoRelease => Primary::Unavailable(tl!("Coming soon")),
            AppStatus::Unavailable => Primary::Unavailable(if entry.failure().is_some() { tl!("Offline") } else { tl!("Not available") }),
        }
    }

    /// The main button and the `⋯` menu beside it. `place` is where the actions appear.
    /// Non-hidden apps get a pin toggle; a pinned app's table row starts with the drag mark
    /// (`card_order`). The details drawer has no siblings to drop onto, so it has none.
    pub(crate) fn actions_in(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, mut width: f32, place: Place) {
        let id = entry.app.id.to_string();
        let gap = ui.spacing().item_spacing.x;
        let show_pin = !self.settings.hidden.contains(entry.app.id);
        // A table row leads with the drag mark; a card has its own on its left edge.
        let show_grip = place == Place::Row && !self.order_held() && self.settings.is_pinned(entry.app.id);
        if show_grip {
            self.order_mark_slot(ui, entry.app.id, entry.app.name);
            width -= crate::card_order::MARK_SLOT_W + gap;
        }
        let squares = 1.0 + if show_pin { 1.0 } else { 0.0 } + if entry.can_quit() && entry.job.is_none() { 1.0 } else { 0.0 };
        let main_w = (width - squares * (crate::density::control_h(ui) + gap)).max(120.0);
        if entry.job.is_some() {
            self.job_actions(ui, entry, &id, main_w, width);
            return;
        }
        if self.paused_actions(ui, entry, status, width, place.links_in_menu(), place.allows_reorder()) {
            return;
        }
        self.primary_button(ui, entry, &id, status, main_w, place);
        self.quit_button(ui, entry, crate::density::control_h(ui));
        if show_pin {
            self.pin_toggle_button(ui, entry);
        }
        self.menu(ui, entry, status, place.links_in_menu(), place.allows_reorder());
    }

    /// A square stop button, `side` points wide, while the app runs; off once it was asked to quit.
    /// Its label names the app, as the pin's does.
    pub(crate) fn quit_button(&mut self, ui: &mut Ui, entry: &AppEntry, side: f32) {
        if !entry.can_quit() {
            // Keeps the ids of the controls after it, so a focused Pin doesn't turn into Quit when
            // the app starts.
            ui.skip_ahead_auto_ids(1);
            return;
        }
        let tip = fmt(tl!("Quit {name}"), &[("name", entry.app.name)]);
        let asked = self.quitting.contains(entry.app.id);
        if ui.add_enabled_ui(!asked, |ui| widgets::glyph_button_sized(ui, widgets::Glyph::Stop, &tip, side)).inner.clicked() {
            self.dialog = Some(Dialog::ConfirmQuit(entry.app.id.to_string()));
        }
    }

    /// The wide details header's actions (Jeremy's mockup, 03/12), in a right-to-left `ui`: plain
    /// buttons 10 px apart, an update as "Open" then "Update to X" side by side rather than one
    /// split button, and no pin or ⋯ (the Manage tab has them, [`Self::pin_and_menu`]).
    pub(crate) fn hero_actions(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus) {
        let id = entry.app.id;
        ui.spacing_mut().item_spacing.x = 10.0;
        let primary = self.primary_action(entry, status);
        // A version chosen in the dropdown that isn't the installed copy: Install beside Open.
        if entry.installed.is_some() {
            match &primary {
                Primary::SelectedVersion { tag, checked } => return self.hero_chosen_install(ui, entry, tag, *checked, false),
                Primary::Open => {
                    // Following the latest release, which is older than the installed copy.
                    if let Some(tag) = self.going_back_to(id) {
                        let ready = self.version_installs(entry, &tag) == Some(true) && self.version_refusal(entry, &tag).is_none();
                        return self.hero_chosen_install(ui, entry, &tag, ready, true);
                    }
                }
                _ => {}
            }
        }
        if !matches!(primary, Primary::Retry(..) | Primary::Update(_)) {
            self.primary_button_with(ui, entry, id, status, (primary, None), (117.0, Place::Details));
            return;
        }
        if let Some(update) = UpdateLabels::of(primary) {
            // Right to left: the update at the right, Open before it.
            let resp = widgets::button(ui, &update.label, update_kind(status), 128.0);
            let resp = match update.tip {
                Some(tip) => resp.on_hover_text(tip),
                None => resp,
            };
            if self.size_hint(resp, entry).clicked() {
                self.install_app(id);
            }
            if let Some((_, about)) = open_labels(entry, status)
                && widgets::labelled_button(ui, tl!("Open"), &about, Kind::Secondary, 117.0).on_hover_text(&about).clicked()
            {
                self.launch_app(id);
            }
        }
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

    /// While a pinned app's drag mark (`card_order::order_mark`) is dragged, hovering another pinned card/row moves the dragged app there.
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
        // A grid card is taken by the middle of the ghost, a table row by the pointer (`card_order`).
        let pos = match axis {
            PinDropAxis::Horizontal => self.ghost_centre(ui, rect),
            PinDropAxis::Vertical => ui.input(|i| i.pointer.interact_pos()),
        };
        let Some(pos) = pos else {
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
            // The card under the ghost moves to the side the dragged card came from.
            PinDropAxis::Horizontal => self.settings.pinned.iter().position(|p| *p == from).is_some_and(|from_i| from_i > to_i),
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
        let bar_w = (width - 2.0 * (crate::density::control_h(ui) + gap) - 4.0).max(100.0);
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
                let f = (total > 0).then_some(done as f32 / total as f32);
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
                let f = (total > 0).then_some(done as f32 / total as f32);
                (f, if short { tl!("Reconnecting…").into() } else { format!("{} {}", tl!("Reconnecting…"), amount(done, total)) }, t.warn)
            }
            JobPhase::Verifying => (None, tl!("Verifying checksum…").into(), rgb(entry.app.color)),
            JobPhase::Queued => (None, tl!("Waiting for another download…").into(), rgb(entry.app.color)),
            JobPhase::Waiting => (None, tl!("Waiting for another app…").into(), rgb(entry.app.color)),
            JobPhase::Installing => (None, tl!("Installing…").into(), rgb(entry.app.color)),
            JobPhase::Removing => (None, tl!("Removing…").into(), rgb(entry.app.color)),
            JobPhase::Moving => (None, tl!("Moving…").into(), rgb(entry.app.color)),
        };
        let downloading = matches!(phase, JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. });
        // A job waiting for its download or for the installer hasn't started it yet, so it can
        // still be called off.
        let waiting = matches!(phase, JobPhase::Queued | JobPhase::Waiting);
        // A move can be called off while it copies; the backend ignores it once the app has
        // been switched to the new folder. It cannot be paused.
        let moving = matches!(phase, JobPhase::Moving);
        // Waiting has one square button beside the bar, like the menu otherwise.
        widgets::progress(ui, fraction, &caption, color, if downloading { bar_w } else { main_w });
        if downloading && widgets::glyph_button(ui, widgets::Glyph::Pause, tl!("Pause download")).clicked() {
            self.act_command(Command::Pause { app: id.to_string() });
        }
        if (downloading || waiting || moving)
            && widgets::glyph_button(ui, widgets::Glyph::Close, if downloading { tl!("Cancel download") } else { tl!("Cancel") }).clicked()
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
        let resume_w = (width - squares * (crate::density::control_h(ui) + gap)).max(90.0);
        // Narrow (the table): just tl!("Resume"); the tooltip says how far it got.
        let label = match resume_w {
            _ if entry.interrupted => tl!("Retry").to_owned(),
            w if w < 150.0 => tl!("Resume").to_string(),
            w if w < 220.0 => format!("{}{pct}", tl!("Resume")),
            _ => format!("{}{pct}", tl!("Resume download")),
        };
        let resp = widgets::button(ui, &label, Kind::Primary, resume_w);
        let tip = if p.total > 0 {
            fmt(tl!("{done} of {total} downloaded"), &[("done", &widgets::human_bytes(p.done)), ("total", &widgets::human_bytes(p.total))])
        } else {
            fmt(tl!("{done} downloaded"), &[("done", &widgets::human_bytes(p.done))])
        };
        if resp.on_hover_text(tip).clicked() {
            self.resume_app(id);
        }
        if widgets::glyph_button(ui, widgets::Glyph::Close, tl!("Discard download")).clicked() {
            self.chosen_installs.remove(id);
            self.act_command(Command::Cancel { app: id.to_string() });
        }
        if show_pin {
            self.pin_toggle_button(ui, entry);
        }
        self.menu(ui, entry, status, links_in_menu, allow_reorder);
        true
    }

    /// "Download for Windows": the main button where the launcher only links to the download.
    fn download_label(&self) -> String {
        match self.platform {
            Some(p) => fmt(tl!("Download for {os}"), &[("os", p.os.label())]),
            None => tl!("Download").into(),
        }
    }

    /// The least width of the main button [`Self::primary_button`] draws on a card not yet
    /// installed: the width of the label it will show, which is often longer than "Install". The
    /// card's download text is cut short to leave this much, so the button stays inside the card.
    fn primary_least_width(&self, ui: &Ui, action: &Primary) -> f32 {
        let label = match action {
            Primary::SelectedVersion { tag, .. } => fmt(tl!("Install version {version}"), &[("version", tag)]),
            Primary::Download(_) => self.download_label(),
            Primary::Unavailable(label) => (*label).to_string(),
            Primary::Retry(label, _) | Primary::Update(label) => label.clone(),
            Primary::Install | Primary::Open => tl!("Install").to_string(),
        };
        widgets::button_width(ui, &label, 80.0)
    }

    /// What the main button does: open, install/update, retry, plain download, or nothing.
    fn primary_button(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str, status: &AppStatus, main_w: f32, place: Place) {
        let action = self.primary_action(entry, status);
        self.primary_button_with(ui, entry, id, status, (action, None), (main_w, place));
    }

    /// [`Self::primary_button`] using a caller-computed [`Primary`] action and optional cached
    /// size hover text (`Some("")` skips the hover text without rescanning assets).
    fn primary_button_with(
        &mut self,
        ui: &mut Ui,
        entry: &AppEntry,
        id: &str,
        status: &AppStatus,
        (action, size_tip): (Primary, Option<&str>),
        (main_w, place): (f32, Place),
    ) {
        match action {
            Primary::Install => {
                if self.size_hint_with(widgets::button(ui, tl!("Install"), Kind::Primary, main_w), entry, size_tip).clicked() {
                    self.install_app(id);
                }
            }
            update @ (Primary::Retry(..) | Primary::Update(_)) => {
                if let Some(labels) = UpdateLabels::of(update) {
                    self.update_button(ui, entry, status, &labels, size_tip, (main_w, place));
                }
            }
            Primary::SelectedVersion { tag, checked } if entry.installed.is_some() => self.chosen_beside_open(ui, entry, &tag, checked, main_w),
            Primary::SelectedVersion { tag, checked } => {
                let label = fmt(tl!("Install version {version}"), &[("version", &tag)]);
                let resp = ui.add_enabled_ui(checked, |ui| widgets::button(ui, &label, Kind::Primary, main_w)).inner;
                let resp = match self.version_refusal(entry, &tag) {
                    Some(why) => resp.on_disabled_hover_text(why),
                    None => resp,
                };
                let resp = if checked { self.size_hint_with(resp, entry, size_tip) } else { resp };
                if resp.clicked() {
                    self.install_app(id);
                }
            }
            Primary::Open => {
                if widgets::button(ui, tl!("Open"), Kind::Secondary, main_w).clicked() {
                    self.launch_app(id);
                }
            }
            Primary::Download(url) => {
                let label = self.download_label();
                if self.size_hint_with(widgets::button(ui, &label, Kind::Primary, main_w), entry, size_tip).clicked() {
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
    fn chosen_beside_open(&mut self, ui: &mut Ui, entry: &AppEntry, tag: &str, checked: bool, main_w: f32) {
        let id = entry.app.id;
        let install = fmt(tl!("Install version {version}"), &[("version", tag)]);
        let open = entry.installed_label().map_or_else(|| tl!("Open").to_string(), |v| fmt(tl!("Open {version}"), &[("version", &v)]));
        let why = self.version_refusal(entry, tag);
        let explain = |resp: egui::Response| match &why {
            Some(why) => resp.on_disabled_hover_text(why),
            None => resp,
        };
        if let Some(split) = widgets::split_layout(ui, main_w, &[&open, tl!("Open")], &[&install, tl!("Install")], false) {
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
                self.install_app(id);
            }
        } else if checked {
            let resp = widgets::labelled_button(ui, fitted(ui, &install, &[tl!("Install")], main_w), &install, Kind::Primary, main_w);
            if self.size_hint(resp, entry).clicked() {
                self.install_app(id);
            }
        } else if widgets::labelled_button(ui, fitted(ui, &open, &[tl!("Open")], main_w), &open, Kind::Secondary, main_w).clicked() {
            self.launch_app(id);
        }
    }

    /// The button that installs an update (`update`). While the update waits, an installed copy
    /// can still be opened as it is: an Open half, naming its version where there's room, sits
    /// before the update half, or above it in a table row too narrow for both side by side. Where
    /// they don't fit at all, the update button shows alone and Open stays in the `⋯` menu.
    fn update_button(
        &mut self,
        ui: &mut Ui,
        entry: &AppEntry,
        status: &AppStatus,
        update: &UpdateLabels,
        size_tip: Option<&str>,
        (main_w, place): (f32, Place),
    ) {
        let id = entry.app.id;
        if let Some((open, about)) = open_labels(entry, status)
            && let Some(split) = update_split(ui, place, main_w, &open, update)
        {
            let (open, install) = widgets::split_button(
                ui,
                widgets::Half { label: &about, kind: Kind::Secondary, enabled: true },
                widgets::Half { label: &update.label, kind: update_kind(status), enabled: true },
                split,
            );
            if open.on_hover_text(&about).clicked() {
                self.launch_app(id);
            }
            let install = match update.tip {
                Some(tip) => install.on_hover_text(tip),
                None => install,
            };
            if self.size_hint_with(install, entry, size_tip).clicked() {
                self.install_app(id);
            }
            return;
        }
        // Shortened to fit, it is still read out in full.
        let resp = widgets::labelled_button(ui, fitted(ui, &update.label, &update.shorter, main_w), &update.label, update_kind(status), main_w);
        let resp = match update.tip {
            Some(tip) => resp.on_hover_text(tip),
            None => resp,
        };
        if self.size_hint_with(resp, entry, size_tip).clicked() {
            self.install_app(id);
        }
    }

    /// The card's "…" menu. Backend commands are queued at the action boundary; dialog, settings and
    /// external-link actions happen inline. "Download again" appears
    /// only for a kept download in a ready available/update state and cancels before installing;
    /// `links` adds the website/repository/releases rows, which the details drawer omits because it
    /// shows them as buttons.
    fn menu(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, links: bool, allow_reorder: bool) {
        self.menu_sized(ui, entry, status, links, allow_reorder, crate::density::control_h(ui));
    }

    fn menu_sized(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, links: bool, allow_reorder: bool, size: f32) {
        widgets::more_menu(ui, entry.app.name, size, |ui| self.menu_items(ui, entry, status, links, allow_reorder));
    }

    /// The rows of an app's menu, the same from the "…" button and from a right-click on its card.
    fn menu_items(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus, links: bool, allow_reorder: bool) {
        let id = entry.app.id.to_string();
        let manage = self.caps.manage_apps;
        {
            let installed = manage && status.is_installed();
            if installed {
                self.menu_open(ui, &id);
            }
            if entry.release().is_some() && ui.action(tl!("Release notes")).clicked() {
                self.dialog = Some(Dialog::Notes(id.clone()));
                ui.close();
            }
            if ui.action(tl!("Choose version")).clicked() {
                self.open_versions(&id);
                ui.close();
            }
            self.menu_pin(ui, entry, &id, allow_reorder);
            // Only where Install would download: an up-to-date app would be reinstalled.
            let can_download_again =
                manage && entry.ready && entry.paused.is_none() && matches!(status, AppStatus::Available | AppStatus::UpdateAvailable);
            if can_download_again && ui.action(tl!("Download again")).clicked() {
                self.act_command(Command::Cancel { app: id.clone() });
                self.install_app(&id);
                ui.close();
            }
            if installed {
                self.menu_installed(ui, entry, status);
            }
            if !manage {
                self.menu_downloads(ui, entry);
            }
            // The drawer shows the links as buttons, so its menu leaves them out (but keeps Hide).
            if links {
                widgets::menu_separator(ui);
                let link = |ui: &mut Ui, label: &str, url: String| {
                    if ui.action(label).clicked() {
                        widgets::open_external_link(ui.ctx(), &url);
                        ui.close();
                    }
                };
                link(ui, tl!("Website"), entry.app.website());
                link(ui, tl!("GitHub repository"), entry.app.repo_url());
                link(ui, tl!("All releases"), entry.app.releases_url());
            }
            self.menu_hide(ui, entry, &id);
        }
    }

    /// Pin — or unpin — the app at the top of the list. Hidden apps are not offered Pin to top
    /// (they can still Unpin if somehow still pinned). Move up/down only where reordering is
    /// allowed (grid/table), same rule as the drag grip.
    fn menu_pin(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str, allow_reorder: bool) {
        widgets::menu_separator(ui);
        let pinned = self.settings.is_pinned(entry.app.id);
        let hidden = self.settings.hidden.contains(entry.app.id);
        if pinned {
            if ui.action(tl!("Unpin")).clicked() {
                self.settings.unpin_app(id);
                ui.close();
            }
            if allow_reorder && !self.order_held() {
                // Neighbors must be on screen under the current search/filter — catalog presence alone
                // would let Move skip over a filtered pin with no visible change.
                let visible: std::collections::HashSet<&str> = self.cached_visible_ids().iter().copied().collect();
                let known = |pid: &str| visible.contains(pid);
                // Up: into the slot before the neighbour above; down: into the slot after the one below.
                let up = self.settings.pinned_neighbor(id, -1, known);
                let down = self.settings.pinned_neighbor(id, 1, known).map(|j| j + 1);
                for (slot, label) in [(up, tl!("Move up")), (down, tl!("Move down"))] {
                    if let Some(slot) = slot
                        && ui.action(label).clicked()
                    {
                        self.settings.reorder_pinned_to(id, slot);
                        ui.close();
                    }
                }
            }
        } else {
            if !hidden && ui.action(tl!("Pin to top")).clicked() {
                self.settings.pin_app(id);
                ui.close();
            }
            // A card that is not pinned moves in the user's own order (`card_order`).
            if allow_reorder && self.settings.view == ViewMode::Grid {
                self.menu_order(ui, id);
            }
        }
    }

    fn menu_open(&mut self, ui: &mut Ui, id: &str) {
        if ui.action(tl!("Open")).clicked() {
            self.launch_app(id);
            ui.close();
        }
    }

    /// The installed copy's rows of the actions menu, from the list the Manage tab also shows
    /// (details_manage.rs), with Uninstall apart under a rule.
    fn menu_installed(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus) {
        for (action, label) in self.installed_actions(entry, status) {
            let uninstall = action == crate::details_manage::InstalledAction::Uninstall;
            if uninstall {
                widgets::menu_separator(ui);
            }
            let text = if uninstall { RichText::new(label).color(Tokens::get(ui.ctx()).bad) } else { RichText::new(label) };
            if ui.action(text).clicked() {
                self.run_installed(action, entry.app.id);
                ui.close();
            }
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
                pick_asset(r, &stems, p, &[*k]).map(|(a, _)| {
                    let label = match widgets::known_bytes(a.size) {
                        Some(size) => format!("{} · {size}", crate::i18n::t(k.label())),
                        None => crate::i18n::t(k.label()).to_string(),
                    };
                    (label, a.url.clone())
                })
            })
            .collect();
        if !options.is_empty() {
            widgets::menu_separator(ui);
            for (label, url) in options {
                if ui.action(label).clicked() {
                    widgets::open_external_link(ui.ctx(), &url);
                    ui.close();
                }
            }
        }
    }

    /// Hide — or unhide — the app, keeping the Hidden filter sane when the hidden set empties.
    /// Hiding also clears a pin so a hidden app cannot float back into the main list.
    fn menu_hide(&mut self, ui: &mut Ui, entry: &AppEntry, id: &str) {
        widgets::menu_separator(ui);
        let hidden = self.settings.hidden.contains(entry.app.id);
        if ui.action(if hidden { tl!("Unhide App") } else { tl!("Hide App") }).clicked() {
            self.toggle_hidden(id);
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

/// The pages the toolbar's toggle offers, in order: the Craft App Suite, Fonts (desktop only),
/// and Extensions when its feature flag is enabled.
fn pages(extensions: bool) -> Vec<(Page, widgets::Cell<'static>)> {
    let mut pages = vec![(Page::Apps, widgets::Cell { label: tl!("Apps"), tip: tl!("Craft App Suite"), count: None })];
    if cfg!(not(target_arch = "wasm32")) {
        pages.push((Page::Fonts, widgets::Cell { label: tl!("Fonts"), tip: tl!("Fonts for every Craft app"), count: None }));
    }
    if extensions {
        pages.push((Page::Extensions, widgets::Cell { label: tl!("Extensions"), tip: tl!("Extensions"), count: None }));
    }
    pages
}

/// What the sort dropdown offers: the order and, for names and installation, which way.
const GRID_SORTS: [(SortKey, bool); 7] = [
    (SortKey::Name, false),
    (SortKey::Name, true),
    (SortKey::Released, true),
    (SortKey::Frequent, true),
    (SortKey::Installation, true),
    (SortKey::Installation, false),
    (SortKey::Custom, false),
];

/// The visible order (excluding pinned apps) and the picker must agree at every width.
pub(crate) fn effective_sort(s: &crate::settings::Settings) -> (SortKey, bool) {
    if s.view == ViewMode::Grid || s.sort == SortKey::Suite { grid_sort_now(s) } else { (s.sort, s.sort_descending) }
}

/// The Sort button's narrowest width; it grows to fit the longest order in the language shown.
const SORT_W: f32 = 120.0;

/// Which of [`GRID_SORTS`] the settings come to. A sort never chosen (the old suite order) reads as
/// Installed, so a first run still opens with the apps on this computer at the top; a table
/// column reads as Name, A to Z.
pub(crate) fn grid_sort_now(s: &crate::settings::Settings) -> (SortKey, bool) {
    match s.sort {
        SortKey::Name => (SortKey::Name, s.sort_descending),
        SortKey::Released => (SortKey::Released, true),
        SortKey::Frequent => (SortKey::Frequent, true),
        SortKey::Installation => (SortKey::Installation, s.sort_descending),
        SortKey::Suite => (SortKey::Installation, false),
        SortKey::Custom => (SortKey::Custom, false),
        _ => (SortKey::Name, false),
    }
}

fn grid_sort_label((key, descending): (SortKey, bool)) -> String {
    // Reuse the already translated sort keys and directions for the less common table orders.
    // In particular, a reversed release-date column must not claim to show recently updated apps.
    let directed = |label: &str| format!("{label} ({})", if descending { tl!("Descending") } else { tl!("Ascending") });
    match (key, descending) {
        (SortKey::Released, true) => tl!("Recently updated").to_owned(),
        (SortKey::Released, false) => directed(tr_ctx(current(), "column", "Released")),
        (SortKey::Frequent, true) => tl!("Frequently used").to_owned(),
        (SortKey::Frequent, false) => directed(tl!("Frequently used")),
        (SortKey::Status, _) => directed(tl!("Status")),
        (SortKey::Installed, _) => directed(tl!("Installed version")),
        (SortKey::Latest, _) => directed(tl!("Latest version")),
        (SortKey::Installation, true) => tl!("Not installed").to_owned(),
        (SortKey::Installation, false) => tl!("Installed").to_owned(),
        (SortKey::Custom, _) => tl!("Custom").to_owned(),
        (_, true) => tl!("Name (Z–A)").to_owned(),
        _ => tl!("Name (A–Z)").to_owned(),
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

#[path = "card_classic.rs"]
mod card_classic;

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

    #[test]
    fn card_size_and_tip_handles_single_pass_sizes_including_partial_zero_assets() {
        use std::cell::Cell;
        use std::rc::Rc;

        use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event, LatestRelease};
        use artcraft_launcher_core::{CraftApp, Os};

        struct CountingBackend {
            size_calls: Rc<Cell<usize>>,
            size: Option<(PackageKind, u64)>,
            manage: bool,
        }
        impl Backend for CountingBackend {
            fn send(&mut self, _command: Command) {}
            fn poll(&mut self) -> Vec<Event> {
                Vec::new()
            }
            fn capabilities(&self) -> Capabilities {
                Capabilities { manage_apps: self.manage, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
            }
            fn platform(&self) -> Option<Platform> {
                Some(Platform { os: Os::Linux, arch: Arch::X64 })
            }
            fn download_size(&self, _app: &str) -> Option<(PackageKind, u64)> {
                self.size_calls.set(self.size_calls.get() + 1);
                self.size
            }
            fn now(&self) -> i64 {
                0
            }
        }

        // Managed desktop path: single lookup yields both card label and button hover text.
        let calls = Rc::new(Cell::new(0));
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        let ui = LauncherUi::new(
            &ctx,
            Box::new(CountingBackend { size_calls: calls.clone(), size: Some((PackageKind::AppImage, 40_000_000)), manage: true }),
            crate::settings::Settings { language: "en".into(), notify: false, ..Default::default() },
        );
        let mut entry = AppEntry::new(CraftApp::by_id("photocraft").unwrap());
        let (card, tip) = ui.card_size_and_tip(&entry, &Primary::Install);
        assert_eq!(calls.get(), 1);
        assert!(card.is_some());
        assert_eq!(card.as_ref().map(|(_, t)| t.as_str()), tip.as_deref());

        // Non-installable action skips `download_sizes` completely.
        let (none_card, none_tip) = ui.card_size_and_tip(&entry, &Primary::Unavailable("Offline"));
        assert_eq!(calls.get(), 1);
        assert!(none_card.is_none() && none_tip.is_none());

        // Unmanaged web path with one unknown-size (0) format and one known-size format:
        // card hides incomplete size range while button tooltip keeps the known format.
        let web_ui = LauncherUi::new(
            &ctx,
            Box::new(CountingBackend { size_calls: Rc::new(Cell::new(0)), size: None, manage: false }),
            crate::settings::Settings { language: "en".into(), notify: false, ..Default::default() },
        );
        entry.latest = Some(LatestRelease::Found(Release {
            tag: "v1.0.0".into(),
            assets: vec![
                Asset { name: "photocraft-1.0.0-linux-x86_64.AppImage".into(), size: 25_000_000, url: "https://dl.example/a".into(), sha256: None },
                Asset { name: "photocraft-1.0.0-linux-x86_64.deb".into(), size: 0, url: "https://dl.example/b".into(), sha256: None },
            ],
            ..Default::default()
        }));
        let (mixed_card, mixed_tip) = web_ui.card_size_and_tip(&entry, &Primary::Download("https://dl.example/a".into()));
        assert!(mixed_card.is_none(), "incomplete format sizes should not show a misleading range on the card");
        assert!(mixed_tip.as_deref().is_some_and(|t| t.contains("AppImage")), "known format tooltip must be preserved: {mixed_tip:?}");
    }
}
