//! Which installed apps AI agents may use (Settings > AI agents > App access).
//!
//! The choice is kept in `access.json` beside the app list. The app list the gateway reads names
//! only the apps the choice allows, so an app left out cannot be reached.
//!
//! Invariants: no file means every app (the behaviour before this choice existed). A file that
//! is there but cannot be read allows no app: a person who limited access must never get every
//! app back because the file broke.

use std::path::Path;

use craft_ai_agents::AppEntry;
use serde::{Deserialize, Serialize};

const FILE: &str = "access.json";
/// Largest choice read; anything bigger is not ours.
const MAX_BYTES: u64 = 64 << 10;

/// The person's choice: every installed app, or only the ones named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// Every installed app, with the ones installed later.
    pub all: bool,
    /// The app ids allowed while `all` is off.
    #[serde(default)]
    pub apps: Vec<String>,
}

impl Default for Access {
    fn default() -> Self {
        Self { all: true, apps: Vec::new() }
    }
}

impl Access {
    /// A choice from the UI: only ids an agent could name, each once, no more than a list holds.
    pub fn new(all: bool, apps: Vec<String>) -> Self {
        let mut kept: Vec<String> = Vec::new();
        for id in apps {
            if craft_ai_agents::valid_id(&id) && !kept.contains(&id) && kept.len() < craft_ai_agents::MAX_APPS {
                kept.push(id);
            }
        }
        Self { all, apps: kept }
    }

    pub fn allows(&self, id: &str) -> bool {
        self.all || self.apps.iter().any(|allowed| allowed == id)
    }

    /// The apps of `services` the choice allows, in their order.
    pub fn filter(&self, services: &[AppEntry]) -> Vec<AppEntry> {
        services.iter().filter(|app| self.allows(&app.id)).cloned().collect()
    }
}

/// The choice saved in `dir`.
pub fn load(dir: &Path) -> Access {
    let file = dir.join(FILE);
    let none = Access { all: false, apps: Vec::new() };
    match std::fs::metadata(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Access::default(),
        Ok(meta) if meta.len() <= MAX_BYTES => {
            std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice::<Access>(&bytes).ok()).map_or(none, |a| Access::new(a.all, a.apps))
        }
        _ => none,
    }
}

/// Save the choice in `dir` (made if missing), replaced in one step.
pub fn save(dir: &Path, access: &Access) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    let text = serde_json::to_string_pretty(access).map_err(|e| e.to_string())?;
    crate::paths::write_atomic(&dir.join(FILE), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> AppEntry {
        AppEntry { id: id.into(), name: id.into(), command: std::path::PathBuf::from("/bin").join(id), args: vec!["mcp".into()] }
    }

    #[test]
    fn no_file_allows_every_app_and_a_broken_file_allows_none() {
        let dir = tempfile::tempdir().unwrap();
        let apps = [entry("photocraft"), entry("wordcraft")];
        assert_eq!(load(dir.path()).filter(&apps).len(), 2);
        std::fs::write(dir.path().join(FILE), b"{ not json").unwrap();
        assert!(load(dir.path()).filter(&apps).is_empty(), "a limit that cannot be read must not become every app");
    }

    #[test]
    fn a_saved_choice_reads_back_and_leaves_out_the_other_apps() {
        let dir = tempfile::tempdir().unwrap();
        let chosen = Access::new(false, vec!["wordcraft".into(), "wordcraft".into(), "Bad Id".into()]);
        save(dir.path(), &chosen).unwrap();
        let back = load(dir.path());
        assert_eq!(back.apps, ["wordcraft"], "each id once, and only ids an agent could name");
        let apps = [entry("photocraft"), entry("wordcraft"), entry("new-app")];
        let ids: Vec<_> = back.filter(&apps).into_iter().map(|app| app.id).collect();
        assert_eq!(ids, ["wordcraft"], "an app installed later stays off");
        save(dir.path(), &Access::new(true, back.apps)).unwrap();
        assert_eq!(load(dir.path()).filter(&apps).len(), 3);
    }
}
