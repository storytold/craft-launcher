use artcraft_launcher_core::catalog::CraftApp;
use artcraft_launcher_core::extensions::{PackageAction, PackageOffer, PackageReply};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use crate::i18n::{fmt, msg};
use crate::widgets;

pub(super) struct PackagePanel {
    pub(super) project: String,
    state: State,
}

enum State {
    Pending(PackageReply),
    Loaded(Option<PackageOffer>),
    Failed(String),
}

impl PackagePanel {
    pub(super) fn open(project: &str, backend: &dyn Backend) -> Self {
        Self { project: project.into(), state: Self::request(project, backend, PackageAction::Inspect) }
    }

    fn request(project: &str, backend: &dyn Backend, action: PackageAction) -> State {
        match backend.extension_package(project, action) {
            Ok(reply) => State::Pending(reply),
            Err(error) => State::Failed(error),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, backend: &dyn Backend) {
        if let State::Pending(reply) = &self.state {
            self.state = match reply.try_recv() {
                Ok(Ok(offer)) => State::Loaded(offer),
                Ok(Err(error)) => State::Failed(error),
                Err(TryRecvError::Disconnected) => State::Failed("The extension request stopped. Try again.".into()),
                Err(TryRecvError::Empty) => {
                    ui.label(tl!("Checking extension…"));
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return;
                }
            };
        }
        let action = match &self.state {
            State::Loaded(Some(offer)) => Self::offer(ui, offer),
            State::Failed(error) => {
                ui.label(msg(error));
                widgets::button(ui, tl!("Retry"), widgets::Kind::Secondary, 80.0).clicked().then_some(PackageAction::Inspect)
            }
            _ => None,
        };
        if let Some(action) = action {
            self.state = Self::request(&self.project, backend, action);
            ui.ctx().request_repaint();
        }
    }

    fn offer(ui: &mut Ui, offer: &PackageOffer) -> Option<PackageAction> {
        ui.separator();
        ui.strong(&offer.name);
        ui.small(&offer.extension_id);
        ui.label(format!("{} · {} · {} · {}", super::parts::kind_name(&offer.kind), tl!("Version"), offer.version, widgets::human_bytes(offer.size)));
        ui.label(tl!("Works with"));
        let mut action = None;
        for app in &offer.apps {
            let name = CraftApp::by_id(&app.id).map_or(app.id.as_str(), |app| app.name);
            if offer.installed {
                let label = fmt(tl!("Enable for {app}"), &[("app", name)]);
                let mut enabled = app.enabled;
                if ui.checkbox(&mut enabled, label).changed() {
                    action = Some(PackageAction::SetEnabled { sha256: offer.sha256.clone(), app: app.id.clone(), enabled });
                }
            } else {
                ui.label(name);
            }
        }
        if offer.installed {
            ui.label(tl!("Installed"));
        } else if widgets::button(ui, tl!("Install"), widgets::Kind::Primary, 100.0)
            .accessible_name(format!("{} · {}", tl!("Install"), offer.name))
            .clicked()
        {
            action = Some(PackageAction::Install { sha256: offer.sha256.clone() });
        }
        action
    }
}
