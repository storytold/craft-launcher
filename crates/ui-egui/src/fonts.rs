//! The Fonts page: the launcher's own font grid and list, and the download consent, preview
//! settings and font sources the Settings dialog shows (the sources are drawn in `font_sources.rs`).
//! Desktop only: the web build has no font store.

use std::sync::Arc;
use std::time::Duration;

use crate::i18n::fmt;
use crate::settings::FontSettings;
use crate::settings_dialog::setting_row;
use crate::settings_general::switch_row;
use crate::theme::Tokens;
use craft_font_manager::craft_font_catalog::{Watch, font_store_dir};
use craft_font_manager::store::{Installer, NoStore, PREVIEW_SERVICE_ENV, PreviewServiceSource, SuiteStore};
use craft_font_manager::{Catalog, Options};

/// How often the consent is read again from the font store's settings file, which every Craft
/// app shares.
const CONSENT_RECHECK_SECS: f64 = 3.0;

/// How often the catalog looks for fonts another Craft app installed or removed, so the page
/// shows them without input.
const CATALOG_WATCH: Duration = Duration::from_secs(2);

/// How long after launch the Fonts page starts warming up: the launcher's own first frames
/// come first.
const WARM_UP_AFTER_SECS: f64 = 2.0;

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
    font_store_dir(Catalog::global().env()).map(|dir| on_host(dir, in_flatpak(), |name| std::env::var_os(name)))
}

/// Whether this process runs inside the Flatpak sandbox: `/.flatpak-info`, as
/// `artcraft_launcher_native::process::in_sandbox` checks, never `$FLATPAK_ID`, which a Flatpak
/// IDE leaks into host processes. This crate can't call native outside its tests.
fn in_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// The folder the Flatpak manifest mounts from the host (`xdg-data/craft-fonts`).
const SHARED_STORE: &str = "craft-fonts";

/// `dir` as the host names it. Inside the Flatpak sandbox the shared store is the host's
/// `$XDG_DATA_HOME/craft-fonts`, mounted over the app's private data folder; on the host that
/// private path is the launcher's older store, so showing or opening it there would be wrong.
/// Only that mount is renamed: another folder (`CRAFT_FONT_STORE`) is the sandbox's own.
fn on_host(dir: std::path::PathBuf, sandboxed: bool, env: impl Fn(&str) -> Option<std::ffi::OsString>) -> std::path::PathBuf {
    if !sandboxed {
        return dir;
    }
    let absolute = |name: &str| env(name).map(std::path::PathBuf::from).filter(|path| path.is_absolute());
    let host = absolute("HOST_XDG_DATA_HOME").or_else(|| absolute("HOME").map(|home| home.join(".local/share")));
    match (absolute("XDG_DATA_HOME"), host) {
        (Some(sandbox), Some(host)) if dir == sandbox.join(SHARED_STORE) => host.join(SHARED_STORE),
        _ => dir,
    }
}

/// What [`adopt_families`] did with an older store's families.
#[derive(Debug, Default, PartialEq)]
pub struct Adopted {
    /// The families installed again into the user's store.
    pub installed: Vec<String>,
    /// The families, or `family (file)` for single files, the indexes no longer have, so they
    /// couldn't be installed.
    pub unavailable: Vec<String>,
    /// Something may work another time (downloads off, a download failed): try again later.
    pub retry: bool,
}

#[derive(serde::Deserialize)]
struct OlderManifest {
    #[serde(default)]
    families: Vec<craft_font_store::InstalledFamily>,
}

/// What the shared store needs from an older store's `settings.json`: the user's choice about
/// downloads and the sources they added. Every field is optional, as in the store's own file.
#[derive(serde::Deserialize, Default)]
struct OlderSettings {
    #[serde(default)]
    network: Option<craft_font_store::Network>,
    #[serde(default)]
    user_sources: Vec<OlderSource>,
}

#[derive(serde::Deserialize)]
struct OlderSource {
    url: String,
}

/// Installs into the user's font store the files an older store's `manifest.json` lists that the
/// store doesn't have. Before 0.21.1 the Flatpak launcher kept its own store, which the shared one
/// now covers; the files are downloaded and checked again, never copied, and the older store is
/// left as it is. `settings` is the older store's `settings.json`, when it has one.
pub fn adopt_families(manifest: &str, settings: Option<&str>) -> Result<Adopted, String> {
    let store = SuiteStore::for_user(Arc::clone(Catalog::global())).ok_or("there is no font store on this computer")?;
    // The store writes `settings.json` for other settings too, and `network` only once the user chose.
    let chosen = font_store_dir(Catalog::global().env())
        .and_then(|dir| std::fs::read_to_string(dir.join("settings.json")).ok())
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|saved| saved.get("network").is_some_and(|network| !network.is_null()));
    adopt_into(&with_launcher_defaults(store), manifest, settings, chosen)
}

/// `chosen`: the shared store holds the user's choice about downloads, which stands; without one
/// the older store's choice is carried over.
fn adopt_into(installer: &dyn Installer, manifest: &str, settings: Option<&str>, chosen: bool) -> Result<Adopted, String> {
    let older: OlderManifest = serde_json::from_str(manifest).map_err(|e| format!("the older font store's manifest: {e}"))?;
    // A settings file that can't be read counts as no settings, as a missing one does.
    let settings: OlderSettings = settings.and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
    let mut adopted = Adopted::default();
    // The settings first, so they carry over even when every font is already in the shared store.
    // The user turned downloads off in the older store and hasn't chosen in the shared one.
    if !chosen && settings.network == Some(craft_font_store::Network::Off) {
        installer.allow_downloads(false).map_err(|e| e.0)?;
    }
    // The sources the user added there, so their families can be found again.
    let known: Vec<String> = installer.user_sources().into_iter().map(|source| source.url).collect();
    let mut added = false;
    for source in settings.user_sources.iter().filter(|source| !known.contains(&source.url)) {
        match installer.add_user_source(&source.url) {
            Ok(()) => added = true,
            Err(e) => {
                log::warn!("couldn't add the older font store's source {}: {}", source.url, e.0);
                adopted.retry = true;
            }
        }
    }
    let have = installer.store_families();
    let present = |family: &str, file: &craft_font_store::InstalledFile| {
        have.iter().filter(|(name, _)| name.eq_ignore_ascii_case(family)).flat_map(|(_, folders)| folders).any(|dir| dir.join(&file.name).is_file())
    };
    // Each family with the files the store lacks: a family stopped part way is finished here.
    let wanted: Vec<_> = older
        .families
        .iter()
        .map(|family| (family, family.files.iter().filter(|file| !present(&family.family, file)).collect::<Vec<_>>()))
        .filter(|(_, missing)| !missing.is_empty())
        .collect();
    if wanted.is_empty() {
        return Ok(adopted);
    }
    if !installer.downloads_allowed() {
        adopted.retry = true;
        return Ok(adopted);
    }
    let mut index = if added { installer.fetch_indexes() } else { installer.indexes() }.map_err(|e| e.0)?;
    // A source with no cached index yet (one whose first download failed) is downloaded again.
    if !added && wanted.iter().any(|(old, _)| index.family_from(&old.source, &old.family).is_none()) {
        index = installer.fetch_indexes().map_err(|e| e.0)?;
    }
    for (old, missing) in wanted {
        let Some(family) = index.family_from(&old.source, &old.family) else {
            // While a source couldn't be downloaded its families may still be there: try again later.
            if index.problems().is_empty() {
                adopted.unavailable.push(old.family.clone());
            } else {
                adopted.retry = true;
            }
            continue;
        };
        let mut whole = true;
        for file in missing {
            // A file the index renamed or dropped is skipped: the family's other files still come back.
            if !family.files.iter().any(|indexed| indexed.path == file.path) {
                adopted.unavailable.push(format!("{} ({})", old.family, file.name));
                continue;
            }
            if let Err(e) = installer.install_file(&index, family, &file.path, &mut |_| {}) {
                log::warn!("couldn't install {} again from the older font store: {}", file.name, e.0);
                adopted.retry = true;
                whole = false;
            }
        }
        if whole {
            adopted.installed.push(old.family.clone());
            if let Err(e) = share(installer, &old.family, old.available_to_all) {
                log::warn!("couldn't make {} available to all apps: {}", old.family, e.0);
            }
        }
    }
    Ok(adopted)
}

/// After an install, what the Fonts page does too: records whether the family is in every app or
/// in Craft apps only and copies it out when it is in every app. A choice the shared store already
/// holds stands; else the older store's, else the store's default.
fn share(installer: &dyn Installer, family: &str, choice: Option<bool>) -> Result<(), craft_font_manager::store::StoreError> {
    if !installer.available_to_all_supported() {
        return Ok(());
    }
    let on = installer.available_to_all_choice(family, &[]).or(choice).unwrap_or_else(|| installer.shares(family, &[]));
    installer.set_available_to_all_choice(family, &[], on)?;
    if on && let craft_font_manager::store::MadeAvailable::Refused(conflicts) = installer.make_available(family, &[])? {
        // As on the Fonts page, fonts already on the system with the same names keep their place.
        log::warn!("{family} stays in Craft apps only: {} fonts on the system have the same names", conflicts.len());
    }
    Ok(())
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
    consent: Option<(bool, f64)>,
    preview: Option<PreviewField>,
    /// Repaints the page when the catalog changes while the window is idle.
    watch: Option<Watch>,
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
    /// The `limit` best matches for `query` as (family, category).
    pub fn search(&mut self, ctx: &egui::Context, query: &str, limit: usize) -> Vec<(String, String)> {
        self.grid.search(ctx, &self.catalog, &self.installer, query, limit)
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
            consent: None,
            preview: None,
            watch: None,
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
            consent: None,
            preview: None,
            watch: None,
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

    /// Saves the consent.
    pub(crate) fn set_downloads_allowed(&mut self, allowed: bool) -> Result<(), String> {
        self.consent = None;
        self.installer.allow_downloads(allowed).map_err(|e| e.to_string())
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

    /// The preview settings were saved: show what the store now holds.
    fn preview_settings_changed(&mut self, now: f64) {
        self.preview = Some(self.read_preview_field(now));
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
            Ok(()) => field.enabled = enabled,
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
                    folder: font_store_dir(self.catalog.env())
                        .map(|dir| on_host(dir, in_flatpak(), |name| std::env::var_os(name)).to_string_lossy().into_owned()),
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

    /// Reads the font indexes and scans the installed fonts in the background, so the Fonts page
    /// opens with both. `now` is the seconds since launch. Does nothing once the page has them.
    /// Before `WARM_UP_AFTER_SECS` it returns the delay until warm-up should start; once started,
    /// the background index read and catalog scan wake `ctx` directly when they finish.
    pub(crate) fn warm_up(&mut self, ctx: &egui::Context, now: f64) -> Option<f64> {
        if self.grid.warm() {
            return None;
        }
        if now < WARM_UP_AFTER_SECS {
            return Some(WARM_UP_AFTER_SECS - now);
        }
        self.grid.warm_up(ctx, &self.catalog, &self.installer);
        None
    }

    /// Stops the catalog watch while another page is drawn; the next [`FontsTab::toolbar`] restarts it.
    pub(crate) fn hidden(&mut self) {
        self.watch = None;
    }

    /// Drops context-bound watches, preview registrations, and clocks when moving to a new window.
    pub(crate) fn attach(&mut self) {
        self.watch = None;
        self.consent = None;
        self.summary = None;
        self.sources.detach_context();
        self.grid.detach_context();
    }

    #[cfg(test)]
    pub(crate) fn seed_context_state_for_test(&mut self, ctx: &egui::Context) {
        self.watch_catalog(ctx);
        self.consent = Some((true, 42.0));
        self.grid.seed_context_state_for_test();
    }

    /// The launcher installed a new font stack: preview faces register again.
    pub(crate) fn fonts_replaced(&mut self) {
        self.grid.fonts_replaced();
    }

    #[cfg(test)]
    pub(crate) fn has_preview_registrations_for_test(&self) -> bool {
        self.grid.has_registrations_for_test()
    }

    #[cfg(test)]
    pub(crate) fn has_context_state_for_test(&self) -> bool {
        self.watch.is_some() || self.consent.is_some() || self.summary.is_some() || self.grid.has_context_state_for_test()
    }

    #[cfg(test)]
    pub(crate) fn watching_catalog_for_test(&self) -> bool {
        self.watch.is_some()
    }

    /// The page's toolbar: the tabs, the count, the category, Filters and the view button.
    pub(crate) fn toolbar(&mut self, ui: &mut egui::Ui, settings: &mut FontSettings) {
        self.watch_catalog(ui.ctx());
        self.poll_sources(ui.ctx());
        if std::mem::take(&mut self.grid.consent_refused) {
            self.consent = None;
        }
        self.grid.downloads_allowed = self.downloads_allowed(ui.input(|i| i.time));
        self.grid.toolbar(ui, &self.catalog, &self.installer, settings);
    }

    /// The page under its toolbar: the preview bar, then the grid or the framed list, as the
    /// page's view button says.
    pub(crate) fn body(&mut self, ui: &mut egui::Ui, settings: &mut FontSettings) {
        self.grid.body(ui, &self.catalog, &self.installer, settings);
    }
}

impl crate::app::LauncherUi {
    /// The Fonts page, in the same shell as the Apps page: one scroll area, toolbar place and
    /// Back to top.
    pub(crate) fn fonts_shell(&mut self, ui: &mut egui::Ui, place: crate::app::PagePlace) {
        let toolbar: fn(&mut Self, &mut egui::Ui) = |this, ui| this.fonts_toolbar(ui);
        self.scrolling_page(ui, place, egui::ScrollArea::vertical(), "fonts-page", toolbar, |this, ui| this.fonts_body(ui));
    }

    pub(crate) fn fonts_toolbar(&mut self, ui: &mut egui::Ui) {
        self.fonts.toolbar(ui, &mut self.settings.fonts);
    }

    pub(crate) fn fonts_body(&mut self, ui: &mut egui::Ui) {
        self.fonts.body(ui, &mut self.settings.fonts);
    }
}

#[path = "font_sources.rs"]
mod sources;

#[cfg(test)]
mod tests {
    use super::*;
    use craft_font_manager::FontEnv;
    use craft_font_manager::index::{Family, Index, SourceProblem};
    use craft_font_manager::store::{Downloaded, PreviewStore, Progress, RemoveRequest, StoreError, UserSource};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn store_in(dir: &std::path::Path) -> Option<SuiteStore> {
        let env = FontEnv { font_store: Some(dir.to_path_buf()), ..FontEnv::default() };
        SuiteStore::for_user(Arc::new(Catalog::new(env))).map(with_launcher_defaults)
    }

    // Flatpak is Linux only, and its paths are Unix paths, which Windows doesn't take as absolute.
    #[cfg(target_os = "linux")]
    #[test]
    fn inside_flatpak_the_store_folder_is_named_as_the_host_sees_it() {
        let sandbox = std::path::PathBuf::from("/home/u/.var/app/id/data/craft-fonts");
        let env = |vars: &'static [(&'static str, &'static str)]| move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.into());
        const FLATPAK: &[(&str, &str)] = &[("XDG_DATA_HOME", "/home/u/.var/app/id/data"), ("HOME", "/home/u")];
        assert_eq!(on_host(sandbox.clone(), true, env(FLATPAK)), std::path::Path::new("/home/u/.local/share/craft-fonts"));
        const CUSTOM: &[(&str, &str)] = &[("XDG_DATA_HOME", "/home/u/.var/app/id/data"), ("HOST_XDG_DATA_HOME", "/data/u")];
        assert_eq!(on_host(sandbox.clone(), true, env(CUSTOM)), std::path::Path::new("/data/u/craft-fonts"));
        assert_eq!(on_host(sandbox.clone(), false, env(FLATPAK)), sandbox, "outside Flatpak");
        // A store folder of its own (`CRAFT_FONT_STORE`) isn't the mounted one, so it keeps its name.
        let own = std::path::PathBuf::from("/home/u/.var/app/id/data/custom-fonts");
        assert_eq!(on_host(own.clone(), true, env(FLATPAK)), own, "only the shared mount is renamed");
    }

    /// An older store's manifest entry for `family`, with the files at `files` of its index entry.
    fn older_entry(family: &craft_font_manager::index::Family, files: &[usize], shared: Option<bool>) -> serde_json::Value {
        let files: Vec<_> = files
            .iter()
            .map(|&i| serde_json::json!({"name": family.files[i].file_name(), "path": family.files[i].path, "size": 1, "sha256": "", "commit": ""}))
            .collect();
        let mut entry = serde_json::json!({"family": family.family, "source": family.source, "dir": family.dir(), "license": "OFL", "license_file": null, "files": files});
        if let Some(on) = shared {
            entry["available_to_all"] = serde_json::json!(on);
        }
        entry
    }

    /// A temporary store folder and a fake store over it, serving every file of `families`.
    fn fake_store(name: &str, families: &[&craft_font_manager::index::Family]) -> (std::path::PathBuf, craft_font_manager::store::FakeStore) {
        let dir = std::env::temp_dir().join(format!("launcher-fonts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let files = families.iter().flat_map(|f| &f.files).map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
        let fake = craft_font_manager::store::FakeStore::new(&dir, files);
        (dir, fake)
    }

    /// The older Flatpak store's families come back by installing their files again; families the
    /// store has are left alone, and nothing is downloaded while downloads are off.
    #[test]
    fn an_older_stores_missing_families_are_installed_again() {
        use craft_font_manager::store::Call;
        let Ok(index) = craft_font_manager::index::bundled() else { return };
        let (Some(wanted), Some(kept)) = (index.family("Abel"), index.families().iter().find(|f| f.family != "Abel")) else { return };
        let (dir, fake) = fake_store("adopt", &[wanted]);
        let kept_folder = dir.join(&kept.family);
        assert!(std::fs::create_dir_all(&kept_folder).is_ok() && std::fs::write(kept_folder.join(kept.files[0].file_name()), b"font").is_ok());
        let gone = serde_json::json!({"family": "No Such Family", "dir": "nosuch", "license": "OFL", "license_file": null,
            "files": [{"name": "gone.ttf", "path": "gone/gone.ttf", "size": 1, "sha256": "", "commit": ""}]});
        let manifest =
            serde_json::json!({"version": 1, "families": [older_entry(wanted, &[0], None), older_entry(kept, &[0], None), gone]}).to_string();

        let off = adopt_into(&fake, &manifest, None, true);
        assert!(off.as_ref().is_ok_and(|a| a.retry && a.installed.is_empty()), "{off:?}");
        assert!(fake.calls().is_empty(), "nothing is downloaded while downloads are off");

        assert!(fake.allow_downloads(true).is_ok());
        let on = adopt_into(&fake, &manifest, None, true);
        assert!(on.as_ref().is_ok_and(|a| !a.retry && a.installed == [wanted.family.clone()] && a.unavailable == ["No Such Family"]), "{on:?}");
        let installs: Vec<_> = fake.calls().into_iter().filter(|call| matches!(call, Call::InstallFile(..))).collect();
        assert_eq!(installs, [Call::InstallFile(wanted.family.clone(), wanted.files[0].path.clone())], "only the missing family's own file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A family stopped part way gets the files it lacks at the next start, and a file the index no
    /// longer has is skipped without holding back the family's other files.
    #[test]
    fn a_partly_restored_family_is_finished_and_a_dropped_file_is_skipped() {
        use craft_font_manager::store::Call;
        let Ok(index) = craft_font_manager::index::bundled() else { return };
        let Some(family) = index.families().iter().find(|f| f.files.len() >= 2) else { return };
        let (dir, fake) = fake_store("partial", &[family]);
        assert!(fake.allow_downloads(true).is_ok());
        let folder = dir.join(&family.family);
        assert!(std::fs::create_dir_all(&folder).is_ok() && std::fs::write(folder.join(family.files[0].file_name()), b"font").is_ok());
        let mut entry = older_entry(family, &[0, 1], None);
        let dropped = serde_json::json!({"name": "Dropped.ttf", "path": "dropped/Dropped.ttf", "size": 1, "sha256": "", "commit": ""});
        if let Some(files) = entry["files"].as_array_mut() {
            files.insert(0, dropped);
        }
        let manifest = serde_json::json!({"version": 1, "families": [entry]}).to_string();

        let adopted = adopt_into(&fake, &manifest, None, true);
        let skipped = format!("{} (Dropped.ttf)", family.family);
        assert!(
            adopted.as_ref().is_ok_and(|a| !a.retry && a.installed == [family.family.clone()] && a.unavailable == [skipped.clone()]),
            "{adopted:?}"
        );
        let installs: Vec<_> = fake.calls().into_iter().filter(|call| matches!(call, Call::InstallFile(..))).collect();
        assert_eq!(installs, [Call::InstallFile(family.family.clone(), family.files[1].path.clone())], "only the file the store lacks");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The older store's settings carry over: its "off" holds where the shared store has no choice
    /// of its own, and the sources the user added there come back.
    #[test]
    fn the_older_stores_download_choice_and_sources_carry_over() {
        let Ok(index) = craft_font_manager::index::bundled() else { return };
        let Some(abel) = index.family("Abel") else { return };
        let (dir, fake) = fake_store("settings", &[abel]);
        assert!(fake.allow_downloads(true).is_ok());
        let manifest = serde_json::json!({"version": 1, "families": [older_entry(abel, &[0], None)]}).to_string();
        let url = "https://example.org/fonts/index.json";
        let settings = serde_json::json!({"network": "off", "user_sources": [{"url": url}]}).to_string();

        // With no fonts to bring back, the settings still carry over.
        let none = adopt_into(&fake, "{}", Some(&settings), false);
        assert!(none.as_ref().is_ok_and(|a| !a.retry && a.installed.is_empty()), "{none:?}");
        assert!(!fake.downloads_allowed(), "the older store's off holds without any fonts");
        assert!(fake.user_sources().iter().any(|source| source.url == url), "the user's own source is back without any fonts");
        assert!(fake.allow_downloads(true).is_ok());

        let off = adopt_into(&fake, &manifest, Some(&settings), false);
        assert!(off.as_ref().is_ok_and(|a| a.retry && a.installed.is_empty()), "{off:?}");
        assert!(!fake.downloads_allowed() && fake.calls().is_empty(), "the older store's off holds, and nothing is downloaded");

        // A choice made in the shared store stands over the older one.
        assert!(fake.allow_downloads(true).is_ok());
        let on = adopt_into(&fake, &manifest, Some(&settings), true);
        assert!(on.as_ref().is_ok_and(|a| !a.retry && a.installed == [abel.family.clone()]), "{on:?}");
        assert!(fake.user_sources().iter().any(|source| source.url == url), "the user's own source is back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each family's choice of every app or Craft apps only comes back with it, as the Fonts page
    /// records it after an install, and a choice the shared store already holds stands.
    #[test]
    fn each_familys_available_to_all_choice_carries_over() {
        use craft_font_manager::store::Call;
        let Ok(index) = craft_font_manager::index::bundled() else { return };
        let (Some(shared), Some(kept)) = (index.family("Abel"), index.families().iter().find(|f| f.family != "Abel")) else { return };
        let (dir, fake) = fake_store("available", &[shared, kept]);
        assert!(fake.allow_downloads(true).is_ok());
        let families = [older_entry(shared, &[0], Some(true)), older_entry(kept, &[0], Some(false))];
        let manifest = serde_json::json!({"version": 1, "families": families}).to_string();
        // The second family is in every app in the shared store already, though the older says not.
        assert!(fake.set_available_to_all_choice(&kept.family, &[], true).is_ok());

        let adopted = adopt_into(&fake, &manifest, None, true);
        assert!(adopted.as_ref().is_ok_and(|a| a.installed.len() == 2), "{adopted:?}");
        assert_eq!(fake.available_to_all_choice(&shared.family, &[]), Some(true));
        assert_eq!(fake.available_to_all_choice(&kept.family, &[]), Some(true), "the shared store's own choice stands");
        let made: Vec<_> = fake.calls().into_iter().filter(|call| matches!(call, Call::MakeAvailable(_))).collect();
        assert_eq!(made.len(), 2, "both families are in every app, so both are copied out: {made:?}");
        let _ = std::fs::remove_dir_all(&dir);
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

    /// The warm-up runs while another page is shown, in a window that may be idle. Its index-read
    /// and catalog-scan threads wake the window directly via `ctx.request_repaint()` when they
    /// finish, so the warm-up does not schedule a 10 Hz polling timer while waiting.
    #[test]
    fn the_warm_up_wakes_the_window_without_polling_until_the_page_has_its_fonts() {
        let root = std::env::temp_dir().join(format!("launcher-fonts-warm-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(std::fs::create_dir_all(&root).is_ok());
        let env = FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..FontEnv::default() };
        let mut tab = FontsTab {
            grid: Default::default(),
            catalog: Arc::new(Catalog::new(env)),
            installer: Arc::new(NoStore),
            consent: None,
            preview: None,
            watch: None,
            sources: Default::default(),
            craft_only: None,
            summary: None,
        };
        let ctx = egui::Context::default();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |info| {
            let _ = wake_tx.send(info.delay);
        });
        assert!(tab.warm_up(&ctx, 0.0).is_some_and(|wait| wait > 0.0), "before it is due, the warm-up says when to call again");
        assert!(!tab.grid.loading(), "the warm-up started before it was due");

        // Run a real frame at WARM_UP_AFTER_SECS: warm_up returns None (no polling timer), and
        // background workers wake `ctx` so driving frames only on wakeups reaches `warm()`.
        let run = |tab: &mut FontsTab| {
            let mut wait = None;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                wait = tab.warm_up(ui.ctx(), WARM_UP_AFTER_SECS);
            });
            output.textures_delta.clear();
            let delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(Duration::MAX, |v| v.repaint_delay);
            (wait, delay)
        };
        let (wait, mut next_frame) = run(&mut tab);
        assert_eq!(wait, None, "warm-up relies on worker wakeups instead of returning a polling delay");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !tab.grid.warm() {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!left.is_zero(), "the warm-up never woke the window to finish");
            if !next_frame.is_zero() {
                let delay = wake_rx.recv_timeout(left).expect("a warm-up worker must wake the window");
                assert_eq!(delay, Duration::ZERO, "worker completion should request an immediate repaint");
            }
            let (wait, delay) = run(&mut tab);
            next_frame = delay;
            assert_eq!(wait, None);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A store with two sources the person added and no saved copy of either. While `failing`, a
    /// download reports why each failed, and reading the indexes again does not, as in the store.
    struct AddedSources {
        added: Mutex<Vec<UserSource>>,
        allowed: AtomicBool,
        failing: AtomicBool,
        saved: AtomicBool,
    }

    impl AddedSources {
        fn with_problem(&self, error: &str) -> Index {
            let problem = |source: UserSource| SourceProblem { name: source.url.clone(), source: source.url, error: error.into() };
            Index::default().with_problems(self.user_sources().into_iter().map(problem))
        }
    }

    impl PreviewStore for AddedSources {}

    impl Installer for AddedSources {
        fn downloads_allowed(&self) -> bool {
            self.allowed.load(Ordering::SeqCst)
        }
        fn allow_downloads(&self, allowed: bool) -> Result<(), StoreError> {
            self.allowed.store(allowed, Ordering::SeqCst);
            Ok(())
        }
        fn install(&self, _: &Index, _: &Family, _: &mut dyn FnMut(Progress)) -> Result<(), StoreError> {
            Err(StoreError::new("not in this test"))
        }
        fn install_file(&self, _: &Index, _: &Family, _: &str, _: &mut dyn FnMut(Progress)) -> Result<(), StoreError> {
            Err(StoreError::new("not in this test"))
        }
        fn remove(&self, _: &RemoveRequest) -> Result<(), StoreError> {
            Err(StoreError::new("not in this test"))
        }
        fn download(&self, _: &Index, _: &Family, _: &mut dyn FnMut(Progress)) -> Result<Vec<Downloaded>, StoreError> {
            Err(StoreError::new("not in this test"))
        }
        fn indexes(&self) -> Result<Index, StoreError> {
            Ok(if self.saved.load(Ordering::SeqCst) { Index::default() } else { self.with_problem("not downloaded yet") })
        }
        fn fetch_indexes(&self) -> Result<Index, StoreError> {
            if self.failing.load(Ordering::SeqCst) {
                return Ok(self.with_problem("HTTP 404"));
            }
            self.saved.store(true, Ordering::SeqCst);
            Ok(Index::default())
        }
        fn user_sources(&self) -> Vec<UserSource> {
            self.added.lock().unwrap().clone()
        }
        fn add_user_source(&self, url: &str) -> Result<(), StoreError> {
            let mut added = self.added.lock().unwrap();
            if !added.iter().any(|source| source.url == url) {
                added.push(UserSource { url: url.into(), added_at: 0, last_sha256: None });
            }
            Ok(())
        }
        fn remove_user_source(&self, url: &str) -> Result<(), StoreError> {
            self.added.lock().unwrap().retain(|source| source.url != url);
            Ok(())
        }
    }

    #[test]
    fn a_source_that_failed_to_download_says_why_until_it_downloads() {
        let store = Arc::new(AddedSources {
            added: Mutex::default(),
            allowed: AtomicBool::new(true),
            failing: AtomicBool::new(true),
            saved: AtomicBool::new(false),
        });
        for url in ["https://a.example/index.json", "https://b.example/index.json"] {
            store.add_user_source(url).unwrap();
        }
        let tab = FontsTab::with_options(Options::new(Arc::new(Catalog::new(FontEnv::default())), store.clone(), Ok(Index::default())));
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::theme::install_fonts(ctx, None);
            })
            .with_size(egui::vec2(900.0, 900.0))
            .build_ui_state(|ui, tab: &mut FontsTab| tab.sources_ui(ui), tab);
        // The download and the reading of the saved list after it both run on threads.
        let settle = |h: &mut Harness<'_, FontsTab>| {
            h.run_steps(2);
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            while h.state().fetching_sources() {
                assert!(std::time::Instant::now() < deadline, "the sources never finished loading");
                std::thread::yield_now();
                h.step();
            }
            h.run_steps(2);
        };
        let update = |h: &mut Harness<'_, FontsTab>| {
            h.get_by_label("Update sources").click();
            settle(h);
        };
        // Announced, since the keyboard is on the button.
        let reasons = |h: &Harness<'_, FontsTab>| {
            h.query_all_by_label("HTTP 404").filter(|n| n.accesskit_node().live() == egui::accesskit::Live::Polite).count()
        };
        settle(&mut h);
        assert_eq!(h.query_all_by_label("not downloaded yet").count(), 2, "nothing was downloaded yet");

        update(&mut h);
        assert_eq!(reasons(&h), 2, "a failed download does not say why");
        assert!(h.query_by_label("not downloaded yet").is_none(), "the reason is shown beside the store's own, vaguer one");

        // The list is read from the store again, which does not know the reason.
        h.get_by_label("Remove https://b.example/index.json").click();
        settle(&mut h);
        assert_eq!(reasons(&h), 1, "removing one source changed what the other says");

        // Added again while downloads are off, it waits for its first download like a new one. The
        // other is still in the list, so adding it changes nothing.
        h.state_mut().set_downloads_allowed(false).unwrap();
        for (url, waiting) in [("https://a.example/index.json", 0), ("https://b.example/index.json", 1)] {
            h.get_by_label("Index address").focus();
            h.step();
            h.get_by_label("Index address").type_text(url);
            h.run_steps(2);
            h.get_by_label("Add").click();
            settle(&mut h);
            assert_eq!((reasons(&h), h.query_all_by_label("not downloaded yet").count()), (1, waiting), "after adding {url}");
        }
        h.state_mut().set_downloads_allowed(true).unwrap();
        h.run_steps(2);

        store.failing.store(false, Ordering::SeqCst);
        update(&mut h);
        assert_eq!(reasons(&h), 0, "the reason stayed after the source downloaded");
    }

    struct CountingInstaller {
        inner: craft_font_manager::store::FakeStore,
        ui_thread: std::thread::ThreadId,
        index_calls: std::sync::atomic::AtomicUsize,
        ui_thread_index_calls: std::sync::atomic::AtomicUsize,
        user_source_calls: std::sync::atomic::AtomicUsize,
    }

    impl CountingInstaller {
        fn new(dir: &std::path::Path) -> Self {
            Self {
                inner: craft_font_manager::store::FakeStore::new(dir, std::collections::HashMap::new()),
                ui_thread: std::thread::current().id(),
                index_calls: std::sync::atomic::AtomicUsize::new(0),
                ui_thread_index_calls: std::sync::atomic::AtomicUsize::new(0),
                user_source_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl craft_font_store::PreviewStore for CountingInstaller {}

    impl Installer for CountingInstaller {
        fn downloads_allowed(&self) -> bool {
            self.inner.downloads_allowed()
        }
        fn allow_downloads(&self, allowed: bool) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.allow_downloads(allowed)
        }
        fn install(
            &self,
            index: &craft_font_manager::index::Index,
            family: &craft_font_manager::index::Family,
            progress: &mut dyn FnMut(craft_font_manager::store::Progress),
        ) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.install(index, family, progress)
        }
        fn install_file(
            &self,
            index: &craft_font_manager::index::Index,
            family: &craft_font_manager::index::Family,
            path: &str,
            progress: &mut dyn FnMut(craft_font_manager::store::Progress),
        ) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.install_file(index, family, path, progress)
        }
        fn remove(&self, request: &craft_font_manager::store::RemoveRequest) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.remove(request)
        }
        fn download(
            &self,
            index: &craft_font_manager::index::Index,
            family: &craft_font_manager::index::Family,
            progress: &mut dyn FnMut(craft_font_manager::store::Progress),
        ) -> Result<Vec<craft_font_manager::store::Downloaded>, craft_font_manager::store::StoreError> {
            self.inner.download(index, family, progress)
        }
        fn indexes(&self) -> Result<craft_font_manager::index::Index, craft_font_manager::store::StoreError> {
            self.index_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if std::thread::current().id() == self.ui_thread {
                self.ui_thread_index_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            self.inner.indexes()
        }
        fn fetch_indexes(&self) -> Result<craft_font_manager::index::Index, craft_font_manager::store::StoreError> {
            self.inner.fetch_indexes()
        }
        fn user_sources(&self) -> Vec<craft_font_manager::store::UserSource> {
            self.user_source_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner.user_sources()
        }
        fn add_user_source(&self, url: &str) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.add_user_source(url)
        }
        fn remove_user_source(&self, url: &str) -> Result<(), craft_font_manager::store::StoreError> {
            self.inner.remove_user_source(url)
        }
    }

    #[test]
    fn sources_ui_loads_off_thread_and_caches_user_sources_across_frames_and_edits() {
        use egui_kittest::kittest::Queryable as _;
        use std::sync::atomic::Ordering;

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let dir = std::env::temp_dir().join(format!("launcher-fonts-sources-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: dir.clone(), ..FontEnv::default() };
        let counting = Arc::new(CountingInstaller::new(&dir));
        let installer: Arc<dyn Installer> = counting.clone();
        let tab = FontsTab {
            grid: Default::default(),
            catalog: Arc::new(Catalog::new(env).with_font_service(false)),
            installer,
            consent: None,
            preview: None,
            watch: None,
            sources: Default::default(),
            craft_only: None,
            summary: None,
        };

        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::theme::install_fonts(ctx, None);
                egui_extras::install_image_loaders(ctx);
                crate::theme::apply(ctx, crate::theme::ThemeChoice::Light);
            })
            .with_size(egui::vec2(900.0, 1200.0))
            .build_ui_state(
                |ui, tab: &mut FontsTab| {
                    egui::ScrollArea::vertical().show(ui, |ui| tab.sources_ui(ui));
                },
                tab,
            );
        harness.step();
        assert_eq!(counting.ui_thread_index_calls.load(Ordering::Relaxed), 0, "sources_ui must not call installer.indexes() on the UI thread");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !harness.state().has_loaded_sources_for_test() {
            assert!(std::time::Instant::now() < deadline, "background source load never finished");
            std::thread::yield_now();
            harness.step();
        }

        let indexes_after_load = counting.index_calls.load(Ordering::Relaxed);
        let users_after_load = counting.user_source_calls.load(Ordering::Relaxed);
        assert!(indexes_after_load >= 1 && users_after_load >= 1);
        for _ in 0..8 {
            harness.step();
        }
        assert_eq!(counting.index_calls.load(Ordering::Relaxed), indexes_after_load, "steady frames must not reread indexes");
        assert_eq!(counting.user_source_calls.load(Ordering::Relaxed), users_after_load, "steady frames must not reread user_sources");

        // Adding a source refreshes the cached user sources and reloads indexes off the UI thread.
        let url = "https://example.org/fonts/index.json";
        harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Index address").focus();
        harness.run_steps(2);
        harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Index address").type_text(url);
        harness.run_steps(2);
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Add").click();
        harness.run_steps(2);
        assert_eq!(harness.state().cached_user_source_urls_for_test(), vec![url.to_owned()]);
        while !harness.state().has_loaded_sources_for_test() {
            assert!(std::time::Instant::now() < deadline, "background reload after add never finished");
            std::thread::yield_now();
            harness.step();
        }
        assert_eq!(counting.ui_thread_index_calls.load(Ordering::Relaxed), 0, "reload after add must stay off the UI thread");
        let users_after_add = counting.user_source_calls.load(Ordering::Relaxed);
        for _ in 0..5 {
            harness.step();
        }
        assert_eq!(counting.user_source_calls.load(Ordering::Relaxed), users_after_add, "frames after add must keep user_sources cached");

        // Removing the source clears it from the cache and reloads indexes off the UI thread.
        harness.get_by_role_and_label(egui::accesskit::Role::Button, &format!("Remove {url}")).click();
        harness.run_steps(2);
        assert!(harness.state().cached_user_source_urls_for_test().is_empty());
        while !harness.state().has_loaded_sources_for_test() {
            assert!(std::time::Instant::now() < deadline, "background reload after remove never finished");
            std::thread::yield_now();
            harness.step();
        }
        assert_eq!(counting.ui_thread_index_calls.load(Ordering::Relaxed), 0, "reload after remove must stay off the UI thread");
        let users_after_remove = counting.user_source_calls.load(Ordering::Relaxed);
        for _ in 0..5 {
            harness.step();
        }
        assert_eq!(counting.user_source_calls.load(Ordering::Relaxed), users_after_remove, "frames after remove must keep user_sources cached");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
