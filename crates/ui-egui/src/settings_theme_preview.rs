//! Settings > Appearance: the Live preview beside Theme, Layout and App icons, a parts sheet:
//! the header with its logo, a sample app card on the cards colour, then one of each part
//! the theme editor changes (the text colours, buttons, a field, a switch, a menu and the four status colours), all
//! in the colours, corners and edge the window shows, the editor's draft included.
//!
//! Update all, a joined choice and a progress bar are there too. The column is narrow and a window
//! can be short, so parts share a line where they fit, and a colour or control added to the editor
//! needs a part here that shows it.
//!
//! Invariants: the parts are the launcher's own widgets and boxes, so they draw as the pages do.
//! The sample card's buttons lead to the app's real card; the other parts act only on the preview
//! itself (the switch, the field, the joined choice) or not at all (the sample buttons, the menu picture), and say so.
//! It draws real values only (the installed version, the chosen sizes) and invents no state.
//! The sample card follows the theme's card options (`card_style`): it is a small copy of a card
//! of Apps as it is now, from the same geometry (its shape, up to [`SAMPLE_TALLEST`], its icon
//! beside or above the text, its lines of description), the top of a second card sits below it
//! at the chosen gap,
//! and it takes the app's colour under the pointer when Color on hover is on.

use crate::controls::Controls as _;
use craft_theme::Mode;
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::settings_dialog::{context_card, scaled};
use crate::theme::Tokens;
use crate::toggle;
use crate::widgets::{self, Kind};

/// The tallest the sample card gets, as a share of its width, so the parts under it stay in reach.
const SAMPLE_TALLEST: f32 = 1.6;

/// The preview's own state: its switch and its field. Kept between frames, never saved.
#[derive(Clone)]
struct Sample {
    on: bool,
    text: String,
    /// The chosen cell of the joined choice.
    installed: bool,
}

impl Default for Sample {
    /// The switch starts on: its track is one of the places the accent shows.
    fn default() -> Self {
        Self { on: true, text: String::new(), installed: false }
    }
}

fn sample_id() -> egui::Id {
    egui::Id::unique("appearance-preview-sample")
}

/// A button that shows its style and does nothing. It says so to everyone: in its tooltip, which
/// keyboard focus opens too, and in its description for assistive technology.
fn sample_button(ui: &mut Ui, label: &str, kind: Kind) {
    let tip = tl!("A sample of this button style. It does nothing.");
    let button = widgets::button(ui, label, kind, 0.0);
    ui.ctx().accesskit_node_builder(button.id, |node| node.set_description(tip));
    if button.has_focus() {
        button.show_tooltip_text(tip);
    } else {
        button.on_hover_text(tip);
    }
}

/// The header as the window draws it: the logo, as chosen, on the header's own colour.
fn header(ui: &mut Ui, logo: crate::brand::LogoStyle, t: &Tokens) {
    let frame = egui::Frame::new().fill(t.top_bar).stroke(t.hairline()).corner_radius(crate::theme_shape::radius(t.shape.panel)).inner_margin(10);
    frame.show(ui, |ui| {
        let size = crate::brand::size(logo, false);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::brand::MARK), egui::Sense::hover());
        let rect = egui::Rect::from_min_size(egui::pos2(row.left(), row.center().y - size.y / 2.0), size);
        crate::brand::paint(ui, logo, false, rect, t);
    });
}

/// A line in the text colours: headings, body, and the accent as links have it. One label, so a screen
/// reader reads it once.
fn text_sample(ui: &mut Ui, t: &Tokens) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, (text, color)) in [(tl!("Headings"), t.ink), (tl!("Body"), t.muted), (tl!("Accent"), t.accent_ink)].into_iter().enumerate() {
        job.append(text, if i == 0 { 0.0 } else { 16.0 }, egui::TextFormat::simple(font.clone(), color));
    }
    ui.caption(job);
}

/// A menu as a popup draws it, its second row under the pointer. A picture: it takes no input.
fn menu_picture(ui: &mut Ui, t: &Tokens) {
    let rows = [tl!("Open"), tl!("Uninstall")];
    let frame = egui::Frame::new()
        .fill(t.popover)
        .stroke(egui::Stroke::new(1.0, t.border_popover))
        .corner_radius(crate::theme_shape::radius(t.shape.surface))
        .inner_margin(4);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, row) in rows.into_iter().enumerate() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::density::control_h(ui) - 6.0), egui::Sense::hover());
            if i == 1 {
                ui.painter().rect_filled(rect, crate::theme_shape::corner(t.shape.control, rect), t.menu_item_hover);
            }
            let font = egui::TextStyle::Body.resolve(ui.style());
            ui.painter().text(rect.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, row, font, t.ink);
        }
    });
}

/// The top of a second card under the sample card, at the gap Card gap gives two rows of cards:
/// apart, or on the sample card's own edge at 0 %. A picture: it takes no input.
fn next_card_top(ui: &mut Ui, style: crate::card_style::CardStyle, t: &Tokens) {
    const SHOWN: f32 = 14.0;
    let gap = style.gap(crate::card_parts::CARD_ROW_GAP);
    ui.add_space(gap - ui.spacing().item_spacing.y);
    let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), SHOWN), egui::Sense::hover());
    // The rest of the card is cut off below the strip, so its bottom edge is never drawn.
    let card = strip.with_max_y(strip.bottom() + 2.0 * t.shape.panel + SHOWN);
    ui.painter().with_clip_rect(strip.intersect(ui.clip_rect())).rect(
        card,
        crate::theme_shape::corner(t.shape.panel, card),
        t.surface,
        t.hairline(),
        egui::StrokeKind::Inside,
    );
}

impl LauncherUi {
    /// The card beside Theme, Layout and App icons: the parts sheet. The ThemeCraft editor is on the Theme
    /// page itself ([`crate::settings_theme_editor`]).
    pub(crate) fn settings_appearance_cards(&mut self, ui: &mut Ui) {
        context_card(ui, tl!("Live preview"), 0.0, |ui| {
            let t = Tokens::get(ui.ctx());
            self.preview_caption(ui, &t);
            ui.add_space(10.0);
            header(ui, self.theme_layout_shown().logo, &t);
            ui.add_space(8.0);
            self.preview_card(ui, &t);
            ui.add_space(crate::density::block_gap(ui));
            // No closing paragraph: the caption above says what the parts show, and the card ends
            // at its last part so it fits a 900-point window without a few points of scroll.
            self.preview_parts(ui, &t);
        });
    }

    /// The choices the preview shows: mode, density, text size and icon size.
    fn preview_caption(&self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.caption(RichText::new(self.mode_shown().label()).size(scaled(ui, 12.0)).color(t.accent_ink));
            let rest = format!(
                " · {} · {}% · {}",
                if self.settings.compact_density { tl!("Compact") } else { tl!("Comfortable") },
                self.settings.text_scale_pct.unwrap_or(100),
                crate::settings_appearance::icon_size_label(self.settings.icon_size)
            );
            ui.caption(RichText::new(rest).size(scaled(ui, 12.0)).color(t.muted));
        });
    }

    /// A sample app card on the cards colour. Its buttons lead to the app's own card, where the
    /// real actions are.
    fn preview_card(&mut self, ui: &mut Ui, t: &Tokens) {
        let Some(app) = artcraft_launcher_core::CraftApp::by_id("photocraft") else { return };
        let version = self.entry(app.id).and_then(|entry| entry.installed_label());
        let style = crate::card_style::CardStyle::get(ui.ctx());
        // The shape and the lines of description of a card on the Apps page, as wide as it is now.
        let (columns, real_w) = crate::catalog_layout::CatalogLayout::card_grid(ui.ctx(), self.settings.icon_size);
        let real_h = crate::card_parts::card_row_height(ui, self.settings.icon_size, real_w, columns);
        let real = crate::card_parts::CardGeometry::shaped(
            egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(real_w, real_h)),
            crate::catalog_layout::CatalogLayout::new(ui.ctx().content_rect().width(), self.settings.icon_size).icon,
            true,
            crate::card_parts::card_own_height(ui, self.settings.icon_size),
        );
        const MARGIN: f32 = 14.0;
        // The sample is a small card: its icon and its lines are the real card's, to scale, and
        // never under half the catalogue's icon.
        let scale = (ui.available_width() / real_w.max(1.0)).min(1.0);
        let icon = (real.icon.width() * scale).max(crate::catalog_layout::CatalogLayout::new(1280.0, self.settings.icon_size).icon / 2.0);
        let rows = ((real.blurb_rows() as f32 * scale).round() as usize).max(1);
        let stacked = real.stacked();
        let shape_h = ui.available_width() * (real_h / real_w.max(1.0)).min(SAMPLE_TALLEST) - 2.0 * MARGIN;
        // Where the card was last frame says whether the pointer is over it now.
        let place = ui.scope_id().with("preview-card");
        let lit = ui.data(|d| d.get_temp::<egui::Rect>(place)).map_or(0.0, |rect| crate::card_parts::hover(ui, rect, "preview-card"));
        let mut open = false;
        let mut under = None;
        let classic = style.look == crate::card_style::CardLook::Classic;
        // A Classic card's parts are in its own type, here too.
        let part = crate::card_type::mark(egui::UiBuilder::new(), classic);
        let sample = |ui: &mut Ui| {
            ui.set_width(ui.available_width());
            let top = ui.cursor().top();
            // The hover colour goes here, over the surface and under the content.
            under = Some(ui.painter().add(egui::Shape::Noop));
            if classic {
                // A Classic card's strip (`card_classic`): the version, and the link's place. Only
                // drawn here: the real link is on the app's card.
                let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::density::control_h(ui) * 0.75), egui::Sense::hover());
                let left = widgets::hud_galley(ui, version.as_deref().unwrap_or_default(), t.app_ink(app));
                let right = widgets::hud_galley(ui, &format!("{} ↗", tl!("GitHub")), t.muted);
                let at = |x: f32, galley: &egui::Galley| egui::pos2(x, strip.center().y - galley.size().y / 2.0);
                ui.painter().galley(at(strip.left(), &left), left, t.app_ink(app));
                ui.painter().galley(at(strip.right() - right.size().x, &right), right, t.muted);
                ui.painter().hline(strip.x_range(), strip.bottom(), t.hairline());
                ui.add_space(crate::density::block_gap(ui));
            }
            let version = version.filter(|_| !classic);
            let identity = |ui: &mut Ui| {
                if let Some(image) = crate::icons::app_image(ui.ctx(), app.id, true) {
                    let (slot, _) = ui.allocate_exact_size(vec2(icon, icon), egui::Sense::hover());
                    image.paint_at(ui, style.icon(slot, lit));
                }
                if style.minimal {
                    // The name alone, straight in the row, so it is centred on the icon beside it
                    // as on a real minimal card (`CardGeometry::identity`).
                    widgets::wordmark(ui, app, 16.0);
                    return;
                }
                ui.vertical(|ui| {
                    widgets::wordmark(ui, app, 16.0);
                    if let Some(version) = version {
                        ui.caption(RichText::new(version).size(scaled(ui, 12.0)).color(t.muted));
                    }
                });
            };
            // As the real card: the name beside the icon, or under it on a card about as tall as wide.
            if stacked {
                ui.vertical(identity);
            } else {
                ui.horizontal(identity);
            }
            ui.add_space(crate::density::block_gap(ui));
            // A minimal card has no description (`CardStyle::minimal`).
            if !style.minimal {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    crate::card_parts::description(ui, app, if classic { t.muted } else { t.ink }, rows);
                });
            }
            // The buttons sit at the bottom of the card's shape, as a card's action row does.
            let spare = top + shape_h - ui.cursor().top() - crate::density::control_h(ui);
            ui.add_space(spare.max(crate::density::block_gap(ui)));
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
                let tip = tl!("App details");
                open |= widgets::button(ui, tl!("Open"), Kind::Secondary, width).on_hover_text(tip).clicked();
                open |= widgets::button(ui, tl!("Update"), Kind::TableUpdate, width).on_hover_text(tip).clicked();
            });
        };
        let card = ui.scope_builder(part, |ui| crate::boxes::surface(t).inner_margin(MARGIN).show(ui, sample)).inner;
        let rect = card.response.rect;
        ui.data_mut(|d| d.insert_temp(place, rect));
        if let Some(under) = under {
            ui.painter().set(under, style.hover_shapes(t, rect, t.app_ink(app), lit));
        }
        crate::boxes::bevel(ui, rect);
        next_card_top(ui, style, t);
        if open {
            self.dialog = None;
            self.detail_catalog_navigation = false;
            self.detail = Some(app.id.to_owned());
        }
    }

    /// One of each part the editor changes, on the page's own colour.
    fn preview_parts(&self, ui: &mut Ui, t: &Tokens) {
        text_sample(ui, t);
        let mut sample = ui.data(|d| d.get_temp::<Sample>(sample_id())).unwrap_or_default();
        let gap = crate::density::block_gap(ui);
        ui.horizontal_wrapped(|ui| {
            for (label, kind) in [(tl!("Primary"), Kind::Primary), (tl!("Secondary"), Kind::Secondary), (tl!("Danger"), Kind::Danger)] {
                sample_button(ui, label, kind);
            }
        });
        ui.horizontal_wrapped(|ui| {
            sample_button(ui, tl!("Update all"), Kind::ToolbarUpdate);
            let labels = [tl!("All"), tl!("Installed")];
            let cells =
                [false, true].map(|value| (value, widgets::Cell { label: labels[usize::from(value)], tip: labels[usize::from(value)], count: None }));
            // One block, so where it does not fit beside the button the whole choice wraps.
            let size = vec2(widgets::cells_width(ui, &labels), crate::density::control_h(ui));
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                widgets::cells(ui, &mut sample.installed, &cells);
            });
        });
        ui.add_space(gap);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - toggle::TRACK.x - 2.0 * ui.spacing().item_spacing.x).max(0.0);
            let field = ui.add(egui::TextEdit::singleline(&mut sample.text).hint_text(tl!("Search apps")).desired_width(width));
            ui.ctx().accesskit_node_builder(field.id, |node| node.set_label(tl!("Field")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (track, mut switch) = ui.allocate_exact_size(toggle::TRACK, egui::Sense::click());
                toggle::answer(ui, &mut switch, &mut sample.on, tl!("Switch"));
                toggle::paint_track(ui, &switch, track, sample.on, t);
                switch.on_hover_cursor(egui::CursorIcon::PointingHand);
            });
        });
        widgets::progress(ui, Some(0.6), tl!("Downloading"), t.accent, ui.available_width());
        ui.add_space(gap);
        menu_picture(ui, t);
        ui.add_space(crate::density::block_gap(ui));
        let mode = if t.dark { Mode::Dark } else { Mode::Light };
        let shown =
            self.suite.draft().cloned().or_else(|| self.suite.look().themes[usize::from(ui.ctx().theme() == egui::Theme::Dark)].as_deref().cloned());
        let info = shown.and_then(|theme| crate::theme_draft::drawn_color(&theme, mode, "status.info.text")).map(|c| {
            let [r, g, b, _] = c.0;
            crate::theme_map::readable(egui::Color32::from_rgb(r, g, b), t.sunken)
        });
        ui.horizontal_wrapped(|ui| {
            for (label, color) in [(tl!("Success"), Some(t.good)), (tl!("Warning"), Some(t.warn)), (tl!("Error"), Some(t.bad)), (tl!("Info"), info)] {
                if let Some(color) = color {
                    widgets::badge(ui, label, color);
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(sample_id(), sample));
    }
}
