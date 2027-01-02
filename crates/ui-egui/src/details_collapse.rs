//! The details page's header when the page is wide and tall: it stays at the top while the page
//! scrolls under it, and folds from the full hero into one compact bar (epic #1803, P2-2).
//!
//! Invariants:
//! - The page's scroll area spans the card from its top, so its bar runs the card's full height;
//!   the header is drawn over it afterwards, narrowed by the bar's gutter so the bar stays seen.
//! - The header's bottom edge follows the page (one pixel of scroll lifts it one pixel) until it
//!   is as short as the compact bar, so the page never parts from it or slides beneath it early.
//! - The icon, wordmark and controls are laid out once at the current scroll position. Only
//!   the extra text fades out, so pausing or reversing the scroll never shows two headers.
//! - On the wide card (`details_wide::mockup_layout`) the bar is Jeremy's mockup (03/12): one row
//!   with the icon and wordmark at the left and plain buttons then the close at the right, no
//!   arrows, pin or ⋯; a running or paused download adds a status line and a progress bar under it.

use artcraft_launcher_core::protocol::{Command, JobPhase};
use egui::{Rect, RichText, Ui, emath::easing, lerp, pos2, vec2};

use crate::app::LauncherUi;
use crate::i18n::{current, fmt, tr_ctx};
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::widgets::{self, Kind};
use artcraft_launcher_core::details::AppDetails;
use artcraft_launcher_core::status::AppStatus;

/// Ease the change over the first part of the scroll, without a separate animation clock.
pub(crate) const COLLAPSE_PX: f32 = 50.0;
/// The wide compact bar has one row; the narrower bar always reserves two for actions.
const BAR_H: f32 = 72.0;
pub(crate) const COMPACT_BAR_H: f32 = 112.0;
/// The wide card's bar with a download: the row, then an 8 px gap, the status line, 6 px and the
/// progress bar, inside the same 16 px margins.
const WIDE_BAR_WITH_JOB_H: f32 = 104.0;
/// The wide bar's app icon and its progress bar.
const WIDE_ICON: f32 = 26.0;
const PROGRESS_H: f32 = 3.0;

fn downloaded(done: u64, total: u64) -> String {
    if total > 0 {
        fmt(tl!("{done} of {total} downloaded"), &[("done", &widgets::human_bytes(done)), ("total", &widgets::human_bytes(total))])
    } else {
        fmt(tl!("{done} downloaded"), &[("done", &widgets::human_bytes(done))])
    }
}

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
    /// The header's top-left and width; its height is `height`.
    area: Rect,
    offset: f32,
}

impl Fold {
    /// The fold for `entry`'s page scrolled `offset` px, its header at `area`'s top-left and width;
    /// `manage` when this launcher can resume a paused download (else the bar shows no transfer).
    pub(crate) fn new(ui: &Ui, area: Rect, offset: f32, entry: &AppEntry, manage: bool) -> Self {
        let (full, bar) = if crate::details_wide::mockup_layout(ui.ctx()) {
            let transfer = entry.job.is_some() || (entry.paused.is_some() && manage);
            (crate::details_hero::WIDE_HERO_H, if transfer { WIDE_BAR_WITH_JOB_H } else { BAR_H })
        } else {
            (crate::details_hero::stacked_height(ui, entry), COMPACT_BAR_H)
        };
        Self { full, height: header_height(full, bar, offset), area, offset }
    }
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
        let mut header = ui.new_child(egui::UiBuilder::new().id_salt("details-header").max_rect(rect));
        header.set_clip_rect(ui.clip_rect().intersect(rect));
        if crate::details_wide::mockup_layout(ui.ctx()) {
            self.wide_header(&mut header, entry, t, fold.offset);
        } else {
            self.stacked_header(&mut header, entry, details, around, t, fold);
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    }

    /// Keep the same buttons (and their focus) as the row moves up and pins in place.
    fn wide_header(&mut self, ui: &mut Ui, entry: &AppEntry, t: &Tokens, offset: f32) {
        let p = collapse_progress(offset);
        let area = ui.max_rect();
        let h = crate::density::control_h(ui);
        let pinned = area.top() + 16.0 + h / 2.0;
        let mid = (area.top() + crate::details_hero::WIDE_HERO_H / 2.0 - offset).max(pinned);
        let row = Rect::from_min_max(pos2(area.left(), mid - h / 2.0), pos2(area.right() - lerp(20.0..=16.0, p), mid + h / 2.0));
        let status = entry.status(self.platform, self.caps.manage_apps);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::right_to_left(egui::Align::Center)));
        right.spacing_mut().item_spacing.x = 10.0;
        self.details_close(&mut right);
        let transfer = self.wide_bar_transfer(&mut right, entry, &status);
        if transfer.is_none() {
            self.hero_actions(&mut right, entry, &status);
        }

        let mut x = area.left() + lerp(28.0..=16.0, p);
        if let Some(image) = crate::icons::app_image(ui.ctx(), entry.app.id, true) {
            let size = lerp(crate::details_hero::ICON..=WIDE_ICON, p);
            let top = lerp(area.top() + 20.0..=pinned - WIDE_ICON / 2.0, p);
            let icon = Rect::from_min_size(pos2(x, top), vec2(size, size));
            image.corner_radius(lerp(16.0..=6.0, p).round() as u8).paint_at(ui, icon);
            x = icon.right() + lerp(20.0..=10.0, p);
        }
        let top = lerp(area.top() + 20.0..=pinned - 11.0, p);
        let identity = Rect::from_min_max(pos2(x, top), pos2(right.min_rect().left() - 10.0, area.bottom()));
        let mut text = ui.new_child(egui::UiBuilder::new().max_rect(identity).layout(egui::Layout::top_down(egui::Align::Min)));
        widgets::wordmark(&mut text, entry.app, lerp(24.0..=18.0, p));
        let extra = (1.0 - 2.0 * p).max(0.0);
        if extra > 0.0 {
            text.multiply_opacity(extra);
            text.label(tr_ctx(current(), entry.app.id, entry.app.tagline));
            text.small(fmt(tl!("by {name}"), &[("name", entry.app.publisher)]));
        }

        if let Some((line, fraction)) = transfer {
            // Keep the transfer under the actions until the expanded description has faded.
            let left = lerp(area.center().x..=area.left() + 16.0, (2.0 * p - 1.0).max(0.0));
            let text = Rect::from_min_size(pos2(left, row.bottom() + 8.0), vec2(area.right() - 16.0 - left, 14.0));
            let mut line_ui = ui.new_child(egui::UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
            line_ui.add(crate::controls::Caption::new(RichText::new(line).size(12.0).color(t.muted)).selectable(false).truncate());
            let track = Rect::from_min_size(text.left_bottom() + vec2(0.0, 6.0), vec2(text.width(), PROGRESS_H));
            ui.painter().rect_filled(track, egui::CornerRadius::ZERO, t.line);
            if let Some(JobPhase::Downloading { done, total } | JobPhase::Reconnecting { done, total }) = entry.job {
                widgets::progress_fill(ui, track, fraction, t.accent);
                let progress = ui.interact(track, ui.scope_id().with("details-progress"), egui::Sense::hover());
                progress.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, downloaded(done, total)));
            } else if entry.job.is_some() {
                // A queued job may still carry the previous download's paused fraction.
                widgets::progress_fill(ui, track, None, t.accent);
            } else if fraction.is_some() {
                widgets::progress_fill(ui, track, fraction, t.accent);
            }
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
            self.pin_and_menu(ui, entry, status, crate::views::Place::Details);
            return Some((downloaded(p.done, p.total), entry.transfer_progress()));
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
        let cancel_tip = if downloading { tl!("Cancel download") } else { tl!("Cancel") };
        if (cancellable || matches!(phase, JobPhase::Moving))
            && widgets::button(ui, tl!("Cancel"), Kind::Secondary, 90.0).on_hover_text(cancel_tip).clicked()
        {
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
