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
    font_store_dir(Catalog::global().env()).map(|dir| on_host(dir, |name| std::env::var_os(name)))
}

/// `dir` as the host names it. Inside the Flatpak sandbox the shared store is the host's
/// `$XDG_DATA_HOME/craft-fonts`, mounted over the app's private data folder; on the host that
/// private path is the launcher's older store, so showing or opening it there would be wrong.
fn on_host(dir: std::path::PathBuf, env: impl Fn(&str) -> Option<std::ffi::OsString>) -> std::path::PathBuf {
    if env("FLATPAK_ID").is_none() {
        return dir;
    }
    let absolute = |name: &str| env(name).map(std::path::PathBuf::from).filter(|path| path.is_absolute());
    let host = absolute("HOST_XDG_DATA_HOME").or_else(|| absolute("HOME").map(|home| home.join(".local/share")));
    match (absolute("XDG_DATA_HOME"), host) {
        (Some(sandbox), Some(host)) => dir.strip_prefix(&sandbox).map(|rest| host.join(rest)).unwrap_or(dir),
        _ => dir,
    }
}

/// What [`adopt_families`] did with an older store's families.
#[derive(Debug, Default, PartialEq)]
pub struct Adopted {
    /// The families installed again into the user's store.
    pub installed: Vec<String>,
    /// The families the indexes no longer have, so they couldn't be installed.
    pub unavailable: Vec<String>,
    /// Something may work another time (downloads off, a download failed): try again later.
    pub retry: bool,
}

#[derive(serde::Deserialize)]
struct OlderManifest {
    families: Vec<craft_font_store::InstalledFamily>,
}

/// Installs into the user's font store the files an older store's `manifest.json` lists, for each
/// family the store doesn't have. Before 0.21.1 the Flatpak launcher kept its own store, which
/// the shared one now covers; the files are downloaded and checked again, never copied, and the
/// older store is left as it is.
pub fn adopt_families(manifest: &str) -> Result<Adopted, String> {
    let store = SuiteStore::for_user(Arc::clone(Catalog::global())).ok_or("there is no font store on this computer")?;
    adopt_into(&with_launcher_defaults(store), manifest)
}

fn adopt_into(installer: &dyn Installer, manifest: &str) -> Result<Adopted, String> {
    let older: OlderManifest = serde_json::from_str(manifest).map_err(|e| format!("the older font store's manifest: {e}"))?;
    let mut adopted = Adopted::default();
    let have: Vec<String> = installer.store_families().into_iter().map(|(family, _)| family.to_lowercase()).collect();
    let wanted: Vec<_> = older.families.iter().filter(|f| !have.contains(&f.family.to_lowercase())).collect();
    if wanted.is_empty() {
        return Ok(adopted);
    }
    if !installer.downloads_allowed() {
        adopted.retry = true;
        return Ok(adopted);
    }
    let index = installer.indexes().map_err(|e| e.0)?;
    for old in wanted {
        let Some(family) = index.family_from(&old.source, &old.family) else {
            adopted.unavailable.push(old.family.clone());
            continue;
        };
        match old.files.iter().try_for_each(|file| installer.install_file(&index, family, &file.path, &mut |_| {})) {
            Ok(()) => adopted.installed.push(old.family.clone()),
            Err(e) => {
                log::warn!("couldn't install {} again from the older font store: {}", old.family, e.0);
                adopted.retry = true;
            }
        }
    }
    Ok(adopted)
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
    pub fn search(&mut self, query: &str, limit: usize) -> Vec<(String, String)> {
        self.grid.search(&self.catalog, &self.installer, query, limit)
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
                    folder: font_store_dir(self.catalog.env()).map(|dir| on_host(dir, |name| std::env::var_os(name)).to_string_lossy().into_owned()),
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
    /// Until the page has them it returns the seconds to the next call that has work to do, for
    /// the caller to ask for a frame then: an idle window draws none by itself, and neither
    /// background thread can wake it.
    pub(crate) fn warm_up(&mut self, now: f64) -> Option<f64> {
        if self.grid.warm() {
            return None;
        }
        if now < WARM_UP_AFTER_SECS {
            return Some(WARM_UP_AFTER_SECS - now);
        }
        self.grid.warm_up(&self.catalog, &self.installer);
        (!self.grid.warm()).then(|| crate::font_grid::SCAN_POLL.as_secs_f64())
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

    /// The page's toolbar: the tabs, the count, the category, Filters and the view button.
    pub(crate) fn toolbar(&mut self, ui: &mut egui::Ui, settings: &mut FontSettings) {
        self.watch_catalog(ui.ctx());
        self.poll_sources();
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
        const FLATPAK: &[(&str, &str)] = &[("FLATPAK_ID", "id"), ("XDG_DATA_HOME", "/home/u/.var/app/id/data"), ("HOME", "/home/u")];
        assert_eq!(on_host(sandbox.clone(), env(FLATPAK)), std::path::Path::new("/home/u/.local/share/craft-fonts"));
        const CUSTOM: &[(&str, &str)] = &[("FLATPAK_ID", "id"), ("XDG_DATA_HOME", "/home/u/.var/app/id/data"), ("HOST_XDG_DATA_HOME", "/data/u")];
        assert_eq!(on_host(sandbox.clone(), env(CUSTOM)), std::path::Path::new("/data/u/craft-fonts"));
        assert_eq!(on_host(sandbox.clone(), env(&[("XDG_DATA_HOME", "/home/u/.var/app/id/data"), ("HOME", "/home/u")])), sandbox, "outside Flatpak");
    }

    /// The older Flatpak store's families come back by installing their files again; families the
    /// store has are left alone, and nothing is downloaded while downloads are off.
    #[test]
    fn an_older_stores_missing_families_are_installed_again() {
        use craft_font_manager::store::{Call, FakeStore};
        let dir = std::env::temp_dir().join(format!("launcher-fonts-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let Ok(index) = craft_font_manager::index::bundled() else { return };
        let (Some(wanted), Some(kept)) = (index.family("Abel"), index.families().iter().find(|f| f.family != "Abel")) else { return };
        assert!(std::fs::create_dir_all(dir.join(&kept.family)).is_ok(), "the store already has this family");
        let entry = |f: &craft_font_manager::index::Family| {
            serde_json::json!({"family": f.family, "source": f.source, "dir": f.dir(), "license": "OFL", "license_file": null,
                "files": [{"name": f.files[0].file_name(), "path": f.files[0].path, "size": 1, "sha256": "", "commit": ""}]})
        };
        let gone = serde_json::json!({"family": "No Such Family", "dir": "nosuch", "license": "OFL", "license_file": null, "files": []});
        let manifest = serde_json::json!({"version": 1, "families": [entry(wanted), entry(kept), gone]}).to_string();
        let files = wanted.files.iter().map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
        let fake = FakeStore::new(&dir, files);

        let off = adopt_into(&fake, &manifest);
        assert!(off.as_ref().is_ok_and(|a| a.retry && a.installed.is_empty()), "{off:?}");
        assert!(fake.calls().is_empty(), "nothing is downloaded while downloads are off");

        assert!(fake.allow_downloads(true).is_ok());
        let on = adopt_into(&fake, &manifest);
        assert!(on.as_ref().is_ok_and(|a| !a.retry && a.installed == [wanted.family.clone()] && a.unavailable == ["No Such Family"]), "{on:?}");
        assert_eq!(fake.calls(), [Call::InstallFile(wanted.family.clone(), wanted.files[0].path.clone())], "only the missing family's own file");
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

    /// The warm-up runs while another page is shown, in a window that may be idle. Neither of its
    /// threads can wake the window, so the warm-up asks for another frame for as long as the page
    /// has not taken their results in. Without that the results wait for the user's next input.
    #[test]
    fn the_warm_up_asks_for_another_frame_until_the_page_has_its_fonts() {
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
        assert!(tab.warm_up(0.0).is_some_and(|wait| wait > 0.0), "before it is due, the warm-up says when to call again");
        assert!(!tab.grid.loading(), "the warm-up started before it was due");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let wait = tab.warm_up(WARM_UP_AFTER_SECS);
            let warm = tab.grid.warm();
            assert_eq!(wait.is_some(), !warm, "the warm-up asks for another frame exactly while the page lacks its fonts");
            if warm {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the warm-up never ended");
            std::thread::yield_now();
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
