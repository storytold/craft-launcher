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

use egui::{Id, Margin, Rect, Ui, emath::easing, vec2};

use crate::app::LauncherUi;
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::widgets;
use artcraft_launcher_core::details::AppDetails;

/// How far the page scrolls while the hero gives way to the compact bar.
pub(crate) const COLLAPSE_PX: f32 = 80.0;
/// The compact bar: 16 px margins round one 40 px row, or two while a job runs.
const BAR_H: f32 = 72.0;
const BAR_WITH_JOB_H: f32 = 112.0;
/// The full hero's height until it has been measured once (the 1200 px wide hero).
const HERO_GUESS_H: f32 = 232.0;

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
    /// The fold for a page scrolled `offset` px, its header at `area`'s top-left and width;
    /// `job` while an install or update runs.
    pub(crate) fn new(ui: &Ui, area: Rect, offset: f32, job: bool) -> Self {
        let key = Id::unique("details-hero-height");
        let full = ui.ctx().data(|d| d.get_temp::<f32>(key)).unwrap_or(HERO_GUESS_H);
        let bar = if job { BAR_WITH_JOB_H } else { BAR_H };
        Self { full, height: header_height(full, bar, offset), progress: collapse_progress(offset), area, key }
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
        let clip = ui.clip_rect().intersect(rect);
        if fold.progress < 1.0 {
            // The hero lifts out of the top as the header shortens, and fades as the bar comes in.
            let lifted = Rect::from_min_size(rect.min - vec2(0.0, fold.full - fold.height), vec2(rect.width(), fold.full));
            let mut hero =
                ui.new_child(egui::UiBuilder::new().id_salt("details-hero-full").max_rect(lifted).layout(egui::Layout::top_down(egui::Align::Min)));
            hero.set_clip_rect(clip);
            hero.set_opacity(1.0 - fold.progress);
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
            bar.set_opacity(fold.progress);
            self.compact_bar(&mut bar, entry, around, t);
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    }

    /// The header folded: the wordmark and the close and previous / next buttons, with the
    /// running job's buttons on a second row.
    fn compact_bar(&mut self, ui: &mut Ui, entry: &AppEntry, around: (Option<&str>, Option<&str>), t: &Tokens) {
        egui::Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::wordmark(ui, entry.app, 18.0);
                self.hero_top_row(ui, around, t);
            });
            if entry.job.is_some() {
                ui.horizontal(|ui| {
                    let status = entry.status(self.platform, self.caps.manage_apps);
                    self.actions_in(ui, entry, &status, ui.available_width(), crate::views::Place::Details)
                });
            }
        });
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
