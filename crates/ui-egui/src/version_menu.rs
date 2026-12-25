//! The details card's compact version dropdown (Jeremy's mockup, 05/12): a small outlined button
//! showing the version, and a list that opens from the button's RIGHT edge, so it stays inside the
//! card. Each row names a version, with "Latest" or "Installed" at the right. A row under the
//! pointer, or with keyboard focus, shows an Install button there instead.
//!
//! Why not egui's `ComboBox`: it always opens from its button's left edge and has no room for a
//! button in a row. The wider dropdowns (Settings, the Choose version dialog) still use it.
//!
//! Invariants:
//! - A click on a row only chooses the version, as before. Install chooses it and installs it.
//! - The Install button is reachable by keyboard: it stays while its row or the button has focus.
//! - Nothing here installs by itself: the caller applies the returned [`MenuPick`].

use crate::controls::Controls as _;
use artcraft_launcher_core::catalog::CraftApp;
use artcraft_launcher_core::protocol::VersionTrack;
use artcraft_launcher_core::release::{Release, is_nightly, separate_channel_nightly};
use egui::{CornerRadius, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::app::LauncherUi;
use crate::model::AppEntry;
use crate::theme::Tokens;
use crate::versions::LatestTag;
use crate::widgets::{self, Kind};

/// The tallest the list gets before it scrolls.
const LIST_H: f32 = 390.0;
/// The list is wider than its button, so a version and its Install button fit on one row.
const LIST_W: f32 = 220.0;
const ROW_H: f32 = 32.0;
/// The room either side of a row's text.
const ROW_PAD: f32 = 12.0;
const INSTALL_SIZE: egui::Vec2 = vec2(64.0, 24.0);

/// What the person did in the list.
pub(crate) struct MenuPick {
    /// The version to follow or keep from now on.
    pub(crate) track: VersionTrack,
    /// The release tag to install right away, when the row's Install button was pressed.
    pub(crate) install: Option<String>,
}

/// One row, worked out before the list is drawn.
struct Row {
    /// What the row shows: "0.5.0".
    text: String,
    /// What a screen reader says: "0.5.0 (latest release)" on the latest row.
    name: String,
    /// "Latest" or "Installed", at the right.
    note: Option<&'static str>,
    track: VersionTrack,
    selected: bool,
    enabled: bool,
    /// The tag Install asks for, on rows that offer it.
    install: Option<String>,
    /// Why Install is offered but can't start.
    refusal: Option<String>,
}

/// What stands in for the releases while there are none to show.
enum Notice {
    Checking,
    Failed(String),
    Empty,
}

impl LauncherUi {
    /// The button and, while open, its list. `summary` is the button's text, `choice` what the app
    /// follows now, and `latest` the cached tag of the newest stable release that installs here
    /// (resolved lazily only when the popup opens if the closed button did not need it).
    pub(crate) fn version_menu(
        &self,
        ui: &mut Ui,
        app: &CraftApp,
        summary: &str,
        choice: &VersionTrack,
        latest: LatestTag<'_>,
        label: egui::Id,
    ) -> Option<MenuPick> {
        show_version_menu(ui, summary, label, || {
            let latest = latest.resolve(|| self.listed_latest(app));
            self.menu_rows(app, choice, latest)
        })
    }

    /// The list's rows, in the order the wider dropdown shows them, and what to say under them
    /// while the releases are not in.
    fn menu_rows(&self, app: &CraftApp, choice: &VersionTrack, latest: Option<&str>) -> (Vec<Row>, Option<Notice>) {
        let mut rows = Vec::new();
        let plain = |text: &str, track: VersionTrack, enabled: bool| Row {
            text: text.to_owned(),
            name: text.to_owned(),
            note: None,
            selected: *choice == track,
            track,
            enabled,
            install: None,
            refusal: None,
        };
        // Until the list is in, a plain "Latest release" row keeps that choice.
        if latest.is_none() {
            rows.push(plain(tl!("Latest release"), VersionTrack::Stable, true));
        }
        let list = self.version_lists.get(app.id);
        let published = list.and_then(|result| result.as_ref().ok());
        if !app.has_separate_nightly_channel() {
            let nightly = published.is_some_and(|releases| releases.iter().any(|r| is_nightly(r) && self.has_version_download(app, r)));
            let text = if nightly { tl!("Nightly") } else { tl!("Nightly (none published yet)") };
            rows.push(plain(text, VersionTrack::Nightly, nightly));
        }
        let notice = match list {
            None => Some(Notice::Checking),
            Some(Err(why)) => Some(Notice::Failed(why.clone())),
            Some(Ok(releases)) if releases.is_empty() => Some(Notice::Empty),
            Some(Ok(_)) => None,
        };
        let entry = self.entry(app.id);
        for release in published.map(Vec::as_slice).unwrap_or_default() {
            if (app.has_separate_nightly_channel() && separate_channel_nightly(release)) || !self.has_version_download(app, release) {
                continue;
            }
            rows.push(self.release_row(entry, release, choice, latest));
        }
        (rows, notice)
    }

    fn release_row(&self, entry: Option<&AppEntry>, release: &Release, choice: &VersionTrack, latest: Option<&str>) -> Row {
        let pin = VersionTrack::Pinned(release.tag.clone());
        let is_latest = latest == Some(release.tag.as_str());
        let text = release.version_label();
        let installed =
            entry.and_then(|e| e.installed.as_ref()).and_then(|i| i.version.as_ref()).is_some_and(|have| Some(have) == release.version.as_ref());
        // Install is for a copy this launcher manages, with nothing else running for the app.
        let offer = self.caps.manage_apps && !installed && entry.is_some_and(|e| e.job.is_none() && e.paused.is_none());
        Row {
            name: if is_latest { crate::fmt(tl!("{version} (latest release)"), &[("version", &text)]) } else { text.clone() },
            text,
            note: if installed {
                Some(tl!("Installed"))
            } else if is_latest {
                Some(tl!("Latest"))
            } else {
                None
            },
            selected: if is_latest { *choice == VersionTrack::Stable || *choice == pin } else { *choice == pin },
            track: if is_latest { VersionTrack::Stable } else { pin },
            enabled: true,
            install: offer.then(|| release.tag.clone()),
            refusal: entry.filter(|_| offer).and_then(|e| self.no_way_back(e, &release.tag)),
        }
    }
}

/// Draws the compact version button and, only while its popup is open, builds and renders the
/// list rows inside the popup.
fn show_version_menu(ui: &mut Ui, summary: &str, label: egui::Id, build_rows: impl FnOnce() -> (Vec<Row>, Option<Notice>)) -> Option<MenuPick> {
    let t = Tokens::get(ui.ctx());
    let button = menu_button(ui, summary, &t).labelled_by(label);
    let popup_id = egui::Popup::default_response_id(&button);
    let mut pick = None;
    let frame = egui::Frame::popup(ui.style())
        .fill(t.action_menu)
        .stroke(Stroke::new(1.0, t.line_strong))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::same(6));
    let shown = egui::Popup::menu(&button)
        .align(egui::RectAlign::BOTTOM_END)
        .align_alternatives(&[egui::RectAlign::TOP_END])
        .gap(4.0)
        .frame(frame)
        .style(egui::style::StyleModifier::default())
        .width(LIST_W)
        .max_height_from_constrain(true)
        .show(|ui| {
            let (rows, notice) = build_rows();
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::vertical().max_height(LIST_H).show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.spacing_mut().item_spacing.y = 0.0;
                // The row whose Install button had the keyboard focus last frame: that button
                // must be drawn again this frame, or the focus has nowhere to be.
                let focus_key = popup_id.with("install-focus");
                let was_focused: Option<usize> = ui.data(|d| d.get_temp(focus_key)).flatten();
                let mut now_focused = None;
                for (index, row) in rows.iter().enumerate() {
                    let (clicked, install, focused) = menu_row(ui, row, was_focused == Some(index), &t);
                    if focused {
                        now_focused = Some(index);
                    }
                    if install {
                        pick = Some(MenuPick { track: row.track.clone(), install: row.install.clone() });
                    } else if clicked {
                        pick = Some(MenuPick { track: row.track.clone(), install: None });
                    }
                }
                ui.data_mut(|d| d.insert_temp(focus_key, now_focused));
                match &notice {
                    Some(Notice::Checking) => {
                        ui.horizontal(|ui| {
                            crate::widgets::busy_spinner(ui, None, None);
                            ui.caption(tl!("Checking…"));
                        });
                    }
                    Some(Notice::Failed(why)) => {
                        ui.caption(RichText::new(why).color(t.bad));
                    }
                    Some(Notice::Empty) => {
                        ui.caption(tl!("No release published yet"));
                    }
                    None => {}
                }
            });
        });
    if shown.is_some() {
        ui.ctx().accesskit_node_builder(popup_id, |node| node.set_role(egui::accesskit::Role::ListBox));
    }
    pick
}

/// One row of the list. Returns whether the row was chosen, whether its Install button was
/// pressed, and whether that button has the keyboard focus.
fn menu_row(ui: &mut Ui, row: &Row, install_was_focused: bool, t: &Tokens) -> (bool, bool, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), if row.enabled { Sense::click() } else { Sense::hover() });
    let visible = ui.is_rect_visible(rect);
    let over = visible && row.enabled && ui.rect_contains_pointer(rect);
    if visible {
        // The chosen row is marked by its fill and by its selected state, not by colour alone.
        let fill = match (row.selected, over) {
            (true, _) => t.pressed,
            (false, true) => t.menu_item_hover,
            (false, false) => egui::Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
        widgets::paint_focus(ui, &response, t);
        let ink = if row.enabled { t.ink } else { t.muted };
        let font = egui::FontId::proportional(14.0);
        ui.painter().text(pos2(rect.left() + ROW_PAD, rect.center().y), egui::Align2::LEFT_CENTER, &row.text, font, ink);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, row.enabled, row.selected, &row.name));
    if let Some(note) = row.note {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(note));
    }

    let show_install = row.install.is_some() && (over || response.has_focus() || install_was_focused);
    let (mut install, mut focused) = (false, false);
    if show_install {
        let at = Rect::from_min_size(pos2(rect.right() - ROW_PAD / 2.0 - INSTALL_SIZE.x, rect.center().y - INSTALL_SIZE.y / 2.0), INSTALL_SIZE);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let mut slot = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(layout));
        let label = crate::fmt(tl!("Install version {version}"), &[("version", &row.text)]);
        let button =
            slot.add_enabled_ui(row.refusal.is_none(), |ui| widgets::sized_button(ui, tl!("Install"), &label, Kind::Primary, INSTALL_SIZE)).inner;
        let button = match &row.refusal {
            Some(why) => button.on_disabled_hover_text(why),
            None => button,
        };
        install = button.clicked();
        focused = button.has_focus();
    } else if visible && let Some(note) = row.note {
        let font = egui::FontId::proportional(12.5);
        ui.painter().text(pos2(rect.right() - ROW_PAD, rect.center().y), egui::Align2::RIGHT_CENTER, note, font, t.muted);
    }
    let chosen = response.clicked() && !install;
    if row.enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    (chosen, install, focused)
}

/// The dropdown's button: the version, 12 px either side and an outline chevron, never under 84 px
/// wide. It takes its fill and outline from the widget visuals the caller set, and reads as a
/// combo box to a screen reader.
fn menu_button(ui: &mut Ui, text: &str, t: &Tokens) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), egui::TextStyle::Button.resolve(ui.style()), t.ink);
    let chevron = ui.spacing().icon_width;
    let width = (galley.size().x + 24.0 + chevron + ui.spacing().icon_spacing).max(84.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, ui.spacing().interact_size.y), Sense::click());
    let visuals = if egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response)) {
        ui.visuals().widgets.open
    } else {
        *ui.style().interact(&response)
    };
    ui.painter().rect(rect, CornerRadius::ZERO, visuals.weak_bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
    widgets::paint_focus(ui, &response, t);
    ui.painter().galley(pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0), galley, t.ink);
    if let Some(icon) = crate::icons::glyph("chevron-down") {
        let at = pos2(rect.right() - 12.0 - chevron / 2.0, rect.center().y);
        egui::Image::new(icon).tint(t.muted).paint_at(ui, Rect::from_center_size(at, vec2(14.0, 14.0)));
    }
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::new(egui::Role::ComboBox);
        info.enabled = ui.is_enabled();
        info.current_text_value = Some(text.to_owned());
        info
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use artcraft_launcher_core::protocol::VersionTrack;
    use egui_kittest::kittest::Queryable;

    use super::{MenuPick, Row, show_version_menu};

    #[test]
    fn closed_version_menu_skips_building_rows_until_opened() {
        let builds = Rc::new(Cell::new(0usize));
        let builds_in_ui = Rc::clone(&builds);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::theme_fonts::install_fonts(ctx, None);
                egui_extras::install_image_loaders(ctx);
            })
            .with_size(egui::vec2(480.0, 480.0))
            .build_ui_state(
                move |ui, picked: &mut Option<MenuPick>| {
                    let label = ui.label("Choose version").id;
                    if let Some(pick) = show_version_menu(ui, "0.5.0", label, || {
                        builds_in_ui.set(builds_in_ui.get() + 1);
                        let rows = vec![
                            Row {
                                text: "0.5.0".into(),
                                name: "0.5.0 (latest release)".into(),
                                note: Some("Latest"),
                                track: VersionTrack::Stable,
                                selected: true,
                                enabled: true,
                                install: Some("v0.5.0".into()),
                                refusal: None,
                            },
                            Row {
                                text: "0.4.0".into(),
                                name: "0.4.0".into(),
                                note: None,
                                track: VersionTrack::Pinned("v0.4.0".into()),
                                selected: false,
                                enabled: true,
                                install: Some("v0.4.0".into()),
                                refusal: None,
                            },
                        ];
                        (rows, None)
                    }) {
                        *picked = Some(pick);
                    }
                },
                None,
            );

        harness.run_steps(5);
        assert_eq!(builds.get(), 0, "closed version menu must not build rows");
        let button = harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Choose version");
        assert_eq!(button.value().as_deref(), Some("0.5.0"));
        assert!(harness.query_all_by_role(egui::accesskit::Role::ListBox).next().is_none());

        button.click();
        harness.run_steps(3);
        assert!(builds.get() > 0, "opening the version menu must build its rows");
        assert!(harness.query_all_by_role(egui::accesskit::Role::ListBox).next().is_some());
        assert!(harness.query_by_role_and_label(egui::accesskit::Role::Button, "0.5.0 (latest release)").is_some());

        harness.get_by_role_and_label(egui::accesskit::Role::Button, "0.4.0").click();
        harness.run_steps(3);
        let pick = harness.state().as_ref().expect("clicking a row returns its pick");
        assert_eq!(pick.track, VersionTrack::Pinned("v0.4.0".into()));
        assert_eq!(pick.install, None);

        let builds_after_close = builds.get();
        harness.run_steps(5);
        assert_eq!(builds.get(), builds_after_close, "closing the version menu stops building rows again");
    }
}
