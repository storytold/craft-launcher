//! The About ArtCraft Launcher dialog: product overview, Contributors, and Models credits.

use artcraft_launcher_core::catalog::{GITHUB_URL, WEBSITE_URL};
use egui::{RichText, Ui, vec2};

use crate::app::LauncherUi;
use crate::sheet;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Kind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AboutTab {
    #[default]
    About,
    Contributors,
    Models,
}

impl LauncherUi {
    pub(crate) fn about_dialog(&mut self, ui: &mut Ui) -> bool {
        let t = Tokens::get(ui.ctx());
        let size = sheet::size(ui.ctx(), vec2(960.0, 720.0));
        ui.set_width(size.x);
        ui.set_max_height(size.y);

        let hero_h = sheet::hero(
            ui,
            Some(crate::icons::artcraft_mark()),
            tl!("About ArtCraft Launcher"),
            &format!("ArtCraft Launcher {}", env!("CARGO_PKG_VERSION")),
            |_| {},
        );

        let footer_h = theme::CONTROL_H + 32.0;
        let tab_id = egui::Id::unique("launcher_about_tab");
        let mut tab = ui.data_mut(|d| d.get_temp::<AboutTab>(tab_id)).unwrap_or_default();

        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                for (candidate, label) in
                    [(AboutTab::About, tl!("About")), (AboutTab::Contributors, tl!("Contributors")), (AboutTab::Models, tl!("Models"))]
                {
                    if ui.selectable_label(tab == candidate, label).clicked() {
                        tab = candidate;
                    }
                }
            });
        });
        ui.data_mut(|d| d.insert_temp(tab_id, tab));

        let body_h = (size.y - hero_h - footer_h - 46.0).max(160.0);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(body_h);
            match tab {
                AboutTab::About => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(tl!("ArtCraft Launcher — the unified launcher and updater for the ArtCraft creative suite.")).color(t.ink),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if widgets::button(ui, tl!("Join our Discord"), Kind::Primary, 0.0).clicked() {
                                widgets::open_external_link(ui.ctx(), self.discord_url);
                            }
                            if ui.link(tl!("Website")).clicked() {
                                widgets::open_external_link(ui.ctx(), WEBSITE_URL);
                            }
                            if ui.link(tl!("GitHub")).clicked() {
                                widgets::open_external_link(ui.ctx(), GITHUB_URL);
                            }
                        });
                        ui.add_space(12.0);
                        ui.label(RichText::new("MIT OR Apache-2.0 · egui · eframe").small().color(t.muted));
                    });
                }
                AboutTab::Contributors => crate::credits::contributors_ui(ui, body_h),
                AboutTab::Models => crate::credits::models_ui(ui, body_h),
            }
        });

        let rule_y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), rule_y, t.hairline());
        let mut close = false;
        egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::PAD as i8, 16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = widgets::button(ui, tl!("Done"), Kind::Primary, 90.0).clicked();
            });
        });
        close
    }
}
