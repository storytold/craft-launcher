//! Explain a positive Windows update guard for SolidCraft's CLI-hosted MCP worker.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use sysinfo::{Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// A failed or inconclusive lookup leaves the existing running-app guard in charge.
pub(super) fn update_message(installed: &Path) -> Option<String> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let name = installed.file_name()?;
    let candidates: Vec<_> = system.processes().values().filter(|p| p.name().eq_ignore_ascii_case(name)).map(Process::pid).collect();
    if candidates.is_empty() {
        return None;
    }
    // Only read arguments from matching processes. Never display or log a command line.
    let details = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always).with_cmd(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&candidates), true, details);
    let mut clients = BTreeSet::new();
    let mut found_worker = false;
    for worker in candidates.iter().filter_map(|pid| system.process(*pid)) {
        if !is_mcp_worker(installed, worker.exe(), worker.cmd()) {
            continue;
        }
        found_worker = true;
        if let Some(cli) = parent(&system, worker)
            && cli.name().eq_ignore_ascii_case("solidcraft-cli.exe")
            && let Some(host) = parent(&system, cli)
        {
            clients.insert(host.name().to_string_lossy().into_owned());
        }
    }
    if !found_worker {
        return None;
    }
    let mut message = String::from(
        "A SolidCraft MCP session is running in the background. Disconnect SolidCraft in each AI client using it, or quit those clients.",
    );
    if !clients.is_empty() {
        message.push_str(&format!(" The CLI was started by {}.", clients.into_iter().collect::<Vec<_>>().join(", ")));
    }
    message.push_str(" If SolidCraft is also open, save your work and quit it. Then retry the update.");
    Some(message)
}

fn parent<'a>(system: &'a System, child: &Process) -> Option<&'a Process> {
    // A Windows parent PID can name an unrelated process after the original parent exits.
    system.process(child.parent()?).filter(|parent| parent.start_time() <= child.start_time())
}

fn is_mcp_worker(installed: &Path, exe: Option<&Path>, args: &[OsString]) -> bool {
    exe.is_some_and(|exe| crate::portable::same_windows_path(exe, installed)) && matches!(args, [_, cli, mcp, ..] if cli == "--cli" && mcp == "mcp")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::running_update_blocker;
    use artcraft_launcher_core::CraftApp;
    use std::os::windows::process::CommandExt;

    #[test]
    fn a_running_mcp_worker_blocks_the_update_and_explains_how_to_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("solidcraft.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &installed).unwrap();
        let app = CraftApp::by_id("solidcraft").unwrap();
        // A suspended copy of the test binary has a real Windows image path and argv.
        // It never executes our test harness or touches an actual SolidCraft installation.
        const CREATE_SUSPENDED: u32 = 4;
        let mut worker = std::process::Command::new(&installed).args(["--cli", "mcp"]).creation_flags(CREATE_SUSPENDED).spawn().unwrap();
        let message = running_update_blocker(app, &installed);
        let still_running = worker.try_wait().unwrap().is_none();
        worker.kill().unwrap();
        worker.wait().unwrap();
        let message = message.unwrap();
        assert!(message.contains("MCP") && message.contains("client"), "{message}");
        assert!(still_running);
    }

    #[test]
    fn only_mcp_workers_of_the_selected_install_get_client_guidance() {
        let installed = Path::new(r"C:\Apps\SolidCraft\solidcraft.exe");
        let args = ["solidcraft.exe", "--cli", "mcp", "--headless"].map(OsString::from);
        assert!(is_mcp_worker(installed, Some(installed), &args));
        assert!(!is_mcp_worker(installed, Some(Path::new(r"D:\Other\solidcraft.exe")), &args));
        assert!(!is_mcp_worker(installed, None, &args));
        assert!(!is_mcp_worker(installed, Some(installed), &["solidcraft.exe", "drawing", "--cli", "mcp"].map(OsString::from)));
        assert!(!is_mcp_worker(installed, Some(installed), &["solidcraft.exe", "--cli", "export"].map(OsString::from)));
    }
}
