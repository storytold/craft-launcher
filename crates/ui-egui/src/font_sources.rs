//! Settings > Fonts, "Font sources": the built-in sources and the ones the person added, a field
//! to add one, and Update sources, drawn as rows of a settings card like every other page.
//!
//! This replaces Craft Font Manager's own sources widget, which cannot take the launcher's row
//! style. Only the drawing is here: every read and change goes through the shared font store
//! (`Installer`), so the other Craft apps see the same sources.
//!
//! Invariants: a source is added, removed or downloaded only by the person's own click or Enter.
//! Downloading runs on a worker thread and never while downloads are off. After any change the
//! Fonts page reads the indexes again.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use craft_font_manager::index::Index;
use craft_font_manager::store::{StoreError, UserSource};
use egui::{RichText, Ui, vec2};

use super::FontsTab;
use crate::i18n::{fmt, tn};
use crate::settings_dialog::{note, section_heading, setting_row};
use crate::settings_general::{row_divider, rows_card};
use crate::theme::Tokens;
use crate::widgets::{self, Kind};

/// The shape of an index address, shown while the field is empty.
const ADDRESS_EXAMPLE: &str = "https://example.org/fonts/index.json";

/// What the store reports for a source added while downloads are off: a state, not a failure.
// shortcut: the text is matched because craft-font-store has no typed value for it; replace it
// when the store gives the problem a kind.
const NOT_DOWNLOADED: &str = "not downloaded yet";

struct LoadedSources {
    index: Result<Arc<Index>, String>,
    user_sources: Vec<UserSource>,
}

type FetchResult = (u64, Result<(Index, Vec<UserSource>), StoreError>);

/// What "Font sources" keeps between frames.
#[derive(Default)]
pub(crate) struct State {
    /// The address being typed.
    url: String,
    /// The result of the last add, remove or update: whether it is an error, and its text.
    message: Option<(bool, String)>,
    /// Incremented whenever sources change so an older fetch cannot overwrite newer edits.
    generation: u64,
    /// The download of every source's index, while it runs.
    job: Option<Receiver<FetchResult>>,
    /// The offline index and saved user sources being read off the UI thread.
    load_job: Option<Receiver<LoadedSources>>,
    last_pass: Option<u64>,
    /// The indexes as last read from the store; `None` starts a background read.
    index: Option<Result<Arc<Index>, String>>,
    /// The saved user sources as last read from the store; cached instead of re-reading every frame.
    user_sources: Option<Vec<UserSource>>,
}

impl State {
    /// Drops any in-flight background load tied to a destroyed `egui::Context`.
    pub(super) fn detach_context(&mut self) {
        self.load_job = None;
        self.last_pass = None;
    }
}

fn families(n: usize) -> String {
    tn(n as u64, "{n} family", "{n} families")
}

impl FontsTab {
    /// Whether the sources' indexes are being downloaded again.
    pub(crate) fn fetching_sources(&self) -> bool {
        self.sources.job.is_some()
    }

    #[cfg(test)]
    pub(super) fn has_loaded_sources_for_test(&self) -> bool {
        self.sources.index.is_some() && self.sources.user_sources.is_some() && self.sources.load_job.is_none()
    }

    #[cfg(test)]
    pub(super) fn cached_user_source_urls_for_test(&self) -> Vec<String> {
        self.sources.user_sources.iter().flatten().map(|source| source.url.clone()).collect()
    }

    /// The sources changed: this list and the Fonts page read them again.
    fn sources_changed(&mut self) {
        self.sources.generation = self.sources.generation.wrapping_add(1);
        self.sources.index = None;
        self.sources.load_job = None;
        self.grid.reload_index();
    }

    /// Reads the store's offline indexes and saved user sources on a background thread, waking
    /// `ctx` when ready so Settings > Fonts never blocks the UI thread on disk I/O.
    fn start_load_sources(&mut self, ctx: &egui::Context) {
        if self.sources.load_job.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let installer = Arc::clone(&self.installer);
        let wake = ctx.clone();
        match std::thread::Builder::new().name("font-sources-load".into()).spawn(move || {
            let loaded =
                LoadedSources { index: installer.indexes().map(Arc::new).map_err(|e| e.to_string()), user_sources: installer.user_sources() };
            let _ = tx.send(loaded);
            wake.request_repaint();
        }) {
            Ok(_) => self.sources.load_job = Some(rx),
            Err(_) => {
                self.sources.index = Some(self.installer.indexes().map(Arc::new).map_err(|e| e.to_string()));
                self.sources.user_sources = Some(self.installer.user_sources());
            }
        }
    }

    /// Takes up a finished background read or download of the sources. The Fonts page calls it
    /// too, so a download started in Settings reloads the grid after Settings has closed.
    pub(super) fn poll_sources(&mut self) {
        if let Some(load) = &self.sources.load_job {
            match load.try_recv() {
                Ok(loaded) => {
                    self.sources.load_job = None;
                    self.sources.index = Some(loaded.index);
                    self.sources.user_sources = Some(loaded.user_sources);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.sources.load_job = None;
                    self.sources.index = Some(self.installer.indexes().map(Arc::new).map_err(|e| e.to_string()));
                    self.sources.user_sources = Some(self.installer.user_sources());
                }
            }
        }
        let Some(job) = &self.sources.job else { return };
        match job.try_recv() {
            Ok((generation, Ok((index, user_sources)))) => {
                self.sources.job = None;
                self.sources.message = None;
                if generation == self.sources.generation {
                    self.sources.load_job = None;
                    self.sources.index = Some(Ok(Arc::new(index)));
                    self.sources.user_sources = Some(user_sources);
                    self.grid.reload_index();
                } else {
                    self.sources_changed();
                }
            }
            Ok((_, Err(e))) => {
                self.sources.job = None;
                self.sources.message = Some((true, e.to_string()));
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.sources.job = None,
        }
    }

    /// Downloads every source's index again on a worker thread, when downloads are allowed.
    fn fetch_sources(&mut self, ctx: &egui::Context, now: f64) {
        if self.sources.job.is_some() || !self.downloads_allowed(now) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let installer = Arc::clone(&self.installer);
        let generation = self.sources.generation;
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new().name("font-sources".into()).spawn(move || {
            let result = installer.fetch_indexes().map(|index| {
                let user_sources = installer.user_sources();
                (index, user_sources)
            });
            let _ = tx.send((generation, result));
            ctx.request_repaint();
        });
        match worker {
            Ok(_) => self.sources.job = Some(rx),
            Err(e) => self.sources.message = Some((true, e.to_string())),
        }
    }

    fn add_source(&mut self, ctx: &egui::Context, now: f64, allowed: bool) {
        let url = self.sources.url.trim().to_owned();
        match self.installer.add_user_source(&url) {
            Ok(()) => {
                self.sources.url.clear();
                self.sources.message = (!allowed).then(|| (false, tl!("Added. It downloads once downloads are allowed.").to_owned()));
                self.sources_changed();
                self.sources.user_sources = Some(self.installer.user_sources());
                self.fetch_sources(ctx, now);
                if self.sources.job.is_none() {
                    self.start_load_sources(ctx);
                }
            }
            Err(e) => self.sources.message = Some((true, fmt(tl!("The source couldn't be added: {error}"), &[("error", &e.to_string())]))),
        }
    }

    fn remove_source(&mut self, ctx: &egui::Context, url: &str) {
        match self.installer.remove_user_source(url) {
            Ok(()) => {
                self.sources.message = None;
                self.sources_changed();
                self.sources.user_sources = Some(self.installer.user_sources());
                self.start_load_sources(ctx);
            }
            Err(e) => self.sources.message = Some((true, fmt(tl!("The source couldn't be removed: {error}"), &[("error", &e.to_string())]))),
        }
    }

    /// The font sources, for the Settings dialog.
    pub(crate) fn sources_ui(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let now = ui.input(|i| i.time);
        self.poll_sources();
        // Refresh when returning to Settings because another Craft app can edit the shared store.
        let pass = ui.ctx().cumulative_pass_nr();
        let reopened = self.sources.last_pass.replace(pass).is_none_or(|last| pass.saturating_sub(last) > 1);
        if (reopened || self.sources.index.is_none() || self.sources.user_sources.is_none()) && self.sources.job.is_none() {
            self.start_load_sources(ui.ctx());
        }
        let allowed = self.downloads_allowed(now);
        let fetching = self.fetching_sources();
        let loading_index = self.sources.index.is_none() && self.sources.load_job.is_some();
        let index = self.sources.index.as_ref();
        let sources = index.and_then(|res| res.as_ref().ok()).map(|index| index.sources()).unwrap_or_default();
        let problems = index.and_then(|res| res.as_ref().ok()).map(|index| index.problems()).unwrap_or_default();
        let user = self.sources.user_sources.as_deref().unwrap_or(&[]);
        let message = self.sources.message.as_ref();
        let url = &mut self.sources.url;
        let (mut add, mut update, mut remove) = (false, false, None);

        let summary = if sources.is_empty() {
            String::new()
        } else {
            let total = families(sources.iter().map(|source| source.families).sum());
            let count = tn(sources.len() as u64, "{n} source", "{n} sources");
            fmt(tl!("{families} across {sources}"), &[("families", &total), ("sources", &count)])
        };
        section_heading(ui, tl!("Font sources"), &summary);
        rows_card(ui, |ui| {
            let small = |ui: &mut Ui, text: &str, color: egui::Color32| {
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                ui.add_space(10.0);
            };
            let count = |ui: &mut Ui, n: usize| {
                ui.label(RichText::new(families(n)).size(12.0).color(t.muted));
            };
            if loading_index {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    crate::widgets::busy_spinner(ui, Some(16.0), Some(t.muted));
                    note(ui, tl!("Loading…"));
                });
                ui.add_space(10.0);
            } else if let Some(Err(e)) = index {
                ui.add_space(14.0);
                small(ui, e, t.bad);
            }
            for source in sources.iter().filter(|source| source.user_url.is_none()) {
                setting_row(ui, &source.name, tl!("Built-in index"), |ui, _| count(ui, source.families));
            }
            for added in user {
                let source = sources.iter().find(|source| source.user_url.as_deref() == Some(added.url.as_str()));
                let problem = problems.iter().find(|problem| problem.source == added.url);
                let name = source.map_or(added.url.as_str(), |source| source.name.as_str());
                setting_row(ui, name, &added.url, |ui, _| {
                    widgets::badge(ui, tl!("Not curated"), t.warn);
                    if source.is_some_and(|source| source.changed) {
                        let why =
                            tl!("The index at this address isn't the one first downloaded from it. Check the source before installing from it.");
                        widgets::badge(ui, tl!("Changed since added"), t.bad).on_hover_text(why);
                    }
                    if let (Some(source), None) = (source, problem) {
                        count(ui, source.families);
                    }
                    // The name carries the address, so two Remove buttons are not the same control.
                    let label = fmt(tl!("Remove {source}"), &[("source", &added.url)]);
                    if widgets::labelled_button(ui, tl!("Remove"), &label, Kind::Secondary, 0.0).clicked() {
                        remove = Some(added.url.clone());
                    }
                });
                if let Some(problem) = problem {
                    small(ui, &problem.error, if problem.error == NOT_DOWNLOADED { t.muted } else { t.bad });
                }
            }

            // Add a source: the field takes the row, with Add at its right.
            let start = ui.cursor().top();
            ui.add_space(14.0);
            let title = ui.strong(tl!("Add a source"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let add_width = widgets::button_width(ui, tl!("Add"), 76.0);
                let width = (ui.available_width() - add_width - ui.spacing().item_spacing.x).max(120.0);
                let edit = egui::TextEdit::singleline(url).hint_text(ADDRESS_EXAMPLE).desired_width(width);
                let field = ui.add(edit).labelled_by(title.id).accessible_name(tl!("Index address"));
                let ready = !url.trim().is_empty();
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let button = ui.add_enabled_ui(ready, |ui| widgets::button(ui, tl!("Add"), Kind::Secondary, add_width)).inner;
                add = ready && (entered || button.clicked());
            });
            ui.add_space(8.0);
            note(
                ui,
                tl!("A source you add isn't reviewed: add only indexes you trust. Every font is still checked against its index before it is used."),
            );
            if let Some((error, text)) = message {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(text).size(12.0).color(if *error { t.bad } else { t.muted })).wrap());
            }
            ui.add_space(14.0);
            row_divider(ui, ui.max_rect().x_range(), start, ui.cursor().top());

            // Update sources, with what it is doing or why it can't at the left.
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), crate::density::row_h(ui, 62.0)), egui::Sense::hover());
            let mut line = ui.new_child(
                egui::UiBuilder::new().id_salt("font-sources-update").max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            if fetching {
                crate::widgets::busy_spinner(&mut line, Some(16.0), Some(t.muted));
                note(&mut line, tl!("Downloading the sources…"));
            } else if !allowed {
                note(&mut line, tl!("Allow downloads to update"));
            }
            line.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = ui.add_enabled_ui(allowed && !fetching, |ui| widgets::button(ui, tl!("Update sources"), Kind::Secondary, 0.0)).inner;
                update = button.clicked();
            });
            row_divider(ui, rect.x_range(), rect.top(), rect.bottom());
        });

        if update {
            self.fetch_sources(ui.ctx(), now);
        }
        if add {
            self.add_source(ui.ctx(), now, allowed);
        }
        if let Some(url) = remove {
            self.remove_source(ui.ctx(), &url);
        }
    }
}
