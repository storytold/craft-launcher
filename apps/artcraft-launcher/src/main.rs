//! ArtCraft Launcher: install, update and open the Craft App Suite.
//!
//! The window can close to the tray (menu bar) and keep checking for updates, or quit entirely.

#![cfg_attr(windows, windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod custom_icons;
mod frame_log;
#[cfg(target_os = "macos")]
mod hiding;
mod logging;
mod mock;
mod motion;
mod runtime_info;
mod settings_file;
#[cfg(all(unix, not(target_os = "macos")))]
mod settings_portal;
#[cfg(target_os = "macos")]
mod spaces;
mod storage_info;
#[cfg(target_os = "linux")]
mod system_theme;
mod theme_files;
mod tray;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use artcraft_launcher_core::protocol::Backend;
use artcraft_launcher_native::single_instance::{self, Instance};
use artcraft_launcher_native::{NativeBackend, login};
use artcraft_launcher_ui_egui::i18n;
use artcraft_launcher_ui_egui::theme::Tokens;
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings, TitleBar};
use eframe::wgpu::rwh::{HasDisplayHandle, RawDisplayHandle};

const APP_ID: &str = "ai.storyteller.artcraft-launcher";
const SETTINGS_KEY: &str = "settings";
const DEFAULT_WINDOW_SIZE: [f32; 2] = [1280.0, 820.0];
const MIN_WINDOW_SIZE: [f32; 2] = [720.0, 500.0];
/// Room reserved at the bottom of the active monitor for a taskbar or Dock when clamping the
/// initial window size (matches `craft_window::desktop::TASKBAR`).
const STARTUP_TASKBAR_RESERVE: f32 = 48.0;

type Wake = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

fn main() -> ExitCode {
    // First, so the panic report and every start-up warning are recorded (`logging`).
    let logs = logging::install();
    logging::install_panic_hook();
    let cli: Vec<_> = std::env::args_os().skip(1).collect();
    if cli.iter().any(|arg| arg == "--mock-state" || arg == "--mock-route" || arg == "--mock-capture") {
        let result = mock::run_cli(cli);
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("ArtCraft Launcher: {message}");
                ExitCode::FAILURE
            }
        };
    }
    // A copy of the launcher finishing a self-update: no window, log file or single-instance claim.
    #[cfg(windows)]
    if let Some(done) = artcraft_launcher_native::self_update::finish(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        return if done.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    // `std::env::args` panics on an argument that is not UTF-8, and the launcher is started with
    // whatever the desktop hands it: a login entry, a file manager, a terminal in a Latin-1
    // locale. It only ever looks for the two flags below, so an argument it cannot read is one it
    // would have ignored anyway — and a start-up that dies with "internal error: panicked at
    // library/std/src/env.rs" instead is the worst of both.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .filter_map(|a| match a.into_string() {
            Ok(a) => Some(a),
            Err(bad) => {
                log::warn!("ignoring an argument that is not valid UTF-8: {}", bad.to_string_lossy());
                None
            }
        })
        .collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("artcraft-launcher {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let mut hidden = args.iter().any(|a| a == login::HIDDEN_FLAG);
    let settings_path = settings_file::path(APP_ID);
    #[cfg(target_os = "macos")]
    if hidden
        && let Some(settings) = settings_path.as_deref().and_then(|path| settings_file::load::<Settings>(path, SETTINGS_KEY))
        && settings.hide_from_dock_when_hidden
        && settings.close_to_tray
    {
        // Set this before other startup work, or the Dock briefly shows the regular app during login.
        spaces::set_dock_visibility(false, true, true, true);
    }
    // Detect system language in the background so the first frame can use it.
    artcraft_launcher_ui_egui::i18n::detect_system_lang_in_background();
    // Detect Discord protocol handler in the background without blocking startup.
    artcraft_launcher_native::process::ensure_discord_detection_started();

    let wake: Wake = Arc::new(OnceLock::new());
    // A relaunched Wayland retry waits before claiming the instance port: the process that
    // relaunched it is still exiting, and its claim is what frees the port (#1705). A normal
    // start carries no budget in the environment, so it never waits here.
    if std::env::var_os(WAYLAND_RETRIES_LEFT_ENV).is_some() {
        std::thread::sleep(WAYLAND_CONNECT_RETRY_DELAY);
    }
    let starts = match single_instance::claim(wake.clone()) {
        Instance::Secondary => {
            // No log file yet (a second start must not rotate the running one's), so say it on stderr.
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "ArtCraft Launcher: another launcher already holds this account's instance port and was asked to show its window; exiting."
            );
            return ExitCode::SUCCESS;
        }
        Instance::Primary(rx) => rx,
    };
    // The log file lives in the launcher's data folder (beside the executable in portable mode);
    // opened after the arguments (so `--version` leaves no file behind) and once this is the only
    // launcher running, so a second start doesn't rotate away the running one's log. Records
    // logged until now are written to it first.
    if let Some(logs) = logs {
        match artcraft_launcher_native::paths::Paths::new() {
            Ok(paths) => match logs.attach_dir(&paths.logs()) {
                Ok(path) => log::info!("ArtCraft Launcher {}, log file {}", env!("CARGO_PKG_VERSION"), path.display()),
                Err(e) => {
                    logs.no_file();
                    log::warn!("no log file: {e}");
                }
            },
            Err(e) => {
                logs.no_file();
                log::warn!("no log file: {e}");
            }
        }
    }
    // A moved or reinstalled launcher would otherwise leave the login entry pointing at the old path.
    login::refresh();
    #[cfg(target_os = "linux")]
    adopt_older_flatpak_fonts();
    if let Some(error) =
        artcraft_launcher_native::paths::Paths::new().ok().and_then(|paths| artcraft_launcher_native::self_update::take_failure(&paths))
    {
        log::warn!("the last self-update didn't install: {error}");
    }
    let (tray_loop, woken) = sync_channel(1);
    let waker = Arc::new(Waker { window: Mutex::new(None), tray_loop, quit_pending: AtomicBool::new(false) });
    {
        let waker = waker.clone();
        let _ = wake.set(Box::new(move || waker.wake()));
    }

    // The desktop's animation setting comes over D-Bus: ask now, so the answer is in by the first frame.
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = motion::reduced();

    let backend_waker = waker.clone();
    let mut launcher = Launcher::new(Box::new(NativeBackend::new(move || backend_waker.wake())), starts, settings_path.clone());
    #[cfg(target_os = "linux")]
    {
        let theme_waker = waker.clone();
        launcher.system_theme = system_theme::Monitor::start(move || theme_waker.wake());
    }
    // Started hidden at login where a window can't hide: start in the tray without mapping one,
    // so no window flashes up. Without a tray to come back from, the window opens after all.
    let mut window = true;
    if hidden && !window_can_hide_here(|name| std::env::var_os(name)) {
        let settings = saved_settings(settings_path.as_deref());
        launcher.start(settings, &waker);
        window = launcher.tray.is_none();
    }
    // A renderer that can't start on the first-choice backend is tried again on the next one
    // (`StartupBackends`), so a graphics driver that fails the UI pipeline doesn't end the
    // launcher before its window appears.
    let mut backends = StartupBackends::new(eframe::wgpu::Backends::from_env().is_some());
    let mut wayland_retries = WaylandConnectRetries::from_env();
    // One pass per window: where a window can't hide, closing to the tray ends its pass and the
    // launcher carries on without one until the window is asked for again.
    loop {
        if window {
            let attempt = backends.current();
            // Apps the launcher opens on the glow fallback need SYSTEM_VERSION_COMPAT (#2319). Set
            // before the window starts: run_native returns only when the window closes.
            #[cfg(target_os = "macos")]
            artcraft_launcher_native::process::set_glow_fallback(attempt == RendererAttempt::Glow);
            let result = {
                let (waker, launcher) = (waker.clone(), &mut launcher);
                eframe::run_native(
                    "ArtCraft Launcher",
                    native_options(hidden, attempt),
                    Box::new(move |cc| {
                        launcher.open(cc, &waker)?;
                        Ok(Box::new(Shell::new(cc, launcher, hidden)))
                    }),
                )
            };
            waker.set_window(None);
            if let Err(e) = result {
                // The compositor may not be ready yet when a session restore starts the
                // launcher: relaunch a few times before falling back to the next backend
                // or reporting the failure (#1705). The failure can surface while the
                // event loop is created just as well as while the window is created. A
                // second `run_native` in this process can never work: winit lets a process
                // create one event loop only (`EventLoopBuilder::build` sets a flag that
                // is never cleared on native platforms), so the next attempt fails at once
                // with "EventLoop can't be recreated". The retry starts the launcher
                // from scratch, with the budget left carried in the environment. If
                // it spawns a new process, this one exits so the new process can claim
                // the instance port instead of exiting as a second instance.
                if matches!(e, eframe::Error::Winit(_) | eframe::Error::WinitEventLoop(_)) && wayland_retries.take(&e.to_string()) {
                    let attempt = WAYLAND_CONNECT_RETRIES - wayland_retries.remaining();
                    log::warn!("the Wayland connection wasn't ready yet ({e}); relaunching (attempt {attempt} of {WAYLAND_CONNECT_RETRIES})",);
                    if relaunch_with_wayland_retries_left(wayland_retries.remaining(), hidden) {
                        return ExitCode::SUCCESS;
                    }
                    // Relaunching failed: fall through and report the original failure.
                }
                if let Some(next) = backends.after_failure(&e) {
                    log::warn!("the window didn't start: {e}; trying {next} instead");
                    continue;
                }
                report_startup_failure(attempt, &e, startup_language(saved_settings(settings_path.as_deref())));
                return ExitCode::FAILURE;
            }
            // A window opened: a later start gets its own retry budget.
            wayland_retries = WaylandConnectRetries::new();
            if !std::mem::take(&mut launcher.closed_to_tray) {
                return ExitCode::SUCCESS;
            }
        }
        if !launcher.wait_in_tray(&woken) {
            return ExitCode::SUCCESS;
        }
        hidden = false;
        window = true;
    }
}

/// The native window and renderer setup. `hidden` only sets the initial visibility; the shell
/// shows the window after a tray start. `attempt` selects the renderer and, for wgpu, the backend
/// and hardware/software policy (`StartupBackends`). Non-macOS windows are undecorated because the
/// header draws the title bar, while macOS keeps its bundle icon and hides the system title. Window
/// state persists to the portable-aware settings path, system font fallback is off so the
/// deliberate bundled faces stay
/// in charge, and wgpu limits are clamped to the adapter so a short adapter cannot fail device
/// creation.
fn native_options(hidden: bool, attempt: RendererAttempt) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ArtCraft Launcher")
        .with_app_id(APP_ID)
        .with_inner_size(DEFAULT_WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE)
        .with_clamp_size_to_monitor_size(true)
        .with_visible(!hidden);
    // The header is the title bar (see `DesktopHost::title_bar`).
    viewport = if cfg!(target_os = "macos") {
        viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
    } else {
        viewport.with_decorations(false)
    };
    // On macOS the bundle's .icns is the icon. Any icon given to eframe (its egui logo when none
    // is) replaces it in the Dock at runtime with a raw bitmap, which skips the system's icon
    // treatment, so pass the empty icon, which eframe takes as "leave it alone", and skip decoding
    // the 256×256 PNG that macOS would discard.
    #[cfg(target_os = "macos")]
    {
        viewport = viewport.with_icon(egui::IconData::default());
    }
    #[cfg(not(target_os = "macos"))]
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/ai.storyteller.artcraft-launcher.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    // Persistence goes to the same file `settings_file` uses, so a portable suite keeps its
    // settings and window state inside itself instead of in the user's profile.
    eframe::NativeOptions {
        viewport,
        persist_window: true,
        persistence_path: settings_file::path(APP_ID),
        renderer: attempt.renderer(),
        wgpu_options: within_adapter_limits(wgpu_options(attempt)),
        // The launcher's typography is deliberate (its bundled Latin and monochrome emoji faces
        // plus, for a CJK language, the one system face read by `theme`). eframe's system-font
        // provider would enumerate and select fonts asynchronously, changing which face draws Han
        // text and paying startup cost.
        system_font_fallback: false,
        ..Default::default()
    }
}

/// Asks wgpu for no more than the GPU offers. egui requests wgpu's default limits on every backend
/// but GL, and creating the device fails when the adapter falls short of any one of them: the
/// Raspberry Pi 5's V3D driver allows 15 inter-stage shader variables against the default 16, and
/// the launcher exited before the first frame. egui's own shaders need far less than either.
fn within_adapter_limits(mut config: eframe::WgpuConfiguration) -> eframe::WgpuConfiguration {
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        let egui_descriptor = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = egui_descriptor(adapter);
            descriptor.required_limits = fit_limits(descriptor.required_limits, &adapter.limits());
            descriptor
        });
    }
    config
}

/// `requested`, with each limit the adapter can't meet lowered (or raised, for alignments) to
/// what it can.
fn fit_limits(requested: eframe::wgpu::Limits, adapter: &eframe::wgpu::Limits) -> eframe::wgpu::Limits {
    requested.or_worse_values_from(adapter)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RendererAttempt {
    Default,
    #[cfg(any(not(target_os = "macos"), test))]
    OpenGl,
    #[cfg(any(windows, test))]
    Software,
    #[cfg(any(windows, test))]
    SoftwareOpenGl,
    /// eframe's OpenGL renderer (glow), which draws through the system's CGL rather than wgpu. macOS
    /// only: wgpu's own OpenGL backend needs libEGL, which macOS doesn't ship (#841).
    #[cfg(target_os = "macos")]
    Glow,
}

impl RendererAttempt {
    /// The renderer eframe draws this attempt with: glow for the macOS OpenGL fallback, wgpu for
    /// every other attempt.
    fn renderer(self) -> eframe::Renderer {
        #[cfg(target_os = "macos")]
        if self == Self::Glow {
            return eframe::Renderer::Glow;
        }
        eframe::Renderer::Wgpu
    }

    fn backends(self) -> Option<eframe::wgpu::Backends> {
        match self {
            Self::Default => None,
            #[cfg(any(not(target_os = "macos"), test))]
            Self::OpenGl => Some(eframe::wgpu::Backends::GL),
            #[cfg(any(windows, test))]
            Self::Software => Some(eframe::wgpu::Backends::DX12),
            #[cfg(any(windows, test))]
            Self::SoftwareOpenGl => Some(eframe::wgpu::Backends::GL),
            // glow draws through its own renderer, not a wgpu backend list.
            #[cfg(target_os = "macos")]
            Self::Glow => None,
        }
    }

    #[cfg(any(windows, test))]
    fn accepts(self, device_type: eframe::wgpu::DeviceType) -> bool {
        let software = device_type == eframe::wgpu::DeviceType::Cpu;
        match self {
            Self::Software | Self::SoftwareOpenGl => software,
            Self::Default | Self::OpenGl => !software,
            #[cfg(target_os = "macos")]
            Self::Glow => !software,
        }
    }
}

impl std::fmt::Display for RendererAttempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Default => {
                if cfg!(windows) {
                    "hardware Direct3D 12"
                } else {
                    DEFAULT_BACKENDS_LABEL
                }
            }
            #[cfg(any(not(target_os = "macos"), test))]
            Self::OpenGl => {
                if cfg!(windows) {
                    "hardware OpenGL"
                } else {
                    "OpenGL"
                }
            }
            #[cfg(any(windows, test))]
            Self::Software => "WARP (software Direct3D 12)",
            #[cfg(any(windows, test))]
            Self::SoftwareOpenGl => "software OpenGL",
            #[cfg(target_os = "macos")]
            Self::Glow => "OpenGL",
        };
        f.write_str(name)
    }
}

/// The renderer attempts a start tries, in order, before it gives up.
///
/// Windows tries hardware D3D12, hardware GL, software D3D12 (WARP), then software GL. Both
/// renderer creation and initial surface configuration errors are returned by egui-wgpu, so broken
/// drivers can fall back to software without preferring CPU rendering on machines with working
/// hardware GL (#1907, #2005). Other platforms keep their default backend list and GL fallback.
/// On macOS a wgpu (Metal) failure is retried once on eframe's OpenGL renderer (glow), since Metal
/// can't draw the window on every Mac (#841).
///
/// `WGPU_BACKEND` is the user's own choice, so a start that names one tries that alone.
struct StartupBackends {
    current: RendererAttempt,
    remaining: Vec<RendererAttempt>,
}

impl StartupBackends {
    /// The plan for a start, where `named_by_env` says `WGPU_BACKEND` picked the backend itself.
    fn new(named_by_env: bool) -> Self {
        Self::from_plan(startup_plan(named_by_env))
    }

    fn from_plan(plan: Vec<RendererAttempt>) -> Self {
        let mut iter = plan.into_iter();
        let current = iter.next().unwrap_or(RendererAttempt::Default);
        Self { current, remaining: iter.collect() }
    }

    fn current(&self) -> RendererAttempt {
        self.current
    }

    /// The attempt to try after `error` ended the previous one, or `None` when there is nothing
    /// left to try and the launcher should report the failure and exit.
    fn after_failure(&mut self, error: &eframe::Error) -> Option<RendererAttempt> {
        // Only a renderer that couldn't be created is worth another backend. A window that failed
        // for another reason — no event loop, no display — fails the same way on all of them, and
        // retrying would only hide the first error.
        if !matches!(error, eframe::Error::Wgpu(_)) {
            self.remaining.clear();
            return None;
        }
        if self.remaining.is_empty() {
            return None;
        }
        self.current = self.remaining.remove(0);
        Some(self.current)
    }
}

/// How many times a window start that failed because the Wayland connection was not ready
/// yet is retried, by relaunching the launcher.
const WAYLAND_CONNECT_RETRIES: u8 = 3;

/// The Flatpak launcher before 0.21.1 kept its fonts in a store of its own, which the shared
/// store, mounted at the same path, now hides. Once, in the background, the families listed there
/// are installed again into the shared store; the older folder is only read, through the host.
#[cfg(target_os = "linux")]
fn adopt_older_flatpak_fonts() {
    use artcraft_launcher_native::process;
    if !process::in_sandbox() {
        return;
    }
    let (Ok(paths), Some(data)) = (artcraft_launcher_native::paths::Paths::new(), std::env::var_os("XDG_DATA_HOME")) else { return };
    let done = paths.data.join("older-fonts-adopted");
    if done.exists() {
        return;
    }
    std::thread::spawn(move || {
        // One of the older store's files, read on the host: empty when it has no such file, an
        // error when the host couldn't be asked.
        let read = |name: &str| {
            let path = std::path::Path::new(&data).join("craft-fonts").join(name);
            let path = path.to_str().ok_or("the older font store's path isn't text")?.to_owned();
            let args = ["--host", "sh", "-c", "cat -- \"$1\" 2>/dev/null || ! test -e \"$1\"", "sh", &path];
            process::run("flatpak-spawn", &args, std::time::Duration::from_secs(10))
        };
        let (text, settings) = match (read("manifest.json"), read("settings.json")) {
            (Ok(text), Ok(settings)) => (text, settings),
            (Err(e), _) | (_, Err(e)) => return log::warn!("couldn't read the older font store: {e}"),
        };
        let settings = Some(settings.as_str()).filter(|text| !text.trim().is_empty());
        // Settings alone still carry over: a missing manifest is an empty one.
        let manifest = if text.trim().is_empty() { "{}" } else { text.as_str() };
        let finished = (text.trim().is_empty() && settings.is_none())
            || match artcraft_launcher_ui_egui::adopt_families(manifest, settings) {
                Ok(adopted) => {
                    log::info!("fonts from the older store: installed {:?}, no longer available {:?}", adopted.installed, adopted.unavailable);
                    !adopted.retry
                }
                Err(e) => {
                    log::warn!("couldn't install the older store's fonts again: {e}");
                    false
                }
            };
        if finished && let Err(e) = std::fs::write(&done, b"") {
            log::warn!("couldn't record that the older fonts were installed again: {e}");
        }
    });
}

/// How long a relaunched Wayland retry waits before claiming the instance port, so the
/// process that relaunched it has exited and freed the port.
const WAYLAND_CONNECT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// The environment a relaunched process carries its Wayland retry budget left in, so the
/// next process knows how many attempts remain. It is the launcher's own bookkeeping, not
/// a setting: nothing else reads it. Its presence is also how a process knows it is a
/// retry, and so waits before claiming the instance port.
const WAYLAND_RETRIES_LEFT_ENV: &str = "ARTCRAFT_LAUNCHER_WAYLAND_RETRIES_LEFT";

/// Starts a fresh Wayland attempt. A FUSE AppImage needs a new mount, so start the
/// outer image and let the caller exit once it has spawned. An extracted AppImage
/// instead replaces its payload in place, keeping the original runtime (which owns
/// the extraction directory) waiting on the same PID. Return false if the retry
/// could not start, so the caller can report the original failure.
fn relaunch_with_wayland_retries_left(retries_left: u8, hidden: bool) -> bool {
    let args = relaunch_args(std::env::args_os().skip(1), hidden);
    #[cfg(target_os = "linux")]
    if appimage_is_extracted() {
        use std::os::unix::process::CommandExt as _;

        // AppRun execs the launcher. Replacing that process resets winit and
        // closes the close-on-exec listener without racing AppImage cleanup.
        let Ok(exe) = std::env::current_exe() else { return false };
        let error = std::process::Command::new(exe).args(args).env(WAYLAND_RETRIES_LEFT_ENV, retries_left.to_string()).exec();
        log::warn!("could not restart the extracted AppImage: {error}");
        return false;
    }

    let Ok(program) = login::program() else { return false };
    std::process::Command::new(program).args(args).env(WAYLAND_RETRIES_LEFT_ENV, retries_left.to_string()).spawn().is_ok()
}

/// Whether this AppImage is extracted rather than FUSE-mounted. The runtime can
/// consume `--appimage-extract-and-run` without exporting the equivalent environment
/// variable, so inspect the actual AppDir even if that variable is missing.
#[cfg(target_os = "linux")]
fn appimage_is_extracted() -> bool {
    if std::env::var_os("APPIMAGE").is_none() {
        return false;
    }
    let Some(appdir) = std::env::var_os("APPDIR").filter(|v| !v.is_empty()) else {
        return false;
    };
    let appdir = PathBuf::from(appdir);
    let appdir = std::fs::canonicalize(&appdir).unwrap_or(appdir);
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").ok();
    appdir_is_extracted(&appdir, mountinfo.as_deref())
}

#[cfg(any(target_os = "linux", test))]
fn appdir_is_extracted(appdir: &Path, mountinfo: Option<&str>) -> bool {
    if let Some(info) = mountinfo
        && let Some((is_mount_point, fs_type)) = mount_fs_type(appdir, info)
    {
        // A mounted AppImage owns the AppDir mount itself. An extraction can be a directory
        // under a separate FUSE mount (e.g. an SSHFS-backed TMPDIR).
        return !is_mount_point || (fs_type != "fuse" && !fs_type.starts_with("fuse."));
    }
    appdir.file_name().and_then(|n| n.to_str()).is_some_and(|name| name.starts_with("appimage_extracted_"))
}

#[cfg(any(target_os = "linux", test))]
fn mount_fs_type<'a>(target: &Path, mountinfo: &'a str) -> Option<(bool, &'a str)> {
    let mut best: Option<(usize, bool, &'a str)> = None;
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let Some(mount_point) = left.split_ascii_whitespace().nth(4) else { continue };
        let Some(fs_type) = right.split_ascii_whitespace().next() else { continue };
        let mount_path = PathBuf::from(unescape_mountinfo(mount_point));
        if target.starts_with(&mount_path) {
            let depth = mount_path.components().count();
            if best.is_none_or(|(best_depth, _, _)| depth >= best_depth) {
                best = Some((depth, mount_path == target, fs_type));
            }
        }
    }
    best.map(|(_, is_mount_point, fs_type)| (is_mount_point, fs_type))
}

#[cfg(any(target_os = "linux", test))]
fn unescape_mountinfo(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut rest = field;
    while let Some(pos) = rest.find('\\') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if after.len() >= 3
            && let Ok(byte) = u8::from_str_radix(&after[..3], 8)
        {
            out.push(byte as char);
            rest = &after[3..];
        } else {
            out.push('\\');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The arguments a relaunched Wayland retry starts with: this process's own, without
/// `--hidden` unless the window that failed was itself a hidden start. A login start that
/// had to open its window (no tray yet) stays a login start, so the retry goes to the tray
/// if one has appeared since. A window asked for later, from the tray or a second start,
/// is one the user wants to see; replaying `--hidden` would send the retry back to the tray.
fn relaunch_args(args: impl IntoIterator<Item = OsString>, hidden: bool) -> Vec<OsString> {
    args.into_iter().filter(|arg| hidden || arg != login::HIDDEN_FLAG).collect()
}

/// Retries a window start that failed because the Wayland connection was not ready yet.
///
/// When KDE restores a session it can start the launcher before the compositor is ready, and
/// the first window start then fails with a Wayland "Broken pipe" (os error 32) before any
/// window exists (#1705). The connection can break while the event loop is created just as
/// well as while the window is created, so both surfaces earn the same retries. A few tries
/// over a few seconds cover a session restore; anything else fails the same way on every
/// backend, so only this failure earns another attempt, and the budget is bounded so a start
/// that can never succeed still ends.
///
/// The retry is a fresh process, not another `run_native` in this one: winit lets a process
/// create one event loop only, so a second start in the same process fails at once with
/// "EventLoop can't be recreated" instead of connecting again. The budget left travels in
/// the environment, so a relaunched process knows how many attempts remain. The process
/// that relaunches exits once the new one is started, so the new process can claim the
/// instance port; the new process waits a moment before claiming it, so the old one has
/// exited and freed the port by then.
struct WaylandConnectRetries {
    /// Attempts left, not counting the attempt that just failed.
    remaining: u8,
}

impl WaylandConnectRetries {
    fn new() -> Self {
        Self { remaining: WAYLAND_CONNECT_RETRIES }
    }

    /// The budget a process starts with: the full budget, unless a relaunched process
    /// carries fewer attempts left in the environment.
    fn from_env() -> Self {
        Self { remaining: wayland_retries_left_from_env(std::env::var(WAYLAND_RETRIES_LEFT_ENV).ok().as_deref()) }
    }

    /// Attempts left, not counting the attempt that just failed.
    fn remaining(&self) -> u8 {
        self.remaining
    }

    /// Whether the failed start earns another attempt: its message is the early Wayland
    /// connection failure and the budget is not spent. A granted attempt uses one up. The
    /// caller only passes a winit error's message here, from either the window failure or
    /// the event-loop failure; the variant is checked at the call site, where the error
    /// itself is in hand.
    fn take(&mut self, message: &str) -> bool {
        if self.remaining == 0 || !wayland_connection_failed_early(message) {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

/// Retries left from the environment value a relaunched process carries: the number it
/// names, clamped to the budget, or the full budget when it names nothing usable.
fn wayland_retries_left_from_env(value: Option<&str>) -> u8 {
    value.and_then(|value| value.parse::<u8>().ok()).map_or(WAYLAND_CONNECT_RETRIES, |left| left.min(WAYLAND_CONNECT_RETRIES))
}

/// Whether a failed window start's message is the Wayland connection failing before the
/// first window exists: the compositor is not ready yet and the socket breaks
/// ("Broken pipe", os error 32). The failure can surface while the event loop is created
/// just as well as while the window is created, and the message is the same either way.
/// winit's `OsError` keeps its cause private, so the message is the only thing to match on.
fn wayland_connection_failed_early(message: &str) -> bool {
    message.contains("Broken pipe")
}

/// The settings the launcher saved, for the places that need them without a window having loaded
/// them (a tray start, and a start that never got a window at all).
fn saved_settings(path: Option<&Path>) -> Option<Settings> {
    path.and_then(|path| settings_file::load(path, SETTINGS_KEY))
}

/// The language the startup-failure dialog speaks.
///
/// The UI's language is set per frame from the saved preference (`LauncherUi::logic` calls
/// `i18n::set_current`), so a start that never got a frame has set nothing and `i18n::current()`
/// is still English: the dialog would answer a German user in English. Read the preference itself
/// instead.
///
/// It is used as saved, without the UI's CJK-font gate (`effective_lang`): this dialog is a native
/// one, drawn with the system's own faces, so a language egui could not have drawn is readable.
fn startup_language(saved: Option<Settings>) -> i18n::Lang {
    saved.map(|settings| i18n::Lang::from_pref(&settings.language)).unwrap_or_else(i18n::current)
}

/// Tells the user why no window appeared: the backend that was tried and the error wgpu reported
/// (#1081). The log file says the same thing, but someone whose launcher only ever fails to start
/// never sees a log, and a silent exit code 1 reads as "the launcher is broken" with nothing to
/// act on.
fn report_startup_failure(attempt: RendererAttempt, error: &eframe::Error, lang: i18n::Lang) {
    let message = startup_failure_message(lang, &backend_label(attempt), &error.to_string());
    log::error!("{message}");
    rfd::MessageDialog::new()
        .set_title("ArtCraft Launcher")
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

/// The startup-failure dialog's text in `lang`: the English message is the lookup key, and the
/// `@msg` row carries the placeholders over into the translation, as every status message does.
fn startup_failure_message(lang: i18n::Lang, backend: &str, error: &str) -> String {
    let english = format!("ArtCraft Launcher couldn't start its window on {backend}: {error}");
    i18n::message(lang, &english)
}

/// Names the backend set a start asked wgpu for, for the dialog. `WGPU_BACKEND` outranks the
/// fallback, so a start that names one is described by it, except a glow attempt, which draws
/// with OpenGL whatever `WGPU_BACKEND` names: that choice is for wgpu alone.
fn backend_label(attempt: RendererAttempt) -> String {
    #[cfg(target_os = "macos")]
    if attempt == RendererAttempt::Glow {
        return name_backends(eframe::wgpu::Backends::GL);
    }
    match eframe::wgpu::Backends::from_env().or_else(|| attempt.backends()) {
        Some(backends) => name_backends(backends),
        None => DEFAULT_BACKENDS_LABEL.to_owned(),
    }
}

/// "Direct3D 12 and OpenGL": the names users of the platform's graphics stack know. These are
/// proper names, so they stay in English in every language, like the app names.
fn name_backends(backends: eframe::wgpu::Backends) -> String {
    use eframe::wgpu::Backends;
    let names: Vec<&str> = [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Direct3D 12"), (Backends::METAL, "Metal"), (Backends::GL, "OpenGL")]
        .into_iter()
        .filter(|(backend, _)| backends.contains(*backend))
        .map(|(_, name)| name)
        .collect();
    if names.is_empty() { "the graphics backend".to_owned() } else { names.join(" and ") }
}

/// wgpu's own backend list, as [`wgpu_options`] configures it. The only other place that knows
/// which backends a start with no override asks for.
#[cfg(windows)]
const DEFAULT_BACKENDS_LABEL: &str = "Direct3D 12";
#[cfg(not(any(windows, target_os = "macos")))]
const DEFAULT_BACKENDS_LABEL: &str = "Vulkan and OpenGL";
/// macOS leaves egui-wgpu's `PRIMARY | GL` mask alone, but that doesn't put OpenGL in reach: wgpu's
/// GL backend loads `libEGL.dylib`, which macOS doesn't ship, so it finds no OpenGL adapter to pick
/// and Metal is what a start there can use. The label names what can actually be tried.
#[cfg(target_os = "macos")]
const DEFAULT_BACKENDS_LABEL: &str = "Metal";

/// Windows' attempt order when `WGPU_BACKEND` is unset: hardware D3D12, hardware GL, WARP, then
/// software GL.
#[cfg(any(windows, test))]
fn windows_startup_plan() -> Vec<RendererAttempt> {
    vec![RendererAttempt::Default, RendererAttempt::OpenGl, RendererAttempt::Software, RendererAttempt::SoftwareOpenGl]
}

fn startup_plan(named_by_env: bool) -> Vec<RendererAttempt> {
    if named_by_env {
        return vec![RendererAttempt::Default];
    }
    #[cfg(windows)]
    {
        windows_startup_plan()
    }
    #[cfg(target_os = "macos")]
    {
        // Metal first; eframe's OpenGL renderer (glow) if Metal can't draw the window (#841).
        vec![RendererAttempt::Default, RendererAttempt::Glow]
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        vec![RendererAttempt::Default, RendererAttempt::OpenGl]
    }
}

/// eframe's desktop wgpu defaults (`SurfaceConfig::LOW_LATENCY`), rather than
/// `WgpuConfiguration::default()` which resets `desired_maximum_frame_latency` to
/// `HIGH_THROUGHPUT` (`Some(2)`).
fn default_wgpu_options() -> eframe::WgpuConfiguration {
    eframe::NativeOptions::default().wgpu_options
}

/// Windows tries hardware D3D12, hardware GL, WARP, then software GL (`startup_plan`), not Vulkan:
/// Vulkan goes through vendor ICDs and third-party overlay layers, and on hybrid AMD laptops whose
/// integrated and discrete GPUs run different driver packages (common on OEM machines, where the
/// Adrenalin installer leaves the integrated GPU on the OEM driver) it crashes inside
/// `amdvlk64.dll` before the first frame. `WGPU_BACKEND` still overrides the default, and then
/// wgpu picks the adapter itself. Direct3D 12 shaders compile with FXC ([`pin_dx12_compiler`]).
///
/// Direct3D 12 presents through DirectComposition rather than straight to the window. The
/// borderless window's drop shadow moves its client area down a pixel, and a swapchain made from
/// the window is then stretched over it vertically by the compositor, blurring every horizontal
/// edge and line of text. `WGPU_DX12_PRESENTATION_SYSTEM` still overrides it.
///
/// The launcher defaults to [`eframe::wgpu::PowerPreference::LowPower`] unless `WGPU_POWER_PREF`
/// is set, so hybrid laptops stay on the integrated GPU instead of waking the discrete one (#399).
#[cfg(windows)]
fn wgpu_options(attempt: RendererAttempt) -> eframe::WgpuConfiguration {
    windows_wgpu_options(attempt, eframe::wgpu::PowerPreference::from_env())
}

/// Builds Windows' wgpu configuration using `env_power_pref` (normally
/// `PowerPreference::from_env()`), defaulting to `LowPower` while preserving eframe's
/// `LOW_LATENCY` surface configuration.
#[cfg(any(windows, test))]
fn windows_wgpu_options(attempt: RendererAttempt, env_power_pref: Option<eframe::wgpu::PowerPreference>) -> eframe::WgpuConfiguration {
    use eframe::wgpu::{Backends, Dx12Compiler, Dx12SwapchainKind, PowerPreference};
    let mut config = default_wgpu_options();
    pin_dx12_compiler(&mut config, Dx12Compiler::from_env());
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        setup.power_preference = env_power_pref.unwrap_or(PowerPreference::LowPower);
        setup.instance_descriptor.backend_options.dx12.presentation_system =
            Dx12SwapchainKind::from_env().unwrap_or(Dx12SwapchainKind::DxgiFromVisual);
        let named = Backends::from_env();
        setup.instance_descriptor.backends = named.or_else(|| attempt.backends()).unwrap_or(Backends::DX12);
        if named.is_none() {
            let integrated = setup.power_preference == PowerPreference::LowPower;
            setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
                adapters
                    .iter()
                    .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
                    .filter(|a| attempt.accepts(a.get_info().device_type))
                    .min_by_key(|a| {
                        let info = a.get_info();
                        adapter_rank(info.backend, info.device_type, integrated)
                    })
                    .cloned()
                    .ok_or_else(|| format!("no {attempt} graphics adapter can draw to the window"))
            }));
        }
    }
    config
}

/// Compiles Direct3D 12 shaders with FXC (`d3dcompiler_47.dll`, part of Windows) unless
/// `env_choice` (normally `Dx12Compiler::from_env()`, i.e. `WGPU_DX12_COMPILER`) names another.
/// wgpu's default (`Auto`) loads whichever `dxcompiler.dll` the DLL search path finds. The launcher
/// ships none, and without a matching `dxil.dll` DXC warns that the DXIL is unsigned; wgpu takes
/// the warning for a compile error, its indirect-validation pipeline fails, the device is lost
/// and the launcher exits before the first frame (#126).
#[cfg(any(windows, test))]
fn pin_dx12_compiler(config: &mut eframe::WgpuConfiguration, env_choice: Option<eframe::wgpu::Dx12Compiler>) {
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        setup.instance_descriptor.backend_options.dx12.shader_compiler = env_choice.unwrap_or(eframe::wgpu::Dx12Compiler::Fxc);
    }
}

/// Hardware before software, with D3D12 preferred within each group and the power preference
/// deciding between discrete and integrated GPUs.
#[cfg(any(windows, test))]
fn adapter_rank(backend: eframe::wgpu::Backend, device_type: eframe::wgpu::DeviceType, integrated: bool) -> (bool, bool, u8) {
    use eframe::wgpu::{Backend, DeviceType};
    let device = match device_type {
        DeviceType::DiscreteGpu => 1 + u8::from(integrated),
        DeviceType::IntegratedGpu => 2 - u8::from(integrated),
        DeviceType::Other => 3,
        DeviceType::VirtualGpu => 4,
        DeviceType::Cpu => 5,
    };
    (device_type == DeviceType::Cpu, backend != Backend::Dx12, device)
}

/// wgpu's adapter on Linux and the BSDs: the GPU the desktop runs on. egui asks for the
/// high-performance GPU, which on a hybrid laptop in PRIME on-demand mode is the discrete one while
/// the display server runs on the integrated one: every frame then crosses between the GPUs, and
/// while the window is resized it shows stale or garbled frames and can stop drawing (issue #69).
/// With no preference wgpu takes the first adapter Vulkan lists, and Mesa's device-select layer
/// lists the display server's GPU first (or the one `DRI_PRIME` picks). Without that layer the
/// order follows the ICD files, where lavapipe (`lvp_icd`) can sort before the real driver, so a
/// software rasterizer only wins when nothing else can draw. `WGPU_POWER_PREF` (`low`, `high` or
/// `none`) still overrides it, and then wgpu picks the adapter itself.
#[cfg(not(any(windows, target_os = "macos")))]
fn wgpu_options(attempt: RendererAttempt) -> eframe::WgpuConfiguration {
    use eframe::wgpu::{DeviceType, PowerPreference};
    let mut config = default_wgpu_options();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        if let Some(backends) = attempt.backends() {
            setup.instance_descriptor.backends = backends;
        }
        if let Some(preference) = PowerPreference::from_env() {
            setup.power_preference = preference;
        } else {
            setup.power_preference = PowerPreference::None;
            setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
                adapters
                    .iter()
                    .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
                    .min_by_key(|a| a.get_info().device_type == DeviceType::Cpu)
                    .cloned()
                    .ok_or_else(|| "no graphics adapter can draw to the window".to_owned())
            }));
        }
    }
    config
}

/// Keeps eframe's desktop wgpu defaults (`LOW_LATENCY`), defaults to
/// [`eframe::wgpu::PowerPreference::LowPower`] unless `WGPU_POWER_PREF` is set so dual-GPU Macs
/// stay on the integrated GPU, and skips indirect-call validation shaders on Intel Macs
/// ([`skips_indirect_validation`]).
#[cfg(target_os = "macos")]
fn wgpu_options(attempt: RendererAttempt) -> eframe::WgpuConfiguration {
    macos_wgpu_options(attempt, eframe::wgpu::PowerPreference::from_env())
}

/// Builds macOS's wgpu configuration using `env_power_pref` (normally
/// `PowerPreference::from_env()`), defaulting to `LowPower` while preserving eframe's
/// `LOW_LATENCY` surface configuration.
#[cfg(any(target_os = "macos", test))]
fn macos_wgpu_options(attempt: RendererAttempt, env_power_pref: Option<eframe::wgpu::PowerPreference>) -> eframe::WgpuConfiguration {
    use eframe::wgpu::{InstanceFlags, PowerPreference};
    let mut config = default_wgpu_options();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        setup.power_preference = env_power_pref.unwrap_or(PowerPreference::LowPower);
        if let Some(backends) = attempt.backends() {
            setup.instance_descriptor.backends = backends;
        }
        if skips_indirect_validation(std::env::consts::OS, cfg!(target_arch = "x86_64")) {
            setup.instance_descriptor.flags = setup.instance_descriptor.flags.difference(InstanceFlags::VALIDATION_INDIRECT_CALL).with_env();
        }
    }
    config
}

/// wgpu compiles its indirect-call validation shaders inside `request_device`. On old Intel Macs
/// on Big Sur and Monterey (Iris and Iris Pro among them), Metal's compiler fails on them with an
/// internal error, the device is lost and the launcher exits at startup (#344). Intel Macs skip
/// them, and other platforms keep wgpu's default. The launcher issues no indirect draws or
/// dispatches. `WGPU_VALIDATION_INDIRECT_CALL=1` still turns them back on. PhotoCraft does the same
/// (storytold/photocraft#3171).
#[cfg(any(target_os = "macos", test))]
fn skips_indirect_validation(os: &str, intel: bool) -> bool {
    os == "macos" && intel
}

/// Wakes whatever is running the launcher: the window while there is one, the tray loop otherwise.
struct Waker {
    window: Mutex<Option<egui::Context>>,
    tray_loop: SyncSender<()>,
    /// Quit was picked in the tray and no tick has taken it up yet.
    quit_pending: AtomicBool,
}

/// How long a tray Quit may wait for the window to take it up before the launcher exits anyway.
const QUIT_GRACE: Duration = Duration::from_secs(2);

impl Waker {
    fn wake(&self) {
        if let Some(ctx) = self.window.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            ctx.request_repaint();
        }
        let _ = self.tray_loop.try_send(());
    }

    /// Quit was picked in the tray. A minimized window may get no frames at all (Wayland sends none),
    /// so the quit would wait until the window is restored: if no tick has taken it up in time, exit.
    fn quit_from_tray(self: &Arc<Self>) {
        self.quit_pending.store(true, Ordering::SeqCst);
        let waker = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(QUIT_GRACE);
            if waker.quit_unseen() {
                log::warn!("the window did not answer a quit from the tray: exiting");
                std::process::exit(0);
            }
        });
    }

    /// A tick took up the quit.
    fn quit_seen(&self) {
        self.quit_pending.store(false, Ordering::SeqCst);
    }

    /// Whether a quit from the tray is still waiting (and no longer is).
    fn quit_unseen(&self) -> bool {
        self.quit_pending.swap(false, Ordering::SeqCst)
    }

    fn set_window(&self, ctx: Option<egui::Context>) {
        *self.window.lock().unwrap_or_else(PoisonError::into_inner) = ctx;
    }
}

/// Whether the window system can hide a window and show it again. Wayland can't.
fn window_can_hide(display: Option<RawDisplayHandle>) -> bool {
    !matches!(display, Some(RawDisplayHandle::Wayland(_)))
}

/// [`window_can_hide`] before there is a window, from the environment `env` reads: winit opens a
/// Wayland window wherever `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is set (Linux and the BSDs).
fn window_can_hide_here(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let wayland = || ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|name| env(name).is_some_and(|v| !v.is_empty()));
    !(cfg!(all(unix, not(target_os = "macos"))) && wayland())
}

/// What a close request does.
#[derive(Debug, PartialEq, Eq)]
enum OnClose {
    /// Keep the window and hide it.
    Hide,
    /// Let the window close and carry on in the tray without one.
    ToTray,
    Quit,
}

/// Chooses how to handle a window close, keeping the launcher running only when tray mode is enabled.
fn on_close(has_tray: bool, close_to_tray: bool, window_hides: bool) -> OnClose {
    if !(has_tray && close_to_tray) {
        OnClose::Quit
    } else if window_hides {
        OnClose::Hide
    } else {
        OnClose::ToTray
    }
}

/// What the user asked for, from the tray or by starting the launcher again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Toggle,
    Show,
    Quit,
}

/// What the launcher does next while it has no window.
#[derive(Debug, PartialEq, Eq)]
enum TrayStep {
    Stay,
    OpenWindow,
    Quit,
}

fn tray_step(requests: &[Request]) -> TrayStep {
    if requests.contains(&Request::Quit) {
        TrayStep::Quit
    } else if requests.is_empty() {
        TrayStep::Stay
    } else {
        TrayStep::OpenWindow
    }
}

/// The nearest folder at or above `initial` that exists, so Browse starts near a default that is
/// often created only by the first install (`Program Files\ArtCraft`).
fn nearest_existing_folder(initial: Option<&str>) -> Option<std::path::PathBuf> {
    let folder = initial.map(std::path::PathBuf::from)?;
    folder.ancestors().find(|candidate| candidate.is_dir()).map(|folder| folder.to_path_buf())
}

/// What `LauncherUi::logic` is told about its window while there is none: it isn't focused.
fn no_window() -> egui::RawInput {
    let viewport = egui::ViewportInfo { focused: Some(false), ..Default::default() };
    egui::RawInput { focused: false, viewports: std::iter::once((egui::ViewportId::ROOT, viewport)).collect(), ..Default::default() }
}

/// macOS sends notifications on behalf of a bundle id. When none is set, the library looks up an app named
/// "use_default" and macOS asks the user "Where is use_default?". Set ours before the first notification.
/// The library accepts only one call (even a failed one skips that lookup), so the first outcome is kept and logged once.
#[cfg(target_os = "macos")]
fn claim_notification_identity() -> &'static Result<(), String> {
    static CLAIMED: OnceLock<Result<(), String>> = OnceLock::new();
    CLAIMED.get_or_init(|| {
        let claimed = notify_rust::set_application(APP_ID).map_err(|e| e.to_string());
        if let Err(e) = &claimed {
            log::warn!("notification identity {APP_ID}: {e}");
        }
        claimed
    })
}

/// A default-folder question (format and architecture) with the host's answer.
type DefaultFolderAnswer = ((artcraft_launcher_core::PackageKind, Option<artcraft_launcher_core::Arch>), Option<String>);

/// How long the OS login-item status is reused before re-reading the OS startup entry.
const LOGIN_ITEM_FRESH_FOR: Duration = Duration::from_secs(2);

/// Caches the OS login-item query across frames (`Settings > General` asks twice per frame) and
/// updates or invalidates immediately when the user toggles it.
#[derive(Default)]
struct LoginItemCache(std::cell::Cell<Option<(std::time::Instant, bool)>>);

impl LoginItemCache {
    fn get(&self) -> bool {
        self.get_with(std::time::Instant::now(), login::is_enabled)
    }

    fn get_with(&self, now: std::time::Instant, read: impl FnOnce() -> bool) -> bool {
        if let Some((at, enabled)) = self.0.get()
            && now.saturating_duration_since(at) <= LOGIN_ITEM_FRESH_FOR
        {
            return enabled;
        }
        let enabled = read();
        self.0.set(Some((now, enabled)));
        enabled
    }

    fn set(&self, on: bool) -> Result<(), String> {
        self.set_with(on, std::time::Instant::now(), login::set_enabled)
    }

    fn set_with(&self, on: bool, now: std::time::Instant, write: impl FnOnce(bool) -> Result<(), String>) -> Result<(), String> {
        match write(on) {
            Ok(()) => {
                self.0.set(Some((now, on)));
                Ok(())
            }
            Err(err) => {
                self.0.set(None);
                Err(err)
            }
        }
    }
}

struct DesktopHost {
    software: bool,
    tray: bool,
    quit: bool,
    /// Default-folder answers by question: the fields redraw often while a dialog is open,
    /// Settings asks once per app's package, and the macOS answer probes the disk. There are
    /// only a handful of distinct questions (format and architecture).
    default_folders: Vec<DefaultFolderAnswer>,
    /// The folders Settings › General shows, worked out once: Settings asks on every frame.
    runtime: Option<artcraft_launcher_ui_egui::Runtime>,
    storage: storage_info::StorageInfo,
    /// The OS login-item state and when it was read: Settings › General asks twice per frame.
    login_item: LoginItemCache,
    /// The saved AI connections and when they were read: Settings asks on every frame.
    ai_connections: Option<(std::time::Instant, artcraft_launcher_core::ai_connections::AiConnections)>,
}

/// The title bar the header draws for the window `native_options` builds. That window keeps the
/// system's traffic lights on macOS and has no decorations elsewhere, so every host that draws in
/// it (the launcher and the mock preview) must answer the same, or macOS shows two sets of controls.
fn title_bar() -> TitleBar {
    if cfg!(target_os = "macos") { TitleBar::MacOs } else { TitleBar::Custom }
}

impl Host for DesktopHost {
    fn title_bar(&self) -> TitleBar {
        title_bar()
    }

    fn notify(&mut self, title: &str, body: &str) {
        let (title, body) = (title.to_string(), body.to_string());
        // Some platforms block while the notification is delivered.
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            claim_notification_identity();
            let mut n = notify_rust::Notification::new();
            n.summary(&title).body(&body).appname("ArtCraft Launcher");
            #[cfg(windows)]
            n.app_id(APP_ID);
            #[cfg(all(unix, not(target_os = "macos")))]
            n.icon(APP_ID);
            if let Err(e) = n.show() {
                log::warn!("notification: {e}");
            }
        });
    }

    fn has_tray(&self) -> bool {
        self.tray
    }

    fn has_desktops(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn login_item(&self) -> Option<bool> {
        Some(self.login_item.get())
    }

    fn set_login_item(&mut self, on: bool) -> Result<(), String> {
        self.login_item.set(on)
    }

    fn load_app_icon(&self, app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        custom_icons::load(app)
    }
    fn change_app_icon(&mut self, app: &artcraft_launcher_core::CraftApp) -> Result<Option<egui::ColorImage>, String> {
        custom_icons::change(app)
    }
    fn reset_app_icon(&mut self, app: &artcraft_launcher_core::CraftApp) -> Result<(), String> {
        custom_icons::reset(app)
    }
    fn app_shortcuts_supported(&self) -> bool {
        custom_icons::SHORTCUTS_SUPPORTED
    }
    fn sync_app_shortcut(
        &mut self,
        app: &artcraft_launcher_core::CraftApp,
        location: Option<&str>,
        on: bool,
    ) -> Result<artcraft_launcher_ui_egui::ShortcutIcon, String> {
        custom_icons::sync_shortcut(app, location.map(Path::new), on)
    }
    fn pick_folder(&mut self, initial: Option<&str>) -> Option<String> {
        let mut dialog = rfd::FileDialog::new();
        if let Some(folder) = nearest_existing_folder(initial) {
            dialog = dialog.set_directory(folder);
        }
        dialog.pick_folder().and_then(|p| p.to_str().map(str::to_string))
    }

    fn default_install_folder(&mut self, kind: artcraft_launcher_core::PackageKind, arch: Option<artcraft_launcher_core::Arch>) -> Option<String> {
        if let Some((_, answer)) = self.default_folders.iter().find(|(question, _)| *question == (kind, arch)) {
            return answer.clone();
        }
        let answer = artcraft_launcher_native::paths::Paths::new().ok().and_then(|paths| {
            artcraft_launcher_native::install::default_folder(kind, arch, &paths).and_then(|folder| folder.to_str().map(str::to_string))
        });
        self.default_folders.push(((kind, arch), answer.clone()));
        answer
    }

    fn reduce_motion(&self) -> bool {
        motion::reduced()
    }

    fn software_rendering(&self) -> bool {
        self.software
    }

    fn discord_url(&self) -> &'static str {
        artcraft_launcher_native::process::discord_url()
    }

    fn runtime(&self) -> Option<artcraft_launcher_ui_egui::Runtime> {
        self.runtime.clone()
    }

    fn open_runtime_folder(&mut self, folder: artcraft_launcher_ui_egui::RuntimeFolder) -> Result<(), String> {
        runtime_info::open(folder)
    }

    fn export_settings(&mut self) -> Result<bool, String> {
        let settings = settings_file::path(APP_ID).ok_or("the settings file is unavailable")?;
        runtime_info::export_settings(&settings)
    }

    fn theme_files_supported(&self) -> bool {
        true
    }

    fn open_theme_file(&mut self) -> Result<Option<Vec<u8>>, String> {
        theme_files::open()
    }

    fn save_theme_file(&mut self, name: &str, bytes: &[u8]) -> Result<bool, String> {
        theme_files::save(name, bytes)
    }

    fn storage(&mut self, apps: &[artcraft_launcher_ui_egui::StorageApp], apps_folder: Option<&str>) -> Option<artcraft_launcher_ui_egui::Storage> {
        self.storage.snapshot(apps, apps_folder)
    }

    fn ai_connections(&mut self) -> Option<artcraft_launcher_core::ai_connections::AiConnections> {
        // The store is a small file; it is read again at most every two seconds.
        if self.ai_connections.as_ref().is_none_or(|(read, _)| read.elapsed() > Duration::from_secs(2)) {
            self.ai_connections = Some((std::time::Instant::now(), artcraft_launcher_native::ai_connections::read()));
        }
        self.ai_connections.as_ref().map(|(_, connections)| connections.clone())
    }

    fn clear_download_cache(&mut self) -> Result<(), String> {
        self.storage.clear_cache()
    }

    fn move_download_cache(&mut self, parent: Option<&str>) -> Result<(), String> {
        self.storage.move_cache(parent.map(PathBuf::from))
    }

    fn open_storage_folder(&mut self, folder: artcraft_launcher_ui_egui::StorageFolder, apps_folder: Option<&str>) -> Result<(), String> {
        storage_info::open(folder, apps_folder)
    }

    fn quit(&mut self) {
        self.quit = true;
    }
}

/// Everything that outlives a window: the UI state and its backend, the tray icon, and the work
/// that goes on with or without a window.
struct Launcher {
    #[cfg(target_os = "linux")]
    system_theme: system_theme::Monitor,
    ui: LauncherUi,
    tray: Option<tray::Tray>,
    host: DesktopHost,
    /// Requests from later starts of the launcher.
    starts: Receiver<single_instance::Request>,
    /// Stands in for a window's context while only the tray exists. A window can't reuse it: a
    /// new window's renderer has none of the textures a used context has already handed out.
    windowless: egui::Context,
    /// How soon `LauncherUi::logic` asked to run again, while there is no window.
    run_again: Receiver<Duration>,
    /// The saved settings are in and the tray icon is up.
    started: bool,
    /// The window closed to carry on in the tray, not to quit.
    closed_to_tray: bool,
    /// eframe's settings file, which the launcher writes itself while there is no window.
    settings_path: Option<PathBuf>,
    waker: Option<Arc<Waker>>,
}

impl Launcher {
    fn new(backend: Box<dyn Backend>, starts: Receiver<single_instance::Request>, settings_path: Option<PathBuf>) -> Self {
        let windowless = egui::Context::default();
        let (asked, run_again) = channel();
        windowless.set_request_repaint_callback(move |info| {
            let _ = asked.send(info.delay);
        });
        Self {
            #[cfg(target_os = "linux")]
            system_theme: system_theme::Monitor::default(),
            ui: LauncherUi::new_detached(backend, Settings::default()),
            tray: None,
            host: DesktopHost {
                software: false,
                tray: false,
                quit: false,
                default_folders: Vec::new(),
                runtime: runtime_info::runtime(),
                storage: storage_info::StorageInfo::default(),
                login_item: LoginItemCache::default(),
                ai_connections: None,
            },
            starts,
            windowless,
            run_again,
            started: false,
            closed_to_tray: false,
            settings_path,
            waker: None,
        }
    }

    /// Takes in the saved settings and puts up the tray icon. On macOS the tray icon needs the
    /// event loop running, so this waits for the first window there.
    fn start(&mut self, settings: Option<Settings>, waker: &Arc<Waker>) {
        self.started = true;
        if let Some(settings) = settings {
            self.restore_saved_settings(settings);
        }
        self.waker = Some(waker.clone());
        let suite_wake = waker.clone();
        let before = self.ui.settings.clone();
        self.ui.open_suite(move || suite_wake.wake());
        // Opening the suite folder settles a Use in all apps choice the last run left unanswered.
        // That is saved now: a start in the tray takes the settings as they are for what is
        // saved, and would quit without ever writing it.
        if self.ui.settings != before {
            self.save_settings();
        }
        let (wake, on_quit) = (waker.clone(), waker.clone());
        match tray::Tray::new(move || wake.wake(), move || on_quit.quit_from_tray()) {
            Ok(t) => self.tray = Some(t),
            Err(e) => log::warn!("no tray icon: {e}"),
        }
        self.host.tray = self.tray.is_some();
    }

    fn restore_saved_settings(&mut self, mut settings: Settings) {
        // `LauncherUi::new` sees defaults before the shell loads persisted settings. Filters
        // removed from the 0.6 toolbar must be cleared at this later load boundary too.
        settings.migrate();
        self.ui.settings = settings;
    }

    /// Readies the launcher for a new window. Unless the launcher started in the tray, the first
    /// one brings the saved settings and the tray icon.
    fn open(&mut self, cc: &eframe::CreationContext<'_>, waker: &Arc<Waker>) -> Result<(), String> {
        artcraft_launcher_ui_egui::framework::install(&cc.egui_ctx, APP_ID)?;
        waker.set_window(Some(cc.egui_ctx.clone()));
        if !self.started {
            self.start(cc.storage.and_then(|s| eframe::get_value(s, SETTINGS_KEY)), waker);
        }
        self.host.software = cc.wgpu_render_state.as_ref().is_some_and(|state| {
            let info = state.adapter.get_info();
            log::info!("graphics adapter: {}", eframe::egui_wgpu::adapter_info_summary(&info));
            let software = info.device_type == eframe::wgpu::DeviceType::Cpu;
            if software {
                log::info!("software renderer {} ({:?}): reducing animations and timed redraws", info.name, info.backend);
            }
            software
        });
        self.ui.attach(&cc.egui_ctx);
        Ok(())
    }

    /// Shows or hides the menu-bar icon on macOS, logging platform errors without stopping the app.
    #[cfg(target_os = "macos")]
    fn set_tray_visible(&self, visible: bool) {
        if let Some(tray) = &self.tray
            && let Err(e) = tray.set_visible(visible)
        {
            log::warn!("couldn't change menu-bar icon visibility: {e}");
        }
    }

    /// Saves the settings with no window, where eframe would on a window's behalf.
    fn save_settings(&self) {
        let Some(path) = self.settings_path.as_deref() else { return };
        if let Err(e) = settings_file::save(path, SETTINGS_KEY, &self.ui.settings) {
            log::warn!("couldn't save the settings: {e}");
        }
    }

    /// The work that goes on with or without a window. Returns what the user asked for.
    fn tick(&mut self, ctx: &egui::Context) -> Vec<Request> {
        self.ui.logic(ctx, &mut self.host);
        let mut requests = Vec::new();
        let starts: Vec<single_instance::Request> = self.starts.try_iter().collect();
        if starts.contains(&single_instance::Request::Replace) && !self.ui.busy() {
            // A newer launcher is starting and takes over once this one has quit.
            requests.push(Request::Quit);
        } else if !starts.is_empty() {
            requests.push(Request::Show);
        }
        let actions = self.tray.as_ref().map(tray::Tray::actions).unwrap_or_default();
        for action in actions {
            match action {
                tray::TrayAction::Toggle => requests.push(Request::Toggle),
                tray::TrayAction::Show => requests.push(Request::Show),
                tray::TrayAction::Check => self.ui.check_now(),
                // Straight to the browser: works while the window is hidden in the tray.
                tray::TrayAction::Open(url) => {
                    if url == artcraft_launcher_core::catalog::DISCORD_APP_URL {
                        artcraft_launcher_native::process::open_url_with_fallback(url, artcraft_launcher_core::catalog::DISCORD_URL);
                    } else if let Err(e) = artcraft_launcher_native::process::open(std::ffi::OsStr::new(url)) {
                        log::warn!("couldn't open {url}: {e}");
                    }
                }
                tray::TrayAction::Quit => {
                    if let Some(waker) = &self.waker {
                        waker.quit_seen();
                    }
                    requests.push(Request::Quit);
                }
            }
        }
        if let Some(t) = self.tray.as_mut() {
            t.set_updates(self.ui.update_count());
        }
        if self.host.quit {
            self.host.quit = false;
            requests.push(Request::Quit);
        }
        requests
    }

    /// One [`Self::tick`] with no window.
    fn tick_in_tray(&mut self) -> Vec<Request> {
        self.ui.set_hidden_in_tray(true);
        let ctx = self.windowless.clone();
        // Only what this tick asks for says when the next one is due.
        self.run_again.try_iter().for_each(drop);
        let mut requests = Vec::new();
        let _ = ctx.run_logic(&no_window(), |ctx| requests = self.tick(ctx));
        requests
    }

    /// Carries on with no window until the user asks for it back (`true`) or quits (`false`).
    /// Settings that change meanwhile (the last check, updates announced, tray toggles) are saved
    /// as they change, as no window is there to save them.
    fn wait_in_tray(&mut self, woken: &Receiver<()>) -> bool {
        log::debug!("no window: carrying on in the tray");
        // What eframe saved as the window closed, or what was just read in at a start in the tray.
        let mut saved = self.ui.settings.clone();
        loop {
            let step = tray_step(&self.tick_in_tray());
            if self.ui.settings != saved {
                self.save_settings();
                saved = self.ui.settings.clone();
            }
            match step {
                TrayStep::OpenWindow => return true,
                TrayStep::Quit => return false,
                TrayStep::Stay => {}
            }
            // Sleep until woken, or until `LauncherUi::logic` wants its next scheduled look.
            match self.run_again.try_iter().min() {
                Some(wait) => {
                    if woken.recv_timeout(wait) == Err(RecvTimeoutError::Disconnected) {
                        std::thread::sleep(wait);
                    }
                }
                None => {
                    if woken.recv().is_err() {
                        return false;
                    }
                }
            }
        }
    }
}

/// Clamps `current` to the active monitor's usable size on startup, returning `Some(clamped)` only
/// when the window would extend past the active display or under its taskbar/Dock.
fn clamp_window_to_monitor(current: egui::Vec2, monitor: egui::Vec2) -> Option<egui::Vec2> {
    if !current.x.is_finite() || !current.y.is_finite() || !monitor.x.is_finite() || !monitor.y.is_finite() || monitor.x < 1.0 || monitor.y < 1.0 {
        return None;
    }
    let usable_y = if monitor.y > STARTUP_TASKBAR_RESERVE + 160.0 { monitor.y - STARTUP_TASKBAR_RESERVE } else { monitor.y };
    let clamped = egui::vec2(current.x.min(monitor.x), current.y.min(usable_y));
    (clamped.x < current.x - 0.5 || clamped.y < current.y - 0.5).then_some(clamped)
}

/// One window onto the launcher.
struct Shell<'a> {
    launcher: &'a mut Launcher,
    window_hides: bool,
    /// Whether the shell considers its window shown or put away. On macOS, `logic` notices when
    /// the Dock, Finder, or ⌘Tab externally unhides the app and updates this state for tray toggles.
    visible: bool,
    quitting: bool,
    /// Whether the startup window size has been checked against the active monitor.
    startup_size_clamped: bool,
    #[cfg(target_os = "macos")]
    /// Whether this process hid the app and should show its window after a system reopen.
    app_hidden_by_launcher: bool,
    #[cfg(target_os = "macos")]
    applied_tray_visibility: Option<bool>,
    /// The "show on the current desktop" setting last applied to the window (macOS).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    applied_follow: Option<bool>,
}

impl<'a> Shell<'a> {
    /// Creates the window shell and applies the startup visibility and Dock policy.
    fn new(cc: &eframe::CreationContext<'_>, launcher: &'a mut Launcher, hidden: bool) -> Self {
        let window_hides = window_can_hide(cc.display_handle().ok().map(|d| d.as_raw()));
        // Started hidden at login but there's no tray to come back from: show the window.
        let visible = !hidden || launcher.tray.is_none();
        #[cfg(target_os = "macos")]
        spaces::set_dock_visibility(
            visible,
            launcher.ui.settings.hide_from_dock_when_hidden,
            launcher.tray.is_some(),
            launcher.ui.settings.close_to_tray,
        );
        #[cfg(target_os = "macos")]
        let hidden_start_needs_reopen = should_hide_app_for_hidden_start(hidden, launcher.ui.settings.close_to_tray);
        let mut shell = Self {
            launcher,
            window_hides,
            visible: true,
            quitting: false,
            startup_size_clamped: false,
            #[cfg(target_os = "macos")]
            app_hidden_by_launcher: false,
            #[cfg(target_os = "macos")]
            applied_tray_visibility: None,
            applied_follow: None,
        };
        #[cfg(target_os = "macos")]
        shell.sync_tray_visibility();
        if !visible && window_hides {
            // Started in the tray: the window stays out of sight. On macOS this doesn't hide the
            // app as `put_away` does, since the app is still being activated as it starts, which
            // would unhide it, window and all.
            shell.visible = false;
            shell.launcher.ui.set_hidden_in_tray(true);
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            #[cfg(target_os = "macos")]
            if hidden_start_needs_reopen {
                hiding::hide();
                shell.app_hidden_by_launcher = true;
            }
        } else if !visible {
            shell.put_away(&cc.egui_ctx);
        } else {
            shell.launcher.ui.set_hidden_in_tray(false);
            if hidden {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
        }
        shell
    }

    /// Shows and focuses the window, restoring macOS app and Dock visibility when needed.
    fn show(&mut self, ctx: &egui::Context) {
        self.visible = true;
        self.launcher.ui.set_hidden_in_tray(false);
        // Before the window is ordered front, so it comes to this desktop rather than taking the
        // user to its own (macOS; the setting doesn't exist elsewhere).
        #[cfg(target_os = "macos")]
        {
            self.sync_tray_visibility();
            self.app_hidden_by_launcher = false;
            spaces::set_dock_visibility(
                true,
                self.launcher.ui.settings.hide_from_dock_when_hidden,
                self.launcher.tray.is_some(),
                self.launcher.ui.settings.close_to_tray,
            );
            let on = self.launcher.ui.settings.show_on_current_desktop;
            spaces::follow_current_desktop(on);
            self.applied_follow = Some(on);
            // Back from `put_away`, which hides the whole app here.
            hiding::unhide();
        }
        if self.window_hides {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        } else {
            // The window is already open and can't be raised from here: ask the desktop to point it out.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        ctx.request_repaint();
    }

    /// Keeps the macOS menu-bar icon in sync with the tray setting, independent of window visibility.
    #[cfg(target_os = "macos")]
    fn sync_tray_visibility(&mut self) {
        let visible = self.launcher.ui.settings.close_to_tray;
        if self.applied_tray_visibility != Some(visible) {
            self.launcher.set_tray_visible(visible);
            self.applied_tray_visibility = Some(visible);
        }
    }

    /// Puts the window away without quitting where hiding is supported, or closes it to the tray
    /// otherwise. On macOS, the Dock or an enabled tray icon can bring the hidden app back.
    fn put_away(&mut self, ctx: &egui::Context) {
        self.visible = false;
        self.launcher.ui.set_hidden_in_tray(true);
        if self.window_hides {
            #[cfg(target_os = "macos")]
            {
                spaces::set_dock_visibility(
                    false,
                    self.launcher.ui.settings.hide_from_dock_when_hidden,
                    self.launcher.tray.is_some(),
                    self.launcher.ui.settings.close_to_tray,
                );
                hiding::hide();
                self.app_hidden_by_launcher = true;
            }
            #[cfg(not(target_os = "macos"))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            self.launcher.closed_to_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.launcher.closed_to_tray = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Draws the launcher UI only while the window is visible, skipping full layout and font
    /// warm-up while hidden in the tray.
    fn draw_visible_ui(&mut self, ui: &mut egui::Ui) {
        if !self.visible {
            return;
        }
        artcraft_launcher_ui_egui::perf::span("ui", || self.launcher.ui.ui(ui, &mut self.launcher.host));
        if let Some(wait) = self.launcher.ui.warm_up_fonts(ui.ctx(), ui.input(|i| i.time)) {
            ui.ctx().request_repaint_after(wait);
        }
        ui.ctx().output_mut(|o| {
            o.commands.retain(|cmd| {
                // The Discord deep link goes to the system opener, falling back to the web invite;
                // egui's own link handling only opens web pages.
                if let egui::OutputCommand::OpenUrl(open_url) = cmd
                    && open_url.url == artcraft_launcher_core::catalog::DISCORD_APP_URL
                {
                    artcraft_launcher_native::process::open_url_with_fallback(&open_url.url, artcraft_launcher_core::catalog::DISCORD_URL);
                    return false;
                }
                true
            });
        });
    }
}

impl eframe::App for Shell<'_> {
    /// Processes launcher requests, close requests, and macOS system-unhide state each frame.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.startup_size_clamped {
            let viewport = ctx.input(|i| i.viewport().clone());
            if let (Some(monitor), Some(inner)) = (viewport.monitor_size, viewport.inner_rect) {
                self.startup_size_clamped = true;
                let normal = viewport.maximized != Some(true) && viewport.fullscreen != Some(true);
                if normal && let Some(clamped) = clamp_window_to_monitor(inner.size(), monitor) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(clamped));
                }
            }
        }
        let requests = self.launcher.tick(ctx);
        #[cfg(target_os = "macos")]
        self.sync_tray_visibility();
        #[cfg(target_os = "macos")]
        if should_restore_after_system_unhide(self.app_hidden_by_launcher, hiding::is_hidden()) {
            self.show(ctx);
        }
        #[cfg(target_os = "macos")]
        if self.applied_follow != Some(self.launcher.ui.settings.show_on_current_desktop) {
            let on = self.launcher.ui.settings.show_on_current_desktop;
            spaces::follow_current_desktop(on);
            self.applied_follow = Some(on);
        }
        for request in requests {
            match request {
                Request::Toggle if self.visible => self.put_away(ctx),
                Request::Toggle | Request::Show => self.show(ctx),
                Request::Quit => self.quit(ctx),
            }
        }
        // The close button puts the window away in the tray unless the user chose to quit. That is
        // the window manager's button or the header's own (no decorations), which asks to close
        // with `ViewportCommand::Close` and arrives here the same way.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && !self.launcher.closed_to_tray {
            match on_close(self.launcher.tray.is_some(), self.launcher.ui.settings.close_to_tray, self.window_hides) {
                OnClose::Hide => {
                    self.launcher.ui.hidden_to_tray(&mut self.launcher.host);
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.put_away(ctx);
                }
                OnClose::ToTray => {
                    self.launcher.ui.hidden_to_tray(&mut self.launcher.host);
                    self.visible = false;
                    self.launcher.closed_to_tray = true;
                }
                OnClose::Quit => {}
            }
        }
        artcraft_launcher_ui_egui::framework::close_path(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.visible {
            return;
        }
        frame_log::frame(ui.ctx(), frame);
        artcraft_launcher_ui_egui::framework::before_ui(ui.ctx(), frame);
        self.draw_visible_ui(ui);
        frame_log::drew(self.launcher.ui.drawn());
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        self.launcher.system_theme.apply(raw_input);
        self.launcher.ui.raw_input(ctx, raw_input);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, SETTINGS_KEY, &self.launcher.ui.settings);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        (if visuals.dark_mode { Tokens::DARK.bg } else { Tokens::LIGHT.bg }).to_normalized_gamma_f32()
    }
}

#[cfg(target_os = "macos")]
/// Returns whether macOS has externally unhidden an app this launcher hid for startup or put-away.
fn should_restore_after_system_unhide(app_hidden_by_launcher: bool, app_hidden: Option<bool>) -> bool {
    app_hidden_by_launcher && app_hidden == Some(false)
}

#[cfg(target_os = "macos")]
/// Returns whether a hidden startup without tray mode must hide the app for Dock/Finder reopening.
fn should_hide_app_for_hidden_start(hidden: bool, close_to_tray: bool) -> bool {
    hidden && !close_to_tray
}

#[cfg(test)]
mod tests {
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
    use std::sync::mpsc::Sender;
    use std::time::Instant;

    use artcraft_launcher_core::protocol::{Capabilities, Command, Event, Source};
    use eframe::wgpu::rwh::{AppKitDisplayHandle, WaylandDisplayHandle, WindowsDisplayHandle, XcbDisplayHandle, XlibDisplayHandle};

    use super::*;

    const NOW: i64 = 1_791_500_000;

    /// The bundle id is set once: asking again gives the first outcome, not the library's "already set" error.
    /// (Setting it fails where the launcher is not installed, so the outcome itself is not asserted.)
    #[cfg(target_os = "macos")]
    #[test]
    fn notification_identity_is_claimed_once() {
        let first = claim_notification_identity();
        assert_eq!(claim_notification_identity(), first);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn dock_icon_hides_only_when_hidden_opted_in_and_tray_mode_is_enabled() {
        use objc2_app_kit::NSApplicationActivationPolicy;

        assert_eq!(spaces::activation_policy(true, true, true, true), NSApplicationActivationPolicy::Regular);
        assert_eq!(spaces::activation_policy(false, false, true, true), NSApplicationActivationPolicy::Regular);
        assert_eq!(spaces::activation_policy(false, true, false, true), NSApplicationActivationPolicy::Regular);
        assert_eq!(spaces::activation_policy(false, true, true, false), NSApplicationActivationPolicy::Regular);
        assert_eq!(spaces::activation_policy(false, true, true, true), NSApplicationActivationPolicy::Accessory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_unhide_restores_only_an_app_hidden_by_put_away() {
        assert!(!should_restore_after_system_unhide(false, Some(false)));
        assert!(!should_restore_after_system_unhide(true, Some(true)));
        assert!(!should_restore_after_system_unhide(true, None));
        assert!(should_restore_after_system_unhide(true, Some(false)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_hidden_start_without_tray_mode_hides_the_app_for_reopen() {
        assert!(should_hide_app_for_hidden_start(true, false));
        assert!(!should_hide_app_for_hidden_start(true, true));
        assert!(!should_hide_app_for_hidden_start(false, false));
    }

    #[test]
    fn hiding_from_the_dock_is_disabled_by_default() {
        assert!(!Settings::default().hide_from_dock_when_hidden);
    }

    /// What the tests can see of a [`Quiet`] backend, and its clock.
    #[derive(Default)]
    struct Seen {
        polls: AtomicUsize,
        detects: AtomicUsize,
        clock: AtomicI64,
        /// What the next poll hands out.
        news: Mutex<Vec<Event>>,
    }

    /// A backend with nothing to say unless the test gives it news.
    struct Quiet(Arc<Seen>);

    impl Backend for Quiet {
        fn send(&mut self, command: Command) {
            if command == Command::Detect {
                self.0.detects.fetch_add(1, Ordering::Relaxed);
            }
        }
        fn poll(&mut self) -> Vec<Event> {
            self.0.polls.fetch_add(1, Ordering::Relaxed);
            std::mem::take(&mut *self.0.news.lock().unwrap_or_else(PoisonError::into_inner))
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show in Files", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            self.0.clock.load(Ordering::Relaxed)
        }
    }

    /// A launcher with no tray and no window, the sender of its show requests, and its backend's record.
    fn launcher() -> (Launcher, Sender<single_instance::Request>, Arc<Seen>) {
        let seen = Arc::new(Seen { clock: AtomicI64::new(NOW), ..Seen::default() });
        let (show, show_requests) = channel();
        (Launcher::new(Box::new(Quiet(seen.clone())), show_requests, None), show, seen)
    }

    #[test]
    fn browse_starts_at_the_nearest_folder_that_exists() {
        let existing = std::env::temp_dir();
        assert_eq!(nearest_existing_folder(None), None);
        // A default like `Program Files\ArtCraft` is often created only by the first install:
        // Browse then starts one level up, where the eye can find it again.
        let missing = existing.join("artcraft-launcher-does-not-exist-yet");
        assert_eq!(nearest_existing_folder(missing.to_str()), Some(existing.clone()));
        assert_eq!(nearest_existing_folder(existing.to_str()), Some(existing));
    }

    #[test]
    fn saved_filters_are_migrated_when_desktop_settings_load() {
        use artcraft_launcher_ui_egui::settings::Filter;

        let (mut launcher, _show, _) = launcher();
        // `start` also creates a native tray, which macOS requires on the main thread.
        for (filter, expected) in
            [(Filter::Installed, Filter::All), (Filter::Updates, Filter::All), (Filter::NotInstalled, Filter::All), (Filter::Hidden, Filter::Hidden)]
        {
            launcher.restore_saved_settings(Settings { filter, last_check: Some(NOW), ..Settings::default() });
            assert_eq!(launcher.ui.settings.filter, expected, "{filter:?}");
            assert_eq!(launcher.ui.settings.last_check, Some(NOW));
        }
    }

    #[test]
    fn a_wayland_window_cannot_hide() {
        assert!(!window_can_hide(Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(NonNull::dangling())))));
    }

    #[test]
    fn other_windows_hide() {
        for display in [
            RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, 0)),
            RawDisplayHandle::Xcb(XcbDisplayHandle::new(None, 0)),
            RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
            RawDisplayHandle::AppKit(AppKitDisplayHandle::new()),
        ] {
            assert!(window_can_hide(Some(display)), "{display:?}");
        }
        assert!(window_can_hide(None));
    }

    #[test]
    fn a_wayland_session_is_known_before_the_window_opens() {
        let env = |set: &'static [(&'static str, &'static str)]| move |name: &str| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into());
        let wayland_elsewhere = !cfg!(all(unix, not(target_os = "macos")));
        assert_eq!(window_can_hide_here(env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")])), wayland_elsewhere);
        assert_eq!(window_can_hide_here(env(&[("WAYLAND_SOCKET", "3")])), wayland_elsewhere);
        assert!(window_can_hide_here(env(&[("DISPLAY", ":0")])));
        assert!(window_can_hide_here(env(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", ":0")])));
        assert!(window_can_hide_here(env(&[])));
    }

    #[test]
    fn closing_keeps_the_launcher_in_the_tray() {
        assert_eq!(on_close(true, true, true), OnClose::Hide);
        assert_eq!(on_close(true, true, false), OnClose::ToTray);
    }

    #[test]
    fn closing_quits_without_a_tray_or_when_the_user_turned_it_off() {
        for window_hides in [true, false] {
            assert_eq!(on_close(false, true, window_hides), OnClose::Quit);
            assert_eq!(on_close(true, false, window_hides), OnClose::Quit);
            assert_eq!(on_close(false, false, window_hides), OnClose::Quit);
        }
    }

    #[test]
    fn the_tray_alone_waits_until_asked() {
        assert_eq!(tray_step(&[]), TrayStep::Stay);
    }

    #[test]
    fn the_tray_alone_opens_the_window_when_asked() {
        assert_eq!(tray_step(&[Request::Toggle]), TrayStep::OpenWindow);
        assert_eq!(tray_step(&[Request::Show]), TrayStep::OpenWindow);
    }

    #[test]
    fn quit_wins_over_opening_the_window() {
        assert_eq!(tray_step(&[Request::Quit]), TrayStep::Quit);
        assert_eq!(tray_step(&[Request::Show, Request::Quit]), TrayStep::Quit);
        assert_eq!(tray_step(&[Request::Quit, Request::Toggle]), TrayStep::Quit);
    }

    #[test]
    fn with_no_window_a_show_request_opens_one() {
        let (mut launcher, show, _) = launcher();
        let (_wake, woken) = sync_channel(1);
        assert!(show.send(single_instance::Request::Show).is_ok());
        assert!(launcher.wait_in_tray(&woken));
    }

    #[test]
    fn with_no_window_quit_wins_over_a_show_request() {
        let (mut launcher, show, _) = launcher();
        let (_wake, woken) = sync_channel(1);
        assert!(show.send(single_instance::Request::Show).is_ok());
        launcher.host.quit();
        assert!(!launcher.wait_in_tray(&woken));
    }

    #[test]
    fn with_no_window_it_sleeps_until_woken() {
        let (mut launcher, show, seen) = launcher();
        let (wake, woken) = sync_channel(1);
        // Setting the UI up asked for one immediate run.
        assert!(launcher.tick_in_tray().is_empty());
        let pause = Duration::from_millis(200);
        // Before the spawn: the waker's pause starts there, and a busy machine can hold this thread
        // back between the spawn and a later reading for long enough to fail the check below.
        let started = Instant::now();
        let waking = std::thread::spawn(move || {
            std::thread::sleep(pause);
            let _ = show.send(single_instance::Request::Show);
            let _ = wake.try_send(());
        });
        assert!(launcher.wait_in_tray(&woken));
        assert!(started.elapsed() >= pause);
        // After the first run: once on the way in and once when woken. It slept in between.
        assert_eq!(seen.polls.load(Ordering::Relaxed), 3);
        assert!(waking.join().is_ok());
    }

    #[test]
    fn with_no_window_the_ui_says_when_to_look_again() {
        let (mut launcher, _show, _) = launcher();
        // Setting the UI up asked for one immediate run.
        assert!(launcher.tick_in_tray().is_empty());
        assert_eq!(launcher.run_again.try_iter().min(), Some(Duration::ZERO));
        assert!(launcher.tick_in_tray().is_empty());
        // The UI's own interval, less the frame time egui takes off it.
        let wait = launcher.run_again.try_iter().min().unwrap_or_default();
        assert!(wait > Duration::from_secs(59) && wait <= Duration::from_secs(60), "{wait:?}");
    }

    #[test]
    fn with_no_window_nobody_came_back_to_it() {
        let (mut launcher, _show, seen) = launcher();
        // The window lost focus before it closed.
        let window = egui::Context::default();
        let _ = window.run_logic(&no_window(), |ctx| assert!(launcher.tick(ctx).is_empty()));
        // Long enough that coming back to a window would look again at what's installed.
        seen.clock.store(NOW + 60, Ordering::Relaxed);
        assert!(launcher.tick_in_tray().is_empty());
        assert_eq!(seen.detects.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn with_no_window_changed_settings_are_saved_before_quitting() {
        let dir = std::env::temp_dir().join(format!("artcraft-launcher-tray-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.ron");
        let seen = Arc::new(Seen { clock: AtomicI64::new(NOW), ..Seen::default() });
        let (_show, show_requests) = channel();
        let mut launcher = Launcher::new(Box::new(Quiet(seen.clone())), show_requests, Some(path.clone()));
        let (_wake, woken) = sync_channel(1);
        // A check finishes in the same tick as the user quits from the tray.
        seen.news.lock().unwrap_or_else(PoisonError::into_inner).push(Event::CheckFinished {
            at: NOW - 5,
            source: Source::Feed,
            rate_limited_until: None,
        });
        launcher.host.quit();
        assert!(!launcher.wait_in_tray(&woken));
        let saved: Option<Settings> = settings_file::load(&path, SETTINGS_KEY);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(saved.and_then(|s| s.last_check), Some(NOW - 5));
    }

    #[test]
    fn with_no_window_unchanged_settings_are_not_written() {
        let dir = std::env::temp_dir().join(format!("artcraft-launcher-tray-nosave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (_, show_requests) = channel();
        let mut launcher = Launcher::new(Box::new(Quiet(Arc::new(Seen::default()))), show_requests, Some(dir.join("app.ron")));
        let (_wake, woken) = sync_channel(1);
        launcher.host.quit();
        assert!(!launcher.wait_in_tray(&woken));
        assert!(!dir.exists());
    }

    #[test]
    fn a_tray_quit_nobody_took_up_ends_the_launcher() {
        let (tray_loop, _woken) = sync_channel(1);
        let waker = Waker { window: Mutex::new(None), tray_loop, quit_pending: AtomicBool::new(true) };
        assert!(waker.quit_unseen());
        assert!(!waker.quit_unseen());
        waker.quit_pending.store(true, Ordering::SeqCst);
        waker.quit_seen();
        assert!(!waker.quit_unseen());
    }

    #[test]
    fn quitting_overrides_a_close_to_the_tray() {
        let (mut launcher, _show, _) = launcher();
        let ctx = launcher.windowless.clone();
        let mut shell = Shell {
            launcher: &mut launcher,
            window_hides: false,
            visible: true,
            quitting: false,
            startup_size_clamped: false,
            #[cfg(target_os = "macos")]
            app_hidden_by_launcher: false,
            #[cfg(target_os = "macos")]
            applied_tray_visibility: None,
            applied_follow: None,
        };
        shell.put_away(&ctx);
        assert!(shell.launcher.closed_to_tray);
        shell.quit(&ctx);
        assert!(!shell.launcher.closed_to_tray);
    }

    #[test]
    fn a_window_that_hides_is_not_closed_to_the_tray() {
        let (mut launcher, _show, _) = launcher();
        let ctx = launcher.windowless.clone();
        let mut shell = Shell {
            launcher: &mut launcher,
            window_hides: true,
            visible: true,
            quitting: false,
            startup_size_clamped: false,
            #[cfg(target_os = "macos")]
            app_hidden_by_launcher: false,
            #[cfg(target_os = "macos")]
            applied_tray_visibility: None,
            applied_follow: None,
        };
        shell.put_away(&ctx);
        assert!(!shell.visible);
        assert!(!shell.launcher.closed_to_tray);
    }

    #[test]
    fn hidden_shell_skips_ui_rendering_until_shown_again() {
        let (mut launcher, _show, _) = launcher();
        let ctx = launcher.windowless.clone();
        artcraft_launcher_ui_egui::framework::install_headless(&ctx);
        let mut shell = Shell {
            launcher: &mut launcher,
            window_hides: true,
            visible: true,
            quitting: false,
            startup_size_clamped: false,
            #[cfg(target_os = "macos")]
            app_hidden_by_launcher: false,
            #[cfg(target_os = "macos")]
            applied_tray_visibility: None,
            applied_follow: None,
        };
        let run = |shell: &mut Shell<'_>, time: f64| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 900.0))),
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| shell.draw_visible_ui(ui));
            output.textures_delta.clear();
            output
        };

        // Pass 1 clears the font gate; pass 2 draws the visible UI.
        let _ = run(&mut shell, 0.0);
        let shown = run(&mut shell, 0.1);
        assert!(!shown.shapes.is_empty(), "visible shell should draw UI shapes");

        // Hiding to the tray skips all UI layout and painting.
        shell.put_away(&ctx);
        assert!(!shell.visible);
        let hidden = run(&mut shell, 0.2);
        assert!(hidden.shapes.is_empty(), "hidden shell must not lay out or paint UI shapes");

        // Consume the outstanding frame requested by put_away. egui coalesces
        // immediate repaints until the previous one has been serviced.
        let settled = run(&mut shell, 0.25);
        assert!(settled.shapes.is_empty());
        assert!(!ctx.has_requested_repaint());

        // Reopening sets visible, requests an immediate repaint, and resumes rendering.
        shell.launcher.run_again.try_iter().for_each(drop);
        shell.show(&ctx);
        assert!(shell.visible);
        assert_eq!(shell.launcher.run_again.try_iter().min(), Some(Duration::ZERO), "reopening must request a repaint");
        let reopened = run(&mut shell, 0.3);
        assert!(!reopened.shapes.is_empty(), "reopened shell must draw UI shapes again");
    }

    #[test]
    fn with_no_window_and_manual_checks_it_schedules_no_periodic_wakeups_or_rescans() {
        let (mut launcher, _show, seen) = launcher();
        launcher.ui.settings.check_every = artcraft_launcher_ui_egui::settings::CheckEvery::Never;
        // Drain the startup repaint asked for by initial font setup.
        assert!(launcher.tick_in_tray().is_empty());
        assert!(launcher.tick_in_tray().is_empty());
        assert_eq!(launcher.run_again.try_iter().min(), None, "no periodic wakeup when checks are manual in the tray");
        seen.clock.store(NOW + 15 * 60, Ordering::Relaxed);
        assert!(launcher.tick_in_tray().is_empty());
        assert_eq!(launcher.run_again.try_iter().min(), None, "still no periodic wakeup after time passes");
        assert_eq!(seen.detects.load(Ordering::Relaxed), 0, "no periodic installed-app rescan while in the tray");
    }

    #[test]
    fn default_startup_window_uses_redesigned_size_and_clamps_to_active_monitor() {
        let opts = native_options(false, RendererAttempt::Default);
        assert_eq!(opts.viewport.inner_size, Some(egui::vec2(1280.0, 820.0)));
        assert_eq!(opts.viewport.clamp_size_to_monitor_size, Some(true));

        let default = egui::vec2(1280.0, 820.0);
        // Fits comfortably on a 1920 x 1080 display without resizing.
        assert_eq!(clamp_window_to_monitor(default, egui::vec2(1920.0, 1080.0)), None);
        // Clamps height to stay clear of the taskbar on 1366 x 768 and 1280 x 720 screens.
        let laptop = clamp_window_to_monitor(default, egui::vec2(1366.0, 768.0)).unwrap();
        assert!(laptop.x <= 1366.0 && laptop.y < 768.0);
        let hd = clamp_window_to_monitor(default, egui::vec2(1280.0, 720.0)).unwrap();
        assert!(hd.x <= 1280.0 && hd.y < 720.0);
        // Clamps both axes on a smaller 1024 x 768 display.
        let small = clamp_window_to_monitor(default, egui::vec2(1024.0, 768.0)).unwrap();
        assert!(small.x <= 1024.0 && small.y < 768.0);
    }

    /// The failure dialog speaks the saved preference. A start that never got a frame has set no
    /// language, so reading `i18n::current()` there would answer every user in English.
    #[test]
    fn the_failure_dialog_speaks_the_saved_language() {
        let german = Settings { language: "de".to_owned(), ..Settings::default() };
        assert_eq!(startup_language(Some(german)), i18n::Lang::DE);
        // `auto` follows the system, as the UI's own preference handling does.
        let automatic = Settings { language: "auto".to_owned(), ..Settings::default() };
        assert_eq!(startup_language(Some(automatic)), i18n::system_lang());
        // Nothing saved: whatever this process already speaks.
        assert_eq!(startup_language(None), i18n::current());
    }

    /// The dialog names the backend and the error, and a catalog translates the sentence while
    /// carrying both placeholders' text over (#1081).
    #[test]
    fn the_startup_failure_message_names_the_backend_and_the_error() {
        let error = "The parameter is incorrect. (0x80070057)";
        // English is the lookup key, so the dialog reads the same before a catalog has the row.
        assert_eq!(
            startup_failure_message(i18n::Lang::EN, "Direct3D 12", error),
            "ArtCraft Launcher couldn't start its window on Direct3D 12: The parameter is incorrect. (0x80070057)"
        );
        // A catalog translates the sentence and carries the two placeholders' text over.
        assert_eq!(
            startup_failure_message(i18n::Lang::DE, "Direct3D 12", error),
            "ArtCraft Launcher konnte sein Fenster auf Direct3D 12 nicht starten: The parameter is incorrect. (0x80070057)"
        );
        assert_eq!(
            startup_failure_message(i18n::Lang::JA, "OpenGL", error),
            "ArtCraft Launcher のウィンドウを OpenGL で起動できませんでした: The parameter is incorrect. (0x80070057)"
        );
    }

    /// The dialog names what the attempt actually asked wgpu for, not a fixed list.
    #[test]
    fn the_dialog_names_the_backend_it_tried() {
        use eframe::wgpu::Backends;
        assert_eq!(name_backends(Backends::GL), "OpenGL");
        assert_eq!(name_backends(Backends::DX12 | Backends::GL), "Direct3D 12 and OpenGL");
        assert_eq!(name_backends(Backends::VULKAN | Backends::GL), "Vulkan and OpenGL");
        // An attempt that names no backend is the platform's own list (`wgpu_options`).
        if Backends::from_env().is_none() {
            assert_eq!(backend_label(RendererAttempt::Default), DEFAULT_BACKENDS_LABEL);
            // The fallback names itself.
            assert_eq!(backend_label(RendererAttempt::OpenGl), "OpenGL");
            assert_eq!(backend_label(RendererAttempt::Software), "Direct3D 12");
            assert_eq!(backend_label(RendererAttempt::SoftwareOpenGl), "OpenGL");
        }
        // The glow attempt names OpenGL even when `WGPU_BACKEND` names a wgpu backend.
        #[cfg(target_os = "macos")]
        assert_eq!(backend_label(RendererAttempt::Glow), "OpenGL");
    }

    /// Renderer failures exhaust the platform's plan; they never cycle back to a failed attempt.
    #[test]
    fn a_renderer_that_cannot_start_is_retried_on_the_fallback() {
        // What eframe returns when the driver refuses the UI pipeline (#111, #1081).
        let failure = || eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable);
        let mut backends = StartupBackends::new(false);
        assert_eq!(backends.current(), RendererAttempt::Default);
        for expected in startup_plan(false).into_iter().skip(1) {
            assert_eq!(backends.after_failure(&failure()), Some(expected));
            assert_eq!(backends.current(), expected);
        }
        assert_eq!(backends.after_failure(&failure()), None);
        assert_eq!(backends.after_failure(&failure()), None);
    }

    /// On macOS a Metal failure falls back to eframe's OpenGL renderer, and `native_options` hands
    /// that renderer to `run_native`, so a regression that drops it retries Metal instead of
    /// drawing with OpenGL (#841).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_metal_failure_falls_back_to_the_opengl_renderer() {
        // Any renderer failure on Metal; no adapter at all takes the same path.
        let failure = eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable);
        let mut backends = StartupBackends::new(false);
        assert_eq!(native_options(false, backends.current()).renderer, eframe::Renderer::Wgpu);
        assert_eq!(backends.after_failure(&failure), Some(RendererAttempt::Glow));
        assert_eq!(native_options(false, RendererAttempt::Glow).renderer, eframe::Renderer::Glow);
        // The glow attempt is the last try: a renderer that fails it too ends the launcher.
        assert_eq!(backends.after_failure(&failure), None);
    }

    /// `WGPU_BACKEND` is the user's own choice, so a failure on it ends the start rather than
    /// being overruled by the fallback.
    #[test]
    fn a_start_that_names_a_backend_is_not_overruled() {
        // `WGPU_BACKEND` is the user's own choice, so a failure on it ends the start.
        assert_eq!(startup_plan(true), vec![RendererAttempt::Default]);
        let mut backends = StartupBackends::new(true);
        let failure = eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable);
        assert_eq!(backends.after_failure(&failure), None);
    }

    /// Only a renderer failure earns another backend: a window that failed for another reason
    /// fails the same way on all of them, and retrying would bury its error.
    #[test]
    fn a_window_that_fails_for_another_reason_is_not_retried() {
        // No event loop, no display: every backend fails the same way, and retrying would only
        // bury the first error.
        let mut backends = StartupBackends::new(false);
        let error = eframe::Error::AppCreation(Box::new(std::io::Error::other("no window")));
        assert_eq!(backends.after_failure(&error), None);
    }

    /// A window start that fails because the Wayland connection was not ready yet is
    /// retried, and the retries are bounded so a start that can never succeed still ends (#1705).
    #[test]
    fn a_wayland_connection_that_was_not_ready_yet_is_retried() {
        // The exact error a session restore reports: KDE starts the launcher before the
        // compositor is ready, so the Wayland socket breaks before the first window exists.
        let broken_pipe = "winit error: os error at /home/runner/.cargo/git/checkouts/winit-0b02aa607dc0343f/a517b38/src/platform_impl/linux/wayland/window/mod.rs:206: Backend error: Io error: Broken pipe (os error 32)";
        let mut retries = WaylandConnectRetries::new();
        assert!(retries.take(broken_pipe));
        // The budget is bounded: once it is spent, the same failure earns nothing more.
        while retries.take(broken_pipe) {}
        assert!(!retries.take(broken_pipe));
    }

    /// Other window failures are not retried as a Wayland reconnect, and a failure that
    /// earns nothing does not spend the budget.
    #[test]
    fn other_window_failures_are_not_retried_as_a_wayland_reconnect() {
        let mut retries = WaylandConnectRetries::new();
        for message in [
            "winit error: os error at /home/runner/.cargo/git/checkouts/winit-0b02aa607dc0343f/a517b38/src/platform_impl/linux/wayland/window/mod.rs:206: Backend error: Io error: Connection refused (os error 111)",
            "wgpu error: no surface formats available",
            "no window",
            "",
        ] {
            assert!(!retries.take(message), "{message}");
        }
        // Nothing above spent the budget: the real failure still earns its retries.
        assert!(retries.take("Backend error: Io error: Broken pipe (os error 32)"));
    }

    /// The same failure can surface while the event loop is created, before any window
    /// exists: the message is the same, so it earns the same retries (#1705).
    #[test]
    fn a_wayland_connection_that_breaks_while_the_event_loop_is_created_is_retried() {
        // The exact error a connection that breaks this early reports: the event loop
        // never gets created, so there is no window at all yet.
        let broken_pipe = "winit EventLoopError: os error at /home/runner/.cargo/git/checkouts/winit-0b02aa607dc0343f/a517b38/src/platform_impl/linux/wayland/event_loop/mod.rs:93: Backend error: Io error: Broken pipe (os error 32)";
        let mut retries = WaylandConnectRetries::new();
        assert!(retries.take(broken_pipe));
    }

    /// A relaunched process reads the budget left from the environment: the number it
    /// names, clamped to the budget, or the full budget when it names nothing usable (#1705).
    #[test]
    fn a_relaunched_process_reads_its_wayland_retry_budget_from_the_environment() {
        assert_eq!(wayland_retries_left_from_env(None), WAYLAND_CONNECT_RETRIES);
        assert_eq!(wayland_retries_left_from_env(Some("2")), 2);
        assert_eq!(wayland_retries_left_from_env(Some("0")), 0);
        // More than the budget is still only the budget, and a value that is not a number
        // is the full budget rather than a start that never retries.
        assert_eq!(wayland_retries_left_from_env(Some("99")), WAYLAND_CONNECT_RETRIES);
        assert_eq!(wayland_retries_left_from_env(Some("abc")), WAYLAND_CONNECT_RETRIES);
        assert_eq!(wayland_retries_left_from_env(Some("")), WAYLAND_CONNECT_RETRIES);
    }

    /// A Wayland retry of a window the user asked for opens it, rather than going back to
    /// the tray because the process started at login with `--hidden`; a retry of a hidden
    /// login start stays hidden (#1974).
    #[test]
    fn a_wayland_retry_is_hidden_only_when_the_failed_window_was() {
        let args = || ["--hidden", "--other"].map(OsString::from);
        let shown = relaunch_args(args(), false);
        assert!(!shown.iter().any(|arg| arg == login::HIDDEN_FLAG));
        assert!(shown.iter().any(|arg| arg == "--other"));
        assert_eq!(relaunch_args(args(), true), args());
    }

    #[test]
    fn extracted_appimage_is_detected_from_mountinfo_and_fallback_name() {
        let mountinfo = "\
25 1 0:23 / / rw - ext4 /dev/sda1 rw
40 25 0:30 / /tmp rw - tmpfs tmpfs rw
99 40 0:55 / /tmp/.mount_ArtCra123456 ro - fuse.ArtCraftLauncher.AppImage ArtCraftLauncher.AppImage ro
";
        assert!(!appdir_is_extracted(Path::new("/tmp/.mount_ArtCra123456"), Some(mountinfo)));
        assert!(appdir_is_extracted(Path::new("/tmp/appimage_extracted_abcdef"), Some(mountinfo)));
        assert!(appdir_is_extracted(Path::new("/tmp/appimage_extracted_abcdef"), None));
        assert!(!appdir_is_extracted(Path::new("/tmp/.mount_ArtCra123456"), None));

        let spaced = "40 25 0:30 / /tmp/my\\040dir/.mount_ArtCra ro - fuse.appimage appimage ro\n";
        assert!(!appdir_is_extracted(Path::new("/tmp/my dir/.mount_ArtCra"), Some(spaced)));

        // Extract-and-run on a FUSE-backed TMPDIR must keep the original runtime waiting.
        let fuse_tmp = "40 25 0:30 / /mnt/tmp rw - fuse.sshfs sshfs rw\n";
        assert!(appdir_is_extracted(Path::new("/mnt/tmp/appimage_extracted_abcdef"), Some(fuse_tmp)));
    }

    /// Windows tries hardware D3D12, hardware GL, WARP, then software GL; a surface
    /// configuration failure on a legacy GL driver advances cleanly to WARP (#105, #1907, #2005).
    #[test]
    fn windows_plan_tries_hardware_before_software_and_falls_back_on_surface_error() {
        use eframe::egui_wgpu::WgpuError;
        use eframe::wgpu::{Backends, DeviceType};
        let plan = windows_startup_plan();
        assert_eq!(plan, vec![RendererAttempt::Default, RendererAttempt::OpenGl, RendererAttempt::Software, RendererAttempt::SoftwareOpenGl]);
        for attempt in &plan {
            let software_attempt = matches!(attempt, RendererAttempt::Software | RendererAttempt::SoftwareOpenGl);
            for device in [DeviceType::DiscreteGpu, DeviceType::IntegratedGpu, DeviceType::Other, DeviceType::VirtualGpu, DeviceType::Cpu] {
                assert_eq!(attempt.accepts(device), software_attempt == (device == DeviceType::Cpu), "{attempt:?} {device:?}");
            }
        }
        assert!(
            plan.iter().any(|attempt| attempt.backends().unwrap_or(Backends::DX12).contains(Backends::GL) && attempt.accepts(DeviceType::Cpu)),
            "software OpenGL stays available if WARP fails"
        );
        let surface_failure = || {
            eframe::Error::Wgpu(WgpuError::ConfigureSurface(eframe::wgpu::Error::Validation {
                source: Box::new(std::io::Error::other("legacy GL driver failed")),
                description: "Failed to wait for GPU to come idle before reconfiguring the Surface".to_owned(),
            }))
        };
        let mut backends = StartupBackends::from_plan(plan);
        assert_eq!(backends.current(), RendererAttempt::Default);
        assert_eq!(backends.after_failure(&surface_failure()), Some(RendererAttempt::OpenGl));
        assert_eq!(backends.after_failure(&surface_failure()), Some(RendererAttempt::Software));
        assert_eq!(backends.after_failure(&surface_failure()), Some(RendererAttempt::SoftwareOpenGl));
        assert_eq!(backends.after_failure(&surface_failure()), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn other_platforms_keep_their_startup_backends() {
        #[cfg(target_os = "macos")]
        assert_eq!(startup_plan(false), vec![RendererAttempt::Default, RendererAttempt::Glow]);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(startup_plan(false), vec![RendererAttempt::Default, RendererAttempt::OpenGl]);
    }

    /// Each Windows attempt configures wgpu with its own backend — read through `native_options`,
    /// so a regression that drops the attempt before `run_native` fails here instead of retrying
    /// the backend that just failed.
    #[cfg(windows)]
    #[test]
    fn a_fallback_attempt_starts_only_that_backend() {
        use eframe::egui_wgpu::WgpuSetup;
        /// The backend list `native_options` asks wgpu for: the path a start actually takes.
        fn backends(requested: RendererAttempt) -> eframe::wgpu::Backends {
            match native_options(false, requested).wgpu_options.wgpu_setup {
                WgpuSetup::CreateNew(setup) => setup.instance_descriptor.backends,
                WgpuSetup::Existing(_) => panic!("the launcher creates its own wgpu instance"),
            }
        }
        if eframe::wgpu::Backends::from_env().is_some() {
            // `WGPU_BACKEND` outranks the fallback, and `a_start_that_names_a_backend_is_not_overruled`
            // covers that it is then the only attempt.
            return;
        }
        assert_eq!(backends(RendererAttempt::Default), eframe::wgpu::Backends::DX12);
        assert_eq!(backends(RendererAttempt::OpenGl), eframe::wgpu::Backends::GL);
        assert_eq!(backends(RendererAttempt::Software), eframe::wgpu::Backends::DX12);
        assert_eq!(backends(RendererAttempt::SoftwareOpenGl), eframe::wgpu::Backends::GL);
    }

    #[test]
    fn intel_macs_skip_the_indirect_validation_shaders() {
        // Metal's compiler fails on them on Intel Iris Macs, losing the device (#344).
        assert!(skips_indirect_validation("macos", true));
        // Apple silicon, Windows, Linux and the BSDs keep wgpu's validation.
        for (os, intel) in [("macos", false), ("windows", true), ("windows", false), ("linux", true), ("linux", false), ("freebsd", true)] {
            assert!(!skips_indirect_validation(os, intel), "{os} intel={intel}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn intel_macs_create_the_device_without_indirect_validation() {
        use eframe::egui_wgpu::WgpuSetup;
        use eframe::wgpu::InstanceFlags;
        fn flags(config: eframe::WgpuConfiguration) -> InstanceFlags {
            match config.wgpu_setup {
                WgpuSetup::CreateNew(setup) => setup.instance_descriptor.flags,
                WgpuSetup::Existing(_) => panic!("the launcher creates its own wgpu instance"),
            }
        }
        let launcher = flags(wgpu_options(RendererAttempt::Default));
        if !cfg!(target_arch = "x86_64") {
            // Apple silicon keeps wgpu's flags.
            assert_eq!(launcher, flags(eframe::WgpuConfiguration::default()));
        } else {
            // The flag is off unless `WGPU_VALIDATION_INDIRECT_CALL` turns it back on.
            let asked = std::env::var_os("WGPU_VALIDATION_INDIRECT_CALL").is_some_and(|v| v != "0");
            assert_eq!(launcher.contains(InstanceFlags::VALIDATION_INDIRECT_CALL), asked, "{launcher:?}");
        }
    }

    #[test]
    fn dx12_shaders_compile_with_fxc_unless_asked() {
        use eframe::egui_wgpu::WgpuSetup;
        use eframe::wgpu::Dx12Compiler;
        fn compiler(env_choice: Option<Dx12Compiler>) -> Dx12Compiler {
            let mut config = eframe::WgpuConfiguration::default();
            if let WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
                // wgpu's default: whichever dxcompiler.dll the DLL search path finds (#126).
                setup.instance_descriptor.backend_options.dx12.shader_compiler = Dx12Compiler::Auto;
            }
            pin_dx12_compiler(&mut config, env_choice);
            match config.wgpu_setup {
                WgpuSetup::CreateNew(setup) => setup.instance_descriptor.backend_options.dx12.shader_compiler,
                WgpuSetup::Existing(_) => panic!("the default configuration creates its own instance"),
            }
        }
        assert!(matches!(compiler(None), Dx12Compiler::Fxc));
        assert!(matches!(compiler(Some(Dx12Compiler::Auto)), Dx12Compiler::Auto));
        assert!(matches!(compiler(Some(Dx12Compiler::default_dynamic_dxc())), Dx12Compiler::DynamicDxc { .. }));
    }

    #[test]
    fn hardware_gl_beats_warp_and_keeps_d3d12_and_power_preference() {
        use eframe::wgpu::{Backend, DeviceType};
        let (discrete, integrated) = (DeviceType::DiscreteGpu, DeviceType::IntegratedGpu);
        // Hardware beats software on either backend under both power preferences, while hardware
        // D3D12 still beats hardware GL and WARP beats software GL.
        for low_power in [false, true] {
            let warp = adapter_rank(Backend::Dx12, DeviceType::Cpu, low_power);
            let software_gl = adapter_rank(Backend::Gl, DeviceType::Cpu, low_power);
            assert!(warp < software_gl, "low_power={low_power}");
            for backend in [Backend::Dx12, Backend::Gl] {
                for device in [discrete, integrated, DeviceType::Other, DeviceType::VirtualGpu] {
                    assert!(adapter_rank(backend, device, low_power) < warp, "{backend:?} {device:?} low_power={low_power}");
                }
            }
            assert!(adapter_rank(Backend::Dx12, integrated, low_power) < adapter_rank(Backend::Gl, integrated, low_power));
            assert!(adapter_rank(Backend::Gl, integrated, low_power) < warp);
        }
        for backend in [Backend::Dx12, Backend::Gl] {
            assert!(adapter_rank(backend, discrete, false) < adapter_rank(backend, integrated, false));
            assert!(adapter_rank(backend, integrated, true) < adapter_rank(backend, discrete, true));
        }
    }

    /// `native_options` preserves eframe's `LOW_LATENCY` surface configuration
    /// (`desired_maximum_frame_latency: Some(1)`) on every startup attempt and platform path,
    /// rather than resetting to `HIGH_THROUGHPUT` (`Some(2)`).
    #[test]
    fn native_wgpu_options_preserve_low_latency_surface_config() {
        use eframe::egui_wgpu::SurfaceConfig;
        for attempt in startup_plan(false) {
            let surface = native_options(false, attempt).wgpu_options.surface;
            assert_eq!(surface, SurfaceConfig::LOW_LATENCY, "{attempt:?}");
            assert_eq!(surface.desired_maximum_frame_latency, Some(1), "{attempt:?}");
        }
        for (platform, config) in
            [("windows", windows_wgpu_options(RendererAttempt::Default, None)), ("macos", macos_wgpu_options(RendererAttempt::Default, None))]
        {
            assert_eq!(config.surface, SurfaceConfig::LOW_LATENCY, "{platform}");
            assert_eq!(config.surface.desired_maximum_frame_latency, Some(1), "{platform}");
        }
    }

    /// Windows and macOS default to `PowerPreference::LowPower` so hybrid laptops stay on the
    /// integrated GPU, while honoring an explicit `WGPU_POWER_PREF` override (#399).
    #[test]
    fn windows_and_macos_default_to_low_power_unless_overridden_by_env() {
        use eframe::egui_wgpu::WgpuSetup;
        use eframe::wgpu::PowerPreference;
        fn power_pref(config: eframe::WgpuConfiguration) -> PowerPreference {
            match config.wgpu_setup {
                WgpuSetup::CreateNew(setup) => setup.power_preference,
                WgpuSetup::Existing(_) => panic!("the launcher creates its own wgpu instance"),
            }
        }
        for (env_choice, expected) in [
            (None, PowerPreference::LowPower),
            (Some(PowerPreference::LowPower), PowerPreference::LowPower),
            (Some(PowerPreference::HighPerformance), PowerPreference::HighPerformance),
            (Some(PowerPreference::None), PowerPreference::None),
        ] {
            assert_eq!(power_pref(windows_wgpu_options(RendererAttempt::Default, env_choice)), expected, "windows {env_choice:?}");
            assert_eq!(power_pref(macos_wgpu_options(RendererAttempt::Default, env_choice)), expected, "macos {env_choice:?}");
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            let expected = PowerPreference::from_env().unwrap_or(PowerPreference::LowPower);
            assert_eq!(power_pref(native_options(false, RendererAttempt::Default).wgpu_options), expected);
        }
    }

    #[test]
    fn the_device_asks_for_no_more_than_the_gpu_offers() {
        use eframe::wgpu::Limits;
        // Raspberry Pi 5 (V3D 7.1, Mesa V3DV): wgpu's defaults want 16 inter-stage variables.
        let v3d = Limits { max_inter_stage_shader_variables: 15, ..Limits::default() };
        assert!(!Limits::default().check_limits(&v3d));
        let fitted = fit_limits(Limits::default(), &v3d);
        assert!(fitted.check_limits(&v3d));
        assert_eq!(fitted.max_inter_stage_shader_variables, 15);
        // A GPU that offers more still gets egui's request, not everything it has.
        let generous = Limits { max_inter_stage_shader_variables: 28, ..Limits::default() };
        assert_eq!(fit_limits(Limits::default(), &generous), Limits::default());
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn linux_draws_on_the_desktops_gpu_unless_told_otherwise() {
        use eframe::wgpu::PowerPreference;
        let config = wgpu_options(RendererAttempt::Default);
        let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &config.wgpu_setup else {
            panic!("the launcher creates its own wgpu instance");
        };
        // egui would ask for the discrete GPU: on a PRIME laptop that's not the desktop's (issue #69).
        let expected = PowerPreference::from_env().unwrap_or(PowerPreference::None);
        assert_eq!(setup.power_preference, expected);
    }

    #[test]
    fn login_item_cache_reuses_reads_within_ttl_and_updates_or_invalidates_on_set() {
        let cache = LoginItemCache::default();
        let t0 = std::time::Instant::now();
        let mut reads = 0usize;
        let mut os_enabled = false;

        // First read populates the cache; repeated reads within TTL avoid OS queries.
        assert!(!cache.get_with(t0, || {
            reads += 1;
            os_enabled
        }));
        assert!(!cache.get_with(t0 + Duration::from_secs(1), || {
            reads += 1;
            true
        }));
        assert_eq!(reads, 1);

        // After the TTL expires, the OS is queried again.
        os_enabled = true;
        let t1 = t0 + LOGIN_ITEM_FRESH_FOR + Duration::from_secs(1);
        assert!(cache.get_with(t1, || {
            reads += 1;
            os_enabled
        }));
        assert_eq!(reads, 2);

        // A successful set updates the cached state immediately without another OS read.
        cache
            .set_with(false, t1, |on| {
                os_enabled = on;
                Ok(())
            })
            .unwrap();
        assert!(!cache.get_with(t1, || {
            reads += 1;
            true
        }));
        assert_eq!(reads, 2);

        // A failed set invalidates the cache so the next read checks actual OS state.
        os_enabled = true;
        assert!(cache.set_with(false, t1, |_| Err("denied".into())).is_err());
        assert!(cache.get_with(t1, || {
            reads += 1;
            os_enabled
        }));
        assert_eq!(reads, 3);
    }
}
