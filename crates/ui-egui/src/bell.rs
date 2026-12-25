//! The header's bell: ArtCraft's announcements from the release feed, out of the way until the
//! user looks. A mark on the bell says some are unread; opening it marks them all read.
//! Nothing here opens by itself, makes a sound or raises a system notification.

use artcraft_launcher_core::notices::Notice;
use egui::{Rect, RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::i18n::tn;
use crate::theme::Tokens;
use crate::widgets::{self, Glyph};

/// The panel's max width, and the most of the window's height its list takes before it scrolls.
const PANEL_W: f32 = 440.0;
const LIST_MAX_H: f32 = 420.0;

impl LauncherUi {
    /// Announcements the user has neither dismissed nor seen in the bell.
    pub(crate) fn unread_announcements(&self) -> usize {
        self.listed().filter(|n| !self.settings.read_notices.contains(&n.id)).count()
    }

    /// Announcements neither dismissed nor past their end date.
    fn listed(&self) -> impl Iterator<Item = &Notice> {
        let now = self.backend.now();
        self.announcements.iter().filter(move |n| n.current(now) && !self.settings.dismissed_notices.contains(&n.id))
    }

    /// The bell's header cell, its unread count, and the panel it opens.
    pub(crate) fn bell(&mut self, ui: &mut Ui, height: f32) {
        let unread = self.unread_announcements();
        let name =
            if unread == 0 { tl!("Announcements").to_owned() } else { tn(unread as u64, "Announcements, {n} unread", "Announcements, {n} unread") };
        // The Gear sits to the Bell's right; in the wide header they are one joined pair.
        let bell = widgets::nav_icon_joined(ui, crate::icons::bell(), &name, height, false, true, self.bell_open);
        // A polite live region: a screen reader says the new name, with the count, when it goes up
        // while the user is elsewhere, and nothing changes on screen but the mark.
        ui.ctx().accesskit_node_builder(bell.id, |node| node.set_live(egui::accesskit::Live::Polite));
        if unread > 0 {
            unread_mark(ui, bell.rect);
        }
        if bell.clicked() {
            self.bell_open = !self.bell_open;
            if self.bell_open {
                self.bell_new = self.listed().filter(|n| !self.settings.read_notices.contains(&n.id)).map(|n| n.id.clone()).collect();
            }
        }
        let was_open = self.bell_open;
        let mut list: Vec<Notice> = self.listed().cloned().collect();
        // Newest first; an undated announcement (`None`) sorts last.
        list.sort_by_key(|n| std::cmp::Reverse(n.created_at));
        let t = Tokens::get(ui.ctx());
        let mut open = self.bell_open;
        let popup_w = PANEL_W.min((ui.ctx().content_rect().width() - 8.0).max(240.0));
        let mut close = false;
        let dismissed = egui::Popup::from_response(&bell)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_END)
            .align_alternatives(&[egui::RectAlign::BOTTOM_START])
            .gap(13.0)
            .width(popup_w)
            .accessible_name(tl!("Announcements"))
            .frame(
                egui::Frame::new()
                    .fill(t.popover)
                    .stroke(t.hairline())
                    .corner_radius(crate::theme_shape::radius(t.shape.surface))
                    .inner_margin(egui::Margin::symmetric(19, 12)),
            )
            .show(|ui| self.announcements_panel(ui, &list, popup_w - 38.0, &mut close))
            .and_then(|r| r.inner);
        self.bell_open = open && !close;
        if let Some(id) = dismissed {
            self.settings.dismissed_notices.insert(id);
        }
        // Escape hands focus back to the bell, so keyboard users carry on where they were.
        if was_open && !self.bell_open && (close || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
            bell.request_focus();
        }
    }
    fn announcements_panel(&mut self, ui: &mut Ui, notices: &[Notice], width: f32, close: &mut bool) -> Option<String> {
        let t = Tokens::get(ui.ctx());
        ui.set_width(width.max(200.0));
        let mut dismissed = None;
        ui.horizontal(|ui| {
            ui.label(widgets::heading(tl!("Announcements"), 18.0, t.ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::glyph_button(ui, Glyph::Close, tl!("Close (Esc)")).clicked() {
                    *close = true;
                }
            });
        });
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            widgets::cells(
                ui,
                &mut self.bell_unread_only,
                &[
                    (true, widgets::Cell { label: tl!("Unread"), tip: tl!("Unread"), count: None }),
                    (false, widgets::Cell { label: tl!("All"), tip: tl!("All"), count: None }),
                ],
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, tl!("Mark all read"), widgets::Kind::Secondary, 120.0).clicked() {
                    self.settings.read_notices.extend(notices.iter().map(|n| n.id.clone()));
                }
            });
        });
        let mut shown = false;
        egui::ScrollArea::vertical().max_height(LIST_MAX_H).min_scrolled_height(LIST_MAX_H).auto_shrink([false, true]).show(ui, |ui| {
            for n in notices {
                if self.bell_unread_only && self.settings.read_notices.contains(&n.id) {
                    continue;
                }
                shown = true;
                ui.separator();
                ui.add_space(8.0);
                ui.strong(&n.title);
                ui.label(RichText::new(&n.body).color(t.muted));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let target_page = self.notice_pages.get(&n.id).copied().filter(|&page| page != crate::Page::Extensions || self.flags.extensions);
                    if (n.link.is_some() || target_page.is_some())
                        && widgets::button(ui, tl!("View announcement"), widgets::Kind::Secondary, 0.0).clicked()
                    {
                        self.settings.read_notices.insert(n.id.clone());
                        if let Some(page) = target_page {
                            if matches!(self.dialog, Some(crate::app::Dialog::Settings)) {
                                self.dialog = None;
                            }
                            self.detail = None;
                            self.detail_catalog_navigation = false;
                            self.detail_zoom = false;
                            self.nightly.active = false;
                            self.set_page(page);
                            *close = true;
                        } else if let Some(url) = &n.link {
                            widgets::open_external_link(ui.ctx(), url);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button(ui, tl!("Dismiss"), widgets::Kind::Secondary, 0.0).clicked() {
                            dismissed = Some(n.id.clone());
                        }
                    });
                });
                ui.add_space(8.0);
            }
            if !shown {
                ui.label(tl!("No announcements"));
            }
        });
        dismissed
    }
}

/// The unread mark at the bell's top-right corner: an accent dot with no number, ringed in the
/// bar's colour so it stands off the icon. The count is in the bell's name and in the panel.
fn unread_mark(ui: &Ui, cell: Rect) {
    let t = Tokens::get(ui.ctx());
    // The icon is 16 points; the dot sits on its corner.
    let center = cell.center() + vec2(7.0, -7.0);
    let p = ui.painter();
    p.circle_filled(center, 6.5, t.top_bar);
    p.circle_filled(center, 4.5, t.accent);
}
