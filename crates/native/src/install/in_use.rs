//! Whether an installed Windows Installer app may be updated while programs run from it.
//!
//! AI apps keep a Craft app's command-line tool running as their MCP server, some restarting it
//! within seconds. On Windows that server is the app's own program started with `--cli`, so its
//! image name alone looks like an open window (#1868, #1511). Here only such a process, seen to
//! be started that way, is told apart; everything else counts as the app being open.
//!
//! A server is not ended here. Windows Installer asks the programs that hold the app's files to
//! close, and SolidCraft's servers do (since 0.67.1). So one that is answering a call or holds
//! unsaved work must stop the update instead. SolidCraft's servers say so in a report,
//! `%LOCALAPPDATA%\SolidCraft\at-work\<pid>.json` (since 0.73). One without a report counts as
//! at work.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// A process whose program has the app's file name.
#[derive(Clone, Debug)]
struct Process {
    pid: u32,
    /// Empty or `None` when Windows doesn't say.
    exe: Option<PathBuf>,
    /// The command line, the program first; empty when it can't be read.
    args: Vec<OsString>,
    /// Seconds since 1970, 0 when Windows doesn't say.
    started: u64,
}

/// What a server says about itself.
#[derive(Clone, Copy, Debug, Deserialize)]
struct Report {
    pid: u32,
    started: u64,
    calls: u64,
    holds_work: bool,
}

/// What the processes mean for an update, with the ids behind it for the log.
#[derive(Debug, PartialEq, Eq)]
enum Use {
    /// Nothing, or only this many servers waiting for their next call.
    Free(usize),
    /// A window, or a process that can't be told from one.
    Open(Vec<u32>),
    /// Servers or command-line runs that are, or may be, doing something.
    AtWork(Vec<u32>),
}

fn judge(installed: &Path, processes: &[Process], report: &dyn Fn(u32) -> Option<Report>) -> Use {
    let (tools, open): (Vec<_>, Vec<_>) = processes.iter().partition(|p| p.args.get(1).is_some_and(|first| first == "--cli"));
    // Any path counts here, as it always has: a window is never argued away.
    if !open.is_empty() {
        return Use::Open(open.iter().map(|p| p.pid).collect());
    }
    let ours: Vec<_> = tools.into_iter().filter(|p| !runs_elsewhere(p, installed)).collect();
    // The id and the start time together name a process: Windows gives an id again.
    let idle =
        |p: &Process| report(p.pid).is_some_and(|r| r.pid == p.pid && p.started != 0 && r.started == p.started && r.calls == 0 && !r.holds_work);
    let at_work: Vec<u32> = ours.iter().filter(|p| !idle(p)).map(|p| p.pid).collect();
    if at_work.is_empty() { Use::Free(ours.len()) } else { Use::AtWork(at_work) }
}

/// Whether `process` certainly runs from another copy of the app. Both paths are resolved first,
/// so a junction or a short name doesn't make this copy look like another one.
fn runs_elsewhere(process: &Process, installed: &Path) -> bool {
    let resolved = |path: &Path| std::fs::canonicalize(path).ok();
    match (process.exe.as_deref().and_then(resolved), resolved(installed)) {
        (Some(exe), Some(installed)) => !exe.as_os_str().eq_ignore_ascii_case(&installed),
        _ => false,
    }
}

/// The report of process `pid` in `folder`, when there is a whole one.
fn read_report(folder: &Path, pid: u32) -> Option<Report> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(folder.join(format!("{pid}.json"))).ok()?.take(4096).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Refuses an update of the app at `installed` while it is open or at work; otherwise says how
/// many idle servers Windows Installer will find running.
#[cfg(windows)]
pub(super) fn check(app: &artcraft_launcher_core::CraftApp, installed: &Path) -> Result<usize, String> {
    let folder = std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join(app.name).join("at-work"));
    let found = match running(installed) {
        Some(processes) => judge(installed, &processes, &|pid| read_report(folder.as_deref()?, pid)),
        // Without a list only a clear answer about the image name lets the update go on.
        None if crate::process::is_running_checked(installed) == Some(false) => Use::Free(0),
        None => Use::Open(Vec::new()),
    };
    match found {
        Use::Free(servers) => Ok(servers),
        Use::Open(pids) => {
            log::warn!("{}: not updated, it is open or its command line can't be read (processes {pids:?})", app.name);
            Err(format!("{} is running. Quit it, then try again.", app.name))
        }
        Use::AtWork(pids) => {
            log::warn!("{}: not updated, its command-line tool is at work or doesn't say (processes {pids:?})", app.name);
            Err(format!("An AI app or script is using {}. Quit that app or script, then try again.", app.name))
        }
    }
}

/// The processes with the file name of `installed`, or `None` when Windows gave no list in time.
#[cfg(windows)]
fn running(installed: &Path) -> Option<Vec<Process>> {
    let name = installed.file_name()?.to_os_string();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("running programs".into()).spawn(move || send.send(list(&name))).ok()?;
    receive.recv_timeout(std::time::Duration::from_secs(5)).ok()?
}

#[cfg(windows)]
fn list(name: &std::ffi::OsStr) -> Option<Vec<Process>> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    // A list without this very process is not the whole list.
    system.process(Pid::from_u32(std::process::id()))?;
    let named: Vec<Pid> = system.processes().values().filter(|p| p.name().eq_ignore_ascii_case(name)).map(|p| p.pid()).collect();
    // Only these programs' command lines are read, and none is logged. One that ended since stays
    // in the list without a command line, or goes: either is safe.
    let details = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always).with_cmd(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&named), true, details);
    let found = named.iter().filter_map(|pid| system.process(*pid));
    Some(found.map(|p| Process { pid: p.pid().as_u32(), exe: p.exe().map(PathBuf::from), args: p.cmd().to_vec(), started: p.start_time() }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "solidcraft.exe";

    fn process(pid: u32, exe: Option<&Path>, args: &[&str]) -> Process {
        let args = args.iter().map(OsString::from).collect();
        Process { pid, exe: exe.map(PathBuf::from), args, started: 100 }
    }

    fn server(pid: u32) -> Process {
        process(pid, None, &[APP, "--cli", "mcp"])
    }

    fn idle(pid: u32) -> Option<Report> {
        Some(Report { pid, started: 100, calls: 0, holds_work: false })
    }

    fn judged(processes: &[Process], report: &dyn Fn(u32) -> Option<Report>) -> Use {
        judge(Path::new(r"C:\Apps\SolidCraft\solidcraft.exe"), processes, report)
    }

    #[test]
    fn only_idle_servers_leave_the_way_free() {
        assert_eq!(judged(&[], &idle), Use::Free(0));
        assert_eq!(judged(&[server(1), server(2)], &idle), Use::Free(2));
    }

    /// The failure that must not happen: a window is open and the update goes ahead.
    #[test]
    fn anything_not_seen_to_be_a_command_line_run_is_an_open_window() {
        let elsewhere = Path::new(r"D:\Other\solidcraft.exe");
        for window in [
            process(7, None, &[APP]),
            process(7, None, &[APP, r"C:\Parts\bracket.sc"]),
            process(7, None, &[APP, "--client-file", "x"]),
            // `--cli` counts as the first argument only: later it may be a file's name.
            process(7, None, &[APP, "bracket.sc", "--cli"]),
            // The command line can't be read (a program run as administrator).
            process(7, None, &[]),
            process(7, Some(elsewhere), &[APP]),
        ] {
            assert_eq!(judged(std::slice::from_ref(&window), &idle), Use::Open(vec![7]), "{window:?}");
            assert_eq!(judged(&[server(1), window.clone()], &idle), Use::Open(vec![7]), "beside an idle server: {window:?}");
            assert_eq!(judged(&[server(1), window.clone()], &|_| None), Use::Open(vec![7]), "beside a busy one: {window:?}");
        }
    }

    #[test]
    fn a_server_at_work_or_without_its_own_report_blocks() {
        let base = Report { pid: 1, started: 100, calls: 0, holds_work: false };
        for (why, report) in [
            ("no report", None),
            ("answering a call", Some(Report { calls: 1, ..base })),
            ("holds an unsaved design", Some(Report { holds_work: true, ..base })),
            ("left by an earlier process with this id", Some(Report { started: 40, ..base })),
            ("another process's", Some(Report { pid: 2, ..base })),
        ] {
            assert_eq!(judged(&[server(1)], &|_| report), Use::AtWork(vec![1]), "{why}");
        }
        // Windows doesn't say when it started: the report can't be matched to it.
        let unknown = Process { started: 0, ..server(1) };
        assert_eq!(judged(&[unknown], &|_| Some(Report { started: 0, ..base })), Use::AtWork(vec![1]));
        assert_eq!(judged(&[server(1), server(2)], &|pid| idle(pid).filter(|r| r.pid == 1)), Use::AtWork(vec![2]));
    }

    #[test]
    fn a_server_of_another_copy_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let [installed, other] = ["installed", "other"].map(|folder| {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            let exe = dir.path().join(folder).join(APP);
            std::fs::write(&exe, []).unwrap();
            exe
        });
        let run = |exe: &Path| judge(&installed, &[process(1, Some(exe), &[APP, "--cli", "mcp"])], &|_| None);
        assert_eq!(run(&other), Use::Free(0));
        assert_eq!(run(&installed), Use::AtWork(vec![1]));
        // Windows didn't say, or named a file that can't be resolved: it may be this copy.
        assert_eq!(run(Path::new("")), Use::AtWork(vec![1]));
        assert_eq!(run(&dir.path().join("gone").join(APP)), Use::AtWork(vec![1]));
    }

    #[test]
    fn only_a_whole_report_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            std::fs::write(dir.path().join("5.json"), text).unwrap();
            read_report(dir.path(), 5)
        };
        assert!(read(r#"{"pid":5,"started":100,"calls":0,"holds_work":false}"#).is_some_and(|r| r.calls == 0 && !r.holds_work));
        assert!(read(r#"{"pid":5,"started":100,"calls":0}"#).is_none(), "doesn't say whether it holds work");
        assert!(read(r#"{"pid":5,"star"#).is_none());
        assert!(read_report(dir.path(), 6).is_none());
    }

    /// Real processes: a copy of this test program, suspended so that it never runs.
    #[cfg(windows)]
    #[test]
    fn windows_tells_a_server_from_a_window() {
        use std::os::windows::process::CommandExt;
        const CREATE_SUSPENDED: u32 = 4;
        struct Ends(std::process::Child);
        impl Drop for Ends {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        // A name no other program has, so nothing else on this computer is found.
        let exe = dir.path().join(format!("in-use-{}.exe", std::process::id()));
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let start = |args: &[&str]| Ends(std::process::Command::new(&exe).args(args).creation_flags(CREATE_SUSPENDED).spawn().unwrap());
        let seen = |report: &dyn Fn(&Process) -> Option<Report>| {
            let found = running(&exe).unwrap();
            judge(&exe, &found, &|pid| found.iter().find(|p| p.pid == pid).and_then(report))
        };
        let waiting = |p: &Process| Some(Report { pid: p.pid, started: p.started, calls: 0, holds_work: false });

        assert_eq!(seen(&waiting), Use::Free(0));
        let server = start(&["--cli", "mcp"]);
        assert_eq!(seen(&waiting), Use::Free(1));
        assert_eq!(seen(&|_| None), Use::AtWork(vec![server.0.id()]));
        let window = start(&[]);
        assert_eq!(seen(&waiting), Use::Open(vec![window.0.id()]));
    }
}
