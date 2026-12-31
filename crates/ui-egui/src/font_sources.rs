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

impl LoadedSources {
    fn read(installer: &dyn craft_font_manager::store::Installer, previous: Option<&[UserSource]>) -> Option<Self> {
        let user_sources = installer.user_sources();
        if previous == Some(user_sources.as_slice()) {
            return None;
        }
        Some(Self { index: installer.indexes().map(Arc::new).map_err(|e| e.to_string()), user_sources })
    }
}

type FetchResult = (u64, Result<Vec<craft_font_store::SourceProblem>, StoreError>);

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
    /// An add during a download needs one further fetch after that download finishes.
    fetch_again: bool,
    /// A cached copy may still exist even if the most recent download failed.
    fetch_problems: Vec<craft_font_store::SourceProblem>,
    /// The offline index and saved user sources being read off the UI thread.
    load_job: Option<Receiver<Option<LoadedSources>>>,
    check_after: f64,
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
    /// Whether the sources are still being fetched or read into Settings.
    pub(crate) fn fetching_sources(&self) -> bool {
        self.sources.job.is_some() || self.sources.load_job.is_some()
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

    fn store_loaded_sources(&mut self, loaded: Option<LoadedSources>) {
        if let Some(loaded) = loaded {
            if let Ok(index) = &loaded.index {
                self.grid.reconcile_index(index);
            }
            self.sources.fetch_problems.retain(|problem| loaded.user_sources.iter().any(|source| source.url == problem.source));
            self.sources.index = Some(loaded.index);
            self.sources.user_sources = Some(loaded.user_sources);
        }
    }

    /// A periodic check reads just the shared membership list unless it has changed.
    fn start_load_sources(&mut self, ctx: &egui::Context, check_only: bool) {
        if self.sources.load_job.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let installer = Arc::clone(&self.installer);
        let wake = ctx.clone();
        let previous = if check_only { self.sources.user_sources.clone() } else { None };
        self.sources.check_after = ctx.input(|i| i.time) + super::CONSENT_RECHECK_SECS;
        match std::thread::Builder::new().name("font-sources-load".into()).spawn(move || {
            let _ = tx.send(LoadedSources::read(installer.as_ref(), previous.as_deref()));
            wake.request_repaint();
        }) {
            Ok(_) => self.sources.load_job = Some(rx),
            Err(_) => self.store_loaded_sources(LoadedSources::read(self.installer.as_ref(), None)),
        }
    }

    /// The Fonts page calls this too, so a download started in Settings can finish after it closes.
    pub(super) fn poll_sources(&mut self, ctx: &egui::Context) {
        if let Some(load) = &self.sources.load_job {
            let loaded = match load.try_recv() {
                Ok(loaded) => Some(loaded),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(LoadedSources::read(self.installer.as_ref(), None)),
            };
            if let Some(loaded) = loaded {
                self.sources.load_job = None;
                self.store_loaded_sources(loaded);
            }
        }
        let Some(job) = &self.sources.job else { return };
        match job.try_recv() {
            Ok((generation, result)) if generation == self.sources.generation => match result {
                Ok(problems) => {
                    self.sources.fetch_problems = problems;
                    self.sources.message = None;
                }
                Err(e) => self.sources.message = Some((true, e.to_string())),
            },
            Err(TryRecvError::Empty) => return,
            Ok(_) | Err(TryRecvError::Disconnected) => {}
        }
        self.sources.job = None;
        // Use the offline index even after a successful fetch. A partial download can omit a
        // built-in source whose bundled copy is still available offline.
        self.sources.load_job = None;
        if std::mem::take(&mut self.sources.fetch_again) {
            self.fetch_sources(ctx, ctx.input(|i| i.time));
        }
        if self.sources.job.is_none() {
            self.start_load_sources(ctx, false);
        }
    }

    /// Downloads every source's index again on a worker thread, when downloads are allowed.
    fn fetch_sources(&mut self, ctx: &egui::Context, now: f64) {
        if self.sources.job.is_some() || !self.downloads_allowed(now) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let installer = Arc::clone(&self.installer);
        self.sources.fetch_problems.clear();
        let generation = self.sources.generation;
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new().name("font-sources".into()).spawn(move || {
            let result = installer.fetch_indexes().map(|index| index.problems().to_vec());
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
        // Asked of the store: another app can have removed the source since this list was read.
        let listed = self.installer.user_sources().iter().any(|source| source.url == url);
        match self.installer.add_user_source(&url) {
            Ok(()) => {
                self.sources.url.clear();
                // A source that was removed doesn't come back with its old reason. One still in the
                // list keeps its own.
                if !listed {
                    self.sources.fetch_problems.retain(|problem| problem.source != url);
                }
                self.sources.message = (!allowed).then(|| (false, tl!("Added. It downloads once downloads are allowed.").to_owned()));
                self.sources_changed();
                self.sources.user_sources = Some(self.installer.user_sources());
                if self.sources.job.is_some() {
                    self.sources.fetch_again |= allowed;
                } else {
                    self.fetch_sources(ctx, now);
                }
                if self.sources.job.is_none() {
                    self.start_load_sources(ctx, false);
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
                self.start_load_sources(ctx, false);
            }
            Err(e) => {
                self.sources.message = Some((true, fmt(tl!("The source couldn't be removed: {error}"), &[("error", &e.to_string())])));
                self.sources.load_job = None;
                self.start_load_sources(ctx, false);
            }
        }
    }

    /// The font sources, for the Settings dialog.
    pub(crate) fn sources_ui(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let now = ui.input(|i| i.time);
        // Refresh when returning to Settings because another Craft app can edit the shared store.
        let pass = ui.ctx().cumulative_pass_nr();
        let reopened = self.sources.last_pass.replace(pass).is_none_or(|last| pass.saturating_sub(last) > 1);
        if reopened {
            // Supersede a pending membership-only check: it cannot see changed cached indexes.
            self.sources.load_job = None;
        }
        self.poll_sources(ui.ctx());
        let refresh = reopened
            || self.sources.index.is_none()
            || self.sources.user_sources.is_none()
            || (now >= self.sources.check_after && self.sources.index.as_ref().is_some_and(Result::is_err));
        if (refresh || now >= self.sources.check_after) && self.sources.job.is_none() {
            self.start_load_sources(ui.ctx(), !refresh);
        }
        if !self.fetching_sources() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((self.sources.check_after - now).max(0.0)));
        }
        let allowed = self.downloads_allowed(now);
        let fetching = self.sources.job.is_some();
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
                let said = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                ui.add_space(10.0);
                said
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
                let problem = self.sources.fetch_problems.iter().chain(problems).find(|problem| problem.source == added.url);
                let name = source.map_or(added.url.as_str(), |source| source.name.as_str());
                setting_row(ui, name, &added.url, |ui, _| {
                    widgets::badge(ui, tl!("Not curated"), t.warn);
                    if source.is_some_and(|source| source.changed) {
                        let why =
                            tl!("The index at this address isn't the one first downloaded from it. Check the source before installing from it.");
                        widgets::badge(ui, tl!("Changed since added"), t.bad).on_hover_text(why);
                    }
                    // A source that failed to update still offers the fonts of its saved copy.
                    if let Some(source) = source {
                        count(ui, source.families);
                    }
                    // The name carries the address, so two Remove buttons are not the same control.
                    let label = fmt(tl!("Remove {source}"), &[("source", &added.url)]);
                    if widgets::labelled_button(ui, tl!("Remove"), &label, Kind::Secondary, 0.0).clicked() {
                        remove = Some(added.url.clone());
                    }
                });
                if let Some(problem) = problem {
                    if problem.error == NOT_DOWNLOADED {
                        small(ui, &problem.error, t.muted);
                    } else {
                        let said = small(ui, &problem.error, t.bad);
                        // Announced as it appears: the keyboard is on Update sources, not here.
                        ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(egui::accesskit::Live::Polite));
                    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use craft_font_manager::{Catalog, FontEnv, store::FakeStore};

    #[test]
    fn adding_during_a_fetch_retries_the_new_source_and_ignores_the_old_error() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("font-sources-retry-{}", std::process::id()));
        let mut tab = FontsTab {
            grid: Default::default(),
            catalog: Arc::new(Catalog::new(FontEnv { root: dir.clone(), ..Default::default() }).with_font_service(false)),
            installer: Arc::new(FakeStore::new(&dir, Default::default())),
            consent: None,
            preview: None,
            watch: None,
            sources: Default::default(),
            craft_only: None,
            summary: None,
        };
        tab.set_downloads_allowed(true).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        tab.sources.job = Some(rx);
        let old_generation = tab.sources.generation;
        tab.sources.url = ADDRESS_EXAMPLE.to_owned();
        tab.add_source(&ctx, 0.0, true);
        tx.send((old_generation, Err(StoreError::new("obsolete")))).unwrap();
        tab.poll_sources(&ctx);
        assert!(tab.sources.message.is_none());
        assert!(tab.sources.job.is_some(), "the added source still needs a download");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while tab.fetching_sources() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
            tab.poll_sources(&ctx);
        }
        assert_eq!(tab.cached_user_source_urls_for_test(), vec![ADDRESS_EXAMPLE]);
        assert!(
            tab.sources.fetch_problems.iter().any(|problem| problem.source == ADDRESS_EXAMPLE),
            "the fake server has no data, so the offline refresh must preserve its download error"
        );
        assert!(tab.sources.message.is_none());
    }

    /// Added again at once, before the list was read again without the source.
    #[test]
    fn a_source_added_again_loses_its_old_reason_and_one_still_listed_keeps_it() {
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir().join(format!("font-sources-again-{}", std::process::id()));
        let catalog = Catalog::new(FontEnv { root: dir.clone(), ..Default::default() }).with_font_service(false);
        let store = Arc::new(FakeStore::new(&dir, Default::default()));
        let mut tab = FontsTab::with_options(super::super::Options::new(Arc::new(catalog), store, Ok(Index::default())));
        let (kept, removed, elsewhere) = ("https://a.example/index.json", "https://b.example/index.json", "https://c.example/index.json");
        let problem = |url: &str| craft_font_store::SourceProblem { source: url.into(), name: url.into(), error: "HTTP 404".into() };
        for url in [kept, removed, elsewhere] {
            tab.installer.add_user_source(url).unwrap();
        }
        tab.sources.user_sources = Some(tab.installer.user_sources());
        tab.sources.fetch_problems = [kept, removed, elsewhere].map(problem).to_vec();
        // Another app removes one. It is added again first, while this list still has it.
        tab.installer.remove_user_source(elsewhere).unwrap();
        for url in [elsewhere, kept] {
            tab.sources.url = url.to_owned();
            tab.add_source(&ctx, 0.0, false);
        }
        assert_eq!(tab.sources.fetch_problems, [kept, removed].map(problem));
        tab.remove_source(&ctx, removed);
        for url in [kept, removed] {
            tab.sources.url = url.to_owned();
            tab.add_source(&ctx, 0.0, false);
        }
        assert_eq!(tab.sources.fetch_problems, [problem(kept)]);
    }
}
