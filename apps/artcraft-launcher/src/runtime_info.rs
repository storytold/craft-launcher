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
    let paths = Paths::new()?;
    let target = match folder {
        RuntimeFolder::Config => paths.data,
        RuntimeFolder::Logs => paths.logs(),
    };
    artcraft_launcher_native::process::open(target.as_os_str())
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
}
