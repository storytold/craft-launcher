//! Windows Installer automation on the job's worker thread. The system installer owns
//! elevation. The Launcher owns the status UI and waits for the transaction to finish.

use std::path::{Path, PathBuf};

use artcraft_launcher_core::protocol::CANCELLED;
use winsafe::prelude::oleaut_IDispatch;
use winsafe::{CLSIDFromString, CoCreateInstance, CoInitializeEx, EXCEPINFO, IDispatch, IUnknown, Variant, co};

use super::{CraftApp, MsiScope, explain, held, msi_folder_argument, msi_log, msi_path, msi_scope_arguments, windows, with_msi_log};

// WindowsInstaller.Installer. Resolve the registered system class by its documented CLSID.
const INSTALLER: &str = "{000C1090-0000-0000-C000-000000000046}";
// INSTALLUILEVEL_NONE alone (/qn) suppresses the elevation prompt too. UACONLY keeps it.
const NO_DIALOGS_WITH_UAC: i32 = 2 | 512; // INSTALLUILEVEL_NONE | INSTALLUILEVEL_UACONLY

pub(super) fn install(app: &CraftApp, package: &windows::Package<'_>, destination: Option<&Path>, scope: Option<MsiScope>) -> Result<(), String> {
    let msi = msi_path(package.file)?;
    let _held = held::hold(&msi, package.sha256)?;
    held::check_publisher(app, &msi, scope == Some(MsiScope::PerMachine))?;
    let mut properties = vec!["REBOOT=ReallySuppress".to_owned(), "MSIRESTARTMANAGERCONTROL=DisableShutdown".into(), "MSIDISABLERMRESTART=1".into()];
    if let Some(folder) = destination {
        properties.push(msi_folder_argument(folder)?);
    }
    properties.extend(msi_scope_arguments(scope).into_iter().map(str::to_owned));

    let setup_error = |err: &dyn std::fmt::Display| format!("couldn't configure background Windows Installer ({err})");
    let _com = CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE).map_err(|e| setup_error(&e))?;
    let class = CLSIDFromString(INSTALLER).map_err(|e| setup_error(&e))?;
    let installer = CoCreateInstance::<IDispatch>(&class, None::<&IUnknown>, co::CLSCTX::INPROC_SERVER).map_err(|e| setup_error(&e))?;
    installer.invoke_put("UILevel", &Variant::I4(NO_DIALOGS_WITH_UAC)).map_err(|e| setup_error(&e))?;

    // A new log prevents a failed call from interpreting a previous install's result.
    let parent = msi.parent().ok_or("the MSI has no parent folder")?;
    let log = tempfile::Builder::new().prefix("msi-install-").suffix(".log").tempfile_in(parent).map_err(|e| setup_error(&e))?;
    let log = log.into_temp_path();
    let log_value = Variant::Bstr(super::windows_text(&log)?.into());
    let modes = Variant::Bstr("iwefarucmvop".into());
    installer.invoke_method("EnableLog", &[&modes, &log_value]).map_err(|e| setup_error(&e))?;
    let result =
        installer.invoke_method("InstallProduct", &[&Variant::Bstr(super::windows_text(&msi)?.into()), &Variant::Bstr(properties.join(" "))]);
    let _ = installer.invoke_method("EnableLog", &[&modes, &Variant::Bstr(String::new())]);
    drop(installer);
    let code = if result.is_err() { engine_result(&log) } else { None };
    let path = retain_log(log, &msi_log(&msi));
    result.map(|_| ()).or_else(|error| automation_failure(code, error.as_ref(), path.as_deref()))
}

fn automation_failure(code: Option<i32>, error: &(dyn std::error::Error + 'static), log: Option<&Path>) -> Result<(), String> {
    // A reported engine result takes precedence. Without one, only an explicit Win32
    // cancellation HRESULT proves the prompt was cancelled. Automation can instead return a generic exception.
    let result = match code {
        Some(code) if code != 0 => explain(Some(code)),
        None if com_cancelled(error) => Err(CANCELLED.into()),
        _ => Err(format!("Windows Installer reported an error ({error})")),
    };
    result.map_err(|e| with_msi_log(e, log))
}

fn com_cancelled(error: &(dyn std::error::Error + 'static)) -> bool {
    const CANCELLED_HRESULT: i32 = co::ERROR::CANCELLED.to_hresult().raw().cast_signed();
    const USER_EXIT_HRESULT: i32 = co::ERROR::INSTALL_USEREXIT.to_hresult().raw().cast_signed();
    let code = error
        .downcast_ref::<co::HRESULT>()
        .map(|hr| hr.raw().cast_signed())
        .or_else(|| error.downcast_ref::<EXCEPINFO>().filter(|info| info.wCode == 0).map(|info| info.scode));
    matches!(code, Some(CANCELLED_HRESULT | USER_EXIT_HRESULT))
}

/// Keep the latest transaction's log at the usual package log path for support.
fn retain_log(log: tempfile::TempPath, destination: &Path) -> Option<PathBuf> {
    match log.persist(destination) {
        Ok(()) => Some(destination.to_path_buf()),
        Err(error) => {
            log::warn!("Couldn't save the Windows Installer log at {}: {}", destination.display(), error.error);
            error.path.keep().ok()
        }
    }
}

/// The last engine result in a BOM-marked UTF-16LE or single-byte Windows Installer log.
fn engine_result(log: &Path) -> Option<i32> {
    let bytes = std::fs::read(log).ok()?;
    let text = match bytes.strip_prefix(&[0xff, 0xfe]) {
        Some(utf16) => {
            let units: Vec<_> = utf16.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
            String::from_utf16_lossy(&units).into()
        }
        None => String::from_utf8_lossy(&bytes),
    };
    text.lines().rev().find_map(|line| {
        let (_, suffix) = line.rsplit_once("MainEngineThread is returning ")?;
        suffix.trim().parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_engine_result_accepts_only_explicit_win32_com_cancellation() {
        let mut exception = EXCEPINFO::default();
        for error in [co::ERROR::CANCELLED, co::ERROR::INSTALL_USEREXIT] {
            let cancelled = error.to_hresult();
            exception.scode = cancelled.raw().cast_signed();
            assert_eq!(automation_failure(None, &cancelled, None), Err(CANCELLED.into()));
            assert_eq!(automation_failure(None, &exception, None), Err(CANCELLED.into()));
        }

        exception.wCode = 1223;
        let error = automation_failure(None, &exception, None).unwrap_err();
        assert!(error.starts_with("Windows Installer reported an error"));
        exception.wCode = 0;
        exception.scode = 1223;
        let error = automation_failure(None, &exception, None).unwrap_err();
        assert!(error.starts_with("Windows Installer reported an error"));
        for hresult in [co::HRESULT::E_FAIL, co::HRESULT::E_ACCESSDENIED] {
            let error = automation_failure(None, &hresult, None).unwrap_err();
            assert!(error.starts_with("Windows Installer reported an error"));
        }
    }

    #[test]
    fn the_engine_result_takes_precedence_over_com_cancellation() {
        let cancelled = co::ERROR::CANCELLED.to_hresult();
        let path = Path::new("install.log");
        let error = automation_failure(Some(1603), &cancelled, Some(path)).unwrap_err();
        assert!(error.contains("1603") && error.contains("install.log"));
        let error = automation_failure(Some(0), &cancelled, Some(path)).unwrap_err();
        assert!(error.starts_with("Windows Installer reported an error") && error.contains("install.log"));
    }

    #[test]
    fn engine_result_uses_the_final_code_with_non_utf8_messages() {
        let log = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            log.path(),
            b"MSI (s) [time]: MainEngineThread is returning 1603\r\n\xff\r\nMSI (c) [time]: MainEngineThread is returning 1602\r\n",
        )
        .unwrap();
        assert_eq!(engine_result(log.path()), Some(1602));
    }

    #[test]
    fn engine_result_reads_the_utf16le_log_windows_installer_writes() {
        let log = tempfile::NamedTempFile::new().unwrap();
        let text = concat!(
            "=== Verbose logging started ===\r\n",
            "MSI (s) [time]: MainEngineThread is returning 1603\r\n",
            "MSI (c) [time]: MainEngineThread is returning 1602\r\n",
            "=== Verbose logging stopped ===\r\n",
        );
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(log.path(), bytes).unwrap();
        assert_eq!(engine_result(log.path()), Some(1602));
    }
}
