//! The folder agents work in (Settings > MCP connections > Agent workspace).
//!
//! The launcher passes it to every app's `mcp` command as both automation roots, so the app opens
//! and saves files for agents only inside it. By default it is `Documents/ArtCraft/Agents`, with a
//! folder of its own in it for each app (the apps' own default, `Documents/ArtCraft/Agents/<App>`).
//!
//! Invariants: the choice is kept in `workspace.json` beside the app list. A missing file, one that
//! cannot be read and a folder that is not absolute all mean the default, which is the narrowest
//! choice. An app refuses to start when a root does not exist, so the folders are made before the
//! app list names them.

use std::path::{Path, PathBuf};

use craft_ai_agents::AppEntry;
use serde::{Deserialize, Serialize};

const FILE: &str = "workspace.json";
/// Largest choice read; anything bigger is not ours.
const MAX_BYTES: u64 = 64 << 10;

/// The person's choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// The chosen folder; `None` is the default one.
    pub folder: Option<PathBuf>,
    /// Each app works in a folder of its own inside it, named after the app.
    pub per_app: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        Self { folder: None, per_app: true }
    }
}

/// `Documents/ArtCraft/Agents`, with the home folder's `Documents` where the system names none.
fn default_folder() -> Option<PathBuf> {
    let documents = dirs::document_dir().or_else(|| dirs::home_dir().map(|home| home.join("Documents")))?;
    Some(documents.join("ArtCraft").join("Agents"))
}

impl Workspace {
    /// The folder in use, before each app's own one.
    pub fn root(&self) -> Option<PathBuf> {
        self.folder.clone().or_else(default_folder)
    }

    /// The folder the app called `name` works in.
    fn folder_for(&self, name: &str) -> Option<PathBuf> {
        self.root().map(|root| if self.per_app { root.join(name) } else { root })
    }

    /// The `flatpak run` option that shows the app called `name` its folder.
    #[cfg(any(test, target_os = "linux"))]
    pub fn flatpak_arg(&self, name: &str) -> Option<String> {
        self.folder_for(name)?.to_str().map(filesystem_arg)
    }

    /// `services` with their automation roots, each folder made if it is missing. An app whose
    /// folder cannot be used is left out, because it could only fail to start; the first reason
    /// comes back beside the others.
    pub fn apply(&self, services: &[AppEntry]) -> (Vec<AppEntry>, Option<String>) {
        let mut problem = None;
        let apps = services
            .iter()
            .filter_map(|app| match self.ready_folder(&app.name) {
                Ok(folder) => Some(with_roots(app, &folder)),
                Err(e) => {
                    problem.get_or_insert(e);
                    None
                }
            })
            .collect();
        (apps, problem)
    }

    /// Whether every app of `services` can work here, with the folders made. The workspace itself is
    /// checked too: there may be no app yet.
    pub fn check(&self, services: &[AppEntry]) -> Result<(), String> {
        ready(self.root())?;
        self.apply(services).1.map_or(Ok(()), Err)
    }

    /// The folder of the app called `name`, there and as text.
    fn ready_folder(&self, name: &str) -> Result<String, String> {
        ready(self.folder_for(name))
    }
}

/// `folder`, made if it is missing, as text.
fn ready(folder: Option<PathBuf>) -> Result<String, String> {
    let folder = folder.ok_or("couldn't find the Documents folder for the agent workspace")?;
    std::fs::create_dir_all(&folder).map_err(|e| format!("couldn't create the agent workspace {} ({e})", folder.display()))?;
    // The app list is JSON text: a path it cannot hold exactly would name another folder.
    let path = folder.to_str().ok_or_else(|| format!("the agent workspace {} has a name apps can't be given", folder.display()))?;
    Ok(path.to_owned())
}

/// `flatpak run`'s option to share `folder`, in which `:` starts a suffix such as `:ro`.
fn filesystem_arg(folder: &str) -> String {
    format!("--filesystem={}", folder.replace('\\', "\\\\").replace(':', "\\:"))
}

/// `app` with `folder` as its read and its write root, after its `mcp` command.
fn with_roots(app: &AppEntry, folder: &str) -> AppEntry {
    let mut app = app.clone();
    // `flatpak run <options> <package> mcp`: the sandbox sees the folder only when it is shared.
    if app.args.first().is_some_and(|arg| arg == "run") {
        let package = app.args.len().saturating_sub(2);
        app.args.insert(package, filesystem_arg(folder));
    }
    app.args.extend(["--automation-read-root", folder, "--automation-write-root", folder].map(str::to_owned));
    app
}

/// The choice saved in `dir`. A folder that is not absolute counts as none chosen, so what
/// Settings shows is what is used; the other part of the choice is kept.
pub fn load(dir: &Path) -> Workspace {
    let file = dir.join(FILE);
    let readable = std::fs::metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_BYTES);
    let saved = readable.then(|| std::fs::read(&file).ok()).flatten().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let mut workspace: Workspace = saved.unwrap_or_default();
    workspace.folder = workspace.folder.filter(|folder| folder.is_absolute());
    workspace
}

/// Save the choice in `dir` (made if missing), replaced in one step.
pub fn save(dir: &Path, workspace: &Workspace) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    let text = serde_json::to_string_pretty(workspace).map_err(|e| e.to_string())?;
    crate::paths::write_atomic(&dir.join(FILE), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, args: &[&str]) -> AppEntry {
        AppEntry { id: name.to_lowercase(), name: name.into(), command: "/bin/cli".into(), args: args.iter().map(|a| (*a).to_owned()).collect() }
    }

    /// The value after `flag`.
    fn root<'a>(app: &'a AppEntry, flag: &str) -> &'a Path {
        let at = app.args.iter().position(|arg| arg == flag).unwrap();
        Path::new(&app.args[at + 1])
    }

    #[test]
    fn every_app_gets_an_existing_folder_as_both_roots() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not made yet");
        let services = [entry("PhotoCraft", &["mcp"]), entry("VectorCraft", &["mcp"])];
        let mut workspace = Workspace { folder: Some(folder.clone()), per_app: true };
        let own = workspace.apply(&services).0;
        for app in &own {
            assert_eq!(app.args[0], "mcp");
            let read = root(app, "--automation-read-root");
            assert!(read.is_dir() && read.starts_with(&folder) && read != folder, "{read:?}");
            assert_eq!(read, root(app, "--automation-write-root"));
        }
        assert_ne!(root(&own[0], "--automation-read-root"), root(&own[1], "--automation-read-root"));
        workspace.per_app = false;
        for app in workspace.apply(&services).0 {
            assert_eq!(root(&app, "--automation-read-root"), folder);
        }
    }

    #[test]
    fn a_flatpak_app_is_shown_the_folder_before_its_package_name() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace { folder: Some(dir.path().to_owned()), per_app: true };
        let app = entry("PhotoCraft", &["run", "--user", "--command=photocraft-cli", "ai.storyteller.photocraft", "mcp"]);
        let args = workspace.apply(&[app]).0.remove(0).args;
        let at = |wanted: &str| args.iter().position(|arg| arg.starts_with(wanted)).unwrap();
        assert!(at("run") < at("--filesystem=") && at("--filesystem=") < at("ai.storyteller"), "{args:?}");
        assert!(args.contains(&workspace.flatpak_arg("PhotoCraft").unwrap()), "the window is shown the same folder: {args:?}");
        assert!(at("mcp") < at("--automation-read-root"), "{args:?}");
    }

    #[test]
    fn an_app_whose_folder_cannot_be_made_leaves_the_others_listed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("FilmCraft"), []).unwrap();
        let workspace = Workspace { folder: Some(dir.path().to_owned()), per_app: true };
        let (apps, problem) = workspace.apply(&[entry("FilmCraft", &["mcp"]), entry("PhotoCraft", &["mcp"])]);
        assert_eq!(apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), ["PhotoCraft"]);
        assert!(problem.unwrap().contains("FilmCraft"));
        assert!(workspace.check(&[entry("FilmCraft", &["mcp"])]).is_err());
        assert!(workspace.check(&[]).is_ok());
        let blocked = Workspace { folder: Some(dir.path().join("FilmCraft")), per_app: true };
        assert!(blocked.check(&[]).is_err(), "refused with no app installed too");
    }

    #[test]
    fn the_choice_is_kept_and_a_broken_one_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Workspace::default());
        let chosen = Workspace { folder: Some(dir.path().join("work")), per_app: false };
        save(dir.path(), &chosen).unwrap();
        assert_eq!(load(dir.path()), chosen);
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        assert_eq!(load(dir.path()), Workspace::default());
        // A relative folder would depend on where the gateway was started.
        std::fs::write(dir.path().join(FILE), r#"{"folder":"work","per_app":false}"#).unwrap();
        assert_eq!(load(dir.path()), Workspace { folder: None, per_app: false });
    }
}
