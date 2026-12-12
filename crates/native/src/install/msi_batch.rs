//! Package checks and command-line arguments for batched Windows installs.

#![cfg_attr(not(windows), allow(dead_code))]

use std::path::Path;

use super::MsiScope;

/// `path` as text that can sit inside quotes on a command line.
pub(super) fn text(path: &Path) -> Result<&str, String> {
    let text = path.to_str().ok_or("unusual characters in a path")?;
    if text.chars().any(|c| c == '"' || c.is_control()) {
        return Err(format!("couldn't use {text}: the path contains invalid characters"));
    }
    Ok(text)
}

#[derive(Clone, Copy)]
pub(super) enum Ui {
    Progress,
    /// /qn suppresses the elevation prompt too. The caller must arrange any required consent.
    Background,
}

impl Ui {
    pub(super) fn argument(self) -> &'static str {
        match self {
            Self::Progress => "/passive",
            Self::Background => "/qn",
        }
    }
}

/// The `msiexec` arguments for one package, including its UI mode and the destination and scope
/// already resolved by the Launcher.
pub(super) fn line(msi: &Path, destination: Option<&Path>, scope: Option<MsiScope>, ui: Ui) -> Result<String, String> {
    let msi = super::msi_path(msi)?;
    let log = super::msi_log(&msi);
    let mode = ui.argument();
    let mut line = format!("/i \"{}\" {mode} /norestart /l*v \"{}\"", text(&msi)?, text(&log)?);
    if matches!(ui, Ui::Background) {
        line.push_str(" MSIRESTARTMANAGERCONTROL=DisableShutdown MSIDISABLERMRESTART=1");
    }
    if let Some(folder) = destination {
        line.push(' ');
        line.push_str(&super::msi_folder_argument(folder)?);
    }
    for argument in super::msi_scope_arguments(scope) {
        line.push(' ');
        line.push_str(argument);
    }
    Ok(line)
}

/// A checked package, kept exactly as checked until its installer runs.
///
/// The download is checked against its release checksum before it is renamed into the download
/// folder, but an elevated session runs it later from that user-writable folder. The prompt for
/// the session names the launcher, not the package's publisher, so a file swapped in between would go
/// unnoticed (CWE-367). Holding the file open while sharing only reading stops anyone changing,
/// moving or deleting it; hashing it again through that handle proves the held bytes are the
/// checked ones. `msiexec` can still open it to read.
#[cfg(windows)]
pub(super) struct Held {
    _file: std::fs::File,
}

/// Opens `msi` so that it cannot be changed, moved or deleted while held, and checks that it still
/// has the `sha256` it was downloaded against. A symbolic link is refused: a held link can still
/// be pointed at another file.
#[cfg(windows)]
pub(super) fn hold(msi: &Path, sha256: &str) -> Result<Held, String> {
    use std::os::windows::fs::OpenOptionsExt;

    use sha2::{Digest, Sha256};

    /// Others may read the file, but not write, rename or delete it.
    const FILE_SHARE_READ: u32 = 0x1;
    /// Opens a link itself instead of the file it points at.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut file = std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(msi)
        .map_err(|e| format!("couldn't keep the checked package {} safe until it is installed ({e})", msi.display()))?;
    if file.metadata().map_err(|e| format!("couldn't read {} ({e})", msi.display()))?.file_type().is_symlink() {
        return Err(format!("{} is a link, so it wasn't installed.", msi.display()));
    }
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| format!("couldn't read {} ({e})", msi.display()))?;
    let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if !digest.eq_ignore_ascii_case(sha256.trim()) {
        return Err(format!("{} changed after it was checked, so it wasn't installed. Try again.", msi.display()));
    }
    Ok(Held { _file: file })
}

#[cfg(windows)]
impl Held {
    /// A file already opened for reading only (no re-check): the batch session's manifest, held
    /// the same way its packages are (see [`hold`]).
    #[cfg(windows)]
    pub(super) fn keep(file: std::fs::File) -> Held {
        Held { _file: file }
    }
}

#[cfg(test)]
mod tests;
