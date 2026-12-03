//! Read-only project discovery. All platform-specific transport belongs to the backend.
use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, MARKETPLACE};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

#[derive(Default)]
pub(crate) struct Extensions {
    pending: Option<CatalogReply>,
    page: Option<Result<CatalogPage, String>>,
    offset: u32,
    pub(crate) filter: String,
    filters_open: bool,
    official_only: bool,
    list: bool,
    kind: String,
    installed: Option<Vec<String>>,
    pub(crate) installed_only: bool,
}

impl Extensions {
    pub fn browse_themes(&mut self) {
        self.installed_only = false;
        self.filter.clear();
        self.official_only = false;
        self.kind = "theme".to_owned();
        self.filters_open = true;
    }

    pub fn load(&mut self, ctx: &egui::Context, backend: &dyn Backend) {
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
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.page = Some(Err(tl!("Connection lost").to_owned())),
            }
            self.pending = None;
        }
    }

    pub fn search(&self, query: &str) -> Vec<(String, String)> {
        let Some(Ok(page)) = &self.page else {
            return Vec::new();
        };
        let mut hits: Vec<_> = page
            .items
            .iter()
            .filter_map(|r| {
                let rank = crate::views::search_rank(&r.name, query)?;
                Some((std::cmp::Reverse(rank), r.name.clone(), r.summary.clone()))
            })
            .collect();
        hits.sort_unstable();
        hits.into_iter().take(3).map(|(_, name, summary)| (name, summary)).collect()
    }

    pub fn fixture(&mut self, catalog: CatalogPage, installed: Vec<String>) {
        self.page = Some(Ok(catalog));
        self.installed = Some(installed);
    }

    pub fn show(&mut self, ui: &mut Ui, backend: &dyn Backend) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            let mut choices = vec![(false, widgets::Cell { label: tl!("Discover"), tip: tl!("Discover"), count: None })];
            if let Some(installed) = &self.installed {
                choices.push((true, widgets::Cell { label: tl!("Installed"), tip: tl!("Installed"), count: Some((installed.len(), None)) }));
            }
            widgets::cells(ui, &mut self.installed_only, &choices);
            if ui.link("craft.ing ↗").clicked() {
                widgets::open_external_link(ui.ctx(), MARKETPLACE);
            }
            if !cfg!(target_arch = "wasm32") {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(icon) = crate::icons::glyph(if self.list { "list" } else { "layout-grid" })
                        && widgets::nav_icon(ui, icon, tl!("View"), 36.0, false).clicked()
                    {
                        self.list = !self.list;
                    }
                    if widgets::button(ui, tl!("Filters"), widgets::Kind::Secondary, 88.0).clicked() {
                        self.filters_open = !self.filters_open;
                    }
                    let kinds: std::collections::BTreeSet<_> = self
                        .page
                        .as_ref()
                        .and_then(|p| p.as_ref().ok())
                        .into_iter()
                        .flat_map(|page| &page.items)
                        .map(|p| p.details.kind.as_str())
                        .filter(|s| !s.is_empty())
                        .collect();
                    egui::ComboBox::from_id_salt("extension-kind")
                        .selected_text(if self.kind.is_empty() { tl!("All") } else { &self.kind })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.kind, String::new(), tl!("All"));
                            for kind in kinds {
                                ui.selectable_value(&mut self.kind, kind.to_owned(), kind);
                            }
                        })
                        .response
                        .accessible_name(tl!("Filters"));
                });
            }
        });
        if cfg!(target_arch = "wasm32") {
            return;
        }
        self.load(ui.ctx(), backend);
        if self.pending.is_some() {
            ui.spinner();
            return;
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
        if self.filters_open {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(tl!("Filter extensions"))).accessible_name(tl!("Filter extensions"));
                ui.checkbox(&mut self.official_only, tl!("ArtCraft"));
            });
        }
        ui.add_space(16.0);
        let filter = self.filter.trim().to_lowercase();
        let visible: Vec<_> = page
            .items
            .iter()
            .filter(|p| {
                (!self.installed_only || self.installed.as_ref().is_some_and(|ids| ids.contains(&p.path_slug)))
                    && (!self.official_only || p.details.official)
                    && (self.kind.is_empty() || self.kind.eq_ignore_ascii_case(&p.details.kind))
                    && (p.name.to_lowercase().contains(&filter)
                        || p.namespace.display_name.to_lowercase().contains(&filter)
                        || p.compatibility.iter().any(|c| c.host.to_lowercase().contains(&filter)))
            })
            .collect();
        let h = ui.available_height();
        egui::ScrollArea::vertical().max_height((h - 42.0).max(32.0)).id_salt("extension-list").show(ui, |ui| {
            ui.set_width(ui.available_width());
            if visible.is_empty() {
                ui.label(tl!("No matching extensions"));
                return;
            }
            if self.installed_only || self.list {
                for item in visible {
                    egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width() * 0.40);
                                ui.strong(&item.name);
                                ui.small(&item.summary);
                                Self::project_link(ui, item);
                            });
                            ui.vertical(|ui| {
                                ui.set_width(240.0_f32.min(ui.available_width() * 0.4));
                                for host in &item.compatibility {
                                    ui.small(&host.host);
                                }
                            });
                            ui.label(item.details.version.as_deref().unwrap_or_default());
                            if let Some(rating) = item.details.rating_average {
                                ui.small(format!("{rating:.1} / 5"));
                            }
                        });
                    });
                }
                return;
            }
            let cols = ((ui.available_width() + 20.0) / 420.0).floor().clamp(1.0, 6.0) as usize;
            if filter.is_empty()
                && cols > 1
                && let Some(spotlight) = visible.first()
            {
                ui.horizontal_top(|ui| {
                    let width = ui.available_width();
                    ui.vertical(|ui| {
                        ui.set_width(width * 0.64 - 10.0);
                        Self::card(ui, spotlight, 160.0, &t);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(width * 0.36 - 10.0);
                        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(160.0);
                            ui.strong(tl!("Top rated"));
                            let mut ranked = visible.clone();
                            ranked.sort_by(|a, b| {
                                b.details.rating_average.unwrap_or_default().total_cmp(&a.details.rating_average.unwrap_or_default())
                            });
                            for item in ranked.into_iter().filter(|item| item.details.rating_average.is_some()).take(4) {
                                ui.horizontal(|ui| {
                                    ui.label(&item.name);
                                    ui.small(format!("{:.1} / 5", item.details.rating_average.unwrap_or_default()));
                                });
                            }
                        });
                    });
                });
                ui.add_space(12.0);
                let hosts: std::collections::BTreeSet<_> = visible.iter().flat_map(|p| p.compatibility.iter().map(|c| c.host.as_str())).collect();
                if !hosts.is_empty() {
                    ui.strong(tl!("Browse by Craft app"));
                    ui.horizontal_wrapped(|ui| {
                        for host in hosts.iter().take(8) {
                            let app = artcraft_launcher_core::SUITE.iter().find(|app| app.name.eq_ignore_ascii_case(host));
                            let mut button = egui::Button::new(*host);
                            if let Some(image) = app.and_then(|app| crate::icons::app_image(ui.ctx(), app.id, true)) {
                                button = egui::Button::image_and_text(image.fit_to_exact_size(egui::vec2(26.0, 26.0)), *host);
                            }
                            if ui.add_sized([(ui.available_width() / 8.0).clamp(108.0, 154.0), 50.0], button).clicked() {
                                self.filter = host.to_string();
                            }
                        }
                    });
                }
            }
            ui.add_space(8.0);
            ui.strong(tl!("New on craft.ing"));
            for row in visible.chunks(cols) {
                ui.columns(cols, |cells| {
                    for (cell, item) in cells.iter_mut().zip(row) {
                        Self::card(cell, item, 120.0, &t);
                    }
                });
                ui.add_space(10.0);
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
    fn card(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing, height: f32, t: &Tokens) {
        egui::Frame::new().fill(t.surface).stroke(t.hairline()).inner_margin(16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(height);
            ui.horizontal(|ui| {
                let shape = match item.details.kind.to_lowercase().as_str() {
                    "theme" => "palette",
                    "brushes" => "paintbrush",
                    "plugin" => "puzzle",
                    _ => "boxes",
                };
                if let Some(icon) = crate::icons::glyph(shape) {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(egui::vec2(32.0, 32.0)).tint(t.accent_ink));
                }
                ui.vertical(|ui| {
                    ui.strong(&item.name);
                    ui.label(&item.summary);
                });
            });
            ui.small(fmt(tl!("by {name}"), &[("name", &item.namespace.display_name)]));
            ui.horizontal_wrapped(|ui| {
                for host in &item.compatibility {
                    ui.small(&host.host);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.small(&item.details.kind);
                if let Some(version) = &item.details.version {
                    ui.small(version);
                }
                Self::project_link(ui, item);
            });
        });
    }
    fn project_link(ui: &mut Ui, item: &artcraft_launcher_core::extensions::Listing) {
        if let Some(url) = item.project_page()
            && ui.link("craft.ing ↗").accessible_name(format!("craft.ing ↗ · {}", item.name)).clicked()
        {
            widgets::open_external_link(ui.ctx(), &url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::extensions::{Listing, Publisher};
    use artcraft_launcher_core::protocol::{Capabilities, Command, Event};
    use egui_kittest::kittest::Queryable;

    struct NoBackend;
    impl Backend for NoBackend {
        fn send(&mut self, _command: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
    }

    fn listing(name: &str, slug: &str) -> Listing {
        Listing {
            details: Default::default(),
            name: name.into(),
            summary: String::new(),
            namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
            path_slug: slug.into(),
            compatibility: Vec::new(),
        }
    }

    fn shown(list: bool, installed_only: bool) -> egui_kittest::Harness<'static, Extensions> {
        let mut extensions = Extensions { list, installed_only, ..Default::default() };
        extensions.fixture(
            CatalogPage { items: vec![listing("Ink Brush", "ink-brush"), listing("Bad Slug", "..")], next_offset: None },
            vec!["ink-brush".into(), "..".into()],
        );
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(400.0, 700.0))
            .allow_missing_glyphs()
            .build_ui_state(|ui, extensions: &mut Extensions| extensions.show(ui, &NoBackend), extensions);
        harness.run_steps(3);
        harness
    }

    #[test]
    fn list_and_installed_rows_link_to_the_project_page_like_cards() {
        for (list, installed_only) in [(false, false), (true, false), (false, true)] {
            let mut harness = shown(list, installed_only);
            let link = harness.query_all_by_label("craft.ing ↗ · Ink Brush").next();
            assert!(link.is_some(), "list={list} installed_only={installed_only}");
            if let Some(link) = link {
                let rect = link.rect();
                assert!(rect.max.x <= 400.0, "the link stays inside a narrow row: {rect:?}");
                link.click_accesskit();
            }
            assert!(harness.query_all_by_label("craft.ing ↗ · Bad Slug").next().is_none(), "list={list} installed_only={installed_only}");
            harness.step();
            let opened_urls: Vec<_> = harness
                .output()
                .platform_output
                .commands
                .iter()
                .filter_map(|command| match command {
                    egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(opened_urls, ["https://craft.ing/studio/ink-brush"], "list={list} installed_only={installed_only}");
        }
    }
}
