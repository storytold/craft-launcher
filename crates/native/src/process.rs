//! Starting programs: the Craft Apps themselves, the file manager, and helper tools.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A `Command` that won't flash a console window on Windows, and clears AppImage-injected
/// environment variables that corrupt system helper binaries and external applications. It also
/// removes the launcher's own GitHub token from the child's environment, so a program started
/// with a plain `Command::new` instead of this helper would inherit that credential.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    // The launcher's GitHub token is its own credential. Installed apps, including approved
    // community apps, have no business with it (audit: launcher #2).
    cmd.env_remove(crate::http::GITHUB_TOKEN_ENV);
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

/// Runs a helper in the `C` locale (`LC_ALL=C`) so programmatic output parsing does not break
/// under translated system locales.
#[cfg(target_os = "linux")]
pub fn capture_c_locale(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut cmd = command(program);
    cmd.args(args).env("LC_ALL", "C");
    run_command(cmd, program, timeout).ok()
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
    /// The exit code, or `None` when a signal ended the helper.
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
    spawn_observed_for(cmd, STARTUP)
}

fn spawn_observed_for(cmd: Command, startup: Duration) -> Result<(), String> {
    match observe_startup(cmd, startup)? {
        None => Ok(()),
        Some(status) => Err(format!("The Developer Build exited during startup ({status}).")),
    }
}

/// How long a launch watches a new process for an immediate exit.
const STARTUP: Duration = Duration::from_secs(1);

/// Starts `cmd` and watches it for `startup`. Returns the exit status when it failed in that
/// time; `None` when it is still running (it is then reaped in the background, never killed) or
/// exited cleanly, which can be a handoff to an instance that is already running.
fn observe_startup(mut cmd: Command, startup: Duration) -> Result<Option<std::process::ExitStatus>, String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("couldn't start it ({e})"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(None),
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if started.elapsed() < startup => std::thread::sleep(Duration::from_millis(15)),
            Ok(None) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(None);
            }
            Err(error) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(format!("couldn't watch it start ({error})"));
            }
        }
    }
}

pub(crate) enum LibraryProbe<'a> {
    #[cfg(target_os = "linux")]
    Local(&'a Path),
    Host(&'a Path),
}

/// Watches an installed app or its platform launcher. Pass the native executable when known.
/// An app that fails straight away is reported instead of vanishing: most often the system
/// lacks a shared library it links, which the dynamic loader prints to the app's (discarded)
/// error output, so the libraries are found again with `ldd` and named in the error.
pub(crate) fn spawn_app(cmd: Command, exe: Option<LibraryProbe<'_>>) -> Result<(), String> {
    match observe_startup(cmd, STARTUP)? {
        None => Ok(()),
        Some(status) => {
            let missing = exe.map(missing_libraries).unwrap_or_default();
            if missing.is_empty() {
                Err(format!("it quit as soon as it started ({status})"))
            } else {
                Err(missing_libraries_message(&missing, cfg!(target_os = "freebsd")))
            }
        }
    }
}

/// The shared libraries `exe` links that the system can't find, from `ldd`. Empty when there
/// are none, or on systems without `ldd`.
fn missing_libraries(probe: LibraryProbe<'_>) -> Vec<String> {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return Vec::new();
    }
    const LDD: &str = "/usr/bin/ldd";
    let (mut cmd, exe) = match probe {
        LibraryProbe::Host(path) if in_sandbox() => {
            let mut cmd = command("flatpak-spawn");
            cmd.args(["--host", LDD]);
            (cmd, path)
        }
        #[cfg(target_os = "linux")]
        LibraryProbe::Local(path) => (command(LDD), path),
        LibraryProbe::Host(path) => (command(LDD), path),
    };
    cmd.arg(exe);
    match run_command_bounded(cmd, "ldd", Duration::from_secs(5)) {
        // ldd may exit nonzero when a library is missing; what it printed still says which.
        Ok(output) => not_found_libraries(&format!("{}\n{}", output.stdout, output.stderr)),
        Err(_) => Vec::new(),
    }
}

/// The libraries `ldd` output lists as `name => not found` (glibc and FreeBSD print the same).
fn not_found_libraries(ldd_output: &str) -> Vec<String> {
    let mut libraries: Vec<String> = Vec::new();
    for line in ldd_output.lines() {
        if let Some((library, target)) = line.trim().split_once(" => ")
            && target.trim_start().starts_with("not found")
            && !libraries.iter().any(|l| l == library)
        {
            libraries.push(library.to_string());
        }
    }
    libraries
}

/// What to tell the user about `missing` libraries, with the `pkg` packages that provide them
/// on FreeBSD. Other systems name their packages differently, so they get the libraries only.
fn missing_libraries_message(missing: &[String], freebsd: bool) -> String {
    let mut message = format!("it needs shared libraries that aren't installed: {}.", missing.join(", "));
    let mut packages: Vec<&str> = Vec::new();
    if freebsd {
        for package in missing.iter().flat_map(|l| freebsd_packages(l)) {
            if !packages.contains(package) {
                packages.push(package);
            }
        }
    }
    if packages.is_empty() {
        message.push_str(" Install them with your system's package manager.");
    } else {
        message.push_str(&format!(" Install them as root with: pkg install {}", packages.join(" ")));
    }
    message
}

/// The FreeBSD packages that provide `library` (a soname such as `libasound.so.2`): the
/// runtime libraries the Craft Apps link, as the FreeBSD build installs them.
fn freebsd_packages(library: &str) -> &'static [&'static str] {
    match library.split(".so").next().unwrap_or(library) {
        // ALSA on FreeBSD plays through OSS, which alsa-plugins provides; without it the app
        // starts but has no sound.
        "libasound" => &["alsa-lib", "alsa-plugins"],
        "libvulkan" => &["vulkan-loader"],
        "libxkbcommon" | "libxkbcommon-x11" => &["libxkbcommon"],
        "libwayland-client" | "libwayland-cursor" | "libwayland-egl" => &["wayland"],
        "libX11" | "libX11-xcb" => &["libX11"],
        "libXcursor" => &["libXcursor"],
        "libXrandr" => &["libXrandr"],
        "libXi" => &["libXi"],
        "libxcb" => &["libxcb"],
        "libEGL" | "libGL" | "libGLESv2" => &["libglvnd"],
        "libgbm" => &["mesa-libs"],
        "libgtk-3" | "libgdk-3" => &["gtk3"],
        "libwebkit2gtk-4.1" | "libjavascriptcoregtk-4.1" => &["webkit2-gtk_41"],
        "libsoup-3.0" => &["libsoup3"],
        "libfontconfig" => &["fontconfig"],
        "libfreetype" => &["freetype2"],
        _ => &[],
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

    #[cfg(unix)]
    #[test]
    fn installed_app_that_quits_at_startup_is_reported() {
        // Before, an installed app was started detached, so one the dynamic loader refused
        // vanished and the launch counted as a success.
        let error = launch_binary_with_env(Path::new("/bin/sh"), &["-c".into(), "exit 3".into()], &[]).unwrap_err();
        assert!(error.contains('3'), "{error}");
    }

    #[test]
    fn missing_libraries_are_read_from_both_ldd_formats() {
        let glibc = "\tlinux-vdso.so.1 (0x00007ffd)\n\tlibasound.so.2 => not found\n\tlibm.so.6 => /lib64/libm.so.6 (0x7f)\n";
        let freebsd = "/usr/local/bin/deckcraft:\n\tlibasound.so.2 => not found (0)\n\tlibvulkan.so.1 => not found (0)\n\tlibc.so.7 => /lib/libc.so.7 (0x8000)\n";
        let found = not_found_libraries(&format!("{glibc}{freebsd}"));
        assert!(found.contains(&"libasound.so.2".to_string()) && found.contains(&"libvulkan.so.1".to_string()), "{found:?}");
        assert!(!found.iter().any(|l| l.starts_with("libm") || l.starts_with("libc") || l.starts_with("linux-vdso")), "{found:?}");
        assert_eq!(found.iter().filter(|l| *l == "libasound.so.2").count(), 1, "listed once: {found:?}");
    }

    #[test]
    fn freebsd_message_names_the_packages_to_install() {
        let missing = vec!["libasound.so.2".to_string()];
        let freebsd = missing_libraries_message(&missing, true);
        assert!(freebsd.contains("libasound.so.2") && freebsd.contains("pkg install") && freebsd.contains("alsa-lib"), "{freebsd}");
        let other = missing_libraries_message(&missing, false);
        assert!(other.contains("libasound.so.2") && !other.contains("pkg install"), "{other}");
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

#[cfg(test)]
mod system_version_compat_tests {
    use super::*;

    #[test]
    fn glow_fallback_with_variable_unset_adds_it() {
        assert_eq!(system_version_compat_value(true, None).as_deref(), Some(OsStr::new("1")));
    }

    #[test]
    fn a_value_the_launcher_already_has_is_forwarded_unchanged() {
        // LaunchServices doesn't carry `open`'s environment into the app, so a value the user set
        // for the launcher (the #38 workaround) only reaches the app if it is forwarded as is,
        // whatever it is, on either renderer.
        for existing in ["1", "0", ""] {
            for glow in [true, false] {
                assert_eq!(
                    system_version_compat_value(glow, Some(OsStr::new(existing))).as_deref(),
                    Some(OsStr::new(existing)),
                    "{glow} {existing:?}"
                );
            }
        }
    }

    #[test]
    fn metal_start_with_variable_unset_leaves_the_environment_untouched() {
        assert_eq!(system_version_compat_value(false, None), None);
    }

    #[test]
    fn open_gets_the_variable_before_the_bundle_and_args_after_it() {
        let args = vec!["--hidden".to_string(), "--profile".to_string()];
        let argv = open_app_args(OsStr::new("/Applications/Example.app"), &args, Some(OsStr::new("1")));
        let pos = |s: &str| argv.iter().position(|a| a == OsStr::new(s)).unwrap_or_else(|| panic!("{s} missing: {argv:?}"));
        let env = pos("--env");
        assert_eq!(argv[env + 1].as_os_str(), OsStr::new("SYSTEM_VERSION_COMPAT=1"));
        assert!(env < pos("/Applications/Example.app"), "{argv:?}");
        assert!(pos("/Applications/Example.app") < pos("--args"), "{argv:?}");
        assert_eq!(argv.last().map(|a| a.as_os_str()), Some(OsStr::new("--profile")), "{argv:?}");
        assert_eq!(argv.iter().filter(|a| a.as_os_str() == OsStr::new("--env")).count(), 1, "{argv:?}");
    }

    #[test]
    fn open_without_the_variable_or_args_is_just_the_bundle() {
        let argv = open_app_args(OsStr::new("/Applications/Example.app"), &[], None);
        assert_eq!(argv, vec![std::ffi::OsString::from("/Applications/Example.app")]);
        let argv = open_app_args(OsStr::new("/Applications/Example.app"), &["--x".to_string()], None);
        assert!(!argv.iter().any(|a| a == OsStr::new("--env")), "{argv:?}");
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
///
/// Checks only `/.flatpak-info`, never `$FLATPAK_ID`: a terminal inside a Flatpak IDE leaks its
/// own `$FLATPAK_ID` into host child processes (see `login::flatpak_app`).
pub fn in_sandbox() -> bool {
    Path::new("/.flatpak-info").exists()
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

fn flatpak_capture_command(args: &[&str], sandboxed: bool) -> (Command, &'static str) {
    if sandboxed {
        let mut cmd = command("flatpak-spawn");
        cmd.args(["--host", "--env=LC_ALL=C", "flatpak"]).args(args);
        (cmd, "flatpak-spawn")
    } else {
        let mut cmd = command("flatpak");
        cmd.args(args).env("LC_ALL", "C");
        (cmd, "flatpak")
    }
}

/// Runs a flatpak command and captures its standard output in the `C` locale so `flatpak info`
/// and list columns stay unlocalized across every Linux locale.
pub fn capture_flatpak(args: &[&str], timeout: Duration) -> Option<String> {
    let (cmd, program) = flatpak_capture_command(args, in_sandbox());
    run_command(cmd, program, timeout).ok()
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
    // A directly started binary inherits the launcher's environment, so only the value the
    // glow fallback adds (#2319) is missing; a value already set travels on its own.
    #[cfg(target_os = "macos")]
    if GLOW_FALLBACK.load(Ordering::Relaxed) && std::env::var_os(SYSTEM_VERSION_COMPAT).is_none() {
        return spawn_observed(binary_command(exe, args, &[(SYSTEM_VERSION_COMPAT, OsStr::new("1"))]));
    }
    spawn_observed(binary_command(exe, args, &[]))
}

/// Starts an app binary from its own folder with `env` added to its environment. Inside the
/// sandbox `flatpak-spawn` does not pass the launcher's environment on, so each one becomes an
/// `--env=` argument instead.
pub fn launch_binary_with_env(exe: &Path, args: &[String], env: &[(&str, &std::ffi::OsStr)]) -> Result<(), String> {
    spawn_app(binary_command(exe, args, env), Some(LibraryProbe::Host(exe)))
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

/// Opens `target` and checks for a launch failure during a bounded grace period. Call from a
/// worker: some handlers need time to report an error; others stay open until the window closes.
#[cfg(target_os = "linux")]
pub(crate) fn open_checked(target: &std::ffi::OsStr) -> Result<(), String> {
    open_checked_cmd(opener(target)?, Duration::from_secs(10))
}

#[cfg(target_os = "linux")]
fn open_checked_cmd(cmd: Command, startup: Duration) -> Result<(), String> {
    match observe_startup(cmd, startup)? {
        Some(status) => Err(format!("the file manager exited with {status}")),
        None => Ok(()),
    }
}

/// The macOS variable that makes an app see the system version as an older one. Without it, apps
/// the launcher opens on the OpenGL fallback fail with the metal3.2 error (#841, #38, #2319).
const SYSTEM_VERSION_COMPAT: &str = "SYSTEM_VERSION_COMPAT";

/// Whether the launcher is drawing with its OpenGL (glow) fallback, which it only uses when Metal
/// couldn't draw the window (#841). Apps it opens then need `SYSTEM_VERSION_COMPAT` (#2319).
static GLOW_FALLBACK: AtomicBool = AtomicBool::new(false);

/// Records whether the launcher's current renderer attempt is the OpenGL (glow) fallback. The app
/// calls it before each window start. `run_native` returns only when the window closes, so this is
/// set before success is known. If glow also fails, no window exists and no app is launched, so a
/// stale `true` can't affect anything.
pub fn set_glow_fallback(engaged: bool) {
    GLOW_FALLBACK.store(engaged, Ordering::Relaxed);
}

/// The `SYSTEM_VERSION_COMPAT` value an app the launcher opens is given, if any. A value the
/// launcher's own environment already sets is forwarded unchanged, since LaunchServices doesn't
/// carry `open`'s environment into the app and the user's own setting (the #38 workaround) would
/// otherwise be lost. With none set, only the glow fallback adds `1`; apps opened from a Metal
/// start get an untouched environment (#2319).
pub(crate) fn system_version_compat_value(glow_fallback: bool, existing: Option<&std::ffi::OsStr>) -> Option<std::ffi::OsString> {
    match existing {
        Some(value) => Some(value.to_os_string()),
        None if glow_fallback => Some("1".into()),
        None => None,
    }
}

/// The argument list for `open` on macOS: `open [--env SYSTEM_VERSION_COMPAT=1] <bundle> [--args …]`.
/// `--env` must come before the bundle, since `open` reads its own options up to the bundle, and
/// `--args` goes after it. LaunchServices doesn't carry `open`'s own environment into the app, so the
/// variable has to be given to `open` as `--env`.
fn open_app_args(bundle: &std::ffi::OsStr, args: &[String], system_version_compat: Option<&std::ffi::OsStr>) -> Vec<std::ffi::OsString> {
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    if let Some(value) = system_version_compat {
        out.push("--env".into());
        let mut assignment = std::ffi::OsString::from(SYSTEM_VERSION_COMPAT);
        assignment.push("=");
        assignment.push(value);
        out.push(assignment);
    }
    out.push(bundle.to_os_string());
    if !args.is_empty() {
        out.push("--args".into());
        out.extend(args.iter().map(Into::into));
    }
    out
}

/// macOS: opens an `.app` bundle with `open`, handing `args` to the app (`open … --args`).
/// Windows and Linux keep the system opener's own form.
pub fn open_app(bundle: &Path, args: &[String]) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let existing = std::env::var_os(SYSTEM_VERSION_COMPAT);
        let compat = system_version_compat_value(GLOW_FALLBACK.load(Ordering::Relaxed), existing.as_deref());
        let mut cmd = command("open");
        cmd.args(open_app_args(bundle.as_os_str(), args, compat.as_deref()));
        return spawn_app(cmd, None);
    }
    let mut cmd = opener(bundle.as_os_str())?;
    if !args.is_empty() {
        cmd.arg("--args").args(args);
    }
    spawn_app(cmd, None)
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
    asked_running(path, false).unwrap_or(false)
}

/// [`is_running`], with `None` when the system gave no answer: the list of processes could not
/// be asked for, or did not come in time. A caller about to remove a program's files must not
/// read that as "not running".
pub fn is_running_checked(path: &Path) -> Option<bool> {
    asked_running(path, true)
}

/// Asks the system whether a process started from inside `path` is running. Inside a Flatpak
/// sandbox `sure` asks the host's `pgrep` for a count, which tells "none found" from a host that
/// was not reached; [`is_running`] reads both as "not running" and asks as it always did.
fn asked_running(path: &Path, sure: bool) -> Option<bool> {
    if cfg!(windows) {
        let name = path.file_name().and_then(OsStr::to_str)?;
        let filter = format!("IMAGENAME eq {name}");
        let tasklist = windows_system_program(r"System32\tasklist.exe").ok()?;
        let mut cmd = command(tasklist);
        cmd.args(["/FI", &filter, "/NH", "/FO", "CSV"]);
        let out = run_command(cmd, "tasklist", Duration::from_secs(5)).ok()?;
        Some(out.to_ascii_lowercase().contains(&name.to_ascii_lowercase()))
    } else {
        let pattern = pgrep_pattern(path.to_str()?);
        if sure || !in_sandbox() {
            return pgrep_checked(&pattern);
        }
        pgrep_answer(run_with_output("flatpak-spawn", &["--host", "pgrep", "-f", "--", &pattern], Duration::from_secs(5)).ok()?.code)
    }
}

/// Whether a command line matches `pattern`, or `None` when the system gave no answer. pgrep
/// never matches itself, and the patterns here don't match the command line that carries them
/// (flatpak-spawn's).
fn pgrep_checked(pattern: &str) -> Option<bool> {
    let timeout = Duration::from_secs(5);
    if in_sandbox() {
        // `flatpak-spawn` that cannot reach the host exits 1, as `pgrep` does for "none found".
        // The count is in the same call's output, and only `pgrep` writes one.
        pgrep_count(&run_with_output("flatpak-spawn", &["--host", "pgrep", "-c", "-f", "--", pattern], timeout).ok()?.stdout)
    } else {
        pgrep_answer(run_with_output("pgrep", &["-f", "--", pattern], timeout).ok()?.code)
    }
}

/// Whether a process that [`quit`] would end is running: one whose own program is `path`, or lies
/// inside it for a `.app`. Stricter than [`is_running`], which also counts a process that only
/// names `path` in its arguments (an editor, `tail`).
///
/// Always `false` for an AppImage: the app runs from a temporary mount, and the process that
/// carries the AppImage's path only serves its files. Also `false` for a Flatpak, whose location
/// is an app ID.
pub fn can_quit(path: &Path) -> bool {
    can_quit_checked(path).unwrap_or(false)
}

/// [`can_quit`], with `None` when the system gave no answer (see [`is_running_checked`]).
fn can_quit_checked(path: &Path) -> Option<bool> {
    #[cfg(windows)]
    return windows_processes(path).map(|processes| !processes.is_empty());
    #[cfg(not(windows))]
    match program_pattern(path) {
        Some(pattern) => pgrep_checked(&pattern),
        None => Some(false),
    }
}

/// Ends the processes [`can_quit`] finds. `Ok(false)` when there were none, `Ok(true)` once none is
/// left, `Err` when one is still running afterwards or the system doesn't say.
///
/// Without `force` they are asked to end: SIGTERM, or a close request to each window on Windows
/// (a worker without a window can't be asked and stays). With `force` they end at once.
pub fn quit(path: &Path, force: bool) -> Result<bool, String> {
    quit_within(path, force, Duration::from_secs(10))
}

fn quit_within(path: &Path, force: bool, patience: Duration) -> Result<bool, String> {
    const NO_ANSWER: &str = "the running programs couldn't be checked";
    if !can_quit_checked(path).ok_or(NO_ANSWER)? {
        return Ok(false);
    }
    // Neither tool's exit code says whether everything ended; can_quit_checked does.
    #[cfg(windows)]
    {
        let processes = windows_processes(path).ok_or(NO_ANSWER)?;
        let mut cmd = command(windows_system_program(r"System32\taskkill.exe")?);
        for (id, _) in &processes {
            cmd.args(["/PID", &id.to_string()]);
        }
        if force {
            cmd.arg("/F");
        }
        let _ = run_command(cmd, "taskkill", Duration::from_secs(10));
    }
    #[cfg(not(windows))]
    if let Some(pattern) = program_pattern(path) {
        let _ = on_host("pkill", &[if force { "-KILL" } else { "-TERM" }, "-f", "--", &pattern]);
    }
    let deadline = Instant::now() + patience;
    loop {
        let running = can_quit_checked(path);
        if running == Some(false) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Err(running.map_or(NO_ANSWER, |_| "it is still running").into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The running processes whose program is the file at `path`, not another copy with the same name.
/// Holding a handle keeps its process id from being reused before the process is stopped. `None`
/// when Windows didn't list the processes.
#[cfg(windows)]
fn windows_processes(path: &Path) -> Option<Vec<(u32, winsafe::guard::CloseHandleGuard<winsafe::HPROCESS>)>> {
    use winsafe::{HPROCESS, HPROCESSLIST, co};

    let (Some(name), Ok(program)) = (path.file_name().and_then(OsStr::to_str), path.canonicalize()) else { return Some(Vec::new()) };
    let mut list = HPROCESSLIST::CreateToolhelp32Snapshot(co::TH32CS::SNAPPROCESS, None).ok()?;
    let mut found = Vec::new();
    for entry in list.iter_processes() {
        let entry = entry.ok()?;
        if !entry.szExeFile().eq_ignore_ascii_case(name) {
            continue;
        }
        // Another account's process, or one that has just exited, can't be opened: not ours to stop.
        let Ok(process) = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID) else { continue };
        let Ok(image) = process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32) else { continue };
        if Path::new(&image).canonicalize().is_ok_and(|image| image == program) {
            found.push((entry.th32ProcessID, process));
        }
    }
    Some(found)
}

/// The pgrep pattern for command lines that start with `path` (see [`can_quit`]).
#[cfg(not(windows))]
fn program_pattern(path: &Path) -> Option<String> {
    let extension = path.extension().unwrap_or_default();
    if !path.is_absolute() || extension.eq_ignore_ascii_case("AppImage") {
        return None;
    }
    let end = if extension == "app" { "/" } else { "( |$)" };
    Some(format!("^{}{end}", pgrep_pattern(path.to_str()?)))
}

/// Runs a process tool where the apps run: on the host, also from inside the Flatpak sandbox.
#[cfg(not(windows))]
fn on_host(tool: &str, args: &[&str]) -> Option<String> {
    if in_sandbox() {
        capture("flatpak-spawn", &[&["--host", tool], args].concat(), Duration::from_secs(5))
    } else {
        capture(tool, args, Duration::from_secs(5))
    }
}

/// What `pgrep`'s exit code says: 0 when a process matched and 1 when none did. Any other code,
/// or none (a signal ended it), is no answer: the pattern was refused or the list was not read.
fn pgrep_answer(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// What `pgrep -c` wrote: the number of processes that matched, `0` when none did. Anything
/// else, or nothing, is no answer: `pgrep` did not run, or it does not know `-c`.
fn pgrep_count(stdout: &str) -> Option<bool> {
    stdout.trim().parse::<u64>().ok().map(|matched| matched > 0)
}

#[cfg(test)]
mod pgrep_tests {
    use super::*;

    /// A host that was not reached and "none found" both end with exit code 1. Only the count
    /// tells them apart, so a caller about to remove a program's files is not told "not running"
    /// by a query that never ran.
    #[test]
    fn a_count_that_was_not_written_is_no_answer() {
        assert_eq!(pgrep_answer(Some(1)), Some(false), "the exit code alone cannot tell");
        assert_eq!(pgrep_count(""), None, "the host was not reached");
        assert_eq!(pgrep_count("pgrep: invalid option -- 'c'\n"), None);
        assert_eq!(pgrep_count("0\n"), Some(false));
        assert_eq!(pgrep_count("2\n"), Some(true));
    }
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

/// Quote the path's metacharacters for pgrep's extended regular expression. One character
/// goes in a bracket class, so the pattern never matches its own text: in the Flatpak sandbox
/// the host's pgrep also sees `flatpak-spawn`, whose command line carries the pattern.
fn pgrep_pattern(path: &str) -> String {
    let mut pattern = String::with_capacity(path.len() + 2);
    let mut bracketed = false;
    for c in path.chars() {
        if !bracketed && !matches!(c, '^' | '[' | ']' | '\\') {
            pattern.extend(['[', c, ']']);
            bracketed = true;
            continue;
        }
        if matches!(c, '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern
}

#[cfg(all(test, windows))]
mod windows_quit_tests {
    use std::process::Child;

    use super::*;

    struct Copy(Child);

    impl Drop for Copy {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Another copy with the same exe name in a different folder keeps running.
    #[test]
    fn quit_leaves_another_copy_with_the_same_name_running() {
        let dir = tempfile::tempdir().unwrap();
        let start = |folder: &str| {
            let exe = dir.path().join(folder).join("photocraft.exe");
            std::fs::create_dir(exe.parent().unwrap()).unwrap();
            std::fs::copy(windows_system_program(r"System32\cmd.exe").unwrap(), &exe).unwrap();
            // Waits for input that never comes.
            let child = command(&exe).args(["/D", "/Q", "/K"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
            (exe, Copy(child))
        };
        let (installed, _installed) = start("installed");
        let (portable, _portable) = start("portable");
        assert_eq!(quit(&installed, true), Ok(true));
        assert!(!can_quit(&installed));
        assert!(can_quit(&portable));
    }
}

#[cfg(test)]
mod env_tests {
    use super::*;

    #[test]
    fn commands_do_not_pass_the_launchers_github_token_on() {
        let cmd = command("x");
        assert!(cmd.get_envs().any(|(name, value)| name == crate::http::GITHUB_TOKEN_ENV && value.is_none()));
    }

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
            ("dotless/WordCraft", "dotless/WordCraft", true),
        ] {
            let actual = format!("{root}/{actual}");
            let requested = format!("{root}/{requested}");
            let _probe = RunningProbe::start(&actual);
            assert_eq!(is_running(Path::new(&requested)), expected, "{requested}");
        }
    }

    /// In the Flatpak sandbox the pattern sits on `flatpak-spawn`'s own command line while
    /// the host's pgrep runs, so a process carrying the pattern must not count as the app.
    #[test]
    fn a_process_carrying_the_pattern_is_not_the_app() {
        let root = format!("/tmp/artcraft-launcher-process-self-match-{}", std::process::id());
        for path in ["dotless/WordCraft", "dotted/WordCraft.AppImage"] {
            let path = format!("{root}/{path}");
            let _spawner = RunningProbe::start(&pgrep_pattern(&path));
            assert!(!is_running(Path::new(&path)), "{path}");
        }
    }

    /// Starts a shell whose own program name is `program`. It ends when the returned pipe is dropped.
    fn start_as(program: &str, script: &str) -> std::process::ChildStdin {
        use std::os::unix::process::CommandExt as _;
        let mut child = command("/bin/sh")
            .arg0(program)
            .args(["-c", &format!("{script} echo ready; read line")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut ready).unwrap();
        let stdin = child.stdin.take().unwrap();
        // Reaped here: an ended child that nobody waits for would still be listed.
        std::thread::spawn(move || child.wait());
        stdin
    }

    #[test]
    fn quit_ends_only_the_apps_own_processes() {
        let root = format!("/tmp/artcraft-launcher-process-quit-{}", std::process::id());
        let app = format!("{root}/Word (Craft).app");
        let other = format!("{root}/PhotoCraft.app");
        let _window = start_as(&format!("{app}/Contents/MacOS/wordcraft"), "");
        let _worker = start_as(&format!("{app}/Contents/MacOS/wordcraft-cli"), "");
        let _other = start_as(&format!("{other}/Contents/MacOS/photocraft"), "");
        // Names the app's path as an argument only, as an editor or `tail` would.
        let _reader = RunningProbe::start(&format!("{app}/Contents/Info.plist"));

        assert_eq!(quit(Path::new(&app), false), Ok(true));
        assert!(!can_quit(Path::new(&app)));
        assert!(can_quit(Path::new(&other)), "another app keeps running");
        assert!(is_running(Path::new(&app)), "a process that only names the app keeps running");
        assert_eq!(quit(Path::new(&app), false), Ok(false), "nothing left to quit");
    }

    #[test]
    fn only_a_forced_quit_ends_an_app_that_ignores_the_request() {
        let app = format!("/tmp/artcraft-launcher-process-decline-{}/wordcraft", std::process::id());
        let app = Path::new(&app);
        let _process = start_as(app.to_str().unwrap(), "trap '' TERM;");

        assert!(quit_within(app, false, Duration::from_secs(1)).is_err());
        assert!(can_quit(app));
        assert_eq!(quit(app, true), Ok(true));
    }

    /// The process carrying an AppImage's path serves the running app's files: never signal it.
    #[test]
    fn an_appimage_is_never_signalled() {
        let app = format!("/tmp/artcraft-launcher-process-image-{}/WordCraft.AppImage", std::process::id());
        let _mount = start_as(&app, "");
        assert_eq!(quit(Path::new(&app), true), Ok(false));
        assert!(is_running(Path::new(&app)));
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

    #[test]
    fn flatpak_capture_forces_c_locale_on_host_and_in_sandbox() {
        let (host_cmd, host_prog) = flatpak_capture_command(&["info", "--user", "ai.storyteller.anicraft"], false);
        assert_eq!(host_prog, "flatpak");
        assert!(host_cmd.get_envs().any(|(k, v)| k == "LC_ALL" && v == Some(std::ffi::OsStr::new("C"))), "host flatpak capture must force LC_ALL=C");

        let (sandbox_cmd, sandbox_prog) = flatpak_capture_command(&["info", "--user", "ai.storyteller.anicraft"], true);
        assert_eq!(sandbox_prog, "flatpak-spawn");
        let args: Vec<_> = sandbox_cmd.get_args().collect();
        assert_eq!(args, ["--host", "--env=LC_ALL=C", "flatpak", "info", "--user", "ai.storyteller.anicraft"]);
    }

    #[test]
    fn capture_c_locale_forces_c_locale() {
        let out = capture_c_locale("sh", &["-c", "printf '%s' \"$LC_ALL\""], Duration::from_secs(5));
        assert_eq!(out.as_deref(), Some("C"));
    }

    #[test]
    fn open_checked_reports_late_nonzero_exit() {
        let mut ok = command("sh");
        ok.args(["-c", "exit 0"]);
        assert_eq!(open_checked_cmd(ok, Duration::from_secs(3)), Ok(()));

        let mut fail = command("sh");
        fail.args(["-c", "sleep 1.1; exit 4"]);
        let err = open_checked_cmd(fail, Duration::from_secs(3)).unwrap_err();
        assert!(err.contains("exited"), "expected exit failure message, got {err}");
    }

    #[test]
    fn open_checked_stops_observing_a_long_running_handler() {
        let mut foreground = command("sh");
        foreground.args(["-c", "sleep 2; exit 4"]);
        assert_eq!(open_checked_cmd(foreground, Duration::from_millis(50)), Ok(()));
    }
}
