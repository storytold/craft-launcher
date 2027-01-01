//! The details page's header when the page is wide and tall: it stays at the top while the page
//! scrolls under it, and folds from the full hero into one compact bar (epic #1803, P2-2).
//!
//! Invariants:
//! - The page's scroll area spans the card from its top, so its bar runs the card's full height;
//!   the header is drawn over it afterwards, narrowed by the bar's gutter so the bar stays seen.
//! - The header's bottom edge follows the page (one pixel of scroll lifts it one pixel) until it
//!   is as short as the compact bar, so the page never parts from it or slides beneath it early.
//! - The swap from hero to bar is eased over the first [`COLLAPSE_PX`] of scroll and follows the
//!   scroll position, not a clock, so it needs no animation and runs the same with motion off.
//! - On the wide card (`details_wide::mockup_layout`) the bar is Jeremy's mockup (03/12): one row
//!   with the icon and wordmark at the left and plain buttons then the close at the right, no
//!   arrows, pin or ⋯; a running or paused download adds a status line and a progress bar under it.

use artcraft_launcher_core::protocol::{Command, JobPhase};
use egui::{CornerRadius, Id, Margin, Rect, RichText, Ui, emath::easing, vec2};

use crate::app::LauncherUi;
use crate::i18n::fmt;
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::widgets::{self, Kind};
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::status::AppStatus;

/// How far the page scrolls while the hero gives way to the compact bar.
pub(crate) const COLLAPSE_PX: f32 = 80.0;
/// The wide compact bar has one row; the narrower bar always reserves two for actions.
const BAR_H: f32 = 72.0;
const COMPACT_BAR_H: f32 = 112.0;
/// The wide card's bar with a download: the row, then an 8 px gap, the status line, 6 px and the
/// progress bar, inside the same 16 px margins.
const WIDE_BAR_WITH_JOB_H: f32 = 104.0;
/// The wide bar's app icon and its progress bar.
const WIDE_ICON: f32 = 26.0;
const PROGRESS_H: f32 = 3.0;
/// The full hero's height until it has been measured once (the 1200 px wide hero).
const HERO_GUESS_H: f32 = crate::details_hero::WIDE_HERO_H;

/// How far the hero has given way to the compact bar, 0 to 1, after `offset` px of scroll.
pub(crate) fn collapse_progress(offset: f32) -> f32 {
    easing::cubic_in_out((offset / COLLAPSE_PX).clamp(0.0, 1.0))
}

/// The header's height after `offset` px of scroll: it lifts with the page down to `bar`.
pub(crate) fn header_height(full: f32, bar: f32, offset: f32) -> f32 {
    (full - offset.max(0.0)).max(bar.min(full))
}

/// Where the pinned header is this frame, worked out before the page is drawn.
pub(crate) struct Fold {
    /// The full hero's height: the page leaves this much room at its top.
    pub(crate) full: f32,
    /// The header's height now.
    pub(crate) height: f32,
    /// How far the hero has given way to the bar, 0 to 1.
    pub(crate) progress: f32,
    /// The header's top-left and width; its height is `height`.
    area: Rect,
    key: Id,
}

impl Fold {
    /// The fold for `entry`'s page scrolled `offset` px, its header at `area`'s top-left and width;
    /// `manage` when this launcher can resume a paused download (else the bar shows no transfer).
    pub(crate) fn new(ui: &Ui, area: Rect, offset: f32, entry: &AppEntry, manage: bool) -> Self {
        let key = Id::unique("details-hero-height");
        let full = ui.ctx().data(|d| d.get_temp::<f32>(key)).unwrap_or(HERO_GUESS_H);
        let bar = if !crate::details_wide::mockup_layout(ui.ctx()) {
            COMPACT_BAR_H
        } else if entry.job.is_some() || (entry.paused.is_some() && manage) {
            WIDE_BAR_WITH_JOB_H
        } else {
            BAR_H
        };
        Self { full, height: header_height(full, bar, offset), progress: collapse_progress(offset), area, key }
    }
}

/// Both headers are painted during the crossfade, but only the dominant one may take
/// pointer or keyboard input or be exposed to assistive technology. The scroll position
/// can remain between the two endpoints indefinitely. Apply opacity after disabling so
/// the inactive header still paints at its intended crossfade opacity. `set_opacity` replaces
/// what the card handed down, so the crossfade is scaled by it: otherwise the header stays
/// solid while the card fades in or out around it.
fn fade_header(ui: &mut Ui, active: bool, opacity: f32) {
    let card = ui.opacity();
    if !active {
        ui.disable();
        ui.ctx().accesskit_node_builder(ui.unique_id(), |node| node.set_hidden());
    }
    ui.set_opacity(card * opacity);
}

impl LauncherUi {
    /// Draws the pinned header where `fold` puts it.
    pub(crate) fn folding_header(
        &mut self,
        ui: &mut Ui,
        fold: &Fold,
        entry: &AppEntry,
        details: &AppDetails,
        around: (Option<&str>, Option<&str>),
        t: &Tokens,
    ) {
        let rect = Rect::from_min_size(fold.area.min, vec2(fold.area.width(), fold.height));
        ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, t.surface);
        let clip = ui.clip_rect().intersect(rect);
        let focused = ui.memory(|m| m.focused());
        let hero_close = ui.ctx().data(|d| d.get_temp::<Id>(Id::unique("details-hero-close")));
        let bar_close = ui.ctx().data(|d| d.get_temp::<Id>(Id::unique("details-bar-close")));
        let bar_active = fold.progress >= 0.5;
        if fold.progress < 1.0 {
            // The hero lifts out of the top as the header shortens, and fades as the bar comes in.
            let lifted = Rect::from_min_size(rect.min - vec2(0.0, fold.full - fold.height), vec2(rect.width(), fold.full));
            let mut hero =
                ui.new_child(egui::UiBuilder::new().id_salt("details-hero-full").max_rect(lifted).layout(egui::Layout::top_down(egui::Align::Min)));
            hero.set_clip_rect(clip);
            fade_header(&mut hero, !bar_active, 1.0 - fold.progress);
            self.details_hero(&mut hero, entry, details, t, around, true);
            let measured = hero.min_rect().height();
            if (measured - fold.full).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(fold.key, measured));
                ui.ctx().request_repaint();
            }
        }
        if fold.progress > 0.0 {
            let mut bar =
                ui.new_child(egui::UiBuilder::new().id_salt("details-hero-bar").max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
            bar.set_clip_rect(clip);
            fade_header(&mut bar, bar_active, fold.progress);
            if crate::details_wide::mockup_layout(ui.ctx()) {
                self.wide_compact_bar(&mut bar, entry, t);
            } else {
                self.compact_bar(&mut bar, entry, around, t);
            }
        }
        // The inactive header stops accepting focus at the crossfade midpoint. Drawing
        // only one header can also change its auto ID at an endpoint, so follow the
        // currently active Close whenever either header owned focus before this draw.
        let close_focused = focused.is_some() && (focused == hero_close || focused == bar_close);
        let destination = if bar_active { "details-bar-close" } else { "details-hero-close" };
        if close_focused
            && let Some(id) = ui.ctx().data(|d| d.get_temp::<Id>(Id::unique(destination)))
            && Some(id) != focused
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    }

    /// The header folded: the wordmark and the close and previous / next buttons, with the
    /// primary or running-job actions on a second row.
    fn compact_bar(&mut self, ui: &mut Ui, entry: &AppEntry, around: (Option<&str>, Option<&str>), t: &Tokens) {
        egui::Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::wordmark(ui, entry.app, 18.0);
                self.hero_top_row(ui, around, t, true);
            });
            ui.horizontal(|ui| {
                let status = entry.status(self.platform, self.caps.manage_apps);
                self.actions_in(ui, entry, &status, ui.available_width(), crate::views::Place::Details)
            });
        });
    }

    /// The wide card's folded header (Jeremy's mockup, 03/12): the icon and wordmark at the left;
    /// at the right the hero's plain buttons, or a download's Cancel, Open and Pause, then the
    /// close. A download adds a status line and a progress bar under the row.
    fn wide_compact_bar(&mut self, ui: &mut Ui, entry: &AppEntry, t: &Tokens) {
        let status = entry.status(self.platform, self.caps.manage_apps);
        let area = ui.max_rect().shrink(16.0);
        let row = Rect::from_min_size(area.min, vec2(area.width(), crate::density::control_h(ui)));
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        left.spacing_mut().item_spacing.x = 10.0;
        if let Some(image) = crate::icons::app_image(left.ctx(), entry.app.id, true) {
            // Decorative: the wordmark beside it carries the app name.
            let (icon, _) = left.allocate_exact_size(vec2(WIDE_ICON, WIDE_ICON), egui::Sense::hover());
            image.corner_radius(6).paint_at(&left, icon);
        }
        widgets::wordmark(&mut left, entry.app, 18.0);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
        right.spacing_mut().item_spacing.x = 10.0;
        self.details_close(&mut right, true);
        let Some((line, fraction)) = self.wide_bar_transfer(&mut right, entry, &status) else {
            self.hero_actions(&mut right, entry, &status);
            return;
        };
        let text = Rect::from_min_size(row.left_bottom() + vec2(0.0, 8.0), vec2(area.width(), 14.0));
        // A label, not painted text, so screen readers hear how the download is going.
        let mut status_line = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
        status_line.add(crate::controls::Caption::new(RichText::new(line).size(12.0).color(t.muted)).selectable(false).truncate());
        let track = Rect::from_min_size(text.left_bottom() + vec2(0.0, 6.0), vec2(area.width(), PROGRESS_H));
        ui.painter().rect_filled(track, CornerRadius::ZERO, t.line);
        if let Some(f) = fraction {
            ui.painter().rect_filled(track.with_max_x(track.left() + f * track.width()), CornerRadius::ZERO, t.accent);
        }
    }

    /// A running or paused download's buttons in the wide bar's right-to-left `ui`: Pause (or
    /// Resume), Open while the app is installed, then Cancel, so they read Cancel, Open, Pause.
    /// Returns the status line and how far it got, or `None` with no download.
    fn wide_bar_transfer(&mut self, ui: &mut Ui, entry: &AppEntry, status: &AppStatus) -> Option<(String, Option<f32>)> {
        let id = entry.app.id;
        let installed = status.is_installed();
        if let Some(p) = entry.paused.filter(|_| entry.job.is_none() && self.caps.manage_apps) {
            let resume = if entry.interrupted { tl!("Retry") } else { tl!("Resume") };
            if widgets::button(ui, resume, Kind::Secondary, 90.0).clicked() {
                self.resume_app(id);
            }
            self.wide_bar_open(ui, entry, installed);
            if widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).on_hover_text(tl!("Discard download")).clicked() {
                self.chosen_installs.remove(id);
                self.act_command(Command::Cancel { app: id.to_string() });
            }
            let line = if p.total > 0 {
                fmt(tl!("{done} of {total} downloaded"), &[("done", &widgets::human_bytes(p.done)), ("total", &widgets::human_bytes(p.total))])
            } else {
                fmt(tl!("{done} downloaded"), &[("done", &widgets::human_bytes(p.done))])
            };
            return Some((line, entry.transfer_progress()));
        }
        let phase = entry.job?;
        let downloading = matches!(phase, JobPhase::Downloading { .. } | JobPhase::Reconnecting { .. });
        // Waiting for a turn has not started the job, so it can still be called off.
        let cancellable = downloading || matches!(phase, JobPhase::Queued | JobPhase::Waiting);
        if downloading && widgets::button(ui, tl!("Pause"), Kind::Secondary, 90.0).on_hover_text(tl!("Pause download")).clicked() {
            self.act_command(Command::Pause { app: id.to_string() });
        }
        // Open is offered only before the installer runs, so it never races the install.
        if cancellable {
            self.wide_bar_open(ui, entry, installed);
        }
        if cancellable && widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).on_hover_text(tl!("Cancel download")).clicked() {
            self.act_command(Command::Cancel { app: id.to_string() });
        }
        let line = match phase {
            JobPhase::Downloading { .. } => {
                let version = self.pinned_version(id).map(str::to_owned).or_else(|| entry.latest_label());
                match version {
                    Some(version) => fmt(tl!("Downloading {name} {version}"), &[("name", entry.app.name), ("version", &version)]),
                    None => tl!("Downloading…").to_owned(),
                }
            }
            JobPhase::Reconnecting { .. } => tl!("Reconnecting…").to_owned(),
            JobPhase::Verifying => tl!("Verifying checksum…").to_owned(),
            JobPhase::Queued => tl!("Waiting for another download…").to_owned(),
            JobPhase::Waiting => tl!("Waiting for another app…").to_owned(),
            JobPhase::Installing => tl!("Installing…").to_owned(),
            JobPhase::Removing => tl!("Removing…").to_owned(),
            JobPhase::Moving => tl!("Moving…").to_owned(),
        };
        Some((line, entry.transfer_progress()))
    }

    /// "Open" in the wide bar while a download runs, when there is a copy to open.
    fn wide_bar_open(&mut self, ui: &mut Ui, entry: &AppEntry, installed: bool) {
        if installed && widgets::button(ui, tl!("Open"), Kind::Secondary, 90.0).clicked() {
            self.launch_app(entry.app.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hero_gives_way_gradually_and_only_while_the_page_scrolls_the_first_stretch() {
        assert_eq!(collapse_progress(0.0), 0.0);
        let quarter = collapse_progress(COLLAPSE_PX / 4.0);
        let half = collapse_progress(COLLAPSE_PX / 2.0);
        assert!(0.0 < quarter && quarter < half && half < 1.0, "{quarter} {half}");
        // Eased: slow at the start, so a nudge of the wheel barely moves it.
        assert!(quarter < 0.25, "{quarter}");
        assert_eq!(collapse_progress(COLLAPSE_PX * 3.0), 1.0);
        assert_eq!(collapse_progress(-10.0), 0.0);
    }

    #[test]
    fn the_header_lifts_with_the_page_and_stops_at_the_bar() {
        let (full, bar) = (232.0, 72.0);
        assert_eq!(header_height(full, bar, 0.0), full);
        let lifted = header_height(full, bar, 30.0);
        assert!(lifted < full && full - lifted <= 30.0, "{lifted}");
        assert_eq!(header_height(full, bar, 1000.0), bar);
        // A hero shorter than the bar never grows to it.
        assert!(header_height(60.0, bar, 0.0) <= 60.0);
    }
}
