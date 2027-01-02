//! Background MSI removals use the same command in both contexts. The elevated
//! process always creates its own log directory under Program Files.

use std::path::Path;
use std::process::Command;

use artcraft_launcher_core::protocol::CANCELLED;

use super::{explain, windows, with_msi_log};

/// Negative results belong to the session protocol. In particular 1605 is
/// reserved for a real Windows Installer ERROR_UNKNOWN_PRODUCT.
const NOT_STARTED: i32 = -1;
const REFUSED: i32 = -2;

fn command(code: &str, log: &Path) -> Result<Command, String> {
    let mut command = crate::process::command(windows::msiexec()?);
    command.args(["/x", code, "/qn", "/norestart", "/l*v"]).arg(log).args(["MSIRESTARTMANAGERCONTROL=DisableShutdown", "MSIDISABLERMRESTART=1"]);
    Ok(command)
}

fn run(code: &str, log: &Path) -> Result<i32, String> {
    log::info!("removing MSI {code}, log at {}", log.display());
    let status = command(code, log)?.status().map_err(|e| format!("couldn't start the Windows Installer ({e})"))?;
    Ok(status.code().unwrap_or(NOT_STARTED))
}

/// The helper owns the log path and checks both sources again after consent.
pub(super) fn all_users(id: &str, code: &str, log: &Path) -> Result<(), String> {
    use super::MsiScope;
    use artcraft_launcher_core::catalog::CraftApp;
    let verified = crate::msi_context::valid_product_code(code)
        && CraftApp::by_id(id).is_some_and(|app| {
            crate::detect::windows::record_scope(app, code) == Some(MsiScope::PerMachine)
                && matches!(crate::msi_context::probe(code), Ok(MsiScope::PerMachine))
        });
    if !verified {
        return report(Some(REFUSED), log);
    }
    report(Some(run(code, log)?), log)
}

pub(super) fn per_user(code: &str, dir: &Path) -> Result<(), String> {
    with_user_log(dir, |log| run(code, log))
}

fn with_user_log(dir: &Path, remove: impl FnOnce(&Path) -> Result<i32, String>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't create the removal log folder ({e})"))?;
    let log = tempfile::Builder::new()
        .prefix("remove-")
        .suffix(".log")
        .tempfile_in(dir)
        .map_err(|e| format!("couldn't create the removal log ({e})"))?
        .into_temp_path();
    let result = remove(&log)?;
    explain(Some(result)).map_err(|error| {
        if error == CANCELLED || !written(&log) {
            return error;
        }
        // A failure to retain diagnostics must not mask the installer's own result.
        with_msi_log(error, log.keep().ok().as_deref())
    })
}

fn written(log: &Path) -> bool {
    log.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

pub(super) fn report(code: Option<i32>, log: &Path) -> Result<(), String> {
    let result = match code {
        Some(REFUSED) => Err("the launcher couldn't verify this app for all-users removal. Windows Installer was not started.".into()),
        Some(NOT_STARTED) => Err("the launcher couldn't start Windows Installer for removal".into()),
        None => Err("the removal session didn't report a result for this app".into()),
        Some(code) => explain(Some(code)).map_err(|error| with_msi_log(error, written(log).then_some(log))),
    };
    if let Err(error) = &result
        && error != CANCELLED
    {
        log::warn!("all-users MSI removal failed: {error}");
    }
    result
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn background_removal_passes_the_log_as_one_argument_and_keeps_restart_policy() {
        let log = Path::new(r"C:\Program Files\ArtCraft\Launcher installer runs\test\remove.log");
        let command = command("{test}", log).unwrap();
        let args: Vec<_> = command.get_args().collect();
        assert!(args.windows(2).any(|pair| pair == [OsStr::new("/l*v"), log.as_os_str()]));
        for required in ["/qn", "/norestart", "MSIRESTARTMANAGERCONTROL=DisableShutdown", "MSIDISABLERMRESTART=1"] {
            assert!(args.contains(&OsStr::new(required)));
        }
    }

    #[test]
    fn per_user_removal_only_keeps_a_written_failure_log() {
        let dir = tempfile::tempdir().unwrap();
        let remove = |code| {
            with_user_log(dir.path(), |path| {
                std::fs::write(path, "diagnostics").unwrap();
                Ok(code)
            })
        };
        assert_eq!(remove(0), Ok(()));
        assert_eq!(remove(1602), Err(CANCELLED.into()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let failure = remove(1605).unwrap_err();
        let kept = std::fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap().path();
        assert!(failure.contains("1605") && failure.contains(&kept.display().to_string()));
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "diagnostics");
    }

    #[test]
    fn unknown_app_is_refused_before_creating_a_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("remove.log");
        let code = "{00000000-0000-0000-0000-000000000000}";
        let error = all_users("missing-app", code, &log).unwrap_err();
        assert!(error.contains("not started"));
        assert!(!log.exists());
    }

    #[test]
    fn only_a_real_installer_failure_reports_1605_and_a_written_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("remove.log");
        std::fs::write(&log, "").unwrap();
        assert!(!report(Some(1605), &log).unwrap_err().contains("remove.log"));
        std::fs::write(&log, "diagnostics").unwrap();
        let refused = report(Some(REFUSED), &log).unwrap_err();
        assert!(refused.contains("not started"));
        assert!(!refused.contains("1605") && !refused.contains("remove.log"));
        let unknown = report(Some(1605), &log).unwrap_err();
        assert!(unknown.contains("1605") && unknown.contains(&log.display().to_string()));
        assert_eq!(report(Some(1602), &log), Err(CANCELLED.into()));
        assert_eq!(report(Some(3010), &log), Ok(()));
    }
}
