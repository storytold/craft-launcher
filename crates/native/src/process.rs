//! Starting programs: the Craft Apps themselves, the file manager, and helper tools.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A `Command` that won't flash a console window on Windows, and clears AppImage-injected
/// environment variables that corrupt system helper binaries and external applications.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    clean_appimage_env(&mut cmd);
    cmd
}

/// Cleans AppImage runtime environment variables so child processes don't load incompatible
/// libraries from the launcher's bundled AppImage.
#[cfg(unix)]
pub fn clean_appimage_env(cmd: &mut Command) {
    if std::env::var_os("APPIMAGE").is_some() {
        for var in [
            "LD_LIBRARY_PATH",
            "LD_PRELOAD",
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "OWD",
            "GDK_PIXBUF_MODULE_FILE",
            "GIO_MODULE_DIR",
            "GTK_PATH",
            "PYTHONHOME",
            "QT_PLUGIN_PATH",
        ] {
            cmd.env_remove(var);
        }
    }
}

/// Runs a helper and returns its standard output when it succeeds within `timeout`.
pub fn capture(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    run(program, args, timeout).ok()
}

/// Runs a helper and returns its standard output when it succeeds within `timeout`; otherwise
/// the reason, in the helper's own words (its standard error) where it gave one.
pub fn run(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    output_result(program, run_with_output(program, args, timeout)?)
}

/// Output and exit status from a helper, including both streams on failure.
#[derive(Debug)]
pub(crate) struct RunOutput {
    pub success: bool,
    /// Read only by the macOS Gatekeeper verifier; other targets keep the field for the shared
    /// command runner and its tests.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub code: Option<i32>,
    pub status: String,
    pub stdout: String,
    pub stderr: String,
}

impl RunOutput {
    #[cfg(test)]
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn success(stdout: impl Into<String>) -> Self {
        Self { success: true, code: Some(0), status: "exit status: 0".into(), stdout: stdout.into(), stderr: String::new() }
    }

    #[cfg(test)]
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn exit(code: i32, stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self { success: false, code: Some(code), status: format!("exit status: {code}"), stdout: stdout.into(), stderr: stderr.into() }
    }
}

/// Runs a helper and preserves its output streams and exit status when it fails.
pub(crate) fn run_with_output(program: &str, args: &[&str], timeout: Duration) -> Result<RunOutput, String> {
    let mut cmd = command(program);
    cmd.args(args);
    run_command_with_output(cmd, program, timeout)
}

/// Runs a configured helper with bounded output and a timeout.
pub fn run_command(cmd: Command, program: &str, timeout: Duration) -> Result<String, String> {
    output_result(program, run_command_with_output(cmd, program, timeout)?)
}

fn output_result(program: &str, output: RunOutput) -> Result<String, String> {
    if output.success {
        return Ok(output.stdout);
    }
    let reason = output.stderr.trim();
    Err(if reason.is_empty() { format!("{program} failed ({})", output.status) } else { reason.to_string() })
}

pub(crate) fn run_command_with_output(cmd: Command, program: &str, timeout: Duration) -> Result<RunOutput, String> {
    run_command_bounded(cmd, program, timeout).map_err(String::from)
}

/// Why a bounded helper gave no output to judge.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunError {
    /// It, or the capture of its output, ran past the deadline and was stopped.
    TimedOut(String),
    /// It couldn't be started.
    Failed(String),
}

impl From<RunError> for String {
    fn from(error: RunError) -> Self {
        match error {
            RunError::TimedOut(message) | RunError::Failed(message) => message,
        }
    }
}

/// [`run_command_with_output`], saying whether a failure was the deadline.
pub(crate) fn run_command_bounded(mut cmd: Command, program: &str, timeout: Duration) -> Result<RunOutput, RunError> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RunError::Failed(format!("couldn't start {program} ({e})")))?;
    // Read both pipes while it runs, so a chatty helper can't block on a full one.
    let (stdout, stderr) = (read_all(child.stdout.take()), read_all(child.stderr.take()));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::TimedOut(format!("{program} didn't finish within {} seconds", timeout.as_secs())));
            }
        }
    };
    // A descendant may retain a pipe after the direct child exits. Keep reader completion
    // under the same deadline; on timeout the readers detach, as in the child timeout path.
    // Say which deadline expired: the child's own, or the readers' after the child exited.
    while !stdout.is_finished() || !stderr.is_finished() {
        if start.elapsed() >= timeout {
            return Err(RunError::TimedOut(format!(
                "{program} exited, but its output was still being captured at the {} second deadline",
                timeout.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let text = |pipe: std::thread::JoinHandle<Vec<u8>>| String::from_utf8_lossy(&pipe.join().unwrap_or_default()).into_owned();
    let (out, err) = (text(stdout), text(stderr));
    Ok(RunOutput { success: status.success(), code: status.code(), status: status.to_string(), stdout: out, stderr: err })
}

/// Captures at most 8 MB of a child's pipe and drains the rest on its own thread.
fn read_all<R: std::io::Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut pipe, 8 << 20), &mut out);
            // Keep reading without retaining more output: closing a full pipe early can make a
            // successful helper fail with a broken pipe (SIGPIPE on Unix).
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        out
    })
}

/// Starts `cmd` without waiting for it, and reaps it when it exits.
pub fn spawn_detached(mut cmd: Command) -> Result<(), String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("couldn't start it ({e})"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Observe only the initial startup of a Developer Build. An immediate nonzero
/// exit is an Open failure; a clean exit can be a successful single-instance
/// handoff. A running application is reaped asynchronously, never killed at the
/// deadline. Do not capture private application output or keep its pipes open.
pub(crate) fn spawn_observed(cmd: Command) -> Result<(), String> {
    spawn_observed_for(cmd, Duration::from_secs(1))
}

fn spawn_observed_for(mut cmd: Command, startup: Duration) -> Result<(), String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("couldn't start it ({e})"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("The Developer Build exited during startup ({status}).")),
            Ok(None) if started.elapsed() < startup => std::thread::sleep(Duration::from_millis(15)),
            Ok(None) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(error) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(format!("Couldn't observe Developer Build startup ({error})."));
            }
        }
    }
}

#[cfg(test)]
mod observed_startup_tests {
    use super::*;

    fn exit_command(code: i32) -> Command {
        #[cfg(windows)]
        let mut cmd = command("cmd.exe");
        #[cfg(not(windows))]
        let mut cmd = command("/bin/sh");
        #[cfg(windows)]
        cmd.args(["/D", "/C", &format!("exit /b {code}")]);
        #[cfg(not(windows))]
        cmd.args(["-c", &format!("exit {code}")]);
        cmd
    }

    #[test]
    fn observed_startup_reports_nonzero_exit() {
        let error = spawn_observed_for(exit_command(7), Duration::from_secs(5)).unwrap_err();
        assert!(error.contains("exited during startup") && error.contains('7'), "{error}");
    }

    #[test]
    fn observed_startup_accepts_clean_single_instance_handoff() {
        spawn_observed(exit_command(0)).unwrap();
    }

    #[test]
    fn observed_startup_reports_missing_binary() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing-app.exe");
        let error = launch_binary(&missing, &[]).unwrap_err();
        assert!(error.contains("couldn't start it"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn observed_startup_does_not_kill_the_running_app() {
        let dir = tempfile::tempdir().unwrap();
        let release = dir.path().join("release");
        let marker = dir.path().join("finished");
        let mut cmd = command("/bin/sh");
        // The child cannot finish successfully until the observer returns and releases it.
        // A watchdog bounds the fixture even if the observer incorrectly waits for exit.
        cmd.args([
            "-c",
            r#"n=0; while [ ! -f "$1" ]; do
            [ "$n" -lt 300 ] || exit 1
            n=$((n + 1))
            sleep 0.1
        done
        touch "$2""#,
            "fixture",
        ])
        .arg(&release)
        .arg(&marker);
        spawn_observed_for(cmd, Duration::from_millis(50)).unwrap();
        assert!(!marker.exists(), "the child must still be waiting for release");
        std::fs::write(&release, []).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(marker.exists(), "the launched process should finish normally after release");
    }
}

/// Waits up to `timeout` for the process `pid` to exit, and says whether it has. A process that
/// can't be opened, because it's gone or never was, counts as exited.
#[cfg(windows)]
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    use winsafe::{HPROCESS, co};
    let Ok(process) = HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, pid) else { return true };
    // u32::MAX would mean INFINITE.
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    process.WaitForSingleObject(Some(ms)).is_ok_and(|w| w == co::WAIT::OBJECT_0)
}

/// Whether this process is running inside a Flatpak container sandbox.
pub fn in_sandbox() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

/// A command to run `flatpak`, delegating to the host via `flatpak-spawn --host` if inside a sandbox.
pub fn flatpak_command() -> Command {
    if in_sandbox() {
        let mut cmd = command("flatpak-spawn");
        cmd.args(["--host", "flatpak"]);
        cmd
    } else {
        command("flatpak")
    }
}

/// Runs a flatpak command and captures its standard output.
pub fn capture_flatpak(args: &[&str], timeout: Duration) -> Option<String> {
    if in_sandbox() {
        let mut spawn_args = vec!["--host", "flatpak"];
        spawn_args.extend_from_slice(args);
        capture("flatpak-spawn", &spawn_args, timeout)
    } else {
        capture("flatpak", args, timeout)
    }
}

/// Whether Flatpak is available on the machine (or on the host when sandboxed).
pub fn is_flatpak_available() -> bool {
    if in_sandbox() {
        capture("flatpak-spawn", &["--host", "flatpak", "--version"], Duration::from_secs(3)).is_some()
    } else {
        which("flatpak").is_some()
    }
}

static DISCORD_HANDLER_DETECTED: AtomicBool = AtomicBool::new(false);
static DETECTION_STARTED: AtomicBool = AtomicBool::new(false);

/// Starts asynchronous detection of a registered Discord URL scheme handler in the background.
pub fn ensure_discord_detection_started() {
    if !DETECTION_STARTED.swap(true, Ordering::Relaxed) {
        let _ = std::thread::Builder::new().name("discord-detect".into()).spawn(|| {
            let detected = detect_discord_scheme_handler();
            DISCORD_HANDLER_DETECTED.store(detected, Ordering::Relaxed);
        });
    }
}

/// Whether a registered Discord scheme handler has been detected on this machine.
///
/// Triggers background detection if not yet started, and returns immediately without
/// blocking the calling thread.
pub fn is_discord_installed() -> bool {
    ensure_discord_detection_started();
    DISCORD_HANDLER_DETECTED.load(Ordering::Relaxed)
}

/// The URL to use for Discord links: deep-links to the app if a handler is registered,
/// else the web invite. Non-blocking (detection runs in the background).
pub fn discord_url() -> &'static str {
    if is_discord_installed() { artcraft_launcher_core::catalog::DISCORD_APP_URL } else { artcraft_launcher_core::catalog::DISCORD_URL }
}

#[cfg(windows)]
fn detect_discord_scheme_handler() -> bool {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    for hive in [HKEY_CURRENT_USER, HKEY_CLASSES_ROOT, HKEY_LOCAL_MACHINE] {
        let subkey = if hive == HKEY_CLASSES_ROOT { r"discord\shell\open\command" } else { r"Software\Classes\discord\shell\open\command" };
        if let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(subkey, KEY_READ)
            && let Ok(val) = key.get_value::<String, _>("")
            && !val.trim().is_empty()
        {
            return true;
        }
    }
    false
}

#[cfg(target_os = "macos")]
fn detect_discord_scheme_handler() -> bool {
    macos_discord_candidates(dirs::home_dir().as_deref()).iter().any(|app_dir| {
        let plist_path = app_dir.join("Contents/Info.plist");
        if let Ok(content) = std::fs::read_to_string(&plist_path) { content.contains("<string>discord</string>") } else { false }
    })
}

#[cfg(any(target_os = "macos", test))]
fn macos_discord_candidates(home: Option<&Path>) -> Vec<std::path::PathBuf> {
    let apps = ["Discord.app", "Discord Canary.app", "Discord PTB.app", "Discord Development.app"];
    let mut dirs = vec![std::path::PathBuf::from("/Applications")];
    if let Some(home) = home {
        dirs.push(home.join("Applications"));
    }
    let mut out = Vec::new();
    for dir in dirs {
        for app in apps {
            out.push(dir.join(app));
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn detect_discord_scheme_handler() -> bool {
    // 1. Query xdg-mime for the registered scheme handler (on host or in flatpak sandbox).
    let mime_query = if in_sandbox() {
        capture("flatpak-spawn", &["--host", "xdg-mime", "query", "default", "x-scheme-handler/discord"], Duration::from_millis(800))
    } else {
        capture("xdg-mime", &["query", "default", "x-scheme-handler/discord"], Duration::from_millis(800))
    };
    if let Some(out) = mime_query {
        let trimmed = out.trim();
        if !trimmed.is_empty() && trimmed.ends_with(".desktop") {
            return true;
        }
    }

    // 2. Fall back to inspecting installed desktop files to ensure MimeType includes
    // x-scheme-handler/discord (preventing silent failures as in Arch FS#76847).
    for path in linux_discord_candidates(dirs::home_dir().as_deref()) {
        if path.extension().is_some_and(|ext| ext == "desktop")
            && let Ok(content) = std::fs::read_to_string(&path)
            && content.lines().any(|line| {
                let line = line.trim();
                line.starts_with("MimeType=") && line.contains("x-scheme-handler/discord")
            })
        {
            return true;
        }
    }

    false
}

#[cfg(any(target_os = "linux", test))]
fn linux_discord_candidates(home: Option<&Path>) -> Vec<std::path::PathBuf> {
    let mut files = vec![
        std::path::PathBuf::from("/usr/share/applications/discord.desktop"),
        std::path::PathBuf::from("/usr/share/applications/discord-canary.desktop"),
        std::path::PathBuf::from("/usr/share/applications/discord-ptb.desktop"),
        std::path::PathBuf::from("/var/lib/flatpak/exports/share/applications/com.discordapp.Discord.desktop"),
        std::path::PathBuf::from("/var/lib/flatpak/exports/share/applications/com.discordapp.DiscordCanary.desktop"),
        std::path::PathBuf::from("/var/lib/snapd/desktop/applications/discord_discord.desktop"),
        std::path::PathBuf::from("/snap/bin/discord"),
    ];
    if let Some(home) = home {
        files.push(home.join(".local/share/applications/discord.desktop"));
        files.push(home.join(".local/share/applications/discord-canary.desktop"));
        files.push(home.join(".local/share/applications/discord-ptb.desktop"));
        files.push(home.join(".local/share/flatpak/exports/share/applications/com.discordapp.Discord.desktop"));
        files.push(home.join(".local/share/flatpak/exports/share/applications/com.discordapp.DiscordCanary.desktop"));
    }
    files
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn detect_discord_scheme_handler() -> bool {
    false
}

/// Finds a program on `PATH`. The path returned is absolute: a relative `PATH` entry (`.`, `bin`)
/// is taken from the working folder, as the shell does, so the result still names the same file
/// after it is stored and used from elsewhere (launch accepts only absolute locations).
pub(crate) fn which(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    which_in(&path, std::env::current_dir().ok().as_deref(), name)
}

/// [`which`] over the given `PATH` value, with relative entries taken from `cwd`. Without a
/// working folder, relative entries are skipped: what they name can't be said.
fn which_in(path: &std::ffi::OsStr, cwd: Option<&Path>, name: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(path)
        .filter_map(|d| if d.is_absolute() { Some(d) } else { cwd.map(|c| c.join(d)) })
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Starts a Developer Build binary from its own folder and observes early exit.
pub fn launch_binary(exe: &Path, args: &[String]) -> Result<(), String> {
    spawn_observed(binary_command(exe, args, &[]))
}

/// Starts an app binary from its own folder with `env` added to its environment. Inside the
/// sandbox `flatpak-spawn` does not pass the launcher's environment on, so each one becomes an
/// `--env=` argument instead.
pub fn launch_binary_with_env(exe: &Path, args: &[String], env: &[(&str, &std::ffi::OsStr)]) -> Result<(), String> {
    spawn_detached(binary_command(exe, args, env))
}

fn binary_command(exe: &Path, args: &[String], env: &[(&str, &std::ffi::OsStr)]) -> Command {
    let mut cmd = if in_sandbox() {
        let mut c = command("flatpak-spawn");
        c.arg("--host");
        c.args(env_args(env));
        c.arg(exe);
        c
    } else {
        let mut c = command(exe);
        c.envs(env.iter().copied());
        c
    };
    cmd.args(args);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd
}

/// `--env=NAME=VALUE` for each of `env`, as `flatpak run` and `flatpak-spawn` take them.
pub fn env_args(env: &[(&str, &std::ffi::OsStr)]) -> Vec<std::ffi::OsString> {
    env.iter()
        .map(|(name, value)| {
            let mut arg = std::ffi::OsString::from(format!("--env={name}="));
            arg.push(value);
            arg
        })
        .collect()
}

/// Opens a file, folder or URL with the system's default handler.
pub fn open(target: &std::ffi::OsStr) -> Result<(), String> {
    spawn_detached(opener(target)?)
}

/// macOS: opens an `.app` bundle with `open`, handing `args` to the app (`open … --args`).
pub fn open_app(bundle: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = opener(bundle.as_os_str())?;
    if !args.is_empty() {
        cmd.arg("--args").args(args);
    }
    spawn_detached(cmd)
}

/// The system's default opener for `target`: `explorer` on Windows, `open` on macOS, and
/// `xdg-open` elsewhere (on the host, through `flatpak-spawn --host`, inside the sandbox).
fn opener(target: &std::ffi::OsStr) -> Result<Command, String> {
    let mut cmd = if cfg!(target_os = "macos") {
        command("open")
    } else if cfg!(windows) {
        command(windows_system_program("explorer.exe")?)
    } else if in_sandbox() {
        let mut c = command("flatpak-spawn");
        c.arg("--host").arg("xdg-open");
        c
    } else {
        command("xdg-open")
    };
    cmd.arg(target);
    Ok(cmd)
}

/// Opens `primary_url` with the system's default handler. If opening fails (for example,
/// if a custom scheme handler is not found or fails to execute), falls back to `fallback_url`.
pub fn open_url_with_fallback(primary_url: &str, fallback_url: &str) {
    let primary = primary_url.to_string();
    let fallback = fallback_url.to_string();
    std::thread::spawn(move || {
        if !open_and_wait_success(&primary, Duration::from_millis(1500)) {
            log::warn!("couldn't open {primary}; falling back to {fallback}");
            let _ = open(std::ffi::OsStr::new(&fallback));
        }
    });
}

/// Starts the default system opener for `target` and returns `true` unless it fails to start
/// or exits in error within `timeout`. An opener still running after `timeout` counts as
/// success and is reaped in the background.
///
/// `explorer` exits with an error status even when it opens the target, so on Windows only a
/// failure to start counts; the registry check in `detect_discord_scheme_handler` covers the rest.
fn open_and_wait_success(target: &str, timeout: Duration) -> bool {
    let mut cmd = match opener(std::ffi::OsStr::new(target)) {
        Ok(cmd) => cmd,
        Err(error) => {
            log::warn!("couldn't resolve the system opener for {target}: {error}");
            return false;
        }
    };
    if cfg!(windows) {
        return spawn_detached(cmd).is_ok();
    }
    let mut child = match cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(c) => c,
        Err(e) => {
            log::warn!("couldn't start the opener for {target}: {e}");
            return false;
        }
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return true;
            }
            Err(_) => return false,
        }
    }
}

/// Shows `path` selected in the file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let mut cmd = command("open");
        cmd.arg("-R").arg(path);
        spawn_detached(cmd)
    } else if cfg!(windows) {
        reveal_in_explorer(path)
    } else {
        open(path.parent().unwrap_or(path).as_os_str())
    }
}

#[cfg(windows)]
fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = command(windows_system_program("explorer.exe")?);
    // Passed raw: `arg` would wrap all of `/select,...` in quotes when the path has a space
    // (`C:\Program Files\...`), and Explorer then ignores the switch and opens Documents.
    // A quote in the path would end the quoted part early and let the rest reach Explorer as
    // switches; no Windows path has one, so refuse it.
    let arg = explorer_select_arg(path).ok_or_else(|| format!("{} isn't a usable path", path.display()))?;
    cmd.raw_arg(arg);
    spawn_detached(cmd)
}

#[cfg(not(windows))]
fn reveal_in_explorer(_path: &Path) -> Result<(), String> {
    Err("Explorer is only on Windows".into())
}

/// Explorer's `/select,"<path>"` argument as it goes on the command line: only the path is quoted,
/// and forward slashes become backslashes, which Explorer needs to find the item. `None` for a path
/// with a `"` in it.
#[cfg_attr(not(windows), allow(dead_code))]
fn explorer_select_arg(path: &Path) -> Option<std::ffi::OsString> {
    let s = path.to_str()?;
    if s.contains('"') {
        return None;
    }
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(s.replace('/', "\\"));
    arg.push("\"");
    Some(arg)
}

/// The AppleScript that quits Claude Desktop on macOS (as Quit in its menu does, waiting up to
/// 10 s), before `open -a Claude` starts it again.
pub const CLAUDE_DESKTOP_QUIT_APPLESCRIPT: &str = r#"if application "Claude" is running then
  tell application "Claude" to quit
  repeat 50 times
    if application "Claude" is not running then exit repeat
    delay 0.2
  end repeat
end if"#;

/// Quit Claude Desktop and start it again, so it loads the MCP servers in its configuration.
pub fn restart_claude_desktop() -> Result<(), String> {
    if cfg!(windows) {
        restart_claude_desktop_on_windows()
    } else if cfg!(target_os = "macos") {
        run("osascript", &["-e", CLAUDE_DESKTOP_QUIT_APPLESCRIPT], Duration::from_secs(20))?;
        run("open", &["-a", "Claude"], Duration::from_secs(10)).map(|_| ())
    } else {
        Err("restarting Claude Desktop isn't supported on this system".into())
    }
}

#[cfg(windows)]
fn restart_claude_desktop_on_windows() -> Result<(), String> {
    crate::claude_desktop::restart()
}

#[cfg(not(windows))]
fn restart_claude_desktop_on_windows() -> Result<(), String> {
    Err("Claude Desktop is restarted this way only on Windows".into())
}

/// Creates a `.lnk` on the user's Desktop that opens `target`.
///
/// Windows only. Uses the shell Desktop folder (`dirs::desktop_dir`), which follows OneDrive
/// redirection. Does not overwrite an existing desktop entry of the same name (file, directory,
/// or symlink), including against races with another creator.
#[cfg(windows)]
pub fn create_desktop_shortcut(name: &str, target: &Path) -> Result<(), String> {
    let desktop = dirs::desktop_dir().ok_or_else(|| "couldn't find the Desktop folder".to_string())?;
    create_desktop_shortcut_in(&desktop, name, target)
}

/// Same as [`create_desktop_shortcut`], but writes into `desktop` (for tests and callers that
/// already resolved the Desktop folder).
#[cfg(windows)]
pub(crate) fn create_desktop_shortcut_in(desktop: &Path, name: &str, target: &Path) -> Result<(), String> {
    // Must be a real executable path (not a missing path or a directory).
    if !target.is_file() {
        return Err(format!("{} isn't where it was installed", target.display()));
    }
    let lnk = desktop.join(format!("{name}.lnk"));
    // symlink_metadata does not follow links: a dangling symlink still counts as occupied.
    if std::fs::symlink_metadata(&lnk).is_ok() {
        return Err(format!("A desktop shortcut named {name} already exists"));
    }
    // Prefer a normal path without the `\\?\` prefix — .lnk targets work better that way.
    let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    // mslnk panics on non-UTF-8 paths; fail with a toast instead of killing the worker thread.
    if target.to_str().is_none() {
        return Err("path isn't valid Unicode".into());
    }

    // Pure Rust MS-SHLINK writer (no PowerShell). See docs/incident-2026-10-windows-antivirus.md.
    let mut link = mslnk::ShellLink::new(&target).map_err(|e| e.to_string())?;
    if let Some(dir) = target.parent().and_then(|p| p.to_str()) {
        link.set_working_dir(Some(dir.to_string()));
    }

    // Write to a sibling temp file, then publish with CREATE_NEW so we never truncate a
    // destination that appeared after the metadata check (and never follow a symlink).
    let temp = desktop.join(format!(".{name}.{}.lnk.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    if let Err(e) = link.create_lnk(&temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(e.to_string());
    }
    match publish_new_file(&temp, &lnk) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Err(format!("A desktop shortcut named {name} already exists"))
            } else {
                Err(format!("couldn't publish the desktop shortcut: {e}"))
            }
        }
    }
}

/// Copies `temp` onto `dest` only if `dest` does not already exist (no follow, no truncate).
#[cfg(windows)]
fn publish_new_file(temp: &Path, dest: &Path) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let mut src = std::fs::File::open(temp)?;
    let mut dest_file = std::fs::OpenOptions::new().write(true).create_new(true).open(dest)?;
    let mut buf = Vec::new();
    src.read_to_end(&mut buf)?;
    dest_file.write_all(&buf)?;
    dest_file.sync_all()?;
    drop(dest_file);
    let _ = std::fs::remove_file(temp);
    Ok(())
}

#[cfg(not(windows))]
pub fn create_desktop_shortcut(_name: &str, _target: &Path) -> Result<(), String> {
    Err("desktop shortcuts are only supported on Windows".into())
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod desktop_shortcut_tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};

    fn write_fake_exe(dir: &Path, file_name: &str) -> PathBuf {
        let path = dir.join(file_name);
        let mut f = fs::File::create(&path).unwrap();
        f.write_all(b"MZ").unwrap();
        path
    }

    fn read_all(path: &Path) -> Vec<u8> {
        let mut data = Vec::new();
        fs::File::open(path).unwrap().read_to_end(&mut data).unwrap();
        data
    }

    /// MS-SHLINK stores string data as UTF-16 LE; search for `s` in that encoding.
    fn lnk_contains_utf16(data: &[u8], s: &str) -> bool {
        let needle: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        if needle.is_empty() {
            return false;
        }
        data.windows(needle.len()).any(|w| w == needle.as_slice())
    }

    fn assert_lnk_points_at(lnk: &Path, target: &Path) {
        let data = read_all(lnk);
        assert!(data.len() >= 0x4c, "too small for a .lnk: {} bytes", data.len());
        assert_eq!(&data[0..4], &0x4Cu32.to_le_bytes(), "bad ShellLink header size");

        // Match production: dunce::canonicalize before reading parent (avoids 8.3 vs long mismatch).
        let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        let file_name = target.file_name().and_then(|n| n.to_str()).expect("utf-8 file name");
        let parent = target.parent().and_then(|p| p.to_str()).expect("utf-8 parent").to_owned();

        assert!(lnk_contains_utf16(&data, file_name), "shortcut missing target file name {file_name:?} as UTF-16 ({} bytes)", data.len());
        assert!(
            lnk_contains_utf16(&data, &parent) || lnk_contains_utf16(&data, &parent.replace('/', "\\")),
            "shortcut missing working directory {parent:?} as UTF-16 ({} bytes)",
            data.len()
        );
    }

    #[test]
    fn rejects_missing_target() {
        let desktop = tempfile::tempdir().unwrap();
        let missing = desktop.path().join("gone.exe");
        let err = create_desktop_shortcut_in(desktop.path(), "App", &missing).unwrap_err();
        assert!(err.contains("isn't where it was installed"), "{err}");
    }

    #[test]
    fn rejects_directory_as_target() {
        let desktop = tempfile::tempdir().unwrap();
        let dir = desktop.path().join("not-an-exe");
        fs::create_dir(&dir).unwrap();
        let err = create_desktop_shortcut_in(desktop.path(), "App", &dir).unwrap_err();
        assert!(err.contains("isn't where it was installed"), "{err}");
    }

    #[test]
    fn refuses_to_overwrite_existing_shortcut() {
        let desktop = tempfile::tempdir().unwrap();
        let target = write_fake_exe(desktop.path(), "app.exe");
        let lnk = desktop.path().join("PhotoCraft.lnk");
        fs::write(&lnk, b"existing-user-shortcut").unwrap();
        let err = create_desktop_shortcut_in(desktop.path(), "PhotoCraft", &target).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(fs::read(&lnk).unwrap(), b"existing-user-shortcut");
    }

    #[test]
    fn refuses_to_overwrite_dangling_symlink() {
        let desktop = tempfile::tempdir().unwrap();
        let target = write_fake_exe(desktop.path(), "app.exe");
        let lnk = desktop.path().join("Dangle.lnk");
        // Creating symlinks on Windows needs SeCreateSymbolicLinkPrivilege or Developer Mode.
        match std::os::windows::fs::symlink_file(desktop.path().join("missing-target.exe"), &lnk) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("skipping dangling-symlink test: privilege not held ({e})");
                return;
            }
            Err(e) => panic!("symlink_file failed: {e}"),
        }
        let err = create_desktop_shortcut_in(desktop.path(), "Dangle", &target).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert!(fs::symlink_metadata(&lnk).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(desktop.path().join("app.exe")).unwrap(), b"MZ");
    }

    #[test]
    fn create_new_publish_fails_if_dest_appears() {
        let desktop = tempfile::tempdir().unwrap();
        let target = write_fake_exe(desktop.path(), "app.exe");
        let lnk = desktop.path().join("Race.lnk");
        fs::write(&lnk, b"racer").unwrap();
        let err = create_desktop_shortcut_in(desktop.path(), "Race", &target).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(fs::read(&lnk).unwrap(), b"racer");
    }

    #[test]
    fn creates_shortcut_with_spaces_and_non_ascii_target_and_workdir() {
        let desktop = tempfile::tempdir().unwrap();
        // Non-ASCII folder + spaced exe name: both should show up in the .lnk string data.
        let sub = desktop.path().join("приложения apps");
        fs::create_dir(&sub).unwrap();
        let target = write_fake_exe(&sub, "my app.exe");
        create_desktop_shortcut_in(desktop.path(), "My App", &target).unwrap();
        let lnk = desktop.path().join("My App.lnk");
        assert_lnk_points_at(&lnk, &target);
    }

    #[test]
    fn creates_shortcut_for_name_with_apostrophe() {
        let desktop = tempfile::tempdir().unwrap();
        let target = write_fake_exe(desktop.path(), "app.exe");
        create_desktop_shortcut_in(desktop.path(), "App's Tool", &target).unwrap();
        assert_lnk_points_at(&desktop.path().join("App's Tool.lnk"), &target);
    }

    #[test]
    fn uses_provided_desktop_folder_not_a_hardcoded_path() {
        let redirected = tempfile::tempdir().unwrap();
        let target = write_fake_exe(redirected.path(), "app.exe");
        create_desktop_shortcut_in(redirected.path(), "Redirected", &target).unwrap();
        let lnk = redirected.path().join("Redirected.lnk");
        assert_lnk_points_at(&lnk, &target);
        assert!(!PathBuf::from("Redirected.lnk").exists());
    }
}

/// Whether a process started from inside `path` (an exe, an AppImage, or a `.app`) is running.
pub fn is_running(path: &Path) -> bool {
    if cfg!(windows) {
        let Some(name) = path.file_name().and_then(OsStr::to_str) else { return false };
        let filter = format!("IMAGENAME eq {name}");
        let Ok(tasklist) = windows_system_program(r"System32\tasklist.exe") else { return false };
        let mut cmd = command(tasklist);
        cmd.args(["/FI", &filter, "/NH", "/FO", "CSV"]);
        run_command(cmd, "tasklist", Duration::from_secs(5)).ok().is_some_and(|out| out.to_ascii_lowercase().contains(&name.to_ascii_lowercase()))
    } else {
        let Some(p) = path.to_str() else { return false };
        let pattern = pgrep_pattern(p);
        // pgrep exits 0 when something matches; it never matches itself.
        if in_sandbox() {
            capture("flatpak-spawn", &["--host", "pgrep", "-f", "--", &pattern], Duration::from_secs(5)).is_some()
        } else {
            capture("pgrep", &["-f", "--", &pattern], Duration::from_secs(5)).is_some()
        }
    }
}

/// A running program as the system lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningProgram {
    /// Its executable's file name, such as `photocraft.exe`.
    pub name: String,
    /// Its executable's full path, when the system gave it.
    pub path: Option<PathBuf>,
}

/// What the running programs say about a set of installed executables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Running {
    /// None of them is running.
    No,
    /// This installed executable is running.
    Confirmed(PathBuf),
    /// A program with this file name is running, and its location is unknown, so it may be
    /// another copy.
    Possible(String),
}

/// Which of `targets` runs among `programs`. A program whose path is known counts only when the
/// path is one of the targets; one whose path is unknown counts as possible when its file name is
/// a target's. A confirmed match wins over a possible one.
pub fn match_running(targets: &[PathBuf], programs: &[RunningProgram]) -> Running {
    if targets.is_empty() {
        return Running::No;
    }
    // Each file is opened once per check: every target here, every process image below.
    let identities: Vec<_> = targets.iter().map(|target| file_identity(target)).collect();
    let mut possible = None;
    for program in programs {
        match &program.path {
            Some(path) => {
                let identity = file_identity(path);
                if let Some(target) = identity
                    .and_then(|identity| targets.iter().zip(&identities).find(|(_, target)| **target == Some(identity)).map(|(target, _)| target))
                {
                    return Running::Confirmed(target.clone());
                }
                if possible.is_none()
                    && targets.iter().zip(&identities).any(|(target, target_identity)| {
                        let reported = path.to_string_lossy().replace('/', "\\");
                        let expected = target.to_string_lossy().replace('/', "\\");
                        windows_names_equal(reported.trim_start_matches(r"\\?\"), expected.trim_start_matches(r"\\?\"))
                            && (target_identity.is_none() || identity.is_none())
                    })
                {
                    possible = Some(program.name.clone());
                }
            }
            None if possible.is_none()
                && targets.iter().any(|target| windows_file_name(target).is_some_and(|name| windows_names_equal(&name, &program.name))) =>
            {
                possible = Some(program.name.clone());
            }
            None => {}
        }
    }
    possible.map_or(Running::No, Running::Possible)
}

/// Whether two Windows file names or paths are equal ignoring case, as NTFS compares them: each
/// character in the Basic Multilingual Plane is compared by its single-character uppercase form,
/// non-ASCII letters included. Windows folds only UTF-16 code units, so other characters are
/// compared as they are.
fn windows_names_equal(a: &str, b: &str) -> bool {
    fn upper(c: char) -> char {
        if u32::from(c) > 0xFFFF {
            return c;
        }
        let mut upper = c.to_uppercase();
        match (upper.next(), upper.next()) {
            // Windows does not fold a non-ASCII letter such as the dotless `ı` onto an ASCII one.
            (Some(u), None) if u32::from(u) <= 0xFFFF && (c.is_ascii() || !u.is_ascii()) => u,
            _ => c,
        }
    }
    a.chars().map(upper).eq(b.chars().map(upper))
}

/// The file name at the end of a Windows path, after the last `\` or `/`, on every platform.
fn windows_file_name(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    text.rsplit(['\\', '/']).next().filter(|name| !name.is_empty()).map(str::to_string)
}

/// Whether two executable paths identify the same file, including hardlinks and symbolic links.
#[cfg(test)]
fn same_program(left: &Path, right: &Path) -> bool {
    file_identity(left).zip(file_identity(right)).is_some_and(|(left, right)| left == right)
}

#[cfg(test)]
thread_local! {
    /// How many times [`file_identity`] has opened a file on this thread.
    static IDENTITY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn file_identity(path: &Path) -> Option<(u64, u64)> {
    #[cfg(test)]
    IDENTITY_READS.with(|reads| reads.set(reads.get() + 1));
    #[cfg(windows)]
    {
        use winsafe::{HFILE, co};
        let (file, _) = HFILE::CreateFile(
            path.to_str()?,
            co::GENERIC::default(),
            Some(co::FILE_SHARE::READ | co::FILE_SHARE::WRITE | co::FILE_SHARE::DELETE),
            None,
            co::DISPOSITION::OPEN_EXISTING,
            co::FILE_ATTRIBUTE::NORMAL,
            None,
            None,
            None,
        )
        .ok()?;
        let info = file.GetFileInformationByHandle().ok()?;
        Some((u64::from(info.dwVolumeSerialNumber), info.nFileIndex()))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Whether any of `targets` (an app's executable and its command-line tool) is running. On Windows
/// the programs are matched by full path where the system gives one; when the process list can't
/// be read, a program with a target's file name counts as possible. Elsewhere [`is_running`]
/// checks the first target.
pub fn app_running(targets: &[PathBuf]) -> Running {
    #[cfg(windows)]
    {
        let names: Vec<String> = targets.iter().filter_map(|t| t.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        match running_programs(&names) {
            Some(programs) => match_running(targets, &programs),
            None => targets
                .iter()
                .find(|target| is_running(target))
                .and_then(|target| target.file_name())
                .map_or(Running::No, |name| Running::Possible(name.to_string_lossy().into_owned())),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let Some(target) = targets.first() else { return Running::No };
        let Some(pattern) = target.to_str().map(pgrep_pattern) else {
            if in_sandbox() {
                return Running::Possible(program_name(target));
            }
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return Running::Possible(program_name(target));
            };
            let processes: Vec<_> = entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit))
                .map(|entry| entry.path())
                .collect();
            return match_process_images(target, &processes);
        };
        // pgrep -f also matches a program that only names the path in its arguments, such as
        // `tail -f <path>`, so each process it finds is checked by the executable it runs. Inside
        // the Flatpak sandbox the host's processes can't be read, so a match is only possible.
        if in_sandbox() {
            let found = capture("flatpak-spawn", &["--host", "pgrep", "-f", "--", &pattern], Duration::from_secs(5)).is_some();
            return if found { Running::Possible(program_name(target)) } else { Running::No };
        }
        let Some(pids) = capture("pgrep", &["-f", "--", &pattern], Duration::from_secs(5)) else { return Running::No };
        let processes: Vec<PathBuf> =
            pids.split_whitespace().filter(|pid| pid.bytes().all(|b| b.is_ascii_digit())).map(|pid| Path::new("/proc").join(pid)).collect();
        match_process_images(target, &processes)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        match targets.first() {
            Some(target) if is_running(target) => Running::Confirmed(target.clone()),
            _ => Running::No,
        }
    }
}

#[cfg(any(target_os = "linux", all(unix, test)))]
fn program_name(target: &Path) -> String {
    target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether the processes given by their `/proc/<pid>` folders run `target` or a program inside
/// it: as their executable (`exe`), or as the script an interpreter runs, which the system puts
/// after the interpreter and the `#!` line's own argument in `cmdline` when it starts a `#!`
/// script ([`shebang_script_index`]). A process whose
/// executable can't be read (another user's) counts as possible. A process that has exited does
/// not count, and neither does one that runs another program and only names `target` among its
/// other arguments, such as `tail -f <target>`.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn match_process_images(target: &Path, processes: &[PathBuf]) -> Running {
    use std::os::unix::ffi::OsStrExt;

    let identity = file_identity(target);
    let is_target = |path: &Path| path.starts_with(target) || identity.is_some() && file_identity(path) == identity;
    let mut possible = false;
    for process in processes {
        let exe = process.join("exe");
        let image = match std::fs::read_link(&exe) {
            Ok(image) => image,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                possible = true;
                continue;
            }
        };
        if image.starts_with(target) || is_target(&exe) {
            return Running::Confirmed(target.to_path_buf());
        }
        let Ok(cmdline) = std::fs::read(process.join("cmdline")) else { continue };
        let cwd = std::fs::read_link(process.join("cwd")).ok();
        // The script follows the interpreter and any argument retained from its `#!` line.
        let runs_script = cmdline.split(|b| *b == 0).enumerate().skip(1).any(|(index, arg)| {
            let script = PathBuf::from(std::ffi::OsStr::from_bytes(arg));
            let script = match &cwd {
                Some(cwd) if script.is_relative() => cwd.join(script),
                _ => script,
            };
            !arg.is_empty() && is_target(&script) && shebang_script_index(&script, &image).is_some_and(|indices| indices.contains(&index))
        });
        if runs_script {
            return Running::Confirmed(target.to_path_buf());
        }
    }
    if possible { Running::Possible(program_name(target)) } else { Running::No }
}

/// Returns the script's possible argument indices when `image` matches its interpreter.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn shebang_script_index(script: &Path, image: &Path) -> Option<std::ops::RangeInclusive<usize>> {
    use std::os::unix::ffi::OsStrExt;

    let mut start = [0; 256];
    let read = std::io::Read::read(&mut std::fs::File::open(script).ok()?, &mut start).ok()?;
    let line = start[..read].strip_prefix(b"#!")?;
    let line = line.split(|b| *b == b'\n').next().unwrap_or_default();
    let mut words = line.split(|b| *b == b' ' || *b == b'\t').filter(|word| !word.is_empty());
    let interpreter = Path::new(std::ffi::OsStr::from_bytes(words.next()?));
    let matches_image =
        |program: &Path| image == program || file_identity(image).zip(file_identity(program)).is_some_and(|(image, program)| image == program);
    let argument = words.next();
    if interpreter.file_name().is_some_and(|name| name == "env") {
        let matches_program = |word: &[u8]| {
            let program = Path::new(std::ffi::OsStr::from_bytes(word));
            if program.components().count() == 1 && !program.is_absolute() {
                image.file_name() == Some(program.as_os_str()) || program.to_str().and_then(which).is_some_and(|resolved| matches_image(&resolved))
            } else {
                matches_image(program)
            }
        };
        let first = argument?;
        let mut arguments: Vec<&[u8]> = words.collect();
        let split = if first == b"-S" || first == b"--split-string" {
            true
        } else if let Some(program) = first.strip_prefix(b"--split-string=").or_else(|| first.strip_prefix(b"-S")) {
            arguments.insert(0, program);
            true
        } else {
            arguments.insert(0, first);
            false
        };
        let raw = line.trim_ascii_start().strip_prefix(interpreter.as_os_str().as_bytes())?.trim_ascii_start();
        let split_string = if first == b"-S" || first == b"--split-string" {
            raw.strip_prefix(first)?.trim_ascii_start()
        } else {
            raw.strip_prefix(b"--split-string=").or_else(|| raw.strip_prefix(b"-S")).unwrap_or_default()
        };
        if split
            && let Some(arguments) = split_env_arguments(split_string)
            && let Some(program) = arguments.first().filter(|program| !program.starts_with(b"-"))
        {
            return matches_program(program).then_some(arguments.len()..=arguments.len());
        }
        let simple = arguments.iter().all(|word| !word.iter().any(|byte| matches!(byte, b'\'' | b'"' | b'\\' | b'$' | b'#')));
        if let Some(program) = arguments.first().filter(|program| !program.starts_with(b"-"))
            && simple
            && (split || arguments.len() == 1)
        {
            return matches_program(program).then_some(arguments.len()..=arguments.len());
        }
        return arguments.iter().any(|word| !word.starts_with(b"-") && matches_program(word)).then_some(1..=2);
    }
    let index = if argument.is_some() { 2 } else { 1 };
    matches_image(interpreter).then_some(index..=index)
}

#[cfg(any(target_os = "linux", all(unix, test)))]
fn split_env_arguments(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut arguments = Vec::new();
    let mut word = Vec::new();
    let mut quote = None;
    let mut started = false;
    for &byte in line {
        match byte {
            b'\\' | b'$' | b'#' => return None,
            b'\'' | b'"' if quote == Some(byte) => quote = None,
            b'\'' | b'"' if quote.is_none() => {
                quote = Some(byte);
                started = true;
            }
            b' ' | b'\t' | b'\r' if quote.is_none() => {
                if started {
                    arguments.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            _ => {
                word.push(byte);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        arguments.push(word);
    }
    Some(arguments)
}

#[cfg(any(windows, test))]
fn keep_running_program(names: &[String], program: &RunningProgram) -> bool {
    program.path.is_some() || names.iter().any(|wanted| wanted.eq_ignore_ascii_case(&program.name))
}

/// The running programs whose file name is one of `names`, with each one's full path where
/// Windows gives it (not for a program of another user or an elevated one). `None` when the
/// process list can't be read.
#[cfg(windows)]
fn running_programs(names: &[String]) -> Option<Vec<RunningProgram>> {
    use winsafe::{HPROCESS, HPROCESSLIST, co};
    /// More processes than any Windows desktop runs; the list stops there.
    const MAX_PROCESSES: usize = 65_536;
    let mut list = HPROCESSLIST::CreateToolhelp32Snapshot(co::TH32CS::SNAPPROCESS, None).ok()?;
    let mut out = Vec::new();
    for entry in list.iter_processes().take(MAX_PROCESSES) {
        let entry = entry.ok()?;
        let name = entry.szExeFile();
        let path = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID)
            .ok()
            .and_then(|process| process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32).ok())
            .map(PathBuf::from);
        let program = RunningProgram { name, path };
        if keep_running_program(names, &program) {
            out.push(program);
        }
    }
    Some(out)
}

fn windows_system_program(relative: &str) -> Result<PathBuf, String> {
    let root = std::env::var_os("SystemRoot")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "Windows didn't provide its system folder".to_string())?;
    if !root.is_absolute() {
        return Err("Windows provided a non-absolute system folder".into());
    }
    Ok(root.join(relative))
}

/// Quote the path's metacharacters for pgrep's extended regular expression.
fn pgrep_pattern(path: &str) -> String {
    let mut pattern = String::with_capacity(path.len());
    for c in path.chars() {
        if matches!(c, '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

#[cfg(test)]
mod env_tests {
    use super::*;

    #[test]
    fn each_variable_becomes_one_env_argument_with_its_value_intact() {
        let path = std::ffi::OsStr::new("/home/ana/.local/share/artcraft-launcher/versions with space.json");
        let args = env_args(&[("CRAFT_VERSIONS_FILE", path)]);
        assert_eq!(args, [std::ffi::OsString::from("--env=CRAFT_VERSIONS_FILE=/home/ana/.local/share/artcraft-launcher/versions with space.json")]);
        assert!(env_args(&[]).is_empty());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::Child;

    use super::*;

    /// A program found through a relative `PATH` entry comes back as an absolute path, so it is
    /// still a launchable location once stored.
    #[test]
    fn which_makes_a_relative_path_entry_absolute() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::write(dir.path().join("bin").join("wordcraft"), b"").unwrap();
        let path = std::env::join_paths([Path::new("bin"), Path::new("other")]).unwrap();
        let found = which_in(&path, Some(dir.path()), "wordcraft").unwrap();
        assert!(found.is_absolute() && found.is_file(), "{found:?}");
        assert_eq!(found, dir.path().join("bin").join("wordcraft"));
        // An absolute entry is used as it is; without a working folder a relative one is skipped.
        let abs = std::env::join_paths([dir.path().join("bin")]).unwrap();
        assert_eq!(which_in(&abs, None, "wordcraft"), Some(dir.path().join("bin").join("wordcraft")));
        assert_eq!(which_in(&path, None, "wordcraft"), None);
        assert_eq!(which_in(&path, Some(dir.path()), "missing"), None);
    }

    /// A process that only names the copy in its arguments runs another program, so it does not
    /// stop an update; one that runs the copy, a program inside it or a hard link to it does.
    #[test]
    fn a_process_counts_only_when_it_runs_the_copy() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("PhotoCraft.AppImage");
        std::fs::write(&copy, b"app").unwrap();
        let tail = dir.path().join("tail");
        std::fs::write(&tail, b"tail").unwrap();
        let linked = dir.path().join("linked");
        std::fs::hard_link(&copy, &linked).unwrap();
        let bundle = dir.path().join("PhotoCraft");
        std::fs::create_dir(&bundle).unwrap();
        std::fs::write(bundle.join("photocraft"), b"app").unwrap();
        let script = dir.path().join("photocraft.sh");
        std::fs::write(&script, b"#!/bin/sh\nexec photocraft\n").unwrap();
        // A stand-in for `/proc/<pid>`: `exe` links to the program, `cmdline` holds the arguments.
        let process = |name: &str, exe: &Path, args: &[&Path]| {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            std::os::unix::fs::symlink(exe, folder.join("exe")).unwrap();
            let mut cmdline = Vec::new();
            for arg in std::iter::once(exe).chain(args.iter().copied()) {
                cmdline.extend_from_slice(arg.as_os_str().as_encoded_bytes());
                cmdline.push(0);
            }
            std::fs::write(folder.join("cmdline"), cmdline).unwrap();
            folder
        };
        let reads_the_copy = process("pid-tail", &tail, &[Path::new("-f"), &copy]);
        let reads_the_script = process("pid-tail-script", &tail, &[Path::new("-f"), &script]);
        let reads_script_operand = process("pid-tail-script-operand", &tail, &[&script]);
        let runs_the_copy = process("pid-copy", &copy, &[]);
        let runs_a_link = process("pid-linked", &linked, &[]);
        let runs_inside = process("pid-inside", &bundle.join("photocraft"), &[]);
        let runs_the_script = process("pid-script", Path::new("/bin/sh"), &[&script]);
        let exited = dir.path().join("pid-exited");
        let unreadable = dir.path().join("pid-unreadable");
        std::fs::create_dir(&unreadable).unwrap();
        // A regular file in place of the link stands for an executable that can't be read.
        std::fs::write(unreadable.join("exe"), b"").unwrap();

        assert_eq!(match_process_images(&copy, std::slice::from_ref(&reads_the_copy)), Running::No);
        assert_eq!(match_process_images(&copy, &[exited, reads_the_copy.clone()]), Running::No);
        assert_eq!(match_process_images(&copy, &[reads_the_copy.clone(), runs_the_copy]), Running::Confirmed(copy.clone()));
        assert_eq!(match_process_images(&copy, &[runs_a_link]), Running::Confirmed(copy.clone()));
        assert_eq!(match_process_images(&bundle, &[reads_the_copy, runs_inside]), Running::Confirmed(bundle.clone()));
        assert_eq!(match_process_images(&script, &[reads_the_script]), Running::No);
        assert_eq!(match_process_images(&script, &[reads_script_operand]), Running::No);
        assert_eq!(match_process_images(&script, &[runs_the_script]), Running::Confirmed(script.clone()));
        // `#!/bin/sh -e` puts `-e` between the interpreter and the script.
        let strict = dir.path().join("strict.sh");
        std::fs::write(&strict, b"#!/bin/sh -e\nexec photocraft\n").unwrap();
        let runs_strict = process("pid-strict", Path::new("/bin/sh"), &[Path::new("-e"), &strict]);
        assert_eq!(match_process_images(&strict, &[runs_strict]), Running::Confirmed(strict.clone()));
        let reads_strict = process("pid-tail-strict", &tail, &[&strict]);
        assert_eq!(match_process_images(&strict, &[reads_strict]), Running::No);
        let env_script = dir.path().join("env.sh");
        std::fs::write(&env_script, b"#!/usr/bin/env sh\nexec photocraft\n").unwrap();
        let runs_env_script = process("pid-env-script", Path::new("/bin/sh"), &[&env_script]);
        assert_eq!(match_process_images(&env_script, &[runs_env_script]), Running::Confirmed(env_script.clone()));
        let reads_env_script = process("pid-tail-env-script", &tail, &[&env_script]);
        assert_eq!(match_process_images(&env_script, &[reads_env_script]), Running::No);
        for (case, shebang, flags) in [
            ("split-short", "#!/usr/bin/env -S python3 -u", vec!["-u"]),
            ("split-long", "#!/usr/bin/env --split-string python3 -u", vec!["-u"]),
            ("split-equals", "#!/usr/bin/env --split-string=python3 -u", vec!["-u"]),
            ("split-attached", "#!/usr/bin/env -Spython3 -u", vec!["-u"]),
            ("split-many", "#!/usr/bin/env -S python3 -u -B", vec!["-u", "-B"]),
            ("split-quoted", "#!/usr/bin/env -S python3 \"-u\" \"-B\"", vec!["-u", "-B"]),
            ("split-single-quotes", "#!/usr/bin/env -S 'python3' '-u' '-B'", vec!["-u", "-B"]),
            ("split-quoted-space", "#!/usr/bin/env -S python3 \"two words\" -B", vec!["two words", "-B"]),
            ("split-quoted-empty", "#!/usr/bin/env -S python3 '' -B", vec!["", "-B"]),
            ("split-no-flags", "#!/usr/bin/env -S python3", vec![]),
            ("env-option", "#!/usr/bin/env -i python3", vec![]),
            ("env-options", "#!/usr/bin/env -i -S python3 -u", vec!["-u"]),
            ("env-unset", "#!/usr/bin/env --unset=PYTHONPATH python3", vec![]),
        ] {
            let script = dir.path().join(format!("{case}.py"));
            std::fs::write(&script, format!("{shebang}\nprint('app')\n")).unwrap();
            let mut args: Vec<&Path> = flags.iter().map(Path::new).collect();
            args.push(&script);
            let runs_script = process(&format!("pid-{case}"), Path::new("/usr/bin/python3"), &args);
            assert_eq!(match_process_images(&script, &[runs_script]), Running::Confirmed(script.clone()), "{case}");
            let reads_script = process(&format!("pid-tail-{case}"), &tail, &[Path::new("-f"), &script]);
            assert_eq!(match_process_images(&script, &[reads_script]), Running::No, "{case}");
            if !flags.is_empty() && shebang.contains("env -S ") {
                let wrong_index = process(&format!("pid-wrong-index-{case}"), Path::new("/usr/bin/python3"), &[&script]);
                assert_eq!(match_process_images(&script, &[wrong_index]), Running::No, "{case}");
            }
        }
        let raw_script = dir.path().join(std::ffi::OsStr::from_bytes(b"photo\xff.sh"));
        std::fs::write(&raw_script, b"#!/bin/sh\n").unwrap();
        let runs_raw = process("pid-raw", Path::new("/bin/sh"), &[&raw_script]);
        assert_eq!(match_process_images(&raw_script, &[runs_raw]), Running::Confirmed(raw_script.clone()));
        let reads_raw = process("pid-tail-raw", &tail, &[&raw_script]);
        assert_eq!(match_process_images(&raw_script, &[reads_raw]), Running::No);
        assert_eq!(match_process_images(&copy, &[unreadable]), Running::Possible("PhotoCraft.AppImage".into()));
    }

    /// A `#!` script started as the copy runs under its interpreter, and `tail -f` on the copy runs
    /// another program: only the script stops an update.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_script_copy_is_found_and_a_reader_of_it_is_not() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("photocraft");
        std::fs::write(&copy, b"#!/bin/sh\nprintf 'ready\\n'\nread line\n").unwrap();
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();
        let start = |cmd: &mut std::process::Command| {
            let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let mut ready = String::new();
            BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready).unwrap();
            assert_eq!(ready, "ready\n");
            RunningProbe(child)
        };
        {
            let _reader = start(command("/bin/sh").args(["-c", "printf 'ready\\n'; read line", "sh"]).arg(&copy));
            assert_eq!(app_running(std::slice::from_ref(&copy)), Running::No);
        }
        let _script = start(&mut command(&copy));
        assert_eq!(app_running(std::slice::from_ref(&copy)), Running::Confirmed(copy.clone()));

        let raw_copy = dir.path().join(std::ffi::OsStr::from_bytes(b"photo\xffcraft"));
        std::fs::write(&raw_copy, b"#!/bin/sh\nprintf 'ready\\n'\nread line\n").unwrap();
        std::fs::set_permissions(&raw_copy, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _raw_script = start(&mut command(&raw_copy));
        assert_eq!(app_running(std::slice::from_ref(&raw_copy)), Running::Confirmed(raw_copy.clone()));
    }

    struct RunningProbe(Child);

    impl RunningProbe {
        fn start(path: &str) -> Self {
            let child = command("/bin/sh")
                .args(["-c", "printf 'ready\\n'; read line", path])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let mut probe = Self(child);
            let mut ready = String::new();
            BufReader::new(probe.0.stdout.take().unwrap()).read_line(&mut ready).unwrap();
            assert_eq!(ready, "ready\n");
            probe
        }
    }

    impl Drop for RunningProbe {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn running_paths_are_matched_literally() {
        let root = format!("/tmp/artcraft-launcher-process-{}", std::process::id());
        for (actual, requested, expected) in [
            ("plain/PhotoCraft.app", "plain/PhotoCraft.app", true),
            ("Apps (work)/PhotoCraft.app", "Apps (work)/PhotoCraft.app", true),
            ("Apps [work]/PhotoCraft.app", "Apps [work]/PhotoCraft.app", true),
            ("other/PhotoCraftXapp", "other/PhotoCraft.app", false),
            ("symbols/应用.^$*+?()[]{}|\\.app", "symbols/应用.^$*+?()[]{}|\\.app", true),
        ] {
            let actual = format!("{root}/{actual}");
            let requested = format!("{root}/{requested}");
            let _probe = RunningProbe::start(&actual);
            assert_eq!(is_running(Path::new(&requested)), expected, "{requested}");
        }
    }
}

#[cfg(test)]
mod running_tests {
    use super::*;

    #[test]
    fn an_executable_path_that_does_not_exist_is_not_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("photocraft.exe");
        assert!(!same_program(&missing, &missing));
    }

    #[test]
    fn a_matching_reported_path_with_unreadable_identity_is_possible() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photocraft.exe");
        let programs = [RunningProgram { name: "photocraft.exe".into(), path: Some(path.clone()) }];
        assert_eq!(match_running(&[path], &programs), Running::Possible("photocraft.exe".into()));
    }

    /// Windows compares names without case for non-ASCII letters too.
    #[test]
    fn an_unreadable_path_or_name_matches_without_case_beyond_ascii() {
        let target = PathBuf::from(r"C:\Équipe\Photocraft.exe");
        let by_path = [RunningProgram { name: "photocraft.exe".into(), path: Some(PathBuf::from(r"c:\équipe\photocraft.exe")) }];
        assert_eq!(match_running(std::slice::from_ref(&target), &by_path), Running::Possible("photocraft.exe".into()));
        let named = PathBuf::from(r"C:\Apps\Éditeur.exe");
        let by_name = [RunningProgram { name: "éditeur.exe".into(), path: None }];
        assert_eq!(match_running(&[named], &by_name), Running::Possible("éditeur.exe".into()));
        let other = [RunningProgram { name: "photocraft.exe".into(), path: Some(PathBuf::from(r"c:\equipe\photocraft.exe")) }];
        assert_eq!(match_running(&[target], &other), Running::No);
        let deseret = [RunningProgram { name: "a.exe".into(), path: Some(PathBuf::from("C:\\\u{10428}\\a.exe")) }];
        assert_eq!(match_running(&[PathBuf::from("C:\\\u{10400}\\a.exe")], &deseret), Running::No);
        let dotless = [RunningProgram { name: "F\u{131}lmCraft.exe".into(), path: None }];
        assert_eq!(match_running(&[PathBuf::from(r"C:\Apps\FilmCraft.exe")], &dotless), Running::No);
    }

    #[test]
    fn hardlinked_executable_paths_identify_the_same_program() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photocraft.exe");
        let alias = dir.path().join("other.exe");
        std::fs::write(&source, b"program").unwrap();
        std::fs::hard_link(&source, &alias).unwrap();
        assert!(same_program(&source, &alias));
    }

    #[test]
    fn matching_opens_each_target_and_each_process_image_once() {
        let dir = tempfile::tempdir().unwrap();
        let targets: Vec<_> = ["photocraft.exe", "photocraft-cli.exe", "helper.exe"]
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                std::fs::write(&path, name.as_bytes()).unwrap();
                path
            })
            .collect();
        let programs: Vec<_> = (0..4)
            .map(|index| {
                let path = dir.path().join(format!("other-{index}.exe"));
                std::fs::write(&path, b"other").unwrap();
                RunningProgram { name: format!("other-{index}.exe"), path: Some(path) }
            })
            .collect();
        IDENTITY_READS.with(|reads| reads.set(0));
        assert_eq!(match_running(&targets, &programs), Running::No);
        assert_eq!(IDENTITY_READS.with(std::cell::Cell::get), targets.len() + programs.len());
    }

    #[test]
    fn a_known_process_image_is_kept_when_its_name_differs() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photocraft.exe");
        let alias = dir.path().join("other.exe");
        std::fs::write(&source, b"program").unwrap();
        std::fs::hard_link(&source, &alias).unwrap();
        let program = RunningProgram { name: "other.exe".into(), path: Some(alias) };
        let programs: Vec<_> = std::iter::once(program).filter(|program| keep_running_program(&["photocraft.exe".into()], program)).collect();
        assert_eq!(match_running(&[source], &programs), Running::Confirmed(dir.path().join("photocraft.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn enumeration_matches_a_running_hardlink_and_rejects_a_distinct_copy() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::process::{Child, Stdio};

        if std::env::var_os("CRAFT_RUNNING_IMAGE_FIXTURE").is_some() {
            std::io::stdout().write_all(b"\nready\n").unwrap();
            std::io::stdout().flush().unwrap();
            std::io::stdin().read_exact(&mut [0]).unwrap();
            return;
        }

        struct Probe(Child);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let start = |path: &Path| {
            let mut child = Probe(
                command(path)
                    .args(["--exact", "process::running_tests::enumeration_matches_a_running_hardlink_and_rejects_a_distinct_copy", "--nocapture"])
                    .env("CRAFT_RUNNING_IMAGE_FIXTURE", "1")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let mut output = BufReader::new(child.0.stdout.as_mut().unwrap());
            let mut line = String::new();
            loop {
                line.clear();
                assert!(output.read_line(&mut line).unwrap() > 0, "fixture exited before readiness");
                if line.trim_end() == "ready" {
                    break;
                }
            }
            child
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("probe.exe");
        let alias = dir.path().join("other.exe");
        let other_dir = dir.path().join("separate");
        std::fs::create_dir(&other_dir).unwrap();
        let distinct = other_dir.join("probe.exe");
        let executable = std::env::current_exe().unwrap();
        std::fs::copy(&executable, &source).unwrap();
        std::fs::copy(&executable, &distinct).unwrap();
        std::fs::hard_link(&source, &alias).unwrap();
        let active = start(&alias);
        assert_eq!(
            match_running(std::slice::from_ref(&source), &running_programs(&["probe.exe".into()]).unwrap()),
            Running::Confirmed(source.clone())
        );
        drop(active);
        let _distinct = start(&distinct);
        assert_eq!(match_running(&[source], &running_programs(&["probe.exe".into()]).unwrap()), Running::No);
    }

    #[cfg(unix)]
    #[test]
    fn distinct_case_sensitive_executable_paths_are_not_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let lower = dir.path().join("craft");
        let upper = dir.path().join("Craft");
        std::fs::create_dir(&lower).unwrap();
        if let Err(error) = std::fs::create_dir(&upper) {
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            return;
        }
        let lower = lower.join("photocraft.exe");
        let upper = upper.join("photocraft.exe");
        std::fs::write(&lower, b"one").unwrap();
        std::fs::write(&upper, b"two").unwrap();
        assert!(!same_program(&lower, &upper));
    }

    fn targets() -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let targets = vec![dir.path().join("photocraft.exe"), dir.path().join("photocraft-cli.exe")];
        for path in &targets {
            std::fs::write(path, b"program").unwrap();
        }
        (dir, targets)
    }

    fn program(name: &str, path: Option<&str>) -> RunningProgram {
        RunningProgram { name: name.into(), path: path.map(PathBuf::from) }
    }

    #[test]
    fn the_installed_app_or_its_command_line_tool_is_confirmed_by_path() {
        let (_dir, targets) = targets();
        let gui = [program("photocraft.exe", Some(&targets[0].to_string_lossy()))];
        assert_eq!(match_running(&targets, &gui), Running::Confirmed(targets[0].clone()));
        #[cfg(windows)]
        let cli_path = PathBuf::from(format!(r"\\?\{}", targets[1].display()).to_uppercase());
        #[cfg(not(windows))]
        let cli_path = targets[1].clone();
        let cli = [program("photocraft-cli.exe", Some(&cli_path.to_string_lossy()))];
        assert_eq!(match_running(&targets, &cli), Running::Confirmed(targets[1].clone()));
    }

    #[test]
    fn another_copy_with_the_same_name_is_not_this_one() {
        let (_dir, targets) = targets();
        let other =
            [program("photocraft.exe", Some(r"D:\Portable\PhotoCraft\photocraft.exe")), program("notepad.exe", Some(r"C:\Windows\notepad.exe"))];
        assert_eq!(match_running(&targets, &other), Running::No);
        assert_eq!(match_running(&targets, &[]), Running::No);
    }

    #[test]
    fn a_name_without_a_path_is_only_possible_and_a_confirmed_match_wins() {
        let (_dir, targets) = targets();
        let unknown = [program("PhotoCraft-CLI.exe", None)];
        assert_eq!(match_running(&targets, &unknown), Running::Possible("PhotoCraft-CLI.exe".into()));
        let both = [program("photocraft.exe", None), program("photocraft.exe", Some(&targets[0].to_string_lossy()))];
        assert_eq!(match_running(&targets, &both), Running::Confirmed(targets[0].clone()));
        let slashed = [PathBuf::from("C:/Apps/PhotoCraft/photocraft.exe")];
        assert_eq!(match_running(&slashed, &[program("PHOTOCRAFT.EXE", None)]), Running::Possible("PHOTOCRAFT.EXE".into()));
    }

    #[test]
    fn a_program_reached_through_a_link_is_the_installed_one() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("PhotoCraft");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("photocraft.exe"), b"program").unwrap();
        let link = dir.path().join("Linked");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(&link).arg(&folder).status().unwrap().success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        let installed = vec![link.join("photocraft.exe")];
        let running = [program("photocraft.exe", Some(&folder.join("photocraft.exe").to_string_lossy()))];
        assert_eq!(match_running(&installed, &running), Running::Confirmed(installed[0].clone()));
        let missing = [program("photocraft.exe", Some(&dir.path().join("Other").join("photocraft.exe").to_string_lossy()))];
        assert_eq!(match_running(&installed, &missing), Running::No);
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;

    /// A shell command line, for the platform's shell.
    fn shell(script: &str) -> (&'static str, [&str; 2]) {
        if cfg!(windows) { ("cmd", ["/C", script]) } else { ("/bin/sh", ["-c", script]) }
    }

    #[cfg(windows)]
    #[test]
    fn waiting_for_a_process_ends_when_it_exits() {
        let mut child = Command::new("ping").args(["-n", "3", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        assert!(!wait_for_exit(child.id(), Duration::from_millis(200)), "it's still running");
        assert!(wait_for_exit(child.id(), Duration::from_secs(30)), "it has exited");
        child.wait().unwrap();
    }

    #[test]
    fn a_failing_helper_reports_its_own_error() {
        let (program, args) = shell(if cfg!(windows) { "echo no such image 1>&2 & exit /b 3" } else { "echo no such image >&2; exit 3" });
        assert_eq!(run(program, &args, Duration::from_secs(30)), Err("no such image".into()));
        assert_eq!(capture(program, &args, Duration::from_secs(30)), None);
    }

    #[cfg(unix)]
    #[test]
    fn successful_helpers_can_write_past_the_stdout_capture_limit() {
        let out = run("/bin/sh", &["-c", "head -c 9437184 /dev/zero"], Duration::from_secs(10)).unwrap();
        assert_eq!(out.len(), 8 << 20);
    }

    #[cfg(unix)]
    #[test]
    fn successful_helpers_can_write_past_the_stderr_capture_limit() {
        let out = run("/bin/sh", &["-c", "head -c 9437184 /dev/zero >&2"], Duration::from_secs(10));
        assert!(out.is_ok(), "the helper should finish without a broken pipe");
        assert!(out.unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_keeps_writing_still_times_out() {
        let start = Instant::now();
        let err = run("yes", &[], Duration::from_millis(100)).unwrap_err();
        assert!(err.contains("didn't finish within"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_is_told_apart_from_a_helper_that_cannot_start() {
        let mut slow = command("sleep");
        slow.arg("5");
        assert!(matches!(run_command_bounded(slow, "sleep", Duration::from_millis(100)), Err(RunError::TimedOut(_))));
        let missing = command("/nonexistent/craft-helper");
        assert!(matches!(run_command_bounded(missing, "helper", Duration::from_secs(5)), Err(RunError::Failed(_))));
    }

    #[test]
    fn a_silent_failure_and_a_success() {
        let (program, args) = shell("exit 4");
        let err = run(program, &args, Duration::from_secs(30)).unwrap_err();
        assert!(err.starts_with(&format!("{program} failed")), "{err}");
        let (program, args) = shell("echo hello");
        assert_eq!(run(program, &args, Duration::from_secs(30)).map(|out| out.trim().to_string()), Ok("hello".into()));
    }

    #[cfg(unix)]
    #[test]
    fn run_with_output_keeps_both_streams_when_a_helper_exits_nonzero() {
        let output =
            run_with_output("/bin/sh", &["-c", "printf 'assessments disabled\\n'; printf 'diagnostic\\n' >&2; exit 1"], Duration::from_secs(30))
                .unwrap();
        assert!(!output.success);
        assert_eq!(output.code, Some(1));
        assert_eq!(output.stdout, "assessments disabled\n");
        assert_eq!(output.stderr, "diagnostic\n");
    }
}

#[cfg(test)]
mod explorer_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn system_helpers_use_absolute_system_paths() {
        let root = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert_eq!(windows_system_program("explorer.exe").unwrap(), root.join("explorer.exe"));
        assert_eq!(windows_system_program(r"System32\tasklist.exe").unwrap(), root.join(r"System32\tasklist.exe"));
    }

    #[test]
    fn explorer_select_quotes_only_the_path() {
        let arg = explorer_select_arg(Path::new(r"C:\Program Files\PhotoCraft\photocraft.exe"));
        assert_eq!(arg.unwrap(), r#"/select,"C:\Program Files\PhotoCraft\photocraft.exe""#);
    }

    #[test]
    fn explorer_select_without_spaces() {
        let arg = explorer_select_arg(Path::new(r"C:\Apps\photocraft.exe"));
        assert_eq!(arg.unwrap(), r#"/select,"C:\Apps\photocraft.exe""#);
        assert_eq!(explorer_select_arg(Path::new(r#"C:\Apps" /root,C:\x.exe"#)), None);
    }

    #[test]
    fn explorer_select_uses_backslashes() {
        let arg = explorer_select_arg(Path::new("C:/Users/A B/AppData/Local/ArtCraft Launcher/apps/photocraft.exe"));
        assert_eq!(arg.unwrap(), r#"/select,"C:\Users\A B\AppData\Local\ArtCraft Launcher\apps\photocraft.exe""#);
    }
}

#[cfg(test)]
mod discord_tests {
    use super::*;

    #[test]
    fn linux_candidates_include_flatpak_and_system_paths() {
        let fake_home = Path::new("/home/testuser");
        let candidates = linux_discord_candidates(Some(fake_home));
        assert!(candidates.iter().any(|p| p.ends_with("com.discordapp.Discord.desktop")));
        assert!(candidates.iter().any(|p| p == Path::new("/home/testuser/.local/share/applications/discord.desktop")));
        assert!(candidates.iter().any(|p| p == Path::new("/usr/share/applications/discord.desktop")));
        assert!(candidates.iter().any(|p| p == Path::new("/snap/bin/discord")));
    }

    #[test]
    fn macos_candidates_include_standard_apps() {
        let fake_home = Path::new("/Users/testuser");
        let candidates = macos_discord_candidates(Some(fake_home));
        assert!(candidates.iter().any(|p| p == Path::new("/Applications/Discord.app")));
        assert!(candidates.iter().any(|p| p == Path::new("/Users/testuser/Applications/Discord.app")));
        assert!(candidates.iter().any(|p| p == Path::new("/Applications/Discord Canary.app")));
    }

    #[test]
    fn discord_url_gives_app_or_web_url() {
        use artcraft_launcher_core::catalog::{DISCORD_APP_URL, DISCORD_URL};
        let url = discord_url();
        assert!(url == DISCORD_URL || url == DISCORD_APP_URL);
    }
}

#[cfg(test)]
mod inherited_pipe_tests {
    use super::*;
    use std::io::Write;

    fn fixture_args(name: &str, marker: &str) -> Vec<String> {
        let (_, module) = module_path!().split_once("::").unwrap();
        // libtest accepts arbitrary skip filters; this one carries our private fixture path.
        vec!["--ignored".into(), "--exact".into(), format!("{module}::{name}"), "--nocapture".into(), "--skip".into(), marker.into()]
    }

    fn fixture_dir() -> std::path::PathBuf {
        let args: Vec<String> = std::env::args().collect();
        std::path::PathBuf::from(&args[args.iter().position(|arg| arg == "--skip").unwrap() + 1])
    }

    #[test]
    #[ignore = "self-spawned subprocess fixture"]
    fn pipe_holder() {
        let dir = fixture_dir();
        let buffer = [b'x'; 64 << 10];
        // Both streams exceed the capture cap before the direct child exits.
        for _ in 0..144 {
            std::io::stdout().write_all(&buffer).unwrap();
            std::io::stderr().write_all(&buffer).unwrap();
        }
        std::fs::write(dir.join("ready"), []).unwrap();
        // Hold the pipes far longer than any deadline the test tries, so a capture that waited
        // for them would show; the test's guard stops this early.
        let start = Instant::now();
        while !dir.join("stop").exists() && start.elapsed() < HOLD {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(dir.join("done"), []).unwrap();
    }

    #[test]
    #[ignore = "self-spawned subprocess fixture"]
    fn pipe_parent() {
        let dir = fixture_dir();
        let descendant = command(std::env::current_exe().unwrap()).args(fixture_args("pipe_holder", dir.to_str().unwrap())).spawn().unwrap();
        std::fs::write(dir.join("spawned"), []).unwrap();
        // No deadline of its own: run() kills this process at its deadline if it is too slow.
        let start = Instant::now();
        while !dir.join("ready").exists() && start.elapsed() < HOLD {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dir.join("ready").exists(), "descendant did not fill both captured pipes");
        std::fs::write(dir.join("parent-returning"), []).unwrap();
        // Dropping Child leaves the finite fixture running with inherited stdout/stderr.
        drop(descendant);
    }

    /// How long the descendant holds the pipes when nothing stops it.
    const HOLD: Duration = Duration::from_secs(120);

    struct StopHolder(tempfile::TempDir);

    impl Drop for StopHolder {
        fn drop(&mut self) {
            let _ = std::fs::write(self.0.path().join("stop"), []);
            if !self.0.path().join("spawned").exists() {
                return;
            }
            let start = Instant::now();
            while !self.0.path().join("done").exists() && start.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[test]
    fn exited_helper_does_not_wait_past_deadline_for_inherited_pipes() {
        let exe = std::env::current_exe().unwrap();
        // The direct child has to start a second test process and fill both pipes before the
        // deadline, which can take seconds on a slow or emulated machine. An attempt where it
        // didn't get that far says nothing about inherited pipes: retry with a longer deadline.
        const MAX_DEADLINE: Duration = Duration::from_secs(16);
        let mut deadline = Duration::from_secs(1);
        loop {
            let holder = StopHolder(tempfile::tempdir().unwrap());
            let args = fixture_args("pipe_parent", holder.0.path().to_str().unwrap());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let start = Instant::now();
            let result = run(exe.to_str().unwrap(), &args, deadline);
            let elapsed = start.elapsed();
            let parent_returned = holder.0.path().join("parent-returning").exists();
            // The child timing out says nothing about the inherited pipes; its own deadline
            // expired first, as does an attempt that never reached the marker.
            let child_timeout = matches!(&result, Err(error) if error.contains("didn't finish within"));
            if (!parent_returned || child_timeout) && deadline < MAX_DEADLINE {
                deadline *= 4;
                continue;
            }
            assert!(parent_returned, "direct child did not exit its fixture within {deadline:?}");
            let pipe_timeout = matches!(&result, Err(error) if error.contains("still being captured at the"));
            assert!(pipe_timeout, "expected the inherited-pipe deadline, not the child's; helper returned {result:?}, elapsed: {elapsed:?}");
            // The descendant would hold the pipes for HOLD, far past this bound.
            assert!(deadline * 2 < HOLD);
            assert!(elapsed < deadline * 2, "capture exceeded its caller deadline {deadline:?}: {elapsed:?}");
            // The guard stops the finite descendant and waits for its completion marker on failures too.
            break;
        }
    }
}

/// Runs a helper while polling cancellation and draining its bounded output.
#[cfg(target_os = "linux")]
pub(crate) fn cancellable_output(mut cmd: Command, check: impl Fn() -> Result<(), String>) -> Result<std::process::Output, String> {
    check()?;
    let mut child =
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("couldn't run flatpak ({e})"))?;
    let (stdout, stderr) = (read_all(child.stdout.take()), read_all(child.stderr.take()));
    let started = Instant::now();
    let status = loop {
        if started.elapsed() >= Duration::from_secs(60 * 60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Flatpak did not finish within one hour".into());
        }
        if let Err(e) = check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("couldn't wait for flatpak ({e})"));
            }
        }
    };
    let deadline = Instant::now();
    while !stdout.is_finished() || !stderr.is_finished() {
        check()?;
        if deadline.elapsed() > Duration::from_secs(5) {
            return Err("Flatpak output did not close after completion".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(std::process::Output { status, stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() })
}

#[cfg(all(test, target_os = "linux"))]
mod update_cancel_tests {
    use super::*;

    #[test]
    fn cancels_a_running_helper_promptly() {
        let mut cmd = command("sleep");
        cmd.arg("30");
        let start = Instant::now();
        let result = cancellable_output(cmd, || if start.elapsed() >= Duration::from_millis(100) { Err("cancelled".into()) } else { Ok(()) });
        assert_eq!(result.unwrap_err(), "cancelled");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn retains_both_output_streams_and_exit_status() {
        let mut cmd = command("sh");
        cmd.args(["-c", "printf output; printf error >&2; exit 7"]);
        let output = cancellable_output(cmd, || Ok(())).unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"output");
        assert_eq!(output.stderr, b"error");
    }
}
