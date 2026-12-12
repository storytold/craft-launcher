//! What Settings › General shows about this run: the folder the launcher's program is in, the
//! folder it writes its configuration and logs to, and who it is installed for.
//!
//! The paths shown are shortened at a root the person knows by name (`%LOCALAPPDATA%`,
//! `%ProgramFiles%`, `~`); the folders opened are always the full paths.

use std::path::{Path, PathBuf};

use artcraft_launcher_native::paths::Paths;
use artcraft_launcher_ui_egui::{Runtime, RuntimeFolder};

/// A folder the person knows by name, and that name.
type Root = (PathBuf, &'static str);

/// The roots a shown path is shortened at on this system, most specific first.
fn roots() -> Vec<Root> {
    let names: &[(&str, &str)] =
        if cfg!(windows) { &[("LOCALAPPDATA", "%LOCALAPPDATA%"), ("ProgramFiles", "%ProgramFiles%")] } else { &[("HOME", "~")] };
    names.iter().filter_map(|(var, alias)| Some((PathBuf::from(std::env::var_os(var).filter(|value| !value.is_empty())?), *alias))).collect()
}

/// `path` with the first root it is inside replaced by that root's name.
fn shorten(path: &Path, roots: &[Root]) -> String {
    for (root, alias) in roots {
        if let Ok(rest) = path.strip_prefix(root) {
            return if rest.as_os_str().is_empty() { (*alias).to_owned() } else { Path::new(alias).join(rest).display().to_string() };
        }
    }
    path.display().to_string()
}

/// Installed for this account only, when the program's folder says so: inside the account's own
/// folders is per user, inside Program Files is for everyone. Anywhere else is not guessed.
fn per_user(program: &Path, roots: &[Root]) -> Option<bool> {
    if !cfg!(windows) {
        return None;
    }
    roots.iter().find(|(root, _)| program.starts_with(root)).map(|(_, alias)| *alias == "%LOCALAPPDATA%")
}

/// `path` as the settings pages show it: shortened at a root the person knows by name.
pub fn shorten_known(path: &Path) -> String {
    shorten(path, &roots())
}

/// The facts for the card, or `None` when the launcher cannot name its own folders.
pub fn runtime() -> Option<Runtime> {
    let paths = Paths::new().ok()?;
    let program = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let roots = roots();
    Some(Runtime { program_folder: shorten(&program, &roots), logs_folder: shorten(&paths.logs(), &roots), per_user: per_user(&program, &roots) })
}

/// Shows the configuration or the log folder in the file manager.
pub fn open(folder: RuntimeFolder) -> Result<(), String> {
    let target = target_folder(folder, &Paths::new()?, super::settings_file::path(super::APP_ID).as_deref());
    artcraft_launcher_native::process::open(target.as_os_str())
}

fn target_folder(folder: RuntimeFolder, paths: &Paths, settings_path: Option<&Path>) -> PathBuf {
    match folder {
        RuntimeFolder::Config => settings_path.and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| paths.data.clone()),
        RuntimeFolder::Logs => paths.logs(),
    }
}

/// Asks where to save a copy of the settings file (`settings`) and writes it there. `Ok(false)`
/// when the person cancels. The copy is the file as last saved, so a change made in the last
/// seconds may not be in it.
pub fn export_settings(settings: &Path) -> Result<bool, String> {
    let Some(target) = rfd::FileDialog::new().set_file_name("artcraft-launcher-settings.ron").add_filter("RON", &["ron"]).save_file() else {
        return Ok(false);
    };
    copy_settings(settings, &target).map(|()| true)
}

/// Copies the settings file to `target`. It refuses the settings file itself as the target,
/// because a copy onto itself can leave the file empty.
fn copy_settings(settings: &Path, target: &Path) -> Result<(), String> {
    let same = match (settings.canonicalize(), target.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => settings == target,
    };
    if same {
        return Err("choose a different file: that is the settings file itself".into());
    }
    std::fs::copy(settings, target).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod export_tests {
    use super::copy_settings;

    #[test]
    fn a_copy_holds_the_settings_and_the_file_itself_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("app.ron");
        std::fs::write(&settings, "kept").unwrap();
        let copy = dir.path().join("copy.ron");
        copy_settings(&settings, &copy).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "kept");
        assert!(copy_settings(&settings, &settings).is_err());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "kept", "a refused export must leave the settings as they were");
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Root, shorten};

    fn roots() -> Vec<Root> {
        vec![(PathBuf::from("base").join("local"), "%LOCALAPPDATA%")]
    }

    #[test]
    fn a_path_inside_a_known_root_starts_with_that_roots_name() {
        let inside = Path::new("base").join("local").join("ArtCraft").join("logs");
        let shown = shorten(&inside, &roots());
        assert!(shown.starts_with("%LOCALAPPDATA%"), "{shown}");
        assert!(shown.ends_with("logs"), "{shown}");
        assert!(!shown.contains("base"), "{shown}");
    }

    #[test]
    fn a_path_outside_every_root_is_shown_whole() {
        // `localhost` only shares a prefix of the name with the root, not the folder.
        let outside = Path::new("base").join("localhost").join("logs");
        assert_eq!(shorten(&outside, &roots()), outside.display().to_string());
    }

    #[test]
    fn config_folder_opens_the_settings_files_directory() {
        let root = tempfile::tempdir().unwrap();
        let paths = artcraft_launcher_native::paths::Paths::under(&root.path().join("artcraft-launcher"));
        let eframe_dir = root.path().join("ai.storyteller.artcraft-launcher");
        let app_ron = eframe_dir.join("app.ron");
        assert_eq!(super::target_folder(super::RuntimeFolder::Config, &paths, Some(&app_ron)), eframe_dir);
        assert_eq!(super::target_folder(super::RuntimeFolder::Config, &paths, None), paths.data);
        assert_eq!(super::target_folder(super::RuntimeFolder::Logs, &paths, Some(&app_ron)), paths.logs());
    }
}
