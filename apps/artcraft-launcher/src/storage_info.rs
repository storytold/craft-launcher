//! What Settings > Storage shows: the downloads cache and each installed app's size, measured on
//! a worker thread, and the free room on the disk apps are installed on.
//!
//! Invariants: the UI thread never walks a folder. It reads the last finished measurement and,
//! when that is missing, old or for other apps, starts one worker (never two at once).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use artcraft_launcher_native::cache_gate;
use artcraft_launcher_native::paths::Paths;
use artcraft_launcher_native::relocate;
use artcraft_launcher_native::storage;
use artcraft_launcher_ui_egui::{Disk, MoveSupport, Storage, StorageApp, StorageFolder};

/// A measurement is taken again after this long while the page is shown.
const FRESH_FOR: Duration = Duration::from_secs(60);
/// How long an assembled snapshot's disk-space lookup is reused before
/// re-querying the OS. Invalidated immediately on state changes (`clear_cache`, `move_cache`,
/// worker completion, or a different `apps` / `apps_folder` input).
const SNAPSHOT_FRESH_FOR: Duration = Duration::from_secs(2);
/// How many apps are measured at once. Each is a folder walk and a registry read, which wait on
/// the disk and not on each other, so a few together finish sooner than one after another.
const MEASURERS: usize = 4;

struct CachedSnapshot {
    paths: Paths,
    at: Instant,
    apps: Vec<StorageApp>,
    apps_folder: Option<String>,
    /// Assembled snapshot with `cache_failure: None` (a move failure is reported once).
    storage: Storage,
}

#[derive(Default)]
struct Measured {
    /// The installed apps the sizes are for.
    apps: Vec<StorageApp>,
    cache_bytes: u64,
    app_bytes: Vec<(String, u64)>,
    app_moves: Vec<(String, MoveSupport)>,
    /// The shared AI models folder, when the person has one.
    models_folder: Option<PathBuf>,
    finished: Option<Instant>,
    running: bool,
    /// The downloads are being moved, and why the last move failed (reported once).
    moving: bool,
    move_failure: Option<String>,
    /// Counts each clear and move of the downloads. A worker that started measuring before one
    /// holds sizes from before it, and must not report them as fresh.
    invalidated: u64,
    /// Last assembled UI snapshot, reused across frames until it ages out or state changes.
    snapshot: Option<CachedSnapshot>,
}

impl Measured {
    /// The sizes are out of date: they are measured again on the next look.
    fn invalidate(&mut self) {
        self.finished = None;
        self.invalidated += 1;
        self.snapshot = None;
    }
}

/// The measurements, shared with the worker.
#[derive(Clone, Default)]
pub struct StorageInfo(Arc<Mutex<Measured>>);

/// Whether a measurement must start: none is running, and the last is missing, for other apps,
/// or older than [`FRESH_FOR`].
fn due(running: bool, same_apps: bool, age: Option<Duration>) -> bool {
    !running && (!same_apps || age.is_none_or(|age| age > FRESH_FOR))
}

/// The backend's answer in the page's own words.
fn move_support(support: relocate::Support) -> MoveSupport {
    match support {
        relocate::Support::Movable => MoveSupport::Yes,
        relocate::Support::AllUsers => MoveSupport::AllUsers,
        relocate::Support::PerUser => MoveSupport::PerUser,
        relocate::Support::Managed => MoveSupport::No,
    }
}

/// The drive letter of `path` on Windows (`C:`); nothing elsewhere.
fn drive_name(path: &Path) -> Option<String> {
    match path.components().next()? {
        std::path::Component::Prefix(prefix) => prefix.as_os_str().to_str().filter(|name| name.len() == 2 && name.ends_with(':')).map(str::to_owned),
        _ => None,
    }
}

/// `measure` of every item, a few at a time ([`MEASURERS`]), in the items' own order.
fn measured_together<T: Sync, R: Send>(items: &[T], measure: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..MEASURERS.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let result = measure(item);
                    done.lock().unwrap_or_else(PoisonError::into_inner).push((index, result));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

impl StorageInfo {
    /// The current answer for `apps`. `apps_folder` is where new apps are installed; its disk is
    /// the one reported.
    pub fn snapshot(&self, apps: &[StorageApp], apps_folder: Option<&str>) -> Option<Storage> {
        self.snapshot_with(
            apps,
            apps_folder,
            Instant::now(),
            || Paths::new().ok(),
            |disk_of| storage::disk_space(disk_of).map(|(free, total)| Disk { name: drive_name(disk_of), free, total }),
            |work| {
                std::thread::spawn(work);
            },
        )
    }

    fn snapshot_with(
        &self,
        apps: &[StorageApp],
        apps_folder: Option<&str>,
        now: Instant,
        resolve_paths: impl FnOnce() -> Option<Paths>,
        query_disk: impl FnOnce(&Path) -> Option<Disk>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> Option<Storage> {
        {
            let mut measured = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let measure_due = due(measured.running, measured.apps == apps, measured.finished.map(|at| now.saturating_duration_since(at)));
            if !measure_due
                && let Some(cached) = &measured.snapshot
                && now.saturating_duration_since(cached.at) <= SNAPSHOT_FRESH_FOR
                && cached.apps == apps
                && cached.apps_folder.as_deref() == apps_folder
            {
                let mut storage = cached.storage.clone();
                // The chosen drive can disappear or return between redraws.
                // Keep the displayed Clear/Move target in sync with move status.
                let downloads = cached.paths.downloads();
                storage.cache_folder = crate::runtime_info::shorten_known(&downloads);
                storage.cache_custom = downloads != cached.paths.default_downloads();
                storage.cache_failure = measured.move_failure.take();
                return Some(storage);
            }
        }

        // Query disk capacity outside the mutex so slow mounts cannot stall workers.
        let paths = resolve_paths()?;
        let disk_of = apps_folder.map(PathBuf::from).unwrap_or_else(|| paths.cache.clone());
        let disk = query_disk(&disk_of);

        let (work, out) = {
            let mut measured = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let work: Option<Box<dyn FnOnce() + Send>> =
                if due(measured.running, measured.apps == apps, measured.finished.map(|at| now.saturating_duration_since(at))) {
                    measured.running = true;
                    let started = measured.invalidated;
                    let (shared, apps, paths) = (self.0.clone(), apps.to_vec(), paths.clone());
                    Some(Box::new(move || {
                        let cache_bytes = storage::tree_size(&paths.downloads());
                        let own_apps = paths.apps();
                        // Read from the record on disk and the registry, so it is asked here, not per frame.
                        let manifest = artcraft_launcher_native::manifest::Manifest::load(&paths.manifest());
                        let each = measured_together(&apps, |app| {
                            let bytes = measure_app_bytes(app, &own_apps);
                            let support = artcraft_launcher_core::CraftApp::by_id(&app.id)
                                .map(|craft| move_support(relocate::support(craft, &app.location, manifest.apps.get(&app.id))));
                            (bytes, support)
                        });
                        let app_bytes = apps.iter().zip(&each).map(|(app, (bytes, _))| (app.id.clone(), *bytes)).collect();
                        let app_moves = apps.iter().zip(&each).filter_map(|(app, (_, support))| Some((app.id.clone(), (*support)?))).collect();
                        let models_folder = artcraft_launcher_native::ai_models::shared_folder();
                        let mut measured = shared.lock().unwrap_or_else(PoisonError::into_inner);
                        // A move may have started or failed meanwhile: its state is not this worker's.
                        let (moving, move_failure, invalidated) = (measured.moving, measured.move_failure.take(), measured.invalidated);
                        // The downloads were cleared or moved while this was measuring: shown, not fresh.
                        let finished = (invalidated == started).then(Instant::now);
                        *measured = Measured {
                            apps,
                            cache_bytes,
                            app_bytes,
                            app_moves,
                            models_folder,
                            finished,
                            running: false,
                            moving,
                            move_failure,
                            invalidated,
                            snapshot: None,
                        };
                    }))
                } else {
                    None
                };
            let downloads = paths.downloads();
            let base = Storage {
                cache_folder: crate::runtime_info::shorten_known(&downloads),
                cache_bytes: measured.cache_bytes,
                cache_custom: downloads != paths.default_downloads(),
                cache_moving: measured.moving,
                cache_failure: None,
                disk,
                app_bytes: measured.app_bytes.clone(),
                app_moves: measured.app_moves.clone(),
                models_folder: measured.models_folder.as_deref().map(crate::runtime_info::shorten_known),
                measuring: measured.finished.is_none(),
            };
            measured.snapshot =
                Some(CachedSnapshot { paths, at: now, apps: apps.to_vec(), apps_folder: apps_folder.map(str::to_owned), storage: base.clone() });
            let mut out = base;
            out.cache_failure = measured.move_failure.take();
            (work, out)
        };
        if let Some(work) = work {
            spawn(work);
        }
        Some(out)
    }

    /// Empties the downloads cache, then has the sizes measured again.
    pub fn clear_cache(&self) -> Result<(), String> {
        self.clear_cache_in(&Paths::new()?)
    }

    fn clear_cache_in(&self, paths: &Paths) -> Result<(), String> {
        // Refused while an install or update uses the folder, or while it is being moved.
        let _change = cache_gate::change(paths)?;
        let cleared = storage::clear_downloads(&paths.downloads());
        // Measured again either way: some files may have gone before one was refused.
        self.0.lock().unwrap_or_else(PoisonError::into_inner).invalidate();
        cleared
    }
}

/// Copies the downloads to `to_parent`'s launcher folder (or the default), switches the
/// launcher to it, then removes the originals: at every point one complete folder is in use.
fn move_downloads(paths: &Paths, to_parent: Option<&Path>) -> Result<(), String> {
    let from = paths.downloads();
    let to = match to_parent {
        Some(parent) => parent.join(artcraft_launcher_native::paths::DOWNLOADS_FOLDER),
        None => paths.default_downloads(),
    };
    if to_parent.is_some_and(|parent| !parent.is_dir()) {
        return Err("that folder isn't there".into());
    }
    // One folder under two spellings (another case, `..`, a link): there is nothing to move, and
    // copying then removing would empty the folder in use.
    if storage::same_folder(&from, &to) {
        // Back to the default folder while it is already the one in use, because the chosen
        // disk is away: the choice is forgotten, or the launcher returns to that disk with it.
        if to_parent.is_none() {
            paths.choose_downloads(None)?;
        }
        return Ok(());
    }
    // A folder that holds an installed app is not the launcher's downloads, though it has
    // their name: clearing the cache would remove the app. One inside a portable app's own
    // folder would be carried off when that app is moved. No app changes place meanwhile: the
    // caller holds the downloads folder's gate, which a move enters too.
    let manifest = artcraft_launcher_native::manifest::Manifest::load(&paths.manifest());
    if manifest.apps.values().any(|record| relocate::overlaps(record, &to)) {
        return Err("that folder belongs to an installed app".into());
    }
    // A folder a move or an update left an app's files in: downloads put inside it would go with
    // it, and clearing downloads that hold it would remove it. The app may still be repaired
    // there, so the text does not call the files ones to remove.
    if relocate::overlaps_kept(&manifest, &to) {
        return Err("that folder still holds an app's files after a move or an update. Choose another folder".into());
    }
    // Checked before a file is copied: a folder the launcher will not adopt (a link) must not
    // be left holding copies of the downloads.
    if let Some(parent) = to_parent {
        artcraft_launcher_native::paths::downloads_under(parent)?;
    }
    let copied = storage::copy_downloads(&from, &to)?;
    paths.choose_downloads(to_parent)?;
    storage::remove_moved(&from, &copied);
    Ok(())
}

impl StorageInfo {
    /// Starts moving the downloads on a worker; `snapshot` reports it and any failure.
    pub fn move_cache(&self, to_parent: Option<PathBuf>) -> Result<(), String> {
        self.move_cache_with(Paths::new()?, to_parent, |work| {
            std::thread::spawn(work);
        })
    }

    /// [`Self::move_cache`] for the profile at `paths`, with the worker handed to `spawn`.
    fn move_cache_with(&self, paths: Paths, to_parent: Option<PathBuf>, spawn: impl FnOnce(Box<dyn FnOnce() + Send>)) -> Result<(), String> {
        let mut measured = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if measured.moving {
            return Err("a move is already running".into());
        }
        // Held until the worker is done: no install or update starts, and no clear or reset
        // runs, while files are copied, the launcher is switched and the originals are removed.
        let change = cache_gate::change(&paths)?;
        measured.moving = true;
        measured.snapshot = None;
        let shared = self.0.clone();
        drop(measured);
        spawn(Box::new(move || {
            let _change = change;
            let result = move_downloads(&paths, to_parent.as_deref());
            let mut measured = shared.lock().unwrap_or_else(PoisonError::into_inner);
            measured.moving = false;
            measured.move_failure = result.err();
            measured.invalidate();
        }));
        Ok(())
    }
}

/// Measures the disk size of an installed app from its recorded `StorageApp`.
/// On Linux, Flatpak apps record their bare application ID instead of a filesystem path; resolve
/// the deployment through `packages::flatpak_location` using the recorded installation scope, and
/// fall back to host `flatpak info --show-size` when the launcher's Flatpak sandbox cannot read
/// host deployments directly.
fn measure_app_bytes(app: &StorageApp, own_apps: &Path) -> u64 {
    #[cfg(target_os = "linux")]
    if app.source == artcraft_launcher_core::InstallSource::Flatpak {
        return measure_flatpak_bytes(
            &app.location,
            app.installation.as_deref(),
            artcraft_launcher_native::packages::flatpak_location,
            artcraft_launcher_native::packages::flatpak_size,
        );
    }
    let path = Path::new(&app.location);
    if path.is_absolute() {
        return storage::tree_size(&storage::measured_path(path, storage::LAYOUT, own_apps));
    }
    0
}

#[cfg(target_os = "linux")]
fn measure_flatpak_bytes(
    id: &str,
    installation: Option<&str>,
    resolve_location: impl FnOnce(&str, Option<&str>) -> Option<PathBuf>,
    resolve_host_size: impl FnOnce(&str, Option<&str>) -> Option<u64>,
) -> u64 {
    if let Some(dir) = resolve_location(id, installation)
        && let Ok(target) = std::fs::canonicalize(dir)
        && target.is_dir()
        && let Some(bytes) = storage::tree_size_checked(&target)
    {
        return bytes;
    }
    resolve_host_size(id, installation).unwrap_or(0)
}

/// Shows the downloads cache, the folder new apps are installed in or agents work in (`apps_folder`), the shared AI models folder
/// or the shared font folder in the file manager.
pub fn open(folder: StorageFolder, apps_folder: Option<&str>) -> Result<(), String> {
    let target = resolve_open_target(
        folder,
        apps_folder,
        || Ok(Paths::new()?.downloads()),
        artcraft_launcher_native::ai_models::shared_folder,
        artcraft_launcher_ui_egui::font_store_folder,
    )?;
    artcraft_launcher_native::process::open(target.as_os_str())
}

fn resolve_open_target(
    folder: StorageFolder,
    apps_folder: Option<&str>,
    downloads: impl FnOnce() -> Result<PathBuf, String>,
    models: impl FnOnce() -> Option<PathBuf>,
    fonts: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    let target = match folder {
        StorageFolder::Cache => {
            let dir = downloads()?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir
        }
        StorageFolder::Apps => PathBuf::from(apps_folder.ok_or("no install folder is set")?),
        // Made only once agents are on, so it may not be there yet.
        StorageFolder::AgentWorkspace => {
            let dir = PathBuf::from(apps_folder.ok_or("no agent workspace is set")?);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir
        }
        // Asked again here, never taken from the page: the page only holds text to show.
        StorageFolder::Models => models().ok_or("no shared models folder is set")?,
        StorageFolder::Fonts => {
            let dir = fonts().ok_or("this computer has no shared font folder")?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir
        }
    };
    // Only a folder that is there: the path comes from a setting, and "open" would run a file.
    if !target.is_dir() {
        return Err(format!("{} isn't a folder", target.display()));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measurement_starts_only_when_none_runs_and_the_last_is_stale() {
        let fresh = Some(Duration::from_secs(1));
        assert!(due(false, true, None), "never measured");
        assert!(!due(false, true, fresh));
        assert!(due(false, false, fresh), "another app was installed");
        assert!(due(false, true, Some(FRESH_FOR + Duration::from_secs(1))));
        assert!(!due(true, false, None), "one worker at a time");
    }

    #[test]
    fn measuring_together_answers_for_every_item_in_its_own_order() {
        let items: Vec<u32> = (0..23).collect();
        assert_eq!(measured_together(&items, |item| item * 2), items.iter().map(|item| item * 2).collect::<Vec<_>>());
        assert!(measured_together(&[] as &[u32], |item| *item).is_empty());
    }

    #[test]
    fn moving_the_downloads_switches_the_launcher_and_empties_the_old_folder() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        std::fs::create_dir_all(&picked).unwrap();
        std::fs::create_dir_all(paths.default_downloads()).unwrap();
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();

        move_downloads(&paths, Some(&picked)).unwrap();
        assert!(paths.downloads().starts_with(&picked) && paths.downloads() != picked);
        assert_eq!(std::fs::read(paths.downloads().join("app.msi")).unwrap(), b"installer");
        assert!(!paths.default_downloads().join("app.msi").exists());

        assert!(move_downloads(&paths, Some(&root.path().join("missing"))).is_err());
        assert!(paths.downloads().join("app.msi").exists(), "a failed move changes nothing");
        move_downloads(&paths, None).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads());
        assert!(paths.downloads().join("app.msi").exists());
    }

    #[test]
    fn a_folder_that_holds_or_belongs_to_an_installed_app_is_not_taken_for_the_downloads() {
        use artcraft_launcher_native::manifest::{Manifest, Record};
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        std::fs::create_dir_all(paths.default_downloads()).unwrap();
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();
        // An app was moved into a folder that has the downloads folder's name.
        let picked = root.path().join("Big disk");
        let app = picked.join(artcraft_launcher_native::paths::DOWNLOADS_FOLDER).join("photocraft");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("photocraft.exe"), b"program").unwrap();
        let record = Record {
            version: "0.5.0".into(),
            kind: artcraft_launcher_core::PackageKind::PortableZip,
            path: app.join("photocraft.exe"),
            installed_at: 1,
            files: vec![],
            needs_root: false,
        };
        let mut manifest = Manifest::default();
        manifest.apps.insert("photocraft".into(), record);
        std::fs::create_dir_all(paths.manifest().parent().unwrap()).unwrap();
        manifest.save(&paths.manifest()).unwrap();

        // Around the app, and inside the app's own folder.
        for parent in [&picked, &app] {
            assert!(move_downloads(&paths, Some(parent)).is_err(), "{}", parent.display());
            assert_eq!(paths.downloads(), paths.default_downloads());
            assert!(paths.downloads().join("app.msi").exists(), "nothing was copied away");
            assert_eq!(std::fs::read_dir(&app).unwrap().count(), 1, "nothing was copied in");
        }
    }

    #[test]
    fn the_same_folder_under_another_spelling_is_not_moved_onto_itself() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        std::fs::create_dir_all(picked.join("inner")).unwrap();
        move_downloads(&paths, Some(&picked)).unwrap();
        let chosen = paths.downloads();
        std::fs::write(chosen.join("app.msi"), b"installer").unwrap();

        let mut aliases = vec![picked.join("inner").join("..")];
        if cfg!(windows) {
            aliases.push(root.path().join("BIG DISK"));
        }
        #[cfg(unix)]
        {
            aliases.push(root.path().join("link"));
            std::os::unix::fs::symlink(&picked, root.path().join("link")).unwrap();
        }
        for alias in aliases {
            move_downloads(&paths, Some(&alias)).unwrap();
            assert_eq!(std::fs::read(chosen.join("app.msi")).unwrap(), b"installer", "{} emptied the folder in use", alias.display());
            assert_eq!(paths.downloads(), chosen);
        }
    }

    #[test]
    fn going_back_to_the_default_folder_forgets_a_choice_whose_disk_is_away() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        std::fs::create_dir_all(&picked).unwrap();
        move_downloads(&paths, Some(&picked)).unwrap();
        let chosen = paths.downloads();

        // The disk goes away: the launcher falls back to its default folder.
        std::fs::remove_dir_all(&picked).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads());
        move_downloads(&paths, None).unwrap();
        // The disk comes back: the launcher stays where the person put it.
        std::fs::create_dir_all(&chosen).unwrap();
        assert_eq!(paths.downloads(), paths.default_downloads());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_destination_is_refused_before_anything_is_copied_into_it() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let (picked, theirs) = (root.path().join("Big disk"), root.path().join("their files"));
        for folder in [&picked, &theirs, &paths.default_downloads()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();
        std::os::unix::fs::symlink(&theirs, picked.join(artcraft_launcher_native::paths::DOWNLOADS_FOLDER)).unwrap();

        assert!(move_downloads(&paths, Some(&picked)).is_err());
        assert_eq!(std::fs::read_dir(&theirs).unwrap().count(), 0, "nothing was copied through the link");
        assert_eq!(paths.downloads(), paths.default_downloads());
    }

    #[test]
    fn the_downloads_are_not_moved_into_an_old_copy_waiting_to_be_removed() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let old_copy = root.path().join("Old disk").join("photocraft");
        std::fs::create_dir_all(old_copy.join("data")).unwrap();
        let mut manifest = artcraft_launcher_native::manifest::Manifest::default();
        relocate::keep(&mut manifest, &old_copy);
        manifest.save(&paths.manifest()).unwrap();

        assert!(move_downloads(&paths, Some(&old_copy.join("data"))).is_err());
        assert_eq!(paths.downloads(), paths.default_downloads());
        // A folder beside it is free.
        move_downloads(&paths, Some(&root.path().join("Old disk"))).unwrap();
    }

    #[test]
    fn a_different_file_already_at_the_destination_stops_the_move_and_keeps_the_download() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        let theirs = picked.join(artcraft_launcher_native::paths::DOWNLOADS_FOLDER);
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::create_dir_all(paths.default_downloads()).unwrap();
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();
        std::fs::write(theirs.join("app.msi"), b"something else").unwrap();

        assert!(move_downloads(&paths, Some(&picked)).is_err());
        assert_eq!(paths.downloads(), paths.default_downloads(), "the launcher still uses its folder");
        assert_eq!(std::fs::read(paths.downloads().join("app.msi")).unwrap(), b"installer");
        assert_eq!(std::fs::read(theirs.join("app.msi")).unwrap(), b"something else");
    }

    #[test]
    fn the_cache_is_not_moved_or_cleared_while_a_job_uses_it_and_no_job_starts_under_a_move() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        let picked = root.path().join("Big disk");
        std::fs::create_dir_all(&picked).unwrap();
        std::fs::create_dir_all(paths.default_downloads()).unwrap();
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();
        let info = StorageInfo::default();

        // An install or update holds the folder (the backend takes this when it admits a job).
        let job = cache_gate::enter(&paths).unwrap();
        assert!(info.move_cache_with(paths.clone(), Some(picked.clone()), |_| panic!("a refused move starts no worker")).is_err());
        assert!(info.clear_cache_in(&paths).is_err());
        assert!(!info.0.lock().unwrap().moving, "a refused move is not shown as running");
        assert_eq!(std::fs::read(paths.default_downloads().join("app.msi")).unwrap(), b"installer");
        assert_eq!(paths.downloads(), paths.default_downloads());
        drop(job);

        // The move holds it from before its worker starts until the worker is done.
        let mut worker = None;
        info.move_cache_with(paths.clone(), Some(picked), |work| worker = Some(work)).unwrap();
        assert!(cache_gate::enter(&paths).is_err(), "a job was admitted while the downloads were waiting to move");
        assert!(info.clear_cache_in(&paths).is_err());
        worker.unwrap()();
        assert_eq!(std::fs::read(paths.downloads().join("app.msi")).unwrap(), b"installer");
        assert!(cache_gate::enter(&paths).is_ok(), "the folder is free once the move is done");
    }

    #[test]
    fn only_a_windows_drive_has_a_short_name() {
        assert_eq!(drive_name(Path::new("/home/ana/Applications")), None);
        if cfg!(windows) {
            assert_eq!(drive_name(Path::new(r"D:\Apps\ArtCraft")).as_deref(), Some("D:"));
            assert_eq!(drive_name(Path::new(r"\\server\share\Apps")), None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn flatpak_storage_rejects_partial_local_size() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let files = root.path().join("files");
        std::fs::create_dir(&files).unwrap();
        std::fs::write(root.path().join("metadata"), b"metadata").unwrap();
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(&files).is_err();
        let bytes = measure_flatpak_bytes("app", None, |_, _| Some(root.path().into()), |_, _| Some(1234));
        std::fs::set_permissions(&files, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A privileged test runner may be able to read the directory anyway.
        assert_eq!(bytes, if unreadable { 1234 } else { 8 });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn flatpak_storage_uses_recorded_installation_and_falls_back_to_host_size() {
        let root = tempfile::tempdir().unwrap();
        let flatpak_root = root.path().join("flatpak");
        let commit_dir = flatpak_root.join("app/ai.storyteller.photocraft/x86_64/stable/abcdef");
        std::fs::create_dir_all(commit_dir.join("files")).unwrap();
        std::fs::write(commit_dir.join("files/photocraft"), vec![0u8; 4096]).unwrap();

        let branch_dir = flatpak_root.join("app/ai.storyteller.photocraft/x86_64/stable");
        std::os::unix::fs::symlink("abcdef", branch_dir.join("active")).unwrap();
        std::os::unix::fs::symlink("x86_64/stable", flatpak_root.join("app/ai.storyteller.photocraft/current")).unwrap();
        let active = flatpak_root.join("app/ai.storyteller.photocraft/current/active");

        // Local readable deployment: passes recorded installation and measures files locally.
        let mut saw_scope = None;
        let bytes = measure_flatpak_bytes(
            "ai.storyteller.photocraft",
            Some("extra"),
            |id, installation| {
                saw_scope = Some((id.to_owned(), installation.map(str::to_owned)));
                Some(active.clone())
            },
            |_, _| panic!("host size fallback is unnecessary when local deployment is readable"),
        );
        assert_eq!(bytes, 4096);
        assert_eq!(saw_scope, Some(("ai.storyteller.photocraft".into(), Some("extra".into()))));

        // Unreadable host deployment (e.g. `/var/lib/flatpak` from inside a Flatpak sandbox):
        // falls back to host `flatpak info <scope> --show-size`.
        let mut fallback_scope = None;
        let sandbox_bytes = measure_flatpak_bytes(
            "ai.storyteller.photocraft",
            Some("system"),
            |_, _| Some(root.path().join("unreadable-host-path")),
            |id, installation| {
                fallback_scope = Some((id.to_owned(), installation.map(str::to_owned)));
                Some(74_058_752)
            },
        );
        assert_eq!(sandbox_bytes, 74_058_752);
        assert_eq!(fallback_scope, Some(("ai.storyteller.photocraft".into(), Some("system".into()))));

        // Non-Flatpak relative locations never read relative to CWD.
        let non_flatpak = StorageApp {
            id: "photocraft".into(),
            location: "not-a-path".into(),
            source: artcraft_launcher_core::InstallSource::Launcher,
            installation: None,
        };
        assert_eq!(measure_app_bytes(&non_flatpak, root.path()), 0);
    }

    #[test]
    fn opening_the_fonts_folder_creates_it_on_a_fresh_install() {
        let root = tempfile::tempdir().unwrap();
        let fonts = root.path().join("craft-fonts");
        assert!(!fonts.exists());
        let resolved = resolve_open_target(StorageFolder::Fonts, None, || Err("unused".into()), || None, || Some(fonts.clone())).unwrap();
        assert_eq!(resolved, fonts);
        assert!(fonts.is_dir(), "Open fonts folder must create the shared font store folder when absent");
    }

    #[test]
    fn snapshot_caches_os_lookups_within_ttl_and_invalidates_on_changes() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(&root.path().join("launcher"));
        std::fs::create_dir_all(paths.default_downloads()).unwrap();
        std::fs::write(paths.default_downloads().join("app.msi"), b"installer").unwrap();
        let info = StorageInfo::default();
        let apps: Vec<StorageApp> = Vec::new();
        let t0 = Instant::now();
        let path_lookups = std::cell::Cell::new(0usize);
        let disk_lookups = std::cell::Cell::new(0usize);
        let pending_worker = std::cell::RefCell::new(None);

        let take = |apps: &[StorageApp], folder: Option<&str>, at: Instant| {
            info.snapshot_with(
                apps,
                folder,
                at,
                || {
                    path_lookups.set(path_lookups.get() + 1);
                    Some(paths.clone())
                },
                |_| {
                    disk_lookups.set(disk_lookups.get() + 1);
                    Some(Disk { name: None, free: 100, total: 200 })
                },
                |work| *pending_worker.borrow_mut() = Some(work),
            )
            .unwrap()
        };

        // First snapshot starts measurement and caches disk/path lookups.
        let first = take(&apps, Some("/apps-a"), t0);
        assert!(first.measuring);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (1, 1));

        // Repeated frame within TTL while worker runs reuses the resolved roots and disk capacity.
        let second = take(&apps, Some("/apps-a"), t0 + Duration::from_secs(1));
        assert!(second.measuring);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (1, 1));

        // Finishing the measurement worker invalidates the snapshot immediately.
        pending_worker.take().unwrap()();
        let after_measure = take(&apps, Some("/apps-a"), t0 + Duration::from_secs(1));
        assert!(!after_measure.measuring);
        assert_eq!(after_measure.cache_bytes, b"installer".len() as u64);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (2, 2));

        // Subsequent frames within TTL hit cache again.
        let cached = take(&apps, Some("/apps-a"), t0 + Duration::from_secs(2));
        assert!(!cached.measuring);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (2, 2));

        // Changing apps_folder invalidates immediately.
        let _ = take(&apps, Some("/apps-b"), t0 + Duration::from_secs(2));
        assert_eq!((path_lookups.get(), disk_lookups.get()), (3, 3));

        // TTL expiry triggers a fresh lookup.
        let t_expired = t0 + Duration::from_secs(2) + SNAPSHOT_FRESH_FOR + Duration::from_secs(1);
        let _ = take(&apps, Some("/apps-b"), t_expired);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (4, 4));

        // Clearing the cache invalidates immediately.
        info.clear_cache_in(&paths).unwrap();
        let after_clear = take(&apps, Some("/apps-b"), t_expired);
        assert!(after_clear.measuring);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (5, 5));
        pending_worker.take().unwrap()();
        let _ = take(&apps, Some("/apps-b"), t_expired);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (6, 6));

        // Starting a failed move invalidates immediately; finishing it delivers the error ONCE.
        let mut move_worker = None;
        info.move_cache_with(paths.clone(), Some(root.path().join("missing")), |work| move_worker = Some(work)).unwrap();
        let moving = take(&apps, Some("/apps-b"), t_expired);
        assert!(moving.cache_moving);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (7, 7));

        move_worker.take().unwrap()();
        let failed = take(&apps, Some("/apps-b"), t_expired);
        assert!(!failed.cache_moving);
        assert!(failed.cache_failure.is_some(), "move failure must be reported once");
        assert_eq!((path_lookups.get(), disk_lookups.get()), (8, 8));

        // Next frame within TTL hits cache and MUST NOT replay the one-shot move failure.
        let after_failure = take(&apps, Some("/apps-b"), t_expired);
        assert_eq!(after_failure.cache_failure, None);
        assert_eq!((path_lookups.get(), disk_lookups.get()), (8, 8));

        // Changing the installed apps list invalidates immediately and schedules measurement.
        pending_worker.take().unwrap()();
        let _ = take(&apps, Some("/apps-b"), t_expired);
        let lookups_before_app_change = (path_lookups.get(), disk_lookups.get());
        let with_app = vec![StorageApp {
            id: "photocraft".into(),
            location: root.path().join("photocraft").display().to_string(),
            source: artcraft_launcher_core::InstallSource::Launcher,
            installation: None,
        }];
        let _ = take(&with_app, Some("/apps-b"), t_expired);
        assert!(pending_worker.borrow().is_some(), "changing apps should schedule a new measurement");
        assert_eq!((path_lookups.get(), disk_lookups.get()), (lookups_before_app_change.0 + 1, lookups_before_app_change.1 + 1));
    }
}
