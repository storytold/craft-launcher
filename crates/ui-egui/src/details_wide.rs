//! The details card's wide layout (content 1200 px or wider), drawn to Jeremy's mockup (03/12):
//! "About this app" and "What's new" on the left, the Installation facts on the right, and a
//! footer bar pinned under the page with the app's website, source code and support links.
//! Narrower cards keep the stacked layout in `details.rs`.

use artcraft_launcher_core::CraftApp;
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::release::{Release, is_nightly};
use egui::{Margin, RichText, Ui};

use crate::app::LauncherUi;
use crate::details::DetailTab;
use crate::i18n::{current, fmt, tr_ctx};
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::views::date_text;
use crate::widgets::{self, Kind};

/// The footer bar's height: a 36 px button row with 18 px above and below.
pub(crate) const FOOTER_H: f32 = 72.0;
/// The pitch of the Installation rows (mockup: 30 px from one row to the next).
const ROW_PITCH: f32 = 30.0;

/// Whether the window is wide enough for the mockup's layout.
pub(crate) fn mockup_layout(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() >= 1200.0
}

/// The release's channel as the page names it: Nightly, Beta (any other prerelease) or Stable.
pub(crate) fn channel(release: &Release) -> &'static str {
    if is_nightly(release) {
        tl!("Nightly")
    } else if release.prerelease {
        tl!("Beta")
    } else {
        tl!("Stable")
    }
}

/// Where "Support" goes: the app's issue tracker.
fn support_url(app: &CraftApp) -> String {
    format!("{}/issues", app.repo_url())
}

impl LauncherUi {
    /// The Overview tab on a wide card: the story and what's new at the left, the Installation
    /// facts and the version choice at the right.
    pub(crate) fn wide_overview(&mut self, ui: &mut Ui, entry: &AppEntry, details: &AppDetails, t: &Tokens) {
        let width = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            ui.vertical(|ui| {
                ui.set_width((width * 0.62).floor());
                ui.spacing_mut().item_spacing.y = 14.0;
                ui.label(widgets::heading(tl!("About this app"), 16.0, t.ink));
                for paragraph in details.paragraphs() {
                    ui.add(egui::Label::new(RichText::new(tr_ctx(current(), entry.app.id, paragraph)).color(t.muted)).wrap());
                }
                if let Some(release) = entry.release() {
                    ui.add_space(8.0);
                    let version = release.version_label();
                    ui.label(widgets::heading(&fmt(tl!("What's new in {version}"), &[("version", &version)]), 16.0, t.ink));
                    let released = match release.published_at {
                        Some(at) => fmt(tl!("Released {date} · {channel}"), &[("date", &date_text(at)), ("channel", channel(release))]),
                        None => channel(release).to_owned(),
                    };
                    ui.small(RichText::new(released).color(t.muted));
                    crate::notes::show_in_details(ui, &release.notes);
                }
            });
            ui.vertical(|ui| {
                ui.set_width((width * 0.38 - 24.0).floor());
                self.installation(ui, entry, t);
            });
        });
    }

    /// The Installation column: Version, Available, Release and App size, then Choose version
    /// with, while a version is pinned, what that means.
    fn installation(&mut self, ui: &mut Ui, entry: &AppEntry, t: &Tokens) {
        ui.label(widgets::heading(tl!("Installation"), 16.0, t.ink));
        ui.add_space(4.0);
        let size = self.backend.download_size(entry.app.id).and_then(|(_, bytes)| widgets::known_bytes(bytes));
        let rows = [
            (tl!("Version"), entry.installed_label()),
            (tl!("Available"), entry.latest_label()),
            (tl!("Release"), entry.release().map(|r| channel(r).to_owned())),
            (tl!("App size"), size),
        ];
        ui.spacing_mut().item_spacing.y = 0.0;
        for (label, value) in rows {
            if let Some(value) = value {
                fact_row(ui, |ui| {
                    ui.label(RichText::new(label).color(t.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(value));
                });
            }
        }
        self.request_versions(entry.app.id);
        // One row like the facts above: the label left, a compact dropdown right.
        fact_row(ui, |ui| {
            let label = ui.label(RichText::new(tl!("Choose version")).color(t.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.version_combo_compact(ui, entry.app.id, entry.app, label.id);
            });
        });
        if entry.installed.is_some() && self.settings.updates_ignored(entry.app.id) {
            fact_row(ui, |ui| {
                ui.label(RichText::new(tl!("Updates")).color(t.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(tl!("Ignored"));
                    self.updates_ignored_indicator(ui, entry.app.id);
                });
            });
        }
        let Some(tag) = self.pinned_version(entry.app.id).map(str::to_owned) else { return };
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(fmt(tl!("Installing {version} keeps it pinned."), &[("version", &tag)])).size(12.0).color(t.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.link(RichText::new(tl!("Release history")).size(12.0).color(t.accent_ink)).clicked() {
                    self.detail_tab = DetailTab::Notes;
                }
            });
        });
        ui.add(egui::Label::new(RichText::new(tl!("Files saved by a newer version may not open in an older one.")).size(12.0).color(t.muted)).wrap());
    }

    /// The bar pinned under the page: App website and Source code at the left, Support at the
    /// right, under a hairline.
    pub(crate) fn details_footer(&mut self, ui: &mut Ui, app: &CraftApp, t: &Tokens) {
        let top = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), top + 0.5, t.hairline());
        egui::Frame::new().inner_margin(Margin::symmetric(24, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for (label, url) in
                    [(tl!("App website"), app.website()), (tl!("Source code"), app.repo_url()), (tl!("All releases"), app.releases_url())]
                {
                    if widgets::button(ui, label, Kind::Secondary, 120.0).on_hover_text(url.as_str()).clicked() {
                        widgets::open_external_link(ui.ctx(), &url);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let url = support_url(app);
                    if widgets::button(ui, tl!("Support"), Kind::Secondary, 150.0).on_hover_text(url.as_str()).clicked() {
                        widgets::open_external_link(ui.ctx(), &url);
                    }
                });
            });
        });
    }
}

/// One Installation row, [`ROW_PITCH`] tall with its contents centred.
pub(crate) fn fact_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), ROW_PITCH);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        add(ui);
    });
}
