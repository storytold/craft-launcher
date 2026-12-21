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

        let footer_h = 64.0;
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

#[cfg(test)]
mod tests {
    use artcraft_launcher_core::platform::Platform;
    use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use crate::app::{Dialog, Host, LauncherUi};
    use crate::settings::Settings;

    struct StubBackend;
    impl Backend for StubBackend {
        fn send(&mut self, _: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<Platform> {
            None
        }
        fn now(&self) -> i64 {
            1000
        }
    }

    struct StubHost;
    impl Host for StubHost {}

    #[test]
    fn settings_about_done_returns_to_settings() {
        let mut backend = Some(StubBackend);
        let mut harness =
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1180.0, 900.0)).build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if state.is_none()
                        && let Some(backend) = backend.take()
                    {
                        let settings = Settings { language: "en".into(), notify: false, ..Default::default() };
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings));
                    }
                    if let Some(launcher) = state {
                        launcher.logic(&ui.ctx().clone(), &mut StubHost);
                        launcher.ui(ui, &mut StubHost);
                    }
                },
                None,
            );
        harness.run_steps(5);
        harness.get_by_label("Settings").focus();
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(Dialog::Settings)));

        harness.get_by_role_and_label(egui::accesskit::Role::Button, "About").click();
        harness.run_steps(3);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(Dialog::About)));

        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Done").click();
        harness.run_steps(3);
        assert!(matches!(harness.state().as_ref().unwrap().dialog, Some(Dialog::Settings)), "Done on About must return to Settings, not the catalog");

        harness.get_by_label("Done").click();
        harness.run_steps(3);
        assert!(harness.state().as_ref().unwrap().dialog.is_none(), "Done on Settings closes to the catalog");
    }
}
