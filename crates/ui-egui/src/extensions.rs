//! Read-only project discovery. All platform-specific transport belongs to the backend.
use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, MARKETPLACE};
use artcraft_launcher_core::protocol::Backend;
use egui::{RichText, Ui};

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

#[derive(Default)]
pub(crate) struct Extensions {
    pending: Option<CatalogReply>,
    page: Option<Result<CatalogPage, String>>,
    offset: u32,
    filter: String,
    installed: Option<Vec<String>>,
    pub(crate) installed_only: bool,
}

impl Extensions {
    pub fn fixture(&mut self, catalog: CatalogPage, installed: Vec<String>) {
        self.page = Some(Ok(catalog));
        self.installed = Some(installed);
    }

    pub fn show(&mut self, ui: &mut Ui, backend: &dyn Backend) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.installed_only, false, tl!("Discover"));
            if self.installed.is_some() {
                ui.selectable_value(&mut self.installed_only, true, tl!("Installed"));
            }
            if ui.link("craft.ing ↗").clicked() {
                widgets::open_external_link(ui.ctx(), MARKETPLACE);
            }
        });
        if cfg!(target_arch = "wasm32") {
            return;
        }
        if self.page.is_none() && self.pending.is_none() {
            match backend.extension_catalog(self.offset) {
                Ok(rx) => self.pending = Some(rx),
                Err(message) => self.page = Some(Err(message)),
            }
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => self.page = Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.page = Some(Err(tl!("Connection lost").to_owned())),
            }
            self.pending = None;
        }
        let Some(Ok(page)) = &self.page else {
            if let Some(Err(message)) = &self.page {
                ui.label(message);
            }
            if ui.button(tl!("Retry")).clicked() {
                self.page = None;
            }
            return;
        };
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tl!("Filter extensions"))).accessible_name(tl!("Filter extensions"));
        let filter = self.filter.trim().to_lowercase();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let listings = page.items.iter().filter(|p| {
                (!self.installed_only || self.installed.as_ref().is_some_and(|ids| ids.contains(&p.path_slug)))
                    && (p.name.to_lowercase().contains(&filter)
                        || p.namespace.display_name.to_lowercase().contains(&filter)
                        || p.compatibility.iter().any(|c| c.host.to_lowercase().contains(&filter)))
            });
            let mut visible = false;
            if self.installed_only {
                for listing in listings {
                    visible = true;
                    egui::Frame::new().stroke(t.hairline()).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(&listing.name);
                            ui.label(&listing.summary);
                            ui.label(&listing.namespace.display_name);
                            for host in &listing.compatibility {
                                ui.label(&host.host);
                            }
                        });
                    });
                }
                if !visible {
                    ui.label(tl!("No matching extensions"));
                }
                return;
            }
            let columns = ((ui.available_width() + 20.0) / 380.0).floor().clamp(1.0, 6.0) as usize;
            let listings: Vec<_> = listings.collect();
            for row in listings.chunks(columns) {
                ui.columns(columns, |cells| {
                    for (cell, listing) in cells.iter_mut().zip(row) {
                        visible = true;
                        egui::Frame::new().stroke(t.hairline()).inner_margin(16).show(cell, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(RichText::new(&listing.name).strong());
                            ui.label(&listing.summary);
                            for host in &listing.compatibility {
                                ui.label(&host.host);
                            }
                            ui.label(fmt(tl!("by {name}"), &[("name", &listing.namespace.display_name)]));
                            if let Some(url) = listing.project_page()
                                && ui.link("craft.ing ↗").accessible_name(format!("{} · craft.ing", listing.name)).clicked()
                            {
                                widgets::open_external_link(ui.ctx(), &url);
                            }
                        });
                    }
                });
            }
            if !visible {
                ui.label(tl!("No matching extensions"));
            }
        });
        let next = page.next_offset.filter(|n| *n > self.offset);
        ui.horizontal(|ui| {
            if self.offset > 0 && ui.button(tl!("Previous")).clicked() {
                self.offset = self.offset.saturating_sub(24);
                self.page = None;
            }
            if let Some(next) = next
                && ui.button(tl!("Next")).clicked()
            {
                self.offset = next;
                self.page = None;
            }
        });
    }
}
