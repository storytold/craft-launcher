//! The Fonts page: the launcher's own font grid, Craft Font Manager's panel as its table, and the
//! download consent, preview settings and font sources the Settings dialog shows (the sources are
//! drawn in `font_sources.rs`). Desktop only: the web build has no font store.

use std::sync::Arc;
use std::time::Duration;

use crate::i18n::fmt;
use crate::settings::FontSettings;
use crate::settings_dialog::setting_row;
use crate::settings_general::switch_row;
use crate::theme::Tokens;
use craft_font_manager::craft_font_catalog::{Watch, font_store_dir};
use craft_font_manager::store::{Installer, NoStore, PREVIEW_SERVICE_ENV, PreviewServiceSource, SuiteStore};
use craft_font_manager::{Catalog, FontsPanel, FontsPanelSettings, FontsPanelView, Options, Preset};

fn to_panel(settings: &FontSettings) -> FontsPanelSettings {
    let preset = match settings.preset.as_str() {
        "alphabet" => Preset::Alphabet,
        "numerals" => Preset::Numerals,
        _ => Preset::Sentence,
    };
    let mut panel = FontsPanelSettings::default();
    panel.sample = settings.sample.clone();
    panel.preset = preset;
    panel.size = f32::from(settings.size.clamp(8, 200));
    panel.hide_download_note = settings.hide_download_note;
    panel
}

fn from_panel(panel: &FontsPanelSettings, previous: &FontSettings) -> FontSettings {
    let preset = match panel.preset {
        Preset::Alphabet => "alphabet",
        Preset::Numerals => "numerals",
        _ => "sentence",
    };
    FontSettings {
        favourites: previous.favourites.clone(),
        sample: panel.sample.clone(),
        preset: preset.into(),
        size: panel.size.clamp(8.0, 200.0).round() as u16,
        hide_download_note: panel.hide_download_note,
    }
}

/// How often the consent is read again from the font store's settings file, which every Craft
/// app shares.
const CONSENT_RECHECK_SECS: f64 = 3.0;

/// How often the catalog looks for fonts another Craft app installed or removed, so the page
/// shows them without input.
const CATALOG_WATCH: Duration = Duration::from_secs(2);

/// The suite's font preview server, used while neither `CRAFT_FONT_PREVIEW_URL` nor the user sets
/// one. The store keeps it as the host's default and never saves it as the user's choice.
const DEFAULT_PREVIEW_SERVICE: &str = "https://fonts.artcraft.build";

/// The preview settings in Settings, as shown and typed.
struct PreviewField {
    text: String,
    /// Where the server in effect comes from; the environment's can't be edited.
    source: PreviewServiceSource,
    enabled: bool,
    /// Why the last change wasn't saved, from the font store.
    error: Option<String>,
    read_at: f64,
}

/// The shared font store, for the card beside Settings > Fonts.
#[derive(Clone)]
pub(crate) struct StoreSummary {
    pub families: usize,
    /// The size of the installed families' files.
    pub bytes: u64,
    pub folder: Option<String>,
}

/// The shared font store's folder on this computer, for the shell to open it. `None` where there
/// is no per-user folder.
pub fn font_store_folder() -> Option<std::path::PathBuf> {
    font_store_dir(Catalog::global().env())
}

/// The size of the files in one installed family's folder. Folders inside it are not followed:
/// the store keeps a family's files flat.
fn folder_bytes(folder: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    entries.flatten().filter_map(|entry| entry.metadata().ok()).filter(|meta| meta.is_file()).map(|meta| meta.len()).sum()
}

fn preview_server_id(ui: &egui::Ui) -> egui::Id {
    ui.make_persistent_id("font-preview-server")
}

pub(crate) struct FontsTab {
    pub grid: crate::font_grid::FontGrid,
    catalog: Arc<Catalog>,
    installer: Arc<dyn Installer>,
    /// Built when the page first shows: reading the index and scanning the installed fonts wait
    /// until then.
    panel: Option<FontsPanel>,
    /// What the panel is built from, when a test supplies it.
    options: Option<Options>,
    consent: Option<(bool, f64)>,
    preview: Option<PreviewField>,
    /// Repaints the page when the catalog changes while the window is idle.
    watch: Option<Watch>,
    /// Whether the panel has been given the launcher's default filters.
    default_filters: bool,
    /// "Font sources" in Settings.
    sources: sources::State,
    craft_only: Option<(Option<bool>, f64)>,
    summary: Option<(StoreSummary, f64)>,
}

/// The launcher's defaults for the shared store: previews from the default server, and downloads
/// allowed. Neither is saved, so a choice the user made, in this app or another, still wins.
fn with_launcher_defaults(store: SuiteStore) -> SuiteStore {
    store.with_default_preview_service(DEFAULT_PREVIEW_SERVICE).with_default_network(craft_font_store::Network::On)
}

impl FontsTab {
    pub fn search(&mut self, query: &str) -> Vec<(String, String)> {
        self.grid.search(&self.catalog, &self.installer, query)
    }

    /// The process's font catalog and the user's font store.
    pub(crate) fn new() -> FontsTab {
        let catalog = Arc::clone(Catalog::global());
        let installer: Arc<dyn Installer> = match SuiteStore::for_user(Arc::clone(&catalog)) {
            Some(store) => Arc::new(with_launcher_defaults(store)),
            None => Arc::new(NoStore),
        };
        FontsTab {
            grid: Default::default(),
            catalog,
            installer,
            panel: None,
            options: None,
            consent: None,
            preview: None,
            watch: None,
            default_filters: false,
            sources: Default::default(),
            craft_only: None,
            summary: None,
        }
    }

    /// A page built from `options` (tests: a font folder, a fake store and a small index).
    pub(crate) fn with_options(options: Options) -> FontsTab {
        FontsTab {
            grid: Default::default(),
            catalog: Arc::clone(&options.catalog),
            installer: Arc::clone(&options.installer),
            panel: None,
            options: Some(options),
            consent: None,
            preview: None,
            watch: None,
            default_filters: false,
            sources: Default::default(),
            craft_only: None,
            summary: None,
        }
    }

    /// The download consent, read at most every few seconds.
    pub(crate) fn downloads_allowed(&mut self, now: f64) -> bool {
        match self.consent {
            Some((allowed, at)) if (0.0..CONSENT_RECHECK_SECS).contains(&(now - at)) => allowed,
            _ => {
                let allowed = self.installer.downloads_allowed();
                self.consent = Some((allowed, now));
                allowed
            }
        }
    }

    /// Saves the consent; once the page is built it goes through the panel, which reads the
    /// consent again at once instead of after its own recheck.
    pub(crate) fn set_downloads_allowed(&mut self, allowed: bool) -> Result<(), String> {
        self.consent = None;
        let result = match self.panel.as_mut() {
            Some(panel) => panel.set_downloads_allowed(allowed),
            None => self.installer.allow_downloads(allowed),
        };
        result.map_err(|e| e.to_string())
    }

    /// The server the user saved, or the environment's; empty while the default (shown as the
    /// field's placeholder) or none is in effect.
    fn typed_preview_service(&self, source: PreviewServiceSource) -> Option<String> {
        match source {
            PreviewServiceSource::Env | PreviewServiceSource::Saved => self.installer.preview_service(),
            PreviewServiceSource::Default | PreviewServiceSource::None => None,
        }
    }

    fn read_preview_field(&self, now: f64) -> PreviewField {
        let source = self.installer.preview_service_source();
        PreviewField {
            text: self.typed_preview_service(source).unwrap_or_default(),
            source,
            enabled: self.installer.previews_enabled(),
            error: None,
            read_at: now,
        }
    }

    /// The preview settings were saved: show what the store now holds. The panel reads the
    /// preview settings again on its next frame.
    fn preview_settings_changed(&mut self, now: f64) {
        self.preview = Some(self.read_preview_field(now));
        if let Some(panel) = self.panel.as_mut() {
            panel.reload_preview_settings();
        }
    }

    fn preview_error(&mut self, error: String) {
        if let Some(field) = self.preview.as_mut() {
            field.error = Some(error);
        }
    }

    /// Saves the typed preview server in the font store, which every Craft app shares; empty
    /// clears it. The store checks the address.
    fn apply_preview_server(&mut self, now: f64) {
        let Some(field) = self.preview.as_ref() else { return };
        let text = field.text.trim();
        let url = (!text.is_empty()).then_some(text);
        let saved = self.typed_preview_service(self.installer.preview_service_source());
        if url.map(|u| u.trim_end_matches('/')) == saved.as_deref() {
            return;
        }
        match self.installer.set_preview_service(url) {
            Ok(()) => self.preview_settings_changed(now),
            Err(e) => self.preview_error(fmt(tl!("Couldn't use this server: {e}"), &[("e", &e.to_string())])),
        }
    }

    /// Reads the preview settings again from the store every few seconds, unless the server field
    /// is being edited or shows why its address was refused.
    fn fresh_preview(&mut self, ui: &egui::Ui) {
        let now = ui.input(|i| i.time);
        let focused = ui.memory(|m| m.has_focus(preview_server_id(ui)));
        let stale = self.preview.as_ref().is_none_or(|f| f.error.is_none() && !focused && !(0.0..CONSENT_RECHECK_SECS).contains(&(now - f.read_at)));
        if stale {
            self.preview = Some(self.read_preview_field(now));
        }
    }

    /// The previews switch, as a row of the Settings card.
    pub(crate) fn previews_switch_row(&mut self, ui: &mut egui::Ui) {
        self.fresh_preview(ui);
        let Some(field) = self.preview.as_mut() else { return };
        let mut enabled = field.enabled;
        let help = tl!("Fonts you haven't installed show a preview from the font server.");
        if !switch_row(ui, &mut enabled, tl!("Show font previews"), help).changed() {
            return;
        }
        match self.installer.set_previews_enabled(enabled) {
            // Only the switch changed: a refused address typed meanwhile stays, with its error.
            Ok(()) => {
                field.enabled = enabled;
                if let Some(panel) = self.panel.as_mut() {
                    panel.reload_preview_settings();
                }
            }
            Err(e) => self.preview_error(fmt(tl!("Couldn't change the font previews setting: {e}"), &[("e", &e.to_string())])),
        }
    }

    /// The preview server field, as a row of the Settings card. The address is saved when the
    /// field loses focus or on Enter. Why it was refused, or that the environment sets it, is
    /// under the row.
    pub(crate) fn preview_server_row(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let now = ui.input(|i| i.time);
        let id = preview_server_id(ui);
        self.fresh_preview(ui);
        let Some(field) = self.preview.as_mut() else { return };
        let from_env = field.source == PreviewServiceSource::Env;
        let mut lost_focus = false;
        let help = tl!("Empty uses the default server. Installs try it first.");
        setting_row(ui, tl!("Font preview server"), help, |ui, label| {
            let width = ui.available_width().min(340.0);
            let edit = egui::TextEdit::singleline(&mut field.text).id(id).hint_text(tl!("Default")).desired_width(width);
            let response = ui.add_enabled(!from_env, edit).labelled_by(label).on_hover_text(DEFAULT_PREVIEW_SERVICE);
            if response.changed() {
                field.error = None;
            }
            lost_focus = response.lost_focus();
        });
        let small = |ui: &mut egui::Ui, text: &str, color: egui::Color32| {
            ui.add(egui::Label::new(egui::RichText::new(text).size(12.0).color(color)).wrap());
            ui.add_space(10.0);
        };
        if let Some(error) = &field.error {
            small(ui, error, t.bad);
        }
        if from_env {
            small(ui, &fmt(tl!("Set by {name} in the environment."), &[("name", PREVIEW_SERVICE_ENV)]), t.muted);
        }
        if lost_focus {
            self.apply_preview_server(now);
        }
    }

    /// Whether a new font stays in the Craft apps only; `None` where fonts can't be copied into
    /// the system's font folder, so there is nothing to choose. Read at most every few seconds.
    pub(crate) fn craft_apps_only(&mut self, now: f64) -> Option<bool> {
        match self.craft_only {
            Some((only, at)) if (0.0..CONSENT_RECHECK_SECS).contains(&(now - at)) => only,
            _ => {
                let only = self.installer.available_to_all_supported().then(|| self.installer.craft_apps_only());
                self.craft_only = Some((only, now));
                only
            }
        }
    }

    /// Saves [`Self::craft_apps_only`]. Fonts already installed keep their own choice.
    pub(crate) fn set_craft_apps_only(&mut self, only: bool) -> Result<(), String> {
        self.craft_only = None;
        self.installer.set_craft_apps_only(only).map_err(|e| e.to_string())
    }

    /// What the shared store holds, measured at most every few seconds.
    pub(crate) fn store_summary(&mut self, now: f64) -> StoreSummary {
        match &self.summary {
            Some((summary, at)) if (0.0..CONSENT_RECHECK_SECS).contains(&(now - at)) => summary.clone(),
            _ => {
                let families = self.installer.store_families();
                let summary = StoreSummary {
                    families: families.len(),
                    bytes: families.iter().flat_map(|(_, folders)| folders).map(|folder| folder_bytes(folder)).sum(),
                    folder: font_store_dir(self.catalog.env()).map(|dir| dir.to_string_lossy().into_owned()),
                };
                self.summary = Some((summary.clone(), now));
                summary
            }
        }
    }

    /// Repaints `ctx` whenever the catalog rescans for fonts installed or removed meanwhile.
    fn watch_catalog(&mut self, ctx: &egui::Context) {
        if self.watch.is_none() {
            let ctx = ctx.clone();
            self.watch = Some(self.catalog.watch(CATALOG_WATCH, move |_| ctx.request_repaint()));
        }
    }

    /// Stops the catalog watch while another page is drawn; the next [`FontsTab::ui`] restarts it.
    pub(crate) fn hidden(&mut self) {
        self.watch = None;
    }

    /// The panel, built on the first call: reading the indexes and scanning the installed fonts
    /// wait until then. Its settings start as the launcher's, through the host's section it reads them from.
    fn panel_mut(&mut self, host: &craft_host::Host, settings: &FontSettings) -> &mut FontsPanel {
        self.panel.get_or_insert_with(|| {
            let options = self.options.take().unwrap_or_else(|| {
                self.catalog.scan_in_background();
                let index = self.installer.indexes().map_err(|e| e.to_string());
                Options::new(Arc::clone(&self.catalog), Arc::clone(&self.installer), index)
            });
            let initial = to_panel(settings);
            host.set_setting(&initial);
            let mut panel = FontsPanel::new(options);
            panel.set_settings(initial);
            // The launcher's Settings has the download switch.
            panel.show_downloads_switch(false);
            panel
        })
    }

    /// Draws the page into `ui`.
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, host: &craft_host::Host, settings: &mut FontSettings, language: &str) {
        self.watch_catalog(ui.ctx());
        if std::mem::take(&mut self.grid.consent_refused) {
            self.consent = None;
        }
        self.grid.downloads_allowed = self.downloads_allowed(ui.input(|i| i.time));
        if !self.grid.full_library {
            self.grid.show(ui, &self.catalog, &self.installer, settings);
            return;
        }
        // One control-height row: a bare right-to-left layout centres in the full page height and
        // pushes the table below the window.
        let row = egui::vec2(ui.available_width(), crate::theme::CONTROL_H);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| self.grid.view_switch(ui));
        if !self.grid.full_library {
            ui.ctx().request_repaint();
            return;
        }
        let first = !std::mem::replace(&mut self.default_filters, true);
        let panel = self.panel_mut(host, settings);
        if first {
            panel.use_default_filters(language);
        }
        // The grid and the table share the launcher's preview settings. Apply an external
        // edit in place, keeping the panel's filters, selected family and pending jobs.
        let current = to_panel(settings);
        if panel.settings() != &current {
            panel.set_settings(current);
        }
        FontsPanelView::new(panel).show(ui);
        let saved = from_panel(panel.settings(), settings);
        if saved != *settings {
            *settings = saved;
        }
    }

    /// The table reads the font indexes again once it is built: the user's sources changed.
    fn reload_panel_index(&mut self) {
        if let Some(panel) = self.panel.as_mut() {
            panel.set_index(self.installer.indexes().map_err(|e| e.to_string()));
        }
    }

    /// The panel, once the page has shown.
    pub(crate) fn panel(&self) -> Option<&FontsPanel> {
        self.panel.as_ref()
    }
}

#[path = "font_sources.rs"]
mod sources;

#[cfg(test)]
mod tests {
    use super::*;
    use craft_font_manager::FontEnv;

    fn store_in(dir: &std::path::Path) -> Option<SuiteStore> {
        let env = FontEnv { font_store: Some(dir.to_path_buf()), ..FontEnv::default() };
        SuiteStore::for_user(Arc::new(Catalog::new(env))).map(with_launcher_defaults)
    }

    #[test]
    fn downloads_are_allowed_on_a_fresh_store_and_an_explicit_off_persists() {
        let dir = std::env::temp_dir().join(format!("launcher-fonts-default-network-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let Some(store) = store_in(&dir) else { return };
        assert!(store.downloads_allowed(), "on by default");
        assert!(store.allow_downloads(false).is_ok());
        let Some(again) = store_in(&dir) else { return };
        assert!(!again.downloads_allowed(), "an explicit off is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
