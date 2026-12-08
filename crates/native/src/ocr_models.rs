//! The shared OCR folder: listing, installing and removing OCR packs
//! ([`artcraft_launcher_core::ocr`], craft-launcher#1821).
//!
//! An install downloads every file into a hidden staging folder beside the pack's, checks each
//! file's SHA-256, writes the manifest last and only then moves the folder into place, so an app
//! never sees a half-written pack. Removing deletes only a folder that holds a manifest naming it.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::ocr::{
    FOLDER_ENV, Installed, MANIFEST_FILE, MAX_MANIFEST_BYTES, Pack, PackFile, SHARED_FOLDER, parse_manifest, valid_name,
};

/// Most pack folders read in one listing.
const MAX_PACKS: usize = 512;

/// The shared OCR folder: [`FOLDER_ENV`] when it names an absolute folder, else
/// `artcraft/ocr-models` under the per-user data folder. `None` where there is neither.
pub fn shared_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(FOLDER_ENV).map(PathBuf::from).filter(|d| d.is_absolute()) {
        return Some(dir);
    }
    let mut dir = dirs::data_local_dir()?;
    dir.extend(SHARED_FOLDER);
    Some(dir)
}

/// One pack folder in the shared folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub folder: PathBuf,
    /// The manifest, or why it couldn't be read.
    pub manifest: Result<Installed, String>,
    /// Why apps skip the pack although its manifest reads: a file it lists is missing.
    pub problem: Option<String>,
    /// Bytes in the folder's plain files (links are not followed or counted).
    pub size: u64,
}

/// The pack folders in `dir`, sorted by folder name. A missing `dir` is an empty list. Hidden
/// folders (staging and leftovers) and links are skipped; a folder without a manifest is an
/// unfinished install and is skipped too. A folder that can't be read, or whose manifest lists a
/// file that isn't there, is listed with the reason apps skip it, never left out.
pub fn list(dir: &Path) -> Result<Vec<Found>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("couldn't read {} ({e})", dir.display())),
    };
    let mut found = Vec::new();
    for entry in entries.take(MAX_PACKS.saturating_mul(4)) {
        // An entry without a name could be any pack, so the whole listing is refused.
        let entry = entry.map_err(|e| format!("couldn't read {} ({e})", dir.display()))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let folder = entry.path();
        let manifest = match entry.file_type() {
            Ok(kind) if !kind.is_dir() => continue,
            Ok(_) => match std::fs::symlink_metadata(folder.join(MANIFEST_FILE)) {
                Ok(meta) if meta.is_file() => read_pack(&folder, name),
                Ok(_) => Err(format!("{MANIFEST_FILE} is not a plain file")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => Err(format!("couldn't read {} ({e})", folder.display())),
            },
            Err(e) => Err(format!("couldn't read {} ({e})", folder.display())),
        };
        let problem = manifest.as_ref().ok().and_then(|m| missing_file(&folder, m));
        found.push(Found { size: folder_size(&folder), folder, manifest, problem });
        if found.len() >= MAX_PACKS {
            break;
        }
    }
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    Ok(found)
}

/// The manifest of the pack folder `name`, once it names that folder.
fn read_pack(folder: &Path, name: &str) -> Result<Installed, String> {
    let manifest = read_manifest(&folder.join(MANIFEST_FILE))?;
    if manifest.name != name {
        return Err(format!("the manifest names {:?}, not its folder {name:?}", manifest.name));
    }
    Ok(manifest)
}

/// Why apps would skip the pack in `folder`: the first file its manifest lists that isn't there as
/// a plain file. Contents aren't hashed here: apps check them before reading, and the listing stays
/// quick.
fn missing_file(folder: &Path, manifest: &Installed) -> Option<String> {
    manifest.files.iter().find_map(|(path, _)| match std::fs::symlink_metadata(folder.join(path)) {
        Ok(meta) if meta.is_file() => None,
        Ok(_) => Some(format!("{path} is not a plain file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(format!("{path} is missing")),
        Err(e) => Some(format!("couldn't read {path} ({e})")),
    })
}

fn read_manifest(path: &Path) -> Result<Installed, String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_string(&mut text))
        .map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
    parse_manifest(&text)
}

/// Bytes in the plain files under `folder`, two levels deep at most; links are not followed.
fn folder_size(folder: &Path) -> u64 {
    fn walk(dir: &Path, depth: u8) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        entries.flatten().take(4096).fold(0u64, |sum, entry| match entry.file_type() {
            Ok(t) if t.is_file() => sum.saturating_add(entry.metadata().map_or(0, |m| m.len())),
            Ok(t) if t.is_dir() && depth > 0 => sum.saturating_add(walk(&entry.path(), depth - 1)),
            _ => sum,
        })
    }
    walk(folder, 2)
}

/// Installs `pack` into `dir`, replacing a folder of the same name. `fetch(file, dest)` writes one
/// file to `dest` (the backend downloads it there, checking its size and SHA-256); the file's
/// SHA-256 is checked again here before anything moves into place.
pub fn install(dir: &Path, pack: &Pack, mut fetch: impl FnMut(&PackFile, &Path) -> Result<(), String>) -> Result<(), String> {
    if !valid_name(pack.name) {
        return Err(format!("{:?} is not a valid pack name", pack.name));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create {} ({e})", dir.display()))?;
    let staging = dir.join(format!(".{}.installing", pack.name));
    remove_tree(&staging)?;
    std::fs::create_dir_all(&staging).map_err(|e| format!("couldn't create {} ({e})", staging.display()))?;
    let result = (|| {
        for file in pack.files {
            let dest = staging.join(file.path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("couldn't create {} ({e})", parent.display()))?;
            }
            fetch(file, &dest)?;
            let got = crate::http::sha256_file(&dest)?;
            if !got.eq_ignore_ascii_case(file.sha256) {
                return Err(format!("{} failed its check: expected SHA-256 {}, got {got}", file.path, file.sha256));
            }
        }
        // Last: an app only offers a folder that has its manifest.
        std::fs::write(staging.join(MANIFEST_FILE), pack.manifest()).map_err(|e| format!("couldn't write the manifest ({e})"))?;
        let target = dir.join(pack.name);
        // A name nothing has, so an earlier copy that couldn't be deleted (a file another app
        // still has open, or something that isn't a folder) never blocks a replace.
        let old = unused_path(dir, &format!(".{}.old", pack.name))?;
        if target.exists() {
            std::fs::rename(&target, &old).map_err(|e| format!("couldn't move the installed {} aside ({e})", pack.name))?;
        }
        if let Err(e) = std::fs::rename(&staging, &target) {
            // Put the old copy back so the pack is never simply gone.
            let _ = std::fs::rename(&old, &target);
            return Err(format!("couldn't move {} into place ({e})", pack.name));
        }
        Ok(())
    })();
    match result {
        // The new pack is in place. Deleting the old copies is tidying, not part of the install:
        // what can't go now stays hidden, and the next install tries again.
        Ok(()) => sweep_old_copies(dir, pack.name),
        Err(_) => {
            let _ = remove_tree(&staging);
        }
    }
    result
}

/// `dir/base`, or the first of `dir/base-1`, `dir/base-2`… that nothing has. A name the system
/// can't check counts as free, and the move into it then reports why.
fn unused_path(dir: &Path, base: &str) -> Result<PathBuf, String> {
    std::iter::once(dir.join(base))
        .chain((1..=u32::MAX).map(|n| dir.join(format!("{base}-{n}"))))
        .find(|path| std::fs::symlink_metadata(path).is_err())
        .ok_or_else(|| format!("no free name for {base} in {}", dir.display()))
}

/// Deletes what [`unused_path`] named for the pack `name`'s old copies, as far as it can.
fn sweep_old_copies(dir: &Path, name: &str) {
    let base = format!(".{name}.old");
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten().take(4096) {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else { continue };
        let ours = file_name == base
            || file_name
                .strip_prefix(&base)
                .and_then(|r| r.strip_prefix('-'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if ours {
            let path = entry.path();
            let _ =
                if entry.file_type().is_ok_and(|t| t.is_dir()) { remove_tree(&path) } else { std::fs::remove_file(&path).map_err(|e| e.to_string()) };
        }
    }
}

/// Removes the pack folder `name` from `dir` and returns the bytes freed. Refuses a name that
/// isn't a pack name and a folder without a manifest naming it, so nothing else is ever deleted.
pub fn remove(dir: &Path, name: &str) -> Result<u64, String> {
    if !valid_name(name) {
        return Err(format!("{name:?} is not a pack name"));
    }
    let folder = dir.join(name);
    if !std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
        return Err(format!("{name} is not installed"));
    }
    match read_manifest(&folder.join(MANIFEST_FILE)) {
        Ok(m) if m.name == name => {}
        _ => return Err(format!("{} has no manifest naming it, so it was left alone", folder.display())),
    }
    let size = folder_size(&folder);
    remove_tree(&folder)?;
    Ok(size)
}

fn remove_tree(path: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("couldn't remove {} ({e})", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::ocr::PackState;

    const BYTES: &[u8] = b"model bytes";
    // Not the SHA-256 of BYTES.
    const WRONG_SHA: &str = "0b8fa4c9ad8bd2b1bd5b5bd8f2bbcee81a3b4d0b6ed5c9bfde7d0e7fd2b4f1e6";

    fn pack(sha256: &'static str) -> Pack {
        Pack {
            name: "test-pack",
            engine: "ocrs",
            label: "Test",
            languages: &["en"],
            version: "1",
            licence: "MIT",
            creator: "tests",
            files: Box::leak(Box::new([PackFile { path: "sub/model.onnx", url: "https://example.invalid/model.onnx", size: 11, sha256 }])),
        }
    }

    fn real_sha() -> &'static str {
        Box::leak(crate::http::hex(&<sha2::Sha256 as sha2::Digest>::digest(BYTES)).into_boxed_str())
    }

    fn write_bytes(bytes: &'static [u8]) -> impl FnMut(&PackFile, &Path) -> Result<(), String> {
        move |_, dest| std::fs::write(dest, bytes).map_err(|e| e.to_string())
    }

    #[test]
    fn an_install_lists_as_installed_and_a_remove_frees_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let pack = pack(real_sha());
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        let found = list(dir.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        let installed = found[0].manifest.as_ref().unwrap();
        assert_eq!(pack.state(Some(installed)), PackState::Installed);
        assert!(found[0].size >= BYTES.len() as u64);
        assert!(remove(dir.path(), pack.name).unwrap() >= BYTES.len() as u64);
        assert!(list(dir.path()).unwrap().is_empty());
        assert_ne!(WRONG_SHA, real_sha(), "the fixture's wrong digest must stay wrong");
    }

    #[test]
    fn a_file_that_fails_its_check_leaves_no_pack_and_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let good = pack(real_sha());
        install(dir.path(), &good, write_bytes(BYTES)).unwrap();
        let err = install(dir.path(), &pack(WRONG_SHA), write_bytes(BYTES)).unwrap_err();
        assert!(err.contains("model.onnx") && err.contains(WRONG_SHA), "{err}");
        let found = list(dir.path()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(good.state(found[0].manifest.as_ref().ok()), PackState::Installed, "the earlier install must survive a failed one");
        let leftovers: Vec<_> =
            std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_folder_without_its_manifest_is_neither_listed_nor_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("half-done")).unwrap();
        std::fs::write(dir.path().join("half-done/model.onnx"), BYTES).unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
        assert!(remove(dir.path(), "half-done").is_err());
        assert!(dir.path().join("half-done/model.onnx").is_file(), "remove must not delete a folder that isn't a pack");
        for name in ["..", "../x", "", ".hidden", "a/b"] {
            assert!(remove(dir.path(), name).is_err(), "{name:?} was accepted");
        }
    }

    #[test]
    fn a_manifest_that_names_another_folder_is_reported_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), &pack(real_sha()), write_bytes(BYTES)).unwrap();
        std::fs::rename(dir.path().join("test-pack"), dir.path().join("renamed")).unwrap();
        let found = list(dir.path()).unwrap();
        assert!(found[0].manifest.as_ref().is_err_and(|e| e.contains("renamed")), "{found:?}");
        assert!(remove(dir.path(), "renamed").is_err());
    }

    #[test]
    fn a_pack_missing_a_listed_file_is_reported_and_can_still_be_replaced_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let pack = pack(real_sha());
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        std::fs::remove_file(dir.path().join("test-pack/sub/model.onnx")).unwrap();
        let found = list(dir.path()).unwrap();
        assert!(
            found[0].problem.as_ref().is_some_and(|e| e.contains("sub/model.onnx")),
            "a pack apps would skip must not list as installed: {found:?}"
        );
        assert!(found[0].manifest.is_ok(), "its manifest still reads, so the page can offer to remove it");
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        let found = list(dir.path()).unwrap();
        assert_eq!(found[0].problem, None, "installing again repairs it");
        assert_eq!(pack.state(found[0].manifest.as_ref().ok()), PackState::Installed);
        std::fs::remove_file(dir.path().join("test-pack/sub/model.onnx")).unwrap();
        assert!(remove(dir.path(), pack.name).is_ok(), "a damaged pack can still be removed");
    }

    #[test]
    fn an_old_copy_that_cannot_be_deleted_neither_fails_the_install_nor_blocks_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let pack = pack(real_sha());
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        // Something that isn't a folder where the old copy would go.
        std::fs::write(dir.path().join(".test-pack.old"), b"not a folder").unwrap();
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The installed copy's files can't be deleted once it moves aside, like files another
            // app still has open on Windows.
            let sub = dir.path().join("test-pack/sub");
            std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
            let replaced = install(dir.path(), &pack, write_bytes(BYTES));
            let again = install(dir.path(), &pack, write_bytes(BYTES));
            for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
                let _ = std::fs::set_permissions(entry.path().join("sub"), std::fs::Permissions::from_mode(0o755));
            }
            assert_eq!(replaced, Ok(()), "the new pack was in place, so the install succeeded");
            assert_eq!(again, Ok(()), "a stuck old copy must not block the next replace");
        }
        assert_eq!(pack.state(list(dir.path()).unwrap()[0].manifest.as_ref().ok()), PackState::Installed);
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        let leftovers: Vec<_> =
            std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
        assert!(leftovers.is_empty(), "old copies are deleted once they can be: {leftovers:?}");
    }

    #[test]
    fn a_replace_finds_a_free_name_past_a_thousand_taken_ones() {
        let dir = tempfile::tempdir().unwrap();
        let pack = pack(real_sha());
        install(dir.path(), &pack, write_bytes(BYTES)).unwrap();
        std::fs::write(dir.path().join(".test-pack.old"), b"taken").unwrap();
        for n in 1..=1000 {
            std::fs::write(dir.path().join(format!(".test-pack.old-{n}")), b"taken").unwrap();
        }
        assert_eq!(install(dir.path(), &pack, write_bytes(BYTES)), Ok(()), "the old copy needs a name nothing has");
    }

    #[cfg(unix)]
    #[test]
    fn a_pack_folder_that_cannot_be_read_is_listed_with_why_not_left_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), &pack(real_sha()), write_bytes(BYTES)).unwrap();
        let folder = dir.path().join("test-pack");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::symlink_metadata(folder.join(MANIFEST_FILE)).is_ok();
        let found = list(dir.path());
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return; // Running as a user that permissions don't stop.
        }
        let found = found.unwrap();
        assert_eq!(found.len(), 1, "an unreadable pack must not vanish from the list");
        assert!(found[0].manifest.is_err(), "{found:?}");
    }
}
