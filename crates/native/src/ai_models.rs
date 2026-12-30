//! The shared AI models folder, for Settings > Storage.
//!
//! The Craft apps keep one list of model folders in craft-ai's shared store, `connections.json`
//! in the AI folder. The launcher only reads that list to show where the models are.
//!
//! Invariants: read only. The launcher MUST NOT write the store or change a model file from
//! here: craft-ai owns both, and has no API to move a folder. A folder linked from another
//! program (`FolderOrigin::ComfyUi`) is that program's, so it is never shown as ours.

use std::path::PathBuf;

use craft_ai_core::{FolderOrigin, ModelFolder, StoreFile};

/// Replaces the default AI folder, as in craft-ai (headless runs, portable installs).
const DIR_ENV: &str = "CRAFT_AI_DIR";

/// The shared store's file. `over` is [`DIR_ENV`], `base` the system's local settings folder.
// shortcut: the same place as `craft_ai_native::paths::store_path`, written again here because
// that crate brings the keychain and encryption crates (36 packages) for this one path. Use
// craft-ai's own function once it is offered from a crate without them.
fn store_file(over: Option<PathBuf>, base: Option<PathBuf>) -> Option<PathBuf> {
    let dir = match over {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => base?.join("ArtCraft").join("ai"),
    };
    Some(dir.join("connections.json"))
}

/// The folder downloads go to: the person's default, or their first folder when none is marked.
fn chosen(store: &StoreFile) -> Option<&ModelFolder> {
    let mut own = store.model_folders.iter().filter(|folder| folder.origin == FolderOrigin::Chosen);
    own.clone().find(|folder| folder.default).or_else(|| own.next())
}

/// The shared store as it is on disk now. `None` when no app has written one yet, or it cannot
/// be read (a newer format, a broken file).
pub(crate) fn read_store() -> Option<StoreFile> {
    let file = store_file(std::env::var_os(DIR_ENV).map(PathBuf::from), dirs::config_local_dir())?;
    // The store is small by its own rule; a larger file is not one, so it is not read.
    if std::fs::metadata(&file).ok()?.len() > craft_ai_core::store::MAX_STORE_BYTES as u64 {
        return None;
    }
    StoreFile::parse(&std::fs::read_to_string(&file).ok()?).ok()
}

/// The shared models folder, when the person has one and it is on this disk. `None` when no app
/// has set one up yet, or the store cannot be read (a newer format, a broken file).
pub fn shared_folder() -> Option<PathBuf> {
    let store = read_store()?;
    let folder = PathBuf::from(&chosen(&store)?.path);
    (folder.is_absolute() && folder.is_dir()).then_some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, default: bool, origin: FolderOrigin) -> ModelFolder {
        ModelFolder { id: id.into(), label: id.into(), path: format!("/models/{id}"), default, origin, kinds: Default::default() }
    }

    #[test]
    fn the_store_is_in_the_ai_folder_unless_the_person_set_another() {
        let base = Some(PathBuf::from("/cfg"));
        assert_eq!(store_file(None, base.clone()), Some(PathBuf::from("/cfg").join("ArtCraft").join("ai").join("connections.json")));
        assert_eq!(store_file(Some(PathBuf::from("/x")), base.clone()), Some(PathBuf::from("/x").join("connections.json")));
        assert_eq!(store_file(Some(PathBuf::new()), base.clone()), store_file(None, base));
        assert_eq!(store_file(None, None), None);
    }

    #[test]
    fn the_persons_default_folder_wins_and_another_programs_folder_is_never_ours() {
        let mut store = StoreFile::default();
        assert!(chosen(&store).is_none());
        store.model_folders = vec![folder("comfy", true, FolderOrigin::ComfyUi)];
        assert!(chosen(&store).is_none());
        store.model_folders.push(folder("first", false, FolderOrigin::Chosen));
        assert_eq!(chosen(&store).map(|f| f.id.as_str()), Some("first"));
        store.model_folders.push(folder("big-disk", true, FolderOrigin::Chosen));
        assert_eq!(chosen(&store).map(|f| f.id.as_str()), Some("big-disk"));
    }
}
