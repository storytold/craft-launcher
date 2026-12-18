//! Settings › General: one card of rows (language, tray, desktop, login, community apps), the
//! Community row, and the "Runtime & folders" card beside them.
//!
//! Invariants:
//! - A switch row is one target: its title, helper and track flip the switch together, and
//!   assistive technology hears one `Switch` named after the title, with the helper as its
//!   description.
//! - Rows the host cannot act on (no tray, no desktops, no login item) are left out, never shown
//!   disabled, and the runtime card is drawn only where the host reports its folders.

use egui::{RichText, Ui, vec2};

use crate::app::{Host, LauncherUi};
use crate::i18n::fmt;
use crate::settings::Settings;
use crate::settings_dialog::{CONTROL_W, NAME_HELP_GAP, ROW_MIN_H, ROW_PAD, TEXT_CONTROL_GAP, context_card, section_heading, setting_row};
use crate::theme::{self, Tokens};
use crate::toggle;
use crate::widgets::{self, Kind};

/// Where the launcher runs from and keeps its files, as the shell reports them. Paths are already
/// in the form to show (the shell may shorten a known root, such as `%LOCALAPPDATA%`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runtime {
    /// The folder the launcher's program is in.
    pub program_folder: String,
    /// The folder its log files are written to, beside its configuration.
    pub logs_folder: String,
    /// Installed for this account only (`true`) or for everyone (`false`); `None` when unknown.
    pub per_user: Option<bool>,
}

/// A folder [`Host::open_runtime_folder`] can show in the file manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeFolder {
    Config,
    Logs,
}

/// The room between a [`rows_card`]'s border and its rows, at each side.
pub(crate) const ROWS_CARD_SIDE: i8 = 19;

/// What stays below a list that fills the page: its card's own edge and the space after it.
const LIST_FOOT: f32 = 30.0;

/// The height for the last list of a settings page. The list scrolls by itself, so it takes
/// the room that is left down to the bottom of the page, and the page then has nothing to
/// scroll. Only when that room is under half of `comfortable` does the list take `comfortable`
/// and leave the scrolling to the page.
///
/// The room is measured as if the page were not scrolled ([`PAGE_SCROLL`]), so the answer does
/// not change while the page scrolls. A list held at a minimum a little taller than the room
/// made the page scroll by those few points.
///
/// The room ends at the column's own height, not at spare room the column took to fit a small
/// overflow (`sheet::spare_taken`): a list that grew into that room put the page over again.
pub(crate) fn fill_height(ui: &Ui, comfortable: f32) -> f32 {
    let scrolled = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique(PAGE_SCROLL))).unwrap_or(0.0);
    let bottom = ui.clip_rect().bottom() - crate::sheet::spare_taken(ui);
    let room = bottom - (ui.cursor().top() + scrolled) - LIST_FOOT;
    if room >= comfortable / 2.0 { room.floor() } else { comfortable }
}

/// The most each row of a list gives up so that the rows fit the list ([`fitted_row`]).
const ROW_GIVE: f32 = 2.0;

/// The height for each of `rows` rows of a list `height` tall. It is `row`, or a little less
/// where the rows together are over the list by [`ROW_GIVE`] a row or less: the rows then fit, so
/// the list does not scroll by a few points with its last row cut (Jeremy, 18/12/2026, App icons).
/// A list that is over by more scrolls with its rows at their full height.
pub(crate) fn fitted_row(row: f32, rows: usize, height: f32) -> f32 {
    let count = rows as f32;
    let over = row * count - height;
    // A point kept back: each row's edges are rounded to the pixel grid as it is laid out.
    if over > 0.0 && over <= ROW_GIVE * count { (height - 1.0) / count } else { row }
}

/// Where the Settings page keeps how far it is scrolled, in points, for [`fill_height`].
pub(crate) const PAGE_SCROLL: &str = "settings-page-scroll";

/// A list of rows that scrolls inside a [`rows_card`], at most `max_height` tall. Its scroll bar
/// sits at the card's edge: the list reaches into the card's side room and the rows keep the
/// card's own width. The list is a child, so the card does not grow wider.
pub(crate) fn card_scroll(ui: &mut Ui, id: &str, max_height: f32, rows: impl FnOnce(&mut Ui)) {
    let rows_width = ui.available_width();
    let mut reach = ui.available_rect_before_wrap();
    reach.max.x += f32::from(ROWS_CARD_SIDE) - 4.0;
    let mut list = ui.new_child(egui::UiBuilder::new().id_salt((id, "reach")).max_rect(reach));
    // No bar for a list that is over by a few points (`sheet::scroll_hiding_small_bar`).
    let scroll = egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(max_height);
    crate::sheet::scroll_hiding_small_bar(&mut list, scroll, id, |ui| {
        ui.set_width(rows_width);
        rows(ui);
    });
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(reach.min, egui::vec2(rows_width, list.min_rect().height())));
}

/// The box a group of [`setting_row`]s and [`switch_row`]s sits in.
pub(crate) fn rows_card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    let card = crate::boxes::surface(&t).inner_margin(egui::Margin::symmetric(ROWS_CARD_SIDE, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let key = egui::Id::unique("rows-card-top");
        let top = ui.cursor().top();
        let outer = ui.ctx().data_mut(|d| {
            let outer = d.get_temp::<f32>(key);
            d.insert_temp(key, top);
            outer
        });
        body(ui);
        // Put back what an enclosing card stored, so a card inside a card does not confuse it.
        ui.ctx().data_mut(|d| match outer {
            Some(top) => {
                d.insert_temp(key, top);
            }
            None => d.remove::<f32>(key),
        });
    });
    crate::boxes::bevel(ui, card.response.rect);
}

/// The hairline that separates a row from its neighbour. Inside a [`rows_card`] it is drawn above
/// every row but the first, so the last row has no line between it and the card's own border
/// (Jeremy, 05/12). Outside a card it stays under the row, as before.
pub(crate) fn row_divider(ui: &Ui, x: egui::Rangef, top: f32, bottom: f32) {
    let stroke = egui::Stroke::new(1.0, Tokens::get(ui.ctx()).table_divider);
    let y = match ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique("rows-card-top"))) {
        Some(card_top) if top > card_top + 0.5 => top,
        Some(_) => return,
        None => bottom,
    };
    ui.painter().hline(x, y, stroke);
}

/// A row that is one switch: title and helper at the left, the track at the right, and the
/// [`row_divider`]. `helper` may be empty. Its text sits as a [`setting_row`]'s does.
pub(crate) fn switch_row(ui: &mut Ui, on: &mut bool, title: &str, helper: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let text_width = (width - toggle::TRACK.x - TEXT_CONTROL_GAP).max(0.0);
    let title_font = egui::TextStyle::Body.resolve(ui.style());
    let title_galley = ui.painter().layout(title.to_owned(), title_font, ui.visuals().strong_text_color(), text_width);
    let helper_galley = (!helper.is_empty())
        .then(|| ui.painter().layout(helper.to_owned(), egui::FontId::proportional(crate::settings_dialog::scaled(ui, 12.0)), t.muted, text_width));
    let text_height = title_galley.size().y + helper_galley.as_ref().map_or(0.0, |galley| NAME_HELP_GAP + galley.size().y);
    let (rect, mut response) = ui
        .allocate_exact_size(vec2(width, (text_height + 2.0 * ROW_PAD).max(crate::settings_dialog::row_scaled(ui, ROW_MIN_H))), egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let state = *on;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), state, title));
    if !helper.is_empty() {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(helper));
    }
    if ui.is_rect_visible(rect) {
        let top = rect.center().y - text_height / 2.0;
        let helper_top = top + title_galley.size().y + NAME_HELP_GAP;
        ui.painter().galley(egui::pos2(rect.left(), top), title_galley, t.ink);
        if let Some(galley) = helper_galley {
            ui.painter().galley(egui::pos2(rect.left(), helper_top), galley, t.muted);
        }
        let track = egui::Rect::from_min_size(egui::pos2(rect.right() - toggle::TRACK.x, rect.center().y - toggle::TRACK.y / 2.0), toggle::TRACK);
        toggle::paint_track(ui, &response, track, state, &t);
        row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One line of the runtime card: what it is at the left, its value at the right.
pub(crate) fn fact(ui: &mut Ui, key: &str, value: &str) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Wrapped: a long value takes more lines in the room beside the key, and never runs over it.
            ui.add(egui::Label::new(RichText::new(value).size(crate::settings_dialog::scaled(ui, 12.0)).color(t.ink)).wrap());
        });
    });
}

/// A folder of the runtime card: its name, then the path in the monospace face, wrapped.
pub(crate) fn folder(ui: &mut Ui, name: &str, path: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(name).size(crate::settings_dialog::scaled(ui, 13.0)).color(t.ink));
    ui.add(egui::Label::new(RichText::new(path).monospace().size(crate::settings_dialog::scaled(ui, 11.0)).color(t.muted)).wrap());
}

impl LauncherUi {
    pub(crate) fn settings_general(&mut self, ui: &mut Ui, host: &mut dyn Host) {
        let mut login_failure = None;
        rows_card(ui, |ui| {
            self.language_row(ui);
            // How Apps is arranged, not how it looks: here, not in Appearance (Jeremy, 18/12/2026).
            switch_row(
                ui,
                &mut self.settings.group_not_installed,
                tl!("Group apps not installed"),
                tl!("Lists apps you have not installed in their own section at the bottom of Apps."),
            );
            if self.caps.manage_apps {
                if host.has_tray() {
                    switch_row(
                        ui,
                        &mut self.settings.close_to_tray,
                        tl!("Keep running in the tray"),
                        tl!("When you close the window. Open or quit it from the tray icon."),
                    );
                }
                if host.has_desktops() {
                    switch_row(
                        ui,
                        &mut self.settings.show_on_current_desktop,
                        tl!("Open on the current desktop"),
                        tl!("Shows the window on the desktop you are using."),
                    );
                    ui.add_enabled_ui(host.has_tray() && self.settings.close_to_tray, |ui| {
                        switch_row(
                            ui,
                            &mut self.settings.hide_from_dock_when_hidden,
                            tl!("Hide ArtCraft Launcher from the Dock while in the background"),
                            "",
                        );
                    });
                }
                if let Some(mut on) = host.login_item()
                    && switch_row(ui, &mut on, start_at_login_label(), tl!("Opens ArtCraft Launcher when you sign in.")).changed()
                    && let Err(e) = host.set_login_item(on)
                {
                    login_failure = Some(e);
                }
            }
            switch_row(ui, &mut self.settings.hide_community_apps, tl!("Hide community apps"), tl!("Only show apps made by the Craft team."));
        });
        if let Some(e) = login_failure {
            self.toast_from_ui(fmt(tl!("Couldn't change the login item: {e}"), &[("e", &e)]), true);
        }
        self.language_font_warning(ui);
        section_heading(ui, tl!("Community"), "");
        rows_card(ui, |ui| {
            setting_row(ui, tl!("Join the ArtCraft Discord"), tl!("Questions, ideas and news from the ArtCraft team"), |ui, _| {
                if widgets::button(ui, tl!("Open Discord"), Kind::Secondary, 0.0).on_hover_text(self.discord_url).clicked() {
                    widgets::open_external_link(ui.ctx(), self.discord_url);
                }
            });
        });
    }

    /// The language picker. It changes the preference immediately but keeps this pass on a language
    /// that can be drawn now; a CJK face is installed by the next pass's font gate.
    fn language_row(&mut self, ui: &mut Ui) {
        let mut lang_code = self.settings.language.clone();
        let installed = self.cjk_font;
        setting_row(ui, tl!("Language"), tl!("The launcher follows your system language unless you pick one."), |ui, label| {
            let shown = Settings::language_label(&lang_code, installed);
            crate::settings_dialog::picker(ui, "language", shown, CONTROL_W, label, |ui| {
                ui.selectable_value(&mut lang_code, Settings::LANGUAGE_AUTO.to_string(), tl!("Automatic"));
                for lang in crate::i18n::Lang::for_picker() {
                    ui.selectable_value(&mut lang_code, lang.code().to_string(), Settings::language_label(lang.code(), installed));
                }
            });
        });
        if lang_code != self.settings.language {
            self.settings.language = lang_code;
            // A CJK face selected here is installed at the next pass's font gate; keep this pass on
            // a language that can be drawn now rather than asking for missing glyphs.
            crate::i18n::set_current(crate::app::drawable_lang(&self.settings.language, self.cjk_font));
            ui.ctx().request_repaint();
        }
    }

    /// When the language asked for has no font here, an English-only notice says why the interface
    /// stays English.
    fn language_font_warning(&self, ui: &mut Ui) {
        let pref = crate::i18n::Lang::from_pref(&self.settings.language);
        if pref.needs_cjk_font() && !theme::cjk_font_available(pref) {
            // In English on purpose: the language asked for can't be drawn.
            let text = "No font for this language was found on this system, so the interface stays in English. \
                        Installing one (for example Noto Sans CJK or Noto Sans Georgian) and restarting fixes it.";
            ui.add_space(crate::density::block_gap(ui));
            ui.add(egui::Label::new(RichText::new(text).size(crate::settings_dialog::scaled(ui, 12.0)).color(Tokens::get(ui.ctx()).warn)).wrap());
        }
    }

    /// The card beside General: how the launcher is running, and its folders with a button to open
    /// each. Returns `false`, drawing nothing, where the host has no folders to report.
    pub(crate) fn settings_runtime_card(&mut self, ui: &mut Ui, host: &mut dyn Host) -> bool {
        let Some(runtime) = host.runtime() else {
            return false;
        };
        let mut failure = None;
        context_card(ui, tl!("Runtime & folders"), 0.0, |ui| {
            let (on, off) = (tl!("On"), tl!("Off"));
            fact(ui, tl!("Tray status"), if host.has_tray() { tl!("Active") } else { off });
            if let Some(login) = host.login_item() {
                fact(ui, start_at_login_label(), if login { on } else { off });
            }
            if let Some(per_user) = runtime.per_user {
                fact(ui, tl!("Install scope"), if per_user { tl!("Per user") } else { tl!("All users") });
            }
            ui.separator();
            folder(ui, tl!("Program folder"), &runtime.program_folder);
            ui.add_space(6.0);
            folder(ui, tl!("Config & logs"), &runtime.logs_folder);
            ui.separator();
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
                for (label, which) in [(tl!("Open config"), RuntimeFolder::Config), (tl!("Open logs"), RuntimeFolder::Logs)] {
                    if widgets::button(ui, label, Kind::Secondary, width).clicked()
                        && let Err(e) = host.open_runtime_folder(which)
                    {
                        failure = Some(e);
                    }
                }
            });
        });
        if let Some(e) = failure {
            self.toast_from_ui(fmt(tl!("Couldn't open the folder: {e}"), &[("e", &e)]), true);
        }
        true
    }
}

/// The login-item row's name, in the words the OS uses for it.
fn start_at_login_label() -> &'static str {
    if cfg!(windows) { tl!("Start with Windows") } else { tl!("Start at login") }
}

#[cfg(test)]
mod tests {
    use egui::accesskit::{Role, Toggled};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::{LIST_FOOT, PAGE_SCROLL, fact, fill_height, switch_row};

    /// Rows that are over their list by a little are made to fit it. Rows that fit already, and
    /// rows that are over by a lot, keep their height.
    #[test]
    fn rows_a_little_over_their_list_are_made_to_fit() {
        let row = 56.0;
        let fitted = super::fitted_row(row, 17, 17.0 * row - 10.0);
        assert!(fitted < row && fitted * 17.0 <= 17.0 * row - 10.0, "{fitted}");
        assert_eq!(super::fitted_row(row, 17, 17.0 * row + 40.0), row, "rows that fit keep their height");
        assert_eq!(super::fitted_row(row, 17, 5.0 * row), row, "a long list scrolls at full height");
        assert_eq!(super::fitted_row(row, 0, 100.0), row, "no rows");
    }

    /// What `fill_height` answers for a list that starts `above` points down a page `page_h`
    /// tall, with the page scrolled by `scrolled`.
    fn list_height(page_h: f32, above: f32, scrolled: f32, comfortable: f32) -> f32 {
        let mut harness = Harness::new_ui_state(
            |ui, got: &mut f32| {
                let page = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(400.0, page_h));
                let mut content = ui.new_child(egui::UiBuilder::new().max_rect(page.translate(egui::vec2(0.0, -scrolled))));
                content.set_clip_rect(page);
                content.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(PAGE_SCROLL), scrolled));
                content.add_space(above);
                *got = fill_height(&content, comfortable);
            },
            0.0,
        );
        harness.run();
        *harness.state()
    }

    /// The last list ends inside the page when it has over half its comfortable height to
    /// take, so the page has nothing to scroll. Before, it kept the comfortable height, and the
    /// page scrolled by the few points that did not fit.
    #[test]
    fn the_last_list_fits_the_room_that_is_left() {
        let height = list_height(500.0, 300.0, 0.0, 264.0);
        assert!(height < 264.0, "the list gives way: {height}");
        assert!(300.0 + height + LIST_FOOT <= 500.0, "the list and its foot end inside the page: {height}");
        assert_eq!(list_height(500.0, 300.0, 40.0, 264.0), height, "scrolling the page does not resize the list");
    }

    /// With under half its comfortable height left, the list keeps that height and the page scrolls.
    #[test]
    fn the_last_list_keeps_its_height_when_little_room_is_left() {
        assert_eq!(list_height(500.0, 420.0, 0.0, 264.0), 264.0);
    }

    /// The whole row is the switch: one node carries the title, and a click on it flips the value.
    #[test]
    fn switch_row_is_one_switch_named_after_its_title() {
        let mut harness = Harness::new_ui_state(
            |ui, on: &mut bool| {
                switch_row(ui, on, "Hide community apps", "Only show apps made by the Craft team.");
            },
            false,
        );
        harness.run();
        let node = harness.get_by_role_and_label(Role::Switch, "Hide community apps");
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::False));
        assert_eq!(harness.query_all_by_label("Hide community apps").count(), 1, "the title is not a second node");
        harness.get_by_label("Hide community apps").click();
        harness.run();
        assert!(*harness.state(), "a click flips it on");
        let node = harness.get_by_role_and_label(Role::Switch, "Hide community apps");
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::True));
    }

    /// A disabled row ignores clicks (Settings disables the Developer Builds switch where builds
    /// can't be verified).
    #[test]
    fn disabled_switch_row_ignores_clicks() {
        let mut harness = Harness::new_ui_state(
            |ui, on: &mut bool| {
                ui.add_enabled_ui(false, |ui| switch_row(ui, on, "Discover nightly builds", ""));
            },
            false,
        );
        harness.run();
        harness.get_by_label("Discover nightly builds").click();
        harness.run();
        assert!(!*harness.state());
    }

    /// A value too long for the line wraps in the room beside its key (a list of saved keys, for
    /// one); before, it ran left over the key.
    #[test]
    fn a_long_fact_stays_clear_of_its_key() {
        let value = "2 (OpenAI, ArtCraft Omni API key)";
        let mut harness = Harness::new_ui(|ui| {
            ui.set_width(200.0);
            fact(ui, "Saved keys", value);
        });
        harness.run();
        let key = harness.get_by_label("Saved keys").rect();
        let value = harness.get_by_label(value).rect();
        assert!(value.left() >= key.right(), "the value runs over its key: {key:?} and {value:?}");
        assert!(value.height() > key.height(), "the value did not wrap, so the card was wide enough and the test checks nothing");
    }
}

#[cfg(test)]
mod fitted_column_tests {
    use super::{LIST_FOOT, PAGE_SCROLL, fill_height};

    /// The page's content height and its view's height on each of 16 frames: a last list that
    /// fills the page (`fill_height`), in a column that fits small overflows
    /// (`sheet::fitted_scroll`), with `extra` more under the list than `LIST_FOOT` allows for.
    fn frames(extra: f32) -> Vec<(f32, f32)> {
        let mut harness = egui_kittest::Harness::new_ui_state(
            move |ui, seen: &mut Vec<(f32, f32)>| {
                let out = crate::sheet::fitted_scroll(ui, "page", 300.0, 12.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(PAGE_SCROLL), ui.clip_rect().top() - ui.cursor().top()));
                    ui.allocate_space(egui::vec2(40.0, 100.0));
                    let list = fill_height(ui, 264.0);
                    ui.allocate_space(egui::vec2(40.0, list));
                    ui.allocate_space(egui::vec2(40.0, LIST_FOOT + extra));
                });
                seen.push((out.content_size.y, out.inner_rect.height()));
            },
            Vec::new(),
        );
        for _ in 0..16 {
            harness.step();
        }
        harness.state().clone()
    }

    /// A page that is a little over because of what is under its filling list keeps one height
    /// and is shown whole. Before, the list grew into the spare room the column took to fit the
    /// page, the page was then over by more than that room, and its height changed every frame.
    #[test]
    fn a_filling_list_does_not_grow_into_the_spare_room() {
        for extra in [0.0, 5.0, 11.0] {
            let seen = frames(extra);
            let settled = &seen[seen.len() - 6..];
            let (content, view) = settled[0];
            assert!(settled.iter().all(|(height, _)| (height - content).abs() < 0.5), "{extra} over: the page never settles: {seen:?}");
            assert!(content <= view + 0.5, "{extra} over: the page fits its spare room: {content} in {view}");
        }
    }
}
