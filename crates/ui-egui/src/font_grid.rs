//! The desktop font library, as a grid of specimen cards (`cards`) or the framed list (`list`). Both views
//! share the filters, the preview settings and the verified font store.
use crate::controls::Controls as _;
use craft_font_store::preview::{Codepoints, Instance, MAX_CODEPOINTS, PreviewError, PreviewKey, Previews, Subset};
use std::collections::{BTreeSet, HashMap, HashSet};

use preview_fonts::PreviewFonts;
use std::sync::{Arc, mpsc};

use craft_font_manager::Catalog;
use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;
use egui::{FontFamily, Ui};
use serde::Deserialize;

use crate::settings::FontSettings;

mod cards;
mod controls;
mod list;
mod load;
mod preview_fonts;
mod scroll;
mod specimen;
use controls::font_preview_bar;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFamily {
    pub family: String,
    #[serde(skip)]
    source_id: String,
    pub category: String,
    pub styles_count: usize,
    pub variable: bool,
    pub source: String,
    #[serde(default)]
    script: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub favourite: bool,
}

/// Records the family's "available to all apps" choice and copies it into the OS user font
/// folder when that is the choice, as an install from the Fonts panel does.
/// `files` is the family's folder in the store, which tells it from a family of the same name
/// installed from another source.
/// Returns `false` when the copy was refused, which leaves the family installed for the Craft apps only.
fn share(installer: &dyn Installer, family: &str, files: &[std::path::PathBuf]) -> Result<bool, String> {
    if !installer.available_to_all_supported() {
        return Ok(true);
    }
    let share = installer.shares(family, files);
    installer.set_available_to_all_choice(family, files, share).map_err(|e| e.to_string())?;
    if share && let craft_font_manager::store::MadeAvailable::Refused(_) = installer.make_available(family, files).map_err(|e| e.to_string())? {
        return Ok(false);
    }
    Ok(true)
}

/// How an install from the grid ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installed {
    /// Installed, and shared as the family's "available to all apps" choice asks.
    Done,
    /// Installed for the Craft apps only: the copy into the OS user font folder was refused.
    CopyRefused,
    /// The store no longer lists the family's folder after the install, so nothing was shared.
    Gone,
}

/// The folders among the store's installed `families` that hold the index family whose folder
/// in the store is `dir`. A folder of another source can end in the same path (`<source>/abel`
/// beside google/fonts' `abel`); the store root is the shallowest folder holding `dir`, so only
/// the matches at that depth are kept.
fn store_folder(families: Vec<(String, Vec<std::path::PathBuf>)>, dir: &str) -> Vec<std::path::PathBuf> {
    let matches: Vec<_> = families.into_iter().flat_map(|(_, folders)| folders).filter(|folder| folder.ends_with(dir)).collect();
    let depth = matches.iter().map(|folder| folder.components().count()).min();
    matches.into_iter().filter(|folder| Some(folder.components().count()) == depth).collect()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    All,
    Installed,
    Favourites,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FontOrder {
    #[default]
    Catalog,
    Name,
    Styles,
}

/// Derived per-family metadata recomputed only when `families` or `index` changes.
#[derive(Default)]
struct FamilyFacets {
    installed_count: usize,
    categories: Vec<String>,
    scripts: Vec<(String, String)>,
    languages: Vec<(String, String)>,
    sources: Vec<(String, String)>,
    /// Lowercased family names parallel to `FontGrid::families` for allocation-free filter and sort.
    family_lower: Vec<String>,
}

/// Inputs that produced the cached `FontGrid::shown` slice.
struct ShownKey {
    section: Section,
    sort: FontOrder,
    variable_only: bool,
    category: String,
    source: String,
    script: String,
    language: String,
    query: String,
    /// Captured only when `section == Section::Favourites`, the only section that reads favourites.
    favourites: Option<BTreeSet<String>>,
}

impl ShownKey {
    fn matches(&self, grid: &FontGrid, settings: &FontSettings) -> bool {
        self.section == grid.section
            && self.sort == grid.sort
            && self.variable_only == grid.variable_only
            && self.category == grid.category
            && self.source == grid.source
            && self.script == grid.script
            && self.language == grid.language
            && self.query == grid.query
            && (self.section != Section::Favourites || self.favourites.as_ref() == Some(&settings.favourites))
    }

    fn capture(grid: &FontGrid, settings: &FontSettings) -> Self {
        Self {
            section: grid.section,
            sort: grid.sort,
            variable_only: grid.variable_only,
            category: grid.category.clone(),
            source: grid.source.clone(),
            script: grid.script.clone(),
            language: grid.language.clone(),
            query: grid.query.clone(),
            favourites: (grid.section == Section::Favourites).then(|| settings.favourites.clone()),
        }
    }
}

#[derive(Default)]
pub(crate) struct FontGrid {
    families: Vec<LibraryFamily>,
    facets: FamilyFacets,
    index: Option<Arc<Index>>,
    initialized: bool,
    fixture: bool,
    pub(crate) specimens: HashMap<String, &'static [u8]>,
    category: String,
    installed_generation: Option<u64>,
    preview_fonts: PreviewFonts,
    /// Preview fonts to remove from the context once no new font set was installed this pass, each
    /// with the font that takes its place on its card, if it made room for that one.
    to_drop: Vec<(String, Option<String>)>,
    previews: Option<Previews>,
    pending_previews: HashMap<PreviewKey, String>,
    /// The sample the cards show.
    sample: Option<Sample>,
    /// The keys the cards drawn since the last [`Self::cancel_unwanted`] still lack.
    wanted: HashSet<String>,
    /// When each preview last failed to load, by key, and for how long it is then left alone.
    /// Forgotten when `preview_service` changes.
    failed: HashMap<String, (f64, f64)>,
    /// The key each family was last drawn in. It stays on screen until the wanted one is there.
    last_drawn: HashMap<String, String>,
    /// Installed families with no file small enough to draw whole: they are drawn in a preview.
    no_full_face: BTreeSet<String>,
    installed_loader: Option<load::InstalledLoader>,
    pending_installed: BTreeSet<String>,
    preview_available: bool,
    /// The service the store named at the last look (`check_preview_after`).
    preview_service: Option<String>,
    check_preview_after: f64,
    /// The indexes being read on their thread ([`load`]); `None` once they are taken in.
    index_job: Option<load::IndexJob>,
    /// The window context to wake when the index read or initial installed-font scan finishes.
    wake: Arc<std::sync::Mutex<Option<egui::Context>>>,
    /// Whether `Catalog::notify_when_ready` has already been registered for the initial scan.
    scan_wake_registered: bool,
    /// Whether a `Catalog::notify_scan_failure` retry wakeup is currently armed.
    scan_retry_armed: Arc<std::sync::atomic::AtomicBool>,
    /// The download consent as the Fonts tab last read it (it rereads every few seconds). The
    /// Install buttons ask this, not the store, whose answer is a file read; a click asks the store.
    pub(crate) downloads_allowed: bool,
    /// A click found the store refusing downloads while `downloads_allowed` still said yes
    /// (another Craft app turned them off since the last read). The Fonts tab takes this and
    /// reads the consent again at once, so the buttons and the note follow on the next frame.
    pub(crate) consent_refused: bool,
    section: Section,
    pub query: String,
    script: String,
    language: String,
    source: String,
    sort: FontOrder,
    variable_only: bool,
    /// The framed List view instead of the card grid.
    pub list: bool,
    /// The family being installed, and the install's result.
    job: Option<(String, mpsc::Receiver<Result<Installed, String>>)>,
    message: Option<String>,
    /// The inputs that produced [`Self::shown`]; `None` until first computed or after families change.
    shown_key: Option<ShownKey>,
    /// The families that pass the filters, in the chosen order, as indexes into `families`. Cached
    /// until `families`, `index` or a filter/sort input changes, and shared cheaply with the body.
    shown: Arc<[usize]>,
}

/// Backoff before retrying a failed initial catalog scan (paced via `motion::tick`).
const SCAN_RETRY: std::time::Duration = std::time::Duration::from_millis(100);

/// How long typing pauses before its characters are asked for.
const TYPING_PAUSE: f64 = 0.25;
/// How long a preview that failed to load is left alone before it is asked for again.
const PREVIEW_RETRY: f64 = 30.0;
/// The same for a preview the service does not have.
const PREVIEW_MISSING_RETRY: f64 = 600.0;

/// The seconds left of `length` since `start`. A clock that went back (a new window starts its
/// own) leaves none.
fn remaining(now: f64, start: f64, length: f64) -> Option<f64> {
    let passed = now - start;
    (0.0..length).contains(&passed).then_some(length - passed)
}

/// The text the cards show, and the subset it needs.
struct Sample {
    /// The part a card can show ([`specimen::reachable`]).
    text: String,
    subset: Subset,
    /// [`subset_tag`] of `subset`.
    tag: String,
    /// When the text last changed; `None` for the first one, which nobody is typing.
    edited: Option<f64>,
}

/// Chooses the preview subset for the part of `sample` a card can show ([`specimen::reachable`]):
/// printable ASCII when it holds only ASCII text, otherwise the characters of `sample`, those a
/// letter and its marks compose to (a font can have the one without the other) and the ellipsis a
/// cut line ends in. The service takes at most [`MAX_CODEPOINTS`], so a longer sample is asked for
/// by its first characters.
fn sample_subset(sample: &str) -> Subset {
    let sample = specimen::reachable(sample);
    if sample.is_ascii() {
        return Subset::Ascii;
    }
    let mut wanted = BTreeSet::from([specimen::ELLIPSIS]);
    for cluster in unicode_segmentation::UnicodeSegmentation::graphemes(sample, true) {
        for c in specimen::composed(cluster).chars().chain(cluster.chars()).filter(|c| !c.is_control()) {
            if wanted.len() == MAX_CODEPOINTS {
                break;
            }
            wanted.insert(c);
        }
    }
    Subset::Codepoints(wanted.into_iter().collect::<Codepoints>())
}

/// The registration-key suffix that keeps different preview subsets of a family apart.
fn subset_tag(subset: &Subset) -> String {
    match subset {
        Subset::Codepoints(codepoints) => format!("u/{}", codepoints.encode()),
        _ => "ascii".to_owned(),
    }
}

/// The grid keeps its own sentence, but the table's explicit alphabet and numeral presets
/// apply here too whenever the user has not supplied a custom sample.
fn preset_sample(preset: &str) -> &'static str {
    match preset {
        "alphabet" => "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz",
        "numerals" => "0123456789 & ? ! @ # % ( ) [ ] { } $ € £ ¥",
        _ => tl!("Make every pixel yours"),
    }
}

impl FontGrid {
    fn on_families_changed(&mut self) {
        self.shown_key = None;
        let installed_count = self.families.iter().filter(|f| f.installed).count();
        let categories = self
            .families
            .iter()
            .map(|f| f.category.as_str())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let scripts = self
            .index
            .iter()
            .flat_map(|idx| idx.scripts())
            .map(|script| (script.id.as_str(), script.name.as_str()))
            .chain(self.families.iter().filter(|family| !family.script.is_empty()).map(|family| (family.script.as_str(), family.script.as_str())))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect();
        let languages = self.index.iter().flat_map(|idx| idx.languages()).map(|lang| (lang.id.clone(), lang.name.clone())).collect();
        let sources = self
            .families
            .iter()
            .map(|family| family.source.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|s| (s.to_owned(), s.to_owned()))
            .collect();
        let family_lower = self.families.iter().map(|f| f.family.to_lowercase()).collect();
        self.facets = FamilyFacets { installed_count, categories, scripts, languages, sources, family_lower };
    }

    pub fn fixture(&mut self, families: Vec<LibraryFamily>) {
        self.families = families;
        self.initialized = true;
        self.fixture = true;
        // A warm-up may have started reading the real indexes: the fixture stands in for them.
        self.index_job = None;
        self.on_families_changed();
    }

    /// Reads the font indexes again on the next frame the page shows: the user's sources changed.
    pub(crate) fn reload_index(&mut self) {
        if !self.fixture {
            self.initialized = false;
            self.installed_generation = None;
            // The rows stay until the new read ends, but nothing installs from the old index: it
            // may list a source the user has just removed.
            self.index = None;
            self.on_families_changed();
        }
    }

    /// Reuse a successful Settings read without taking the current index out of service
    /// or scheduling another read. Ignore an older read already running for the grid.
    pub(crate) fn reconcile_index(&mut self, index: &Arc<Index>) {
        if self.fixture || !self.initialized {
            return;
        }
        self.index_job = None;
        if self.index.as_ref().is_some_and(|old| {
            old.sources() == index.sources()
                && old.languages() == index.languages()
                && old.scripts() == index.scripts()
                && old.families() == index.families()
        }) {
            return;
        }
        self.set_index(Arc::clone(index));
    }

    fn set_index(&mut self, index: Arc<Index>) {
        self.families = load::families(&index);
        self.index = Some(index);
        self.installed_generation = None;
        self.on_families_changed();
    }

    /// Updates the window context woken when background index/catalog workers complete.
    fn set_wake(&self, ctx: Option<&egui::Context>) {
        *self.wake.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = ctx.cloned();
    }

    /// A wakeup callback for a background font worker (`load::start` or `Catalog::notify_when_ready`).
    fn wake_callback(&self) -> impl Fn() + Send + 'static {
        let wake = Arc::clone(&self.wake);
        move || {
            let target = wake.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if let Some(ctx) = target {
                ctx.request_repaint();
            }
        }
    }

    /// Ensures the catalog's initial background scan wakes the window when it completes, or
    /// schedules a paced retry wakeup if the scan thread fails without setting readiness.
    fn watch_initial_scan(&mut self, catalog: &Arc<Catalog>) {
        if !self.scan_wake_registered {
            self.scan_wake_registered = true;
            catalog.notify_when_ready(self.wake_callback());
        }
        if !self.scan_retry_armed.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let wake = Arc::clone(&self.wake);
            let armed = Arc::clone(&self.scan_retry_armed);
            catalog.notify_scan_failure(move || {
                armed.store(false, std::sync::atomic::Ordering::Release);
                let target = wake.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                if let Some(ctx) = target {
                    ctx.request_repaint_after(crate::motion::tick(&ctx, SCAN_RETRY));
                }
            });
        }
    }

    fn refresh(&mut self, ctx: &egui::Context, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>) {
        if self.fixture {
            return;
        }
        if !self.warm() {
            self.set_wake(Some(ctx));
        }
        if !self.initialized {
            self.initialized = true;
            if !catalog.is_ready() {
                self.watch_initial_scan(catalog);
            }
            crate::perf::span("fonts.scan", || catalog.scan_in_background());
            self.index_job = Some(load::start(store, self.wake_callback()));
        }
        self.take_index(store);
        // A catalog lookup waits for the whole first scan of the installed fonts, and this runs on
        // the UI thread. Until the scan ends the page shows the index alone; `watch_initial_scan`
        // wakes the window once the scan finishes. Asking again starts a scan that could not start
        // or did not finish, and does nothing while one runs.
        if !catalog.is_ready() {
            self.watch_initial_scan(catalog);
            catalog.scan_in_background();
            return;
        }
        // The installed fonts are marked on the index's families. While the indexes are still
        // being read the page keeps what it shows; taking the installed fonts in now would show
        // them alone, as if they were every font.
        if self.index_job.is_some() {
            return;
        }
        let generation = crate::perf::span("fonts.generation", || catalog.generation());
        if self.installed_generation == Some(generation) {
            return;
        }
        // Discard queued faces from the previous catalog before accepting any more previews.
        self.retire_installed_loader();
        self.no_full_face.clear();
        self.installed_generation = Some(generation);
        self.set_wake(None);
        let faces = crate::perf::span("fonts.faces", || catalog.faces());
        let installed = crate::perf::span("fonts.group", || craft_font_manager::installed::group(&faces));
        let names: BTreeSet<_> = installed.iter().map(|f| f.name.as_str()).collect();
        let mut known = BTreeSet::new();
        self.families.retain(|f| self.index.as_ref().is_some_and(|index| index.family(&f.family).is_some()));
        for f in &mut self.families {
            f.installed = names.contains(f.family.as_str());
            known.insert(f.family.clone());
        }
        for f in installed {
            if known.insert(f.name.clone()) {
                self.families.push(LibraryFamily {
                    family: f.name,
                    source_id: String::new(),
                    script: String::new(),
                    source: tl!("Installed").to_owned(),
                    category: String::new(),
                    styles_count: f.faces.len(),
                    variable: false,
                    installed: true,
                    favourite: false,
                });
            }
        }
        self.on_families_changed();
    }

    /// Takes in the indexes once their read has ended. The installed marks are worked out again
    /// for the new families.
    fn take_index(&mut self, store: &Arc<dyn Installer>) {
        let Some(job) = &self.index_job else { return };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            // The thread ended without a result: read here, as the page did before it had one.
            Err(mpsc::TryRecvError::Disconnected) => load::read(store),
        };
        self.index_job = None;
        match result {
            Ok(index) => self.set_index(Arc::new(index)),
            Err(error) => self.message = Some(error),
        }
    }

    /// Whether the page has all it shows: the indexes are read and the installed fonts are marked.
    pub(crate) fn warm(&self) -> bool {
        self.fixture || (self.initialized && self.index_job.is_none() && self.installed_generation.is_some())
    }

    /// Whether the page has started reading what it shows and does not have it all yet.
    pub(crate) fn loading(&self) -> bool {
        self.initialized && !self.warm()
    }

    /// Starts, or takes in, the index read and the scan of the installed fonts while another page
    /// is shown, so the Fonts page has them when it opens.
    pub(crate) fn warm_up(&mut self, ctx: &egui::Context, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>) {
        self.refresh(ctx, catalog, store);
    }

    pub(crate) fn search(
        &mut self,
        ctx: &egui::Context,
        catalog: &Arc<Catalog>,
        store: &Arc<dyn Installer>,
        query: &str,
        limit: usize,
    ) -> Vec<(String, String)> {
        self.refresh(ctx, catalog, store);
        let mut hits: Vec<_> = self
            .families
            .iter()
            .filter_map(|f| {
                let rank = crate::views::search_rank(&f.family, query)?;
                Some((std::cmp::Reverse(rank), f.family.clone(), f.category.clone()))
            })
            .collect();
        hits.sort_unstable();
        hits.truncate(limit);
        hits.into_iter().map(|(_, family, category)| (family, category)).collect()
    }

    /// Drops resources and clocks tied to a destroyed `egui::Context` (e.g. reopening from tray on Wayland).
    pub(crate) fn detach_context(&mut self) {
        self.set_wake(None);
        self.preview_fonts.clear();
        self.to_drop.clear();
        self.previews = None;
        self.pending_previews.clear();
        self.sample = None;
        self.wanted.clear();
        self.failed.clear();
        self.last_drawn.clear();
        self.no_full_face.clear();
        self.installed_loader = None;
        self.pending_installed.clear();
        self.preview_available = false;
        self.preview_service = None;
        self.check_preview_after = 0.0;
    }

    /// Forgets the preview faces registered in the context's fonts, after the launcher installed a
    /// new font stack (Theme, Text size or a CJK face) that no longer holds them, so they register
    /// again and their bytes count afresh. The preview pool and its clock stay, and so do the
    /// previews it is still fetching: they register when they arrive, and are not asked for twice.
    pub(crate) fn fonts_replaced(&mut self) {
        self.preview_fonts.clear();
        self.to_drop.clear();
        for key in self.pending_previews.values() {
            self.preview_fonts.ask(key);
        }
        for key in &self.pending_installed {
            self.preview_fonts.ask(key);
        }
    }

    #[cfg(test)]
    pub(crate) fn has_registrations_for_test(&self) -> bool {
        !self.preview_fonts.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn seed_context_state_for_test(&mut self) {
        self.preview_fonts.seed_for_test();
        self.to_drop.push(("library-preview/Abel".into(), None));
        self.preview_available = true;
        self.check_preview_after = 42.0;
    }

    #[cfg(test)]
    pub(crate) fn has_context_state_for_test(&self) -> bool {
        !self.preview_fonts.is_empty()
            || !self.to_drop.is_empty()
            || self.previews.is_some()
            || !self.pending_previews.is_empty()
            || self.sample.is_some()
            || !self.wanted.is_empty()
            || !self.failed.is_empty()
            || !self.last_drawn.is_empty()
            || !self.no_full_face.is_empty()
            || self.installed_loader.is_some()
            || !self.pending_installed.is_empty()
            || self.preview_available
            || self.preview_service.is_some()
            || self.check_preview_after > 0.0
    }

    fn retire_installed_loader(&mut self) {
        self.installed_loader = None;
        for key in std::mem::take(&mut self.pending_installed) {
            self.preview_fonts.cancel(&key);
        }
    }

    fn request_installed_preview(&mut self, ui: &Ui, catalog: &Arc<Catalog>, key: &str, family: &str) {
        if self.installed_loader.is_none() {
            self.installed_loader = load::InstalledLoader::start(ui.ctx().clone());
        }
        if let Some(loader) = &self.installed_loader {
            match loader.request(catalog, key.to_owned(), family.to_owned()) {
                Ok(()) => {
                    self.preview_fonts.ask(key);
                    self.pending_installed.insert(key.to_owned());
                    return;
                }
                Err(mpsc::TrySendError::Full(())) => {
                    // Bounded queue is full during fast scroll: leave unasked so visible cards retry later.
                    return;
                }
                Err(mpsc::TrySendError::Disconnected(())) => {
                    self.retire_installed_loader();
                }
            }
        }
        // Fallback only when no worker thread could be started.
        self.preview_fonts.ask(key);
        let face = load::load_installed_preview(catalog, family);
        self.take_installed(ui, key, family, face);
    }

    /// Registers an installed family's own face. A family without one to draw is noted, so its
    /// card takes a preview instead and its files are not read again.
    fn take_installed(&mut self, ui: &Ui, key: &str, family: &str, face: Option<(Vec<u8>, u32)>) {
        if let Some((bytes, index)) = face {
            self.register(ui, key, bytes, index);
        } else {
            self.preview_fonts.cancel(key);
            self.no_full_face.insert(family.to_owned());
        }
        // A queued font change may only take effect on the next pass.
        ui.ctx().request_repaint();
    }

    /// Takes in the sample the cards show. Cheap while it stays the same.
    fn set_sample(&mut self, sample: &str, now: f64) {
        let sample = specimen::reachable(sample);
        if self.sample.as_ref().is_some_and(|old| old.text == sample) {
            return;
        }
        let edited = self.sample.is_some().then_some(now);
        let subset = sample_subset(sample);
        self.sample = Some(Sample { text: sample.to_owned(), tag: subset_tag(&subset), subset, edited });
    }

    /// The font `item`'s specimen is drawn in: its own once that is loaded, until then the one it
    /// was last drawn in, else the UI font. The specimen draws what the font lacks in the UI font
    /// ([`specimen`]). A font that is not here yet is asked for.
    fn typeface(&mut self, ui: &Ui, catalog: &Arc<Catalog>, item: &LibraryFamily, sample: &str) -> FontFamily {
        self.set_sample(sample, ui.input(|i| i.time));
        let full_face = self.specimens.contains_key(&item.family) || (item.installed && !self.no_full_face.contains(&item.family));
        let key = match &self.sample {
            Some(sample) if !full_face => format!("library-preview/{}#{}", item.family, sample.tag),
            _ => format!("library-preview/{}", item.family),
        };
        if let Some(family) = self.loaded(ui, &key) {
            // A font no longer held leaves the context on a later pass: `last_drawn` keeps the one
            // that took its place.
            if self.last_drawn.get(&item.family) != Some(&key) && self.preview_fonts.holds(&key) {
                self.last_drawn.insert(item.family.clone(), key);
            }
            return family;
        }
        let last = self.last_drawn.get(&item.family).filter(|last| **last != key).cloned();
        let stand_in = last.and_then(|last| {
            let family = self.loaded(ui, &last)?;
            self.preview_fonts.stand_in(&last, &key);
            Some(family)
        });
        if full_face {
            self.ask_full_face(ui, catalog, item, &key);
        } else {
            self.ask_preview(ui, item, &key);
        }
        stand_in.unwrap_or(FontFamily::Proportional)
    }

    /// The family registered as `key`, marked as drawn, if the context has it.
    fn loaded(&mut self, ui: &Ui, key: &str) -> Option<FontFamily> {
        let family = FontFamily::Name(key.into());
        let in_context = ui.ctx().fonts(|fonts| fonts.definitions().families.contains_key(&family));
        self.preview_fonts.drawn(key, ui.ctx().cumulative_pass_nr(), in_context);
        in_context.then_some(family)
    }

    /// Asks for the whole font of `item`, bundled or installed, under `key`.
    fn ask_full_face(&mut self, ui: &Ui, catalog: &Arc<Catalog>, item: &LibraryFamily, key: &str) {
        if !self.preview_fonts.may_ask(key, ui.ctx().cumulative_pass_nr()) {
            return;
        }
        if let Some(bytes) = self.specimens.get(&item.family).copied() {
            self.preview_fonts.ask(key);
            self.register(ui, key, bytes.to_vec(), 0);
        } else {
            self.request_installed_preview(ui, catalog, key, &item.family);
        }
    }

    /// Asks the preview service for the sample's subset of `item` under `key`, unless typing has
    /// not paused yet or a failed one is still left alone: then a later pass asks.
    fn ask_preview(&mut self, ui: &Ui, item: &LibraryFamily, key: &str) {
        if !self.preview_available {
            return;
        }
        self.wanted.insert(key.to_owned());
        if !self.preview_fonts.may_ask(key, ui.ctx().cumulative_pass_nr()) {
            return;
        }
        let (Some(sample), Some(pool)) = (&self.sample, &self.previews) else { return };
        let now = ui.input(|i| i.time);
        let typing = sample.edited.filter(|_| matches!(sample.subset, Subset::Codepoints(_))).and_then(|at| remaining(now, at, TYPING_PAUSE));
        // Woken at least this often, a page left open also notices that the service was changed.
        let failed = self.failed.get(key).and_then(|(at, length)| remaining(now, *at, *length)).map(|wait| wait.min(PREVIEW_RETRY));
        if let Some(wait) = typing.or(failed) {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        if let Some(f) = self.index.as_ref().and_then(|i| i.family_from(&item.source_id, &item.family))
            && f.is_curated()
            && let Some(file) = f.files.iter().min_by_key(|file| file.weight.abs_diff(400))
            && let Some(preview) = PreviewKey::new(&file.sha256, Instance::List, sample.subset.clone())
        {
            self.failed.remove(key);
            self.preview_fonts.ask(key);
            self.pending_previews.insert(preview.clone(), key.to_owned());
            pool.request(preview, 0);
        }
    }

    /// Cancels the previews no card drawn this pass lacks: the sample changed or the card scrolled
    /// away. Run after the cards.
    fn cancel_unwanted(&mut self) {
        let wanted = std::mem::take(&mut self.wanted);
        let before = self.pending_previews.len();
        let fonts = &mut self.preview_fonts;
        self.pending_previews.retain(|_, key| {
            let keep = wanted.contains(key);
            if !keep {
                fonts.cancel(key);
            }
            keep
        });
        if self.pending_previews.len() < before
            && let Some(pool) = &self.previews
        {
            pool.retain(|preview| self.pending_previews.contains_key(preview));
        }
    }

    /// Registers `key`'s font, dropping the previews drawn longest ago when the budget is full
    /// ([`preview_fonts`]). A font that cannot fit yet is asked for again later.
    fn register(&mut self, ui: &Ui, key: &str, bytes: Vec<u8>, index: u32) {
        use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
        let pass = ui.ctx().cumulative_pass_nr();
        let len = bytes.len();
        let stand_ins = self.preview_fonts.stand_ins(key);
        let Some(dropped) = self.preview_fonts.make_room(key, len, pass) else { return };
        if !dropped.is_empty() {
            // The drop happens on a later pass (`drop_previews`): ask for one, so the dropped fonts
            // do not stay in memory until something else repaints.
            self.to_drop.extend(dropped.into_iter().map(|old| {
                let replacement = stand_ins.contains(&old).then(|| key.to_owned());
                (old, replacement)
            }));
            ui.ctx().request_repaint();
        }
        self.preview_fonts.hold(key, len, pass);
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        ui.ctx().add_font(FontInsert::new(
            key,
            data,
            vec![InsertFontFamily { family: FontFamily::Name(key.into()), priority: FontPriority::Highest }],
        ));
    }

    /// Removes the dropped previews from the context's fonts. A pass that installed a new font set
    /// waits: the set is not in the context until the next pass, and replacing the fonts now with
    /// the old set minus the dropped ones would undo it. The new set has no previews anyway.
    fn drop_previews(&mut self, ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        self.preview_fonts.tick(pass);
        if self.to_drop.is_empty() {
            return;
        }
        if crate::theme_fonts::fonts_installed_on(ctx) == Some(pass) {
            ctx.request_repaint();
            return;
        }
        let mut definitions = ctx.fonts(|fonts| fonts.definitions().clone());
        for (key, replacement) in self.to_drop.drain(..) {
            definitions.families.remove(&FontFamily::Name(key.as_str().into()));
            definitions.font_data.remove(&key);
            // The card may already want another font: until that is here, it is drawn in this one.
            if let Some(replacement) = replacement {
                for last in self.last_drawn.values_mut().filter(|last| **last == key) {
                    last.clone_from(&replacement);
                }
            }
        }
        ctx.set_fonts(definitions);
        // The new set only applies at the start of the next pass.
        ctx.request_repaint();
    }

    fn poll_installed_previews(&mut self, ui: &Ui) {
        let mut ready = Vec::new();
        let mut disconnected = false;
        if let Some(loader) = &self.installed_loader {
            loop {
                match loader.try_recv() {
                    Ok(loaded) => ready.push(loaded),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for loaded in ready {
            self.pending_installed.remove(&loaded.key);
            self.take_installed(ui, &loaded.key, &loaded.family, loaded.face);
        }
        if disconnected {
            self.retire_installed_loader();
        }
    }

    fn poll_previews(&mut self, ui: &Ui, store: &Arc<dyn Installer>) {
        self.poll_installed_previews(ui);
        if self.fixture {
            return;
        }
        let pool = self.previews.get_or_insert_with(|| {
            let ctx = ui.ctx().clone();
            Previews::new(Arc::clone(store) as Arc<dyn craft_font_store::PreviewStore>).on_ready(move || ctx.request_repaint())
        });
        let now = ui.input(|i| i.time);
        if now >= self.check_preview_after {
            let service = store.preview_service();
            self.preview_available = service.is_some() && store.previews_enabled();
            self.check_preview_after = now + 3.0;
            if service != self.preview_service {
                self.preview_service = service;
                self.failed.clear();
                // Every request may have gone to the old service. A cancelled one sends nothing more,
                // so what `poll` returns here is the last of its answers.
                pool.retain(|_| false);
                drop(pool.poll());
                for (_, key) in self.pending_previews.drain() {
                    self.preview_fonts.cancel(&key);
                }
            }
        }
        for result in pool.poll() {
            let Some(key) = self.pending_previews.remove(&result.key) else { continue };
            match result.font {
                Ok(bytes) => self.register(ui, &key, bytes, 0),
                Err(error) => {
                    self.preview_fonts.cancel(&key);
                    if matches!(error, PreviewError::PreviewsOff | PreviewError::NoService) {
                        // Turned off since the last look: nothing is asked for until the next one.
                        self.preview_available = false;
                    } else {
                        let length = if matches!(error, PreviewError::NotFound) { PREVIEW_MISSING_RETRY } else { PREVIEW_RETRY };
                        self.failed.insert(key, (now, length));
                    }
                }
            }
        }
    }

    fn start(&mut self, item: &LibraryFamily, store: &Arc<dyn Installer>, ctx: &egui::Context) {
        let Some(index) = self.index.clone() else {
            return;
        };
        if !store.downloads_allowed() {
            self.consent_refused = true;
            ctx.request_repaint();
            return;
        }
        let name = item.family.clone();
        let label = name.clone();
        let source = item.source_id.clone();
        let installer = Arc::clone(store);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.message = None;
        match std::thread::Builder::new().name("font-library-install".into()).spawn(move || {
            let result = index.family_from(&source, &name).ok_or_else(|| name.clone()).and_then(|family| {
                installer.install(&index, family, &mut |_| {}).map_err(|e| e.to_string())?;
                // With no folder, the sharing calls would match any installed family of the same name.
                let folder = store_folder(installer.store_families(), family.dir());
                if folder.is_empty() {
                    return Ok(Installed::Gone);
                }
                share(installer.as_ref(), &name, &folder).map(|done| if done { Installed::Done } else { Installed::CopyRefused })
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        }) {
            Ok(_) => self.job = Some((label, rx)),
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn reset_filters(&mut self) {
        self.source.clear();
        self.script.clear();
        self.language.clear();
        self.category.clear();
        self.query.clear();
        self.variable_only = false;
        self.sort = FontOrder::Catalog;
    }

    fn locale_matches(&self, family: &LibraryFamily) -> bool {
        if self.script.is_empty() && self.language.is_empty() {
            return true;
        }
        let indexed = self.index.as_ref().and_then(|index| index.family_from(&family.source_id, &family.family).map(|record| (index, record)));
        (self.script.is_empty() || self.script == family.script || indexed.is_some_and(|(_, record)| record.scripts.contains(&self.script)))
            && (self.language.is_empty()
                || indexed.is_some_and(|(index, record)| record.languages(index).any(|language| language.id == self.language)))
    }

    fn matches(&self, index: usize, item: &LibraryFamily, settings: &FontSettings, needle: &str) -> bool {
        (self.section != Section::Installed || item.installed)
            && (self.section != Section::Favourites || settings.favourites.contains(&item.family))
            && (self.category.is_empty() || item.category == self.category)
            && (self.source.is_empty() || self.source == item.source)
            && self.locale_matches(item)
            && (!self.variable_only || item.variable)
            && (needle.is_empty()
                || self.facets.family_lower.get(index).map_or_else(|| item.family.to_lowercase().contains(needle), |lower| lower.contains(needle)))
    }

    /// Recomputes [`Self::shown`] only when `families`, `index`, any filter/sort input, or
    /// (on the Favourites tab) `settings.favourites` changed. Returns whether it recomputed.
    fn ensure_shown(&mut self, settings: &FontSettings) -> bool {
        if self.shown_key.as_ref().is_some_and(|key| key.matches(self, settings)) {
            return false;
        }
        let needle = self.query.trim().to_lowercase();
        let shown = crate::perf::span("fonts.filter", || {
            let mut shown: Vec<usize> =
                self.families.iter().enumerate().filter(|(i, family)| self.matches(*i, family, settings, &needle)).map(|(i, _)| i).collect();
            match self.sort {
                FontOrder::Catalog => {}
                FontOrder::Name => shown.sort_by(|a, b| {
                    let ka = self.facets.family_lower.get(*a).map_or("", String::as_str);
                    let kb = self.facets.family_lower.get(*b).map_or("", String::as_str);
                    ka.cmp(kb)
                }),
                FontOrder::Styles => shown.sort_by_key(|i| std::cmp::Reverse(self.families.get(*i).map_or(0, |f| f.styles_count))),
            }
            shown
        });
        self.shown = Arc::from(shown);
        self.shown_key = Some(ShownKey::capture(self, settings));
        true
    }

    /// The shared View button: one click moves between the grid and the list.
    pub(crate) fn view_switch(&mut self, ui: &mut Ui) {
        let (glyph, current, next) = if self.list { ("list", tl!("List"), tl!("Grid")) } else { ("layout-grid", tl!("Grid"), tl!("List")) };
        if crate::bar::view_button(ui, glyph, current, next).clicked() {
            self.list = !self.list;
        }
    }

    /// The page's toolbar. It runs first in a frame: it also takes in the catalog, the previews
    /// and a finished install, and works out which families the body shows.
    pub fn toolbar(&mut self, ui: &mut Ui, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, settings: &mut FontSettings) {
        crate::perf::span("fonts.refresh", || self.refresh(ui.ctx(), catalog, store));
        // Pending until the indexes are read and the installed fonts are marked on them. The index
        // read thread and the catalog's initial scan wake the window when they finish.
        let pending = !self.warm();
        self.drop_previews(ui.ctx());
        crate::perf::span("fonts.poll_previews", || self.poll_previews(ui, store));
        if let Some((_, rx)) = &self.job {
            match rx.try_recv() {
                Ok(result) => {
                    self.message = match result {
                        Ok(Installed::Done) => None,
                        Ok(Installed::CopyRefused) => {
                            Some(tl!("Installed for the Craft apps only: the copy into the system font folder was refused").to_owned())
                        }
                        Ok(Installed::Gone) => Some(tl!("The font is no longer installed, so it was not shared").to_owned()),
                        Err(error) => Some(error),
                    };
                    self.job = None;
                    catalog.scan_in_background();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.message = Some(tl!("Connection lost").to_owned());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ui.horizontal_wrapped(|ui| {
            let count = self.facets.installed_count;
            crate::bar::tabs(
                ui,
                &mut self.section,
                &[
                    (Section::All, crate::widgets::Cell { label: tl!("All fonts"), count: None, tip: tl!("All fonts") }),
                    // No count until the installed fonts are marked: zero would be wrong.
                    (
                        Section::Installed,
                        crate::widgets::Cell { label: tl!("Installed"), count: (!pending).then_some((count, None)), tip: tl!("Installed") },
                    ),
                    (Section::Favourites, crate::widgets::Cell { label: tl!("Favorites"), count: None, tip: tl!("Favorites") }),
                ],
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.view_switch(ui);
                let active = usize::from(self.variable_only)
                    + [&self.source, &self.script, &self.language, &self.query].iter().filter(|v| !v.is_empty()).count();
                crate::filter_panel::button(ui, active, |ui| self.filter_panel(ui, settings));
                self.ensure_shown(settings);
                let all = tl!("All categories");
                let shown_len = self.shown.len();
                let count = if shown_len == self.families.len() {
                    crate::i18n::tn(self.families.len() as u64, "{n} font", "{n} fonts")
                } else {
                    let (matched, total) = (shown_len.to_string(), self.families.len().to_string());
                    crate::i18n::fmt(tl!("{matched} of {total} fonts"), &[("matched", &matched), ("total", &total)])
                };
                // No count until the installed fonts are marked: the list is not whole before that.
                // The dropdown leaves the count its room, so the count stays clear of the tabs.
                let after = if pending { 0.0 } else { crate::bar::count_width(ui, &count) };
                crate::bar::dropdown(ui, "font-category", all, all, &mut self.category, self.facets.categories.iter().map(String::as_str), after);
                if self.ensure_shown(settings) {
                    ui.ctx().request_discard("font category changed the count and its width");
                }
                if !pending {
                    crate::bar::count(ui, &count);
                }
            });
        });
    }

    fn script_label(&self) -> String {
        self.index
            .as_ref()
            .and_then(|idx| idx.scripts().iter().find(|script| script.id == self.script).map(|script| script.name.clone()))
            .unwrap_or_else(|| self.script.clone())
    }

    fn language_label(&self) -> String {
        self.index
            .as_ref()
            .and_then(|idx| idx.languages().iter().find(|lang| lang.id == self.language).map(|lang| lang.name.clone()))
            .unwrap_or_else(|| self.language.clone())
    }

    /// The page under its toolbar: the preview bar, the filter chips, then the cards or the list.
    /// The page shell owns the scrolling.
    pub fn body(&mut self, ui: &mut Ui, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, settings: &mut FontSettings) {
        self.families_shown(ui, catalog, store, settings);
        self.cancel_unwanted();
    }

    fn families_shown(&mut self, ui: &mut Ui, catalog: &Arc<Catalog>, store: &Arc<dyn Installer>, settings: &mut FontSettings) {
        self.ensure_shown(settings);
        let shown = Arc::clone(&self.shown);
        font_preview_bar(ui, settings);
        if let Some(message) = &self.message {
            let response = ui.caption(message);
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
        let filtered = self.variable_only || [&self.source, &self.category, &self.script, &self.language, &self.query].iter().any(|s| !s.is_empty());
        if filtered {
            ui.horizontal_wrapped(|ui| {
                use crate::page_parts::chip;
                if !self.category.is_empty() && chip(ui, &self.category) {
                    self.category.clear();
                }
                if !self.script.is_empty() && chip(ui, &self.script_label()) {
                    self.script.clear();
                }
                if !self.language.is_empty() && chip(ui, &self.language_label()) {
                    self.language.clear();
                }
                if !self.source.is_empty() && chip(ui, &self.source) {
                    self.source.clear();
                }
                if !self.query.is_empty() && chip(ui, &self.query) {
                    self.query.clear();
                }
                if self.variable_only && chip(ui, tl!("Variable fonts")) {
                    self.variable_only = false;
                }
                if crate::page_parts::clear_all(ui) {
                    self.reset_filters();
                }
            });
        }
        if shown.is_empty() {
            // Nothing found is not yet "no fonts" while the indexes are read or the installed fonts
            // are unmarked: a font that is installed and in no index joins the list with the marks.
            if !self.warm() {
                crate::page_parts::loading(ui);
            } else {
                crate::page_parts::empty(ui, tl!("No fonts found"));
            }
            return;
        }
        // Owned: the views below also change `settings` (the favourites).
        let sample = if settings.sample.trim().is_empty() { preset_sample(&settings.preset) } else { &settings.sample }.to_owned();
        let sample = sample.as_str();
        if self.list {
            ui.add_space(18.0);
            crate::perf::span("fonts.list", || self.list(ui, catalog, store, settings, &shown, sample));
            return;
        }
        crate::perf::span("fonts.cards", || self.cards(ui, catalog, store, settings, &shown, sample));
    }
}

#[cfg(test)]
mod tests;
