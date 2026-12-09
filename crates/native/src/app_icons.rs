//! Giving an installed Craft App the icon the user picked, outside the launcher too.
//!
//! The launcher's own grid draws the bundled artwork directly (`ui_egui::icons`); this is what
//! makes the *installed* app wear it as well — in the Dock, the taskbar, the Start menu, the
//! desktop and the menu. Every platform keeps that answer somewhere different:
//!
//! - **Linux and FreeBSD**: the freedesktop icon theme. A user-level copy of the app's icon under
//!   `$XDG_DATA_HOME/icons/hicolor/` shadows the system's, and every `.desktop` entry for a Craft
//!   App already names its icon `ai.storyteller.<app>` (the bundle id), so no entry has to be
//!   rewritten. Inside the launcher's own Flatpak the host's data folder is used.
//! - **macOS**: `NSWorkspace`'s custom file icon — the same thing Finder's Get Info → paste icon
//!   sets. The bundle's `Contents/Resources` is never touched, so its code signature stays valid.
//! - **Windows**: the icon of the app's shortcuts (Start menu, desktop, taskbar pin), through the
//!   shell's `IShellLink` in this process. The exe's own embedded icon is never touched.
//!
//! [`apply`] with [`IconStyle::Default`] puts the app's own icon back and takes away everything an
//! earlier call wrote. Nothing here is fatal to an install: the caller logs a failure and carries
//! on.

use artcraft_launcher_core::{CraftApp, IconStyle, Installed};

/// The bundled artwork for `app` in `style`: `None` for [`IconStyle::Default`] (the app's own icon
/// belongs to the app, not to us) and for an app the pack wasn't drawn for. Where the packs and
/// their artwork are is [`artcraft_launcher_core::icons`].
fn artwork(app: &CraftApp, style: &IconStyle) -> Option<artcraft_launcher_core::icons::Artwork> {
    artcraft_launcher_core::icons::artwork(app.id, style.pack()?)
}

/// Give `app` the icon `style` everywhere this machine looks for one. [`IconStyle::Default`] puts
/// the app's own icon back. `installed` is where the app is, for the platforms that need to reach
/// it (macOS and Windows); `paths` is where the launcher keeps its own files.
pub fn apply(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
    let style = if app.supports_icon_style(style) { style } else { &IconStyle::Default };
    apply_here(app, style, installed, paths)
}

/// [`apply`] on Linux and FreeBSD: the icon theme, which needs neither the install nor our files.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn apply_here(app: &CraftApp, style: &IconStyle, _installed: Option<&Installed>, _paths: &crate::paths::Paths) -> Result<(), String> {
    theme::apply(app, style)
}

/// [`apply`] on macOS: the bundle's custom Finder icon.
#[cfg(target_os = "macos")]
fn apply_here(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
    macos::apply(app, style, installed, paths)
}

/// [`apply`] on Windows: the icon of the app's shortcuts.
#[cfg(windows)]
fn apply_here(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
    windows::apply(app, style, installed, paths)
}

/// [`apply`] on any other system: nothing to change.
#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos", windows)))]
fn apply_here(_app: &CraftApp, _style: &IconStyle, _installed: Option<&Installed>, _paths: &crate::paths::Paths) -> Result<(), String> {
    Err("changing an app's icon isn't supported here".into())
}

/// Runs `run`, which gives several apps an icon through [`apply`], and lets the system look at what
/// changed once at the end instead of after every app. Only the Linux and FreeBSD icon theme has
/// such a step (its cache refresh); elsewhere this only runs `run`.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn batch<T>(run: impl FnOnce() -> T) -> T {
    theme::batch(run)
}

/// Runs `run`: on this system a batch has nothing to defer.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub fn batch<T>(run: impl FnOnce() -> T) -> T {
    run()
}

/// The master render, decoded. Resizing it to each size an OS asks for reads it once.
#[cfg(any(target_os = "linux", target_os = "freebsd", windows))]
fn decoded(png: &[u8]) -> Result<image::RgbaImage, String> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).map_err(|e| format!("the bundled icon is unreadable ({e})"))?;
    Ok(image.to_rgba8())
}

/// `source` at `size` pixels square, as a PNG.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn png_of(source: &image::RgbaImage, size: u32) -> Result<Vec<u8>, String> {
    let small = crate::icon_packs::resize_premultiplied(source, size);
    let mut out = Vec::new();
    small.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| format!("couldn't write a {size} px icon ({e})"))?;
    Ok(out)
}

/// Linux and FreeBSD: the freedesktop icon theme.
///
/// A user-level copy of an app's icon under `$XDG_DATA_HOME/icons/hicolor/` shadows the system's
/// for every program that looks one up — the dock, the application menu, the window list — because
/// `$XDG_DATA_HOME` comes first in the icon-theme search order. Every Craft App's `.desktop` entry
/// already names its icon `ai.storyteller.<app>` (the bundle id), so no entry has to be rewritten.
///
/// The 128 px folder is the one the launcher's own AppImage integration fills, so going back to
/// [`IconStyle::Default`] puts the app's own icon back there rather than leaving a hole.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod theme {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    use artcraft_launcher_core::catalog::app_icon_png;
    use artcraft_launcher_core::{CraftApp, IconStyle};

    use super::{artwork, decoded, png_of};

    /// The sizes the theme's fixed folders are filled at. The master render is 512 px, so nothing
    /// is ever enlarged.
    const SIZES: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
    /// The one folder [`super::install`]'s AppImage integration writes to.
    const OWN_SIZE: u32 = 128;

    /// Where the launcher's own menu entries and icons go: `$XDG_DATA_HOME`, else
    /// `~/.local/share` — the host's, inside the launcher's own Flatpak.
    fn data_dir() -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        return crate::install::linux::host_data_dir();
        #[cfg(not(target_os = "linux"))]
        dirs::data_dir()
    }

    /// The icon-theme folder for each size, named after the app's bundle id.
    fn sized_files(data: &Path, app: &CraftApp) -> Vec<(u32, PathBuf)> {
        let name = app.bundle_id();
        SIZES.iter().map(|size| (*size, data.join(format!("icons/hicolor/{size}x{size}/apps/{name}.png")))).collect()
    }

    /// The `scalable` folder's entry, which every theme reads at any size.
    fn scalable_file(data: &Path, app: &CraftApp) -> PathBuf {
        data.join("icons/hicolor/scalable/apps").join(format!("{}.svg", app.bundle_id()))
    }

    std::thread_local! {
        /// The data folders to refresh once the running [`batch`] ends; `None` outside a batch.
        static DEFERRED: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
        /// How many times [`refresh_now`] ran on this thread.
        #[cfg(test)]
        pub(super) static REFRESHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Runs `run` with every [`refresh`] held back, then refreshes each data folder once.
    pub fn batch<T>(run: impl FnOnce() -> T) -> T {
        if DEFERRED.with_borrow(Option::is_some) {
            return run();
        }
        DEFERRED.set(Some(Vec::new()));
        let out = run();
        for data in DEFERRED.take().unwrap_or_default() {
            refresh_now(&data);
        }
        out
    }

    pub fn apply(app: &CraftApp, style: &IconStyle) -> Result<(), String> {
        let data = data_dir().ok_or("no per-user data folder on this system")?;
        apply_into(&data, app, style)
    }

    /// [`apply`] into the data folder `data`.
    pub(crate) fn apply_into(data: &Path, app: &CraftApp, style: &IconStyle) -> Result<(), String> {
        let art = artwork(app, style);
        let source = art.as_ref().map(|art| decoded(art.png.as_ref())).transpose()?;
        for (size, path) in sized_files(data, app) {
            match &source {
                Some(source) => crate::paths::write_atomic(&path, &png_of(source, size)?)?,
                None if size == OWN_SIZE => {
                    if let Some(png) = app_icon_png(app.id) {
                        crate::paths::write_atomic(&path, png)?;
                    }
                }
                // Only ever ours: the app's own icon doesn't live in these folders.
                None => crate::paths::remove_if_present(&path)?,
            }
        }
        let scalable = scalable_file(data, app);
        // Only a bundled pack has an SVG; an imported one is PNG only, so a stale one goes.
        match art.as_ref().and_then(|art| art.svg) {
            Some(svg) => crate::paths::write_atomic(&scalable, svg.as_bytes())?,
            None => crate::paths::remove_if_present(&scalable)?,
        }
        refresh(data);
        Ok(())
    }

    /// Ask the desktop to look at the icon theme again, so the change shows at once instead of
    /// after the next sign-in. Best effort: the icons on disk are already right, and most desktops
    /// watch the folders themselves.
    fn refresh(data: &Path) {
        let deferred = DEFERRED.with_borrow_mut(|folders| match folders {
            Some(folders) => {
                if !folders.iter().any(|folder| folder == data) {
                    folders.push(data.to_path_buf());
                }
                true
            }
            None => false,
        });
        if !deferred {
            refresh_now(data);
        }
    }

    fn refresh_now(data: &Path) {
        let hicolor = data.join("icons/hicolor");
        if !hicolor.is_dir() {
            return;
        }
        // A test counts the refreshes and starts nothing.
        #[cfg(test)]
        REFRESHES.with(|count| count.set(count.get() + 1));
        #[cfg(not(test))]
        {
            let Some(dir) = hicolor.to_str() else { return };
            let _ = crate::process::capture("gtk-update-icon-cache", &["-f", "-t", dir], std::time::Duration::from_secs(20));
        }
    }
}

/// macOS: `NSWorkspace`'s custom file icon — exactly what dragging a picture onto Finder's
/// Get Info window sets, and what the Dock, the app switcher and the Finder all show.
///
/// The bundle's `Contents/Resources` is never written to, so its code signature (and the
/// notarization ticket stapled to it) stays valid: a custom icon is Finder metadata beside the
/// bundle, not part of it. A `None` image clears it again, putting the bundle's own icon back.
#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};

    use artcraft_launcher_core::{CraftApp, IconStyle, Installed};
    use objc2::AllocAnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSImage, NSWorkspace, NSWorkspaceIconCreationOptions};
    use objc2_foundation::{NSData, NSString};

    use super::artwork;

    /// The empty file that says the launcher set `app`'s icon. Without it, [`IconStyle::Default`]
    /// leaves the icon alone: it may be one the user set in Finder.
    pub(super) fn marker(paths: &crate::paths::Paths, app: &CraftApp) -> PathBuf {
        paths.data.join("icons").join(format!("{}.custom", app.id))
    }

    /// The largest icon macOS shows is a 256 pt Dock icon at 2x, so the master render is passed
    /// through as it is.
    pub fn apply(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
        let Some(bundle) = installed.map(|i| Path::new(&i.location)) else { return Ok(()) };
        if !bundle.exists() {
            return Ok(());
        }
        let marker = marker(paths, app);
        let png = artwork(app, style).map(|art| art.png);
        let png = png.as_ref().map(AsRef::<[u8]>::as_ref);
        // Back to the app's own icon, and the launcher never set one: nothing of ours to clear.
        if png.is_none() && !marker.is_file() {
            return Ok(());
        }
        let path = bundle.to_str().ok_or("unusual characters in the app's path")?;
        let set = png.is_some();
        with_marker(&marker, set, || {
            let changed = autoreleasepool(|_| {
                let image = match png {
                    // A picture macOS cannot read must not clear the icon that is there.
                    Some(png) => Some(
                        NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png))
                            .ok_or_else(|| format!("couldn't read the pack's picture for {}", app.id))?,
                    ),
                    None => None,
                };
                Ok::<bool, String>(NSWorkspace::sharedWorkspace().setIcon_forFile_options(
                    image.as_deref(),
                    &NSString::from_str(path),
                    NSWorkspaceIconCreationOptions::empty(),
                ))
            })?;
            if changed { Ok(()) } else { Err(format!("macOS wouldn't change the icon of {}", bundle.display())) }
        })
    }

    /// Runs `change` with the marker in the state the icon will be in. A new icon writes the marker
    /// first, so a failed write leaves the icon alone, and a failed `change` takes a marker this call
    /// wrote away again (one that was already there stays: the icon it names is still on the bundle).
    /// Going back to the app's own icon removes the marker once `change` has succeeded.
    pub(super) fn with_marker(marker: &Path, set: bool, change: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if !set {
            change()?;
            return match std::fs::remove_file(marker) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("couldn't remove {} ({e})", marker.display())),
                _ => Ok(()),
            };
        }
        let had_marker = marker.is_file();
        crate::paths::write_atomic(marker, b"")?;
        let Err(error) = change() else { return Ok(()) };
        if had_marker {
            return Err(error);
        }
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{error}; couldn't remove {} ({e})", marker.display())),
            _ => Err(error),
        }
    }
}

/// Windows: the icon of the app's shortcuts.
///
/// Windows takes a window's taskbar icon from its exe, so the exe is never touched; what changes is
/// the icon each `.lnk` points at — the Start menu entry, a desktop shortcut, a taskbar pin. Each
/// shortcut is read and written in this process through the shell's own `IShellLink` and
/// `IPersistFile` (`winsafe`), so no script host starts (docs/incident-2026-10-windows-antivirus.md).
///
/// Going back to [`IconStyle::Default`] clears the icon of every shortcut that still points at the
/// launcher's `.ico`, so each one shows its target's own icon again, as it did before.
#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use artcraft_launcher_core::{CraftApp, IconStyle, Installed};
    use winsafe::co;
    use winsafe::prelude::*;

    use super::{artwork, decoded};

    /// The sizes a Windows `.ico` carries. 256 px is the largest an icon entry may be.
    const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

    pub fn apply(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
        apply_in(app, style, installed, paths, &shortcut_roots(), refresh_shell_icons)
    }

    /// [`apply`] over the shortcut folders `roots`; `refresh` runs once the shortcuts were visited.
    pub(super) fn apply_in(
        app: &CraftApp,
        style: &IconStyle,
        installed: Option<&Installed>,
        paths: &crate::paths::Paths,
        roots: &[PathBuf],
        refresh: impl FnOnce(),
    ) -> Result<(), String> {
        let Some(recorded) = installed.map(|i| PathBuf::from(&i.location)) else { return Ok(()) };
        // Detection records the exe on Windows and the folder for a portable copy; take either.
        let (owner, exe, folder) = if recorded.is_dir() {
            // A drive root holds every shortcut target on the drive, other apps' included.
            if recorded.parent().is_none() {
                return Err(format!("{} is a drive root, so its shortcuts can't be told from other apps'", recorded.display()));
            }
            (Owner::Folder(folder_key(&recorded)), recorded.join(format!("{}.exe", app.id)), recorded.clone())
        } else {
            (Owner::Exe(key(&recorded)), recorded.clone(), recorded.parent().map_or_else(|| recorded.clone(), Path::to_path_buf))
        };
        if !folder.is_dir() {
            return Ok(());
        }
        let ours = paths.data.join("icons").join(format!("{}.ico", app.id));
        let change = match artwork(app, style) {
            Some(art) => {
                crate::paths::write_atomic(&ours, &ico(art.png.as_ref())?)?;
                Change::Point { owner, icon: ours.clone() }
            }
            // No shortcut was ever pointed at an icon of ours, so they all still show their own:
            // nothing to put back, and no shortcut is opened on an ordinary install or update.
            None if !ours.is_file() => return Ok(()),
            None => Change::Clear { icon: ours.clone(), exe },
        };
        let failed = visit(roots, &change)?;
        // The shell holds shortcut icons in memory; this makes it read them again now rather than
        // at the next sign-in. Best effort.
        refresh();
        if failed > 0 {
            return Err(format!("{failed} shortcuts could not be changed"));
        }
        if matches!(change, Change::Clear { .. }) {
            // Every shortcut was read and none points at ours any more. When one could not be read
            // or reset it may still point at ours, so the file stays (the early return above).
            let _ = std::fs::remove_file(&ours);
        }
        Ok(())
    }

    /// Which shortcuts are the app's: those that start its exe, or, for a folder install, anything
    /// inside its folder. Both hold [`key`]s; a folder's ends at a separator.
    enum Owner {
        Exe(String),
        Folder(String),
    }

    impl Owner {
        fn claims(&self, target: &str) -> bool {
            if target.is_empty() {
                return false;
            }
            let target = key(Path::new(target));
            match self {
                Self::Exe(exe) => target == *exe,
                Self::Folder(folder) => target.starts_with(folder.as_str()),
            }
        }
    }

    /// What happens to each shortcut.
    enum Change {
        /// The app's shortcuts point at `icon`.
        Point { owner: Owner, icon: PathBuf },
        /// Every shortcut that points at `icon` points at its target again (at `exe` when it has no
        /// file target), so it shows the target's own icon. An empty icon location doesn't do: the
        /// shell keeps reading the old one while that file exists.
        Clear { icon: PathBuf, exe: PathBuf },
    }

    /// `path` as Windows compares it: long names, backslashes, any case. A path that isn't there is
    /// taken as written.
    fn key(path: &Path) -> String {
        let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        path.to_string_lossy().replace('/', "\\").to_lowercase()
    }

    /// [`key`] of a folder, ending at a separator, so `C:\Apps\Photo` doesn't claim `C:\Apps\Photo2`.
    fn folder_key(folder: &Path) -> String {
        let mut key = key(folder);
        if !key.ends_with('\\') {
            key.push('\\');
        }
        key
    }

    /// Applies `change` to every `.lnk` under `roots`, hidden ones included, and counts what it
    /// couldn't: a folder that can't be read may hold one of the app's shortcuts too.
    fn visit(roots: &[PathBuf], change: &Change) -> Result<usize, String> {
        let com = winsafe::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)
            .map_err(|e| format!("couldn't open the shortcuts ({e})"))?;
        let _com = if com.hr() == co::HRESULT::RPC_E_CHANGED_MODE {
            // COM was already set up on this thread in another mode, and this call didn't add a
            // reference that CoUninitialize should drop.
            std::mem::forget(com);
            None
        } else {
            Some(com)
        };
        let mut failed = 0;
        let mut folders = roots.to_vec();
        while let Some(folder) = folders.pop() {
            let entries = match std::fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    log::warn!("couldn't read {} ({e})", folder.display());
                    failed += 1;
                    continue;
                }
            };
            for entry in entries {
                let Ok((path, kind)) = entry.and_then(|entry| Ok((entry.path(), entry.file_type()?))) else {
                    failed += 1;
                    continue;
                };
                // A link to a folder is not followed, so a loop of links can't trap the walk.
                if kind.is_dir() {
                    folders.push(path);
                } else if kind.is_file()
                    && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                    && let Err(e) = change_shortcut(&path, change)
                {
                    log::warn!("couldn't change the icon of {} ({e})", path.display());
                    failed += 1;
                }
            }
        }
        Ok(failed)
    }

    /// Applies `change` to the one shortcut `lnk`, saving it only when its icon changes.
    fn change_shortcut(lnk: &Path, change: &Change) -> Result<(), String> {
        let name = lnk.to_str().ok_or("unusual characters in its path")?;
        let link = winsafe::CoCreateInstance::<winsafe::IShellLink>(&co::CLSID::ShellLink, None::<&winsafe::IUnknown>, co::CLSCTX::INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        let file = link.QueryInterface::<winsafe::IPersistFile>().map_err(|e| e.to_string())?;
        file.Load(name, co::STGM::READ).map_err(|e| e.to_string())?;
        let (current, _) = link.GetIconLocation().map_err(|e| e.to_string())?;
        let points_at = |icon: &Path| !current.is_empty() && key(Path::new(&current)) == key(icon);
        // No flag: the target's long path with its environment strings expanded.
        let plain = co::SLGP::SHORTPATH & co::SLGP::UNCPRIORITY;
        let target = match link.GetPath(None, plain) {
            Ok(target) => target,
            // A shortcut to something that isn't a file (a Store app, a control panel).
            Err(hr) if hr == co::HRESULT::S_FALSE => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let icon = match change {
            Change::Point { owner, icon } if owner.claims(&target) && !points_at(icon) => icon.as_path(),
            Change::Clear { icon, exe } if points_at(icon) => {
                if target.is_empty() {
                    exe.as_path()
                } else {
                    Path::new(&target)
                }
            }
            _ => return Ok(()),
        };
        let icon = icon.to_str().ok_or("unusual characters in the icon's path")?;
        link.SetIconLocation(icon, 0).map_err(|e| e.to_string())?;
        file.Save(Some(name), true).map_err(|e| e.to_string())
    }

    /// Asks the shell to read shortcut icons again, through the system's own `ie4uinit.exe`: a bare
    /// name would also find one beside the launcher.
    fn refresh_shell_icons() {
        let Ok(program) = crate::process::windows_system_program(r"System32\ie4uinit.exe") else { return };
        let Some(program) = program.to_str() else { return };
        let _ = crate::process::capture(program, &["-show"], Duration::from_secs(30));
    }

    /// The folders Windows keeps an app's shortcuts in: the Start menu (this user's, and the
    /// machine's), the desktop (this user's, and the shared one) and the taskbar's pins.
    pub(super) fn shortcut_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            roots.push(appdata.join("Microsoft/Windows/Start Menu/Programs"));
            roots.push(appdata.join("Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar"));
        }
        if let Some(program_data) = std::env::var_os("ProgramData").map(PathBuf::from) {
            roots.push(program_data.join("Microsoft/Windows/Start Menu/Programs"));
        }
        roots.extend(user_desktop(dirs::desktop_dir(), dirs::home_dir()));
        if let Some(public) = std::env::var_os("PUBLIC").map(PathBuf::from) {
            roots.push(public.join("Desktop"));
        }
        roots
    }

    /// This user's Desktop: where the shell says it is (it may be redirected, to OneDrive for
    /// one), and `<home>/Desktop` only when the shell doesn't say.
    pub(super) fn user_desktop(shell: Option<PathBuf>, home: Option<PathBuf>) -> Vec<PathBuf> {
        shell.or_else(|| home.map(|h| h.join("Desktop"))).into_iter().collect()
    }

    /// A `.ico` holding every size Windows might ask for.
    pub(super) fn ico(png: &[u8]) -> Result<Vec<u8>, String> {
        let source = decoded(png)?;
        let frames = ICO_SIZES
            .iter()
            .map(|size| {
                let small = crate::icon_packs::resize_premultiplied(&source, *size);
                image::codecs::ico::IcoFrame::as_png(small.as_raw(), *size, *size, image::ExtendedColorType::Rgba8)
                    .map_err(|e| format!("couldn't build the {size} px icon ({e})"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        image::codecs::ico::IcoEncoder::new(&mut out).encode_images(&frames).map_err(|e| format!("couldn't write the .ico ({e})"))?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack the catalog offers for an app is one this crate can actually draw and install.
    #[test]
    fn every_style_the_catalog_offers_has_artwork_behind_it() {
        let _turn = crate::icon_packs::registry_turn();
        // An imported pack is on offer too, with a PNG and no SVG: only bundled packs have one.
        let png: std::sync::Arc<[u8]> = crate::icon_packs::test_png(512, 512, [1, 2, 3]).into();
        let art = artcraft_launcher_core::SUITE.iter().map(|app| (app.id.to_string(), png.clone())).collect();
        artcraft_launcher_core::icons::set_imported(vec![artcraft_launcher_core::icons::ImportedPack {
            id: "imported/probe".into(),
            label: "Probe".into(),
            art,
        }]);
        for app in &artcraft_launcher_core::SUITE {
            for style in app.icon_styles() {
                let art = artwork(app, &style).unwrap_or_else(|| panic!("{} has no {style:?} artwork", app.id));
                if style.pack().is_some_and(artcraft_launcher_core::icons::is_imported) {
                    assert!(art.svg.is_none(), "{} {style:?}", app.id);
                } else {
                    assert!(art.svg.is_some_and(|svg| svg.contains("<svg")), "{} {style:?}: the SVG isn't one", app.id);
                }
                assert_eq!(image::guess_format(art.png.as_ref()).ok(), Some(image::ImageFormat::Png), "{} {style:?}", app.id);
            }
            // An app with no artwork of its own is drawn with its own icon, never a pack's.
            if !app.has_alternate_icons() {
                for style in IconStyle::all().into_iter().filter(|s| s.pack().is_some()) {
                    assert!(artwork(app, &style).is_none(), "{} {style:?}", app.id);
                }
            }
        }
    }

    /// Giving several apps an icon inside a batch refreshes the icon theme's cache once, not once
    /// per app. Not compiled locally: Linux and FreeBSD only.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn a_batch_refreshes_the_icon_cache_once() {
        let apps: Vec<&CraftApp> = ["photocraft", "wordcraft"].iter().filter_map(|id| CraftApp::by_id(id)).collect();
        assert!(apps.len() >= 2);
        let dir = tempfile::tempdir().unwrap();
        let refreshes = || theme::REFRESHES.with(std::cell::Cell::get);
        let before = refreshes();
        for app in &apps {
            theme::apply_into(dir.path(), app, &IconStyle::Default).unwrap();
        }
        assert_eq!(refreshes() - before, apps.len(), "each call alone refreshes");
        let before = refreshes();
        batch(|| {
            for app in &apps {
                theme::apply_into(dir.path(), app, &IconStyle::Default).unwrap();
            }
            assert_eq!(refreshes() - before, 0, "nothing refreshes while the batch runs");
        });
        assert_eq!(refreshes() - before, 1, "one refresh when it ends");
    }

    /// A pack a build doesn't have (a saved setting from elsewhere) falls back to the app's own
    /// icon rather than failing.
    #[test]
    fn an_unknown_pack_is_the_apps_own_icon() {
        let app = CraftApp::by_id("photocraft").unwrap();
        let unknown = IconStyle::from("no-such-pack".to_string());
        assert!(!app.supports_icon_style(&unknown));
        assert!(artwork(app, &unknown).is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn scaling_gives_a_square_png_of_the_size_asked_for() {
        let art = artwork(CraftApp::by_id("photocraft").unwrap(), &IconStyle::all().remove(1)).unwrap();
        let source = decoded(art.png.as_ref()).unwrap();
        for size in [16, 256, 512] {
            let image = image::load_from_memory(&png_of(&source, size).unwrap()).unwrap();
            assert_eq!((image.width(), image.height()), (size, size));
        }
    }

    /// The icon theme's folders: the alternate style fills them, and going back to the app's own
    /// icon leaves the 128 px one the launcher's AppImage integration writes and takes the rest.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn the_icon_theme_gets_the_chosen_style_and_loses_it_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("share");
        let app = CraftApp::by_id("photocraft").unwrap();
        let icon = |size: u32| data.join(format!("icons/hicolor/{size}x{size}/apps/{}.png", app.bundle_id()));
        let scalable = data.join(format!("icons/hicolor/scalable/apps/{}.svg", app.bundle_id()));

        theme::apply_into(&data, app, &IconStyle::all().remove(1)).unwrap();
        for size in [16, 24, 32, 48, 64, 128, 256, 512] {
            assert!(icon(size).is_file(), "{}", icon(size).display());
        }
        assert!(scalable.is_file());
        assert_eq!(image::load_from_memory(&std::fs::read(icon(16)).unwrap()).unwrap().width(), 16);

        theme::apply_into(&data, app, &IconStyle::Default).unwrap();
        assert!(icon(128).is_file(), "the app's own icon stays where the AppImage integration put it");
        for size in [16, 24, 32, 48, 64, 256, 512] {
            assert!(!icon(size).exists(), "{}", icon(size).display());
        }
        assert!(!scalable.exists());
    }

    /// An icon file that cannot be removed fails the change instead of leaving a stale icon behind.
    /// Not compiled locally: Linux and FreeBSD only.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn a_file_that_cannot_be_removed_fails_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let app = CraftApp::by_id("photocraft").unwrap();
        // A non-empty folder where the scalable file belongs: `remove_file` fails on it, and not
        // with `NotFound`.
        let scalable = dir.path().join(format!("icons/hicolor/scalable/apps/{}.svg", app.bundle_id()));
        std::fs::create_dir_all(scalable.join("inner")).unwrap();
        let err = theme::apply_into(dir.path(), app, &IconStyle::Default).unwrap_err();
        assert!(err.contains("couldn't remove"), "{err}");
    }

    /// The launcher clears only an icon it set: with no marker, going back to the app's own icon
    /// leaves a Finder icon of the user's alone. Not compiled locally: macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn default_leaves_an_icon_the_launcher_did_not_set() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let paths = crate::paths::Paths { data: data.clone(), cache: dir.path().join("cache") };
        let bundle = dir.path().join("PhotoCraft.app");
        std::fs::create_dir_all(&bundle).unwrap();
        let installed = Installed {
            version: None,
            source: artcraft_launcher_core::InstallSource::MacApp,
            location: bundle.to_string_lossy().into_owned(),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        };
        let app = CraftApp::by_id("photocraft").unwrap();
        assert_eq!(apply(app, &IconStyle::Default, Some(&installed), &paths), Ok(()));
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0, "nothing is written");
    }

    /// The marker sits beside the other icon files the launcher keeps, one per app.
    /// Not compiled locally: macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_marker_follows_the_pack_icon() {
        let paths = crate::paths::Paths { data: std::path::PathBuf::from("/data"), cache: std::path::PathBuf::from("/cache") };
        let app = CraftApp::by_id("photocraft").unwrap();
        assert_eq!(macos::marker(&paths, app), std::path::Path::new("/data/icons/photocraft.custom"));
    }

    /// The marker exists before the icon changes, and a failed change takes it away again, so
    /// Default can always clear an icon the launcher set. Not compiled locally: macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_marker_is_written_before_the_icon_changes() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("icons").join("photocraft.custom");
        let seen = std::cell::Cell::new(false);
        let failed = macos::with_marker(&marker, true, || {
            seen.set(marker.is_file());
            Err("setIcon failed".to_owned())
        });
        assert_eq!(failed, Err("setIcon failed".to_owned()));
        assert!(seen.get(), "the marker was there when the icon changed");
        assert!(!marker.exists(), "a failed change leaves no marker");

        macos::with_marker(&marker, true, || Ok(())).unwrap();
        assert!(marker.is_file(), "a changed icon keeps its marker");
        assert!(macos::with_marker(&marker, true, || Err("again".to_owned())).is_err());
        assert!(marker.is_file(), "a marker from an earlier change stays when this one fails");
        macos::with_marker(&marker, false, || Ok(())).unwrap();
        assert!(!marker.exists(), "Default removes the marker");
    }

    #[cfg(windows)]
    mod windows_shortcuts {
        use super::super::windows;

        /// A Desktop the user moved (OneDrive, a folder redirection) is where the shell says, not
        /// `<home>/Desktop`.
        #[test]
        fn the_users_desktop_comes_from_the_shell() {
            let Some(desktop) = dirs::desktop_dir() else { return };
            let roots = windows::shortcut_roots();
            assert_eq!(roots.iter().filter(|r| **r == desktop).count(), 1, "{roots:?}");
        }

        /// A redirected Desktop replaces `<home>/Desktop`; the home folder's is only the fallback.
        #[test]
        fn a_redirected_desktop_replaces_the_home_folders() {
            use std::path::PathBuf;
            let (moved, home) = (PathBuf::from("D:/Moved/Desktop"), PathBuf::from("C:/Users/Alice"));
            assert_eq!(windows::user_desktop(Some(moved.clone()), Some(home.clone())), vec![moved]);
            assert_eq!(windows::user_desktop(None, Some(home.clone())), vec![home.join("Desktop")]);
            assert!(windows::user_desktop(None, None).is_empty());
        }

        use std::path::{Path, PathBuf};

        use artcraft_launcher_core::{CraftApp, IconStyle, InstallSource, Installed};
        use winsafe::co;
        use winsafe::prelude::*;

        /// A scratch machine: the app's folder, a shortcut folder and the launcher's data folder,
        /// all under one temp folder. Nothing reaches the real Start menu, desktop or taskbar.
        struct Machine {
            dir: tempfile::TempDir,
            paths: crate::paths::Paths,
            roots: Vec<PathBuf>,
        }

        impl Machine {
            fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let paths = crate::paths::Paths { data: dir.path().join("data"), cache: dir.path().join("cache") };
                let roots = vec![dir.path().join("Start Menu"), dir.path().join("no such root")];
                std::fs::create_dir_all(&roots[0]).unwrap();
                Self { dir, paths, roots }
            }

            /// An empty file standing in for an exe.
            fn exe(&self, relative: &str) -> PathBuf {
                let path = self.dir.path().join(relative);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, b"MZ").unwrap();
                path
            }

            /// A real `.lnk` (written by `mslnk`, as the launcher's own desktop shortcut is) in
            /// the shortcut folder, to `target`.
            fn shortcut(&self, relative: &str, target: &Path) -> PathBuf {
                let lnk = self.roots[0].join(relative);
                std::fs::create_dir_all(lnk.parent().unwrap()).unwrap();
                mslnk::ShellLink::new(target).unwrap().create_lnk(&lnk).unwrap();
                lnk
            }

            /// The same, with the hidden attribute set.
            fn hidden_shortcut(&self, relative: &str, target: &Path) -> PathBuf {
                use std::os::windows::fs::OpenOptionsExt;
                let plain = self.shortcut(&format!("{relative}.plain"), target);
                let bytes = std::fs::read(&plain).unwrap();
                std::fs::remove_file(&plain).unwrap();
                let lnk = self.roots[0].join(relative);
                // FILE_ATTRIBUTE_HIDDEN
                let mut file = std::fs::OpenOptions::new().write(true).create_new(true).attributes(0x2).open(&lnk).unwrap();
                std::io::Write::write_all(&mut file, &bytes).unwrap();
                lnk
            }

            fn installed(&self, location: &Path) -> Installed {
                Installed {
                    version: None,
                    source: InstallSource::Msi,
                    location: location.to_string_lossy().into_owned(),
                    package: None,
                    externally_managed: false,
                    origin: None,
                    installation: None,
                }
            }

            fn ico(&self, app: &CraftApp) -> PathBuf {
                self.paths.data.join("icons").join(format!("{}.ico", app.id))
            }

            fn apply(&self, app: &CraftApp, style: &IconStyle, location: &Path) -> Result<(), String> {
                windows::apply_in(app, style, Some(&self.installed(location)), &self.paths, &self.roots, || {})
            }
        }

        /// The icon file a shortcut names, read back through the shell's own `IShellLink`.
        fn icon_of(lnk: &Path) -> String {
            let _com = winsafe::CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE).unwrap();
            let link = winsafe::CoCreateInstance::<winsafe::IShellLink>(&co::CLSID::ShellLink, None::<&winsafe::IUnknown>, co::CLSCTX::INPROC_SERVER)
                .unwrap();
            let file = link.QueryInterface::<winsafe::IPersistFile>().unwrap();
            file.Load(lnk.to_str().unwrap(), co::STGM::READ).unwrap();
            link.GetIconLocation().unwrap().0
        }

        fn same_file(a: &str, b: &Path) -> bool {
            a.eq_ignore_ascii_case(&b.to_string_lossy())
        }

        /// `lnk`'s icon is `old` again, or, where `old` was empty (the target's own icon), the target.
        fn shows_old_icon(lnk: &Path, old: &str, target: &Path) -> bool {
            let icon = icon_of(lnk);
            icon == old || old.is_empty() && dunce::canonicalize(&icon).ok() == dunce::canonicalize(target).ok()
        }

        fn photocraft() -> (&'static CraftApp, IconStyle) {
            let app = CraftApp::by_id("photocraft").unwrap();
            (app, app.icon_styles().into_iter().next().unwrap())
        }

        /// A pack changes the app's own shortcuts, a hidden one included, and leaves a sibling
        /// app's shortcut in the same folder and a shortcut elsewhere alone.
        #[test]
        fn a_pack_changes_only_the_apps_shortcuts() {
            let m = Machine::new();
            let (app, pack) = photocraft();
            let exe = m.exe("Tools/photocraft.exe");
            let sibling = m.exe("Tools/other.exe");
            let elsewhere = m.exe("Elsewhere/thing.exe");
            let own = m.shortcut("PhotoCraft.lnk", &exe);
            let hidden = m.hidden_shortcut("Sub/PhotoCraft hidden.lnk", &exe);
            let other = m.shortcut("Other.lnk", &sibling);
            let far = m.shortcut("Sub/Thing.lnk", &elsewhere);
            let before = (icon_of(&other), icon_of(&far));

            assert_eq!(m.apply(app, &pack, &exe), Ok(()));

            assert!(same_file(&icon_of(&own), &m.ico(app)), "{}", icon_of(&own));
            assert!(same_file(&icon_of(&hidden), &m.ico(app)), "a hidden shortcut is the app's too: {}", icon_of(&hidden));
            assert_eq!((icon_of(&other), icon_of(&far)), before, "another app's shortcuts keep their icon");
        }

        /// A folder install claims targets under its folder, and only at a separator: a shortcut
        /// into `PhotoCraft2` is not PhotoCraft's.
        #[test]
        fn a_folder_install_claims_targets_under_it_at_a_separator() {
            let m = Machine::new();
            let (app, pack) = photocraft();
            let inside = m.exe("Apps/PhotoCraft/bin/helper.exe");
            let next_door = m.exe("Apps/PhotoCraft2/photocraft.exe");
            let ours = m.shortcut("Inside.lnk", &inside);
            let theirs = m.shortcut("NextDoor.lnk", &next_door);
            let before = icon_of(&theirs);

            assert_eq!(m.apply(app, &pack, &m.dir.path().join("Apps/PhotoCraft")), Ok(()));

            assert!(same_file(&icon_of(&ours), &m.ico(app)), "{}", icon_of(&ours));
            assert_eq!(icon_of(&theirs), before);
        }

        /// Going back to the app's own icon puts each shortcut's old icon back (an empty location
        /// shows the target's icon, so the target itself counts as the old value) and removes the
        /// ICO, but keeps the ICO while a shortcut still points at it.
        #[test]
        fn default_puts_the_old_icon_back_and_keeps_the_ico_while_it_is_used() {
            let m = Machine::new();
            let (app, pack) = photocraft();
            let exe = m.exe("Tools/photocraft.exe");
            let first = m.shortcut("PhotoCraft.lnk", &exe);
            let second = m.shortcut("Sub/PhotoCraft.lnk", &exe);
            let old = icon_of(&first);
            assert_eq!(m.apply(app, &pack, &exe), Ok(()));
            assert!(m.ico(app).is_file());

            // A shortcut that cannot be saved still points at the ICO.
            let writable = std::fs::metadata(&second).unwrap().permissions();
            let mut readonly = writable.clone();
            readonly.set_readonly(true);
            std::fs::set_permissions(&second, readonly).unwrap();
            assert!(m.apply(app, &IconStyle::Default, &exe).is_err());
            assert!(m.ico(app).is_file(), "the ICO stays while a shortcut points at it");
            assert!(shows_old_icon(&first, &old, &exe), "{}", icon_of(&first));

            std::fs::set_permissions(&second, writable).unwrap();
            assert_eq!(m.apply(app, &IconStyle::Default, &exe), Ok(()));
            assert!(shows_old_icon(&second, &old, &exe), "{}", icon_of(&second));
            assert!(!m.ico(app).exists(), "no shortcut points at the ICO any more");
        }

        /// A shortcut folder that cannot be read may hold one of ours: the change fails and the
        /// ICO stays.
        #[test]
        fn an_unreadable_folder_fails_and_keeps_the_ico() {
            let mut m = Machine::new();
            let (app, pack) = photocraft();
            let exe = m.exe("Tools/photocraft.exe");
            m.shortcut("PhotoCraft.lnk", &exe);
            assert_eq!(m.apply(app, &pack, &exe), Ok(()));
            // A file where a folder belongs: listing it fails, and not with "not found".
            let unreadable = m.dir.path().join("unreadable");
            std::fs::write(&unreadable, b"").unwrap();
            m.roots.push(unreadable);

            assert!(m.apply(app, &IconStyle::Default, &exe).is_err());
            assert!(m.ico(app).is_file());
        }

        /// A folder install at a drive root would claim every shortcut on the drive: refused.
        #[test]
        fn a_folder_with_no_parent_is_refused() {
            let m = Machine::new();
            let (app, pack) = photocraft();
            let exe = m.exe("Tools/photocraft.exe");
            let lnk = m.shortcut("Tool.lnk", &exe);
            let before = icon_of(&lnk);
            let root = m.dir.path().ancestors().last().unwrap().to_path_buf();
            assert!(root.parent().is_none() && root.is_dir(), "{}", root.display());

            assert!(m.apply(app, &pack, &root).is_err());
            assert_eq!(icon_of(&lnk), before);
            assert!(!m.ico(app).exists());
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd", windows)))]
mod stored_master_tests {
    use super::decoded;
    use crate::icon_packs::{import, load, test_png};

    /// `load` checks the size and the trailer only, so a master broken in the middle is offered;
    /// applying it decodes first and fails before any icon file is written.
    #[test]
    fn a_master_with_a_broken_middle_is_offered_and_fails_on_apply() {
        let (src, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let input = src.path().join("p.png");
        std::fs::write(&input, test_png(512, 512, [200, 30, 90])).unwrap();
        import(root.path(), None, "Neon", &[("photocraft".to_string(), input)]).unwrap();
        let stored = root.path().join("neon").join("photocraft.png");
        let mut bytes = std::fs::read(&stored).unwrap();
        assert!(bytes.len() > 80, "the picture has a middle to break");
        let (from, to) = (33, bytes.len() - 12);
        for byte in &mut bytes[from..to] {
            *byte = !*byte;
        }
        std::fs::write(&stored, &bytes).unwrap();
        let packs = load(root.path());
        assert_eq!(packs.len(), 1, "the broken master is offered");
        assert_eq!(packs[0].art.len(), 1);
        assert!(decoded(&packs[0].art[0].1).is_err(), "applying it fails at the decode");
    }
}

/// The desktop sizes are scaled the way the import scales: with the colour premultiplied by alpha,
/// so the invisible black of a transparent corner leaves no dark ring at small sizes.
#[cfg(test)]
mod fringe_tests {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    use super::decoded;

    #[cfg(any(target_os = "linux", target_os = "freebsd", windows))]
    /// A white 512 px master with fully transparent black corners, as a rounded icon is saved.
    fn rounded_white_master() -> Vec<u8> {
        let side = 512;
        let mut image = image::RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            if x.min(side - 1 - x) + y.min(side - 1 - y) < 120 {
                *pixel = image::Rgba([0, 0, 0, 0]);
            }
        }
        let mut out = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", windows))]
    /// The darkest colour channel of any visible pixel, and whether an edge pixel is part clear.
    fn darkest_visible(image: &image::RgbaImage) -> u8 {
        let edge: Vec<_> = image.pixels().filter(|p| p[3] > 0).collect();
        assert!(edge.iter().any(|p| p[3] < 255), "the corner has an anti-aliased edge");
        edge.iter().map(|p| p[0].min(p[1]).min(p[2])).min().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn the_ico_frames_have_no_dark_ring_at_small_sizes() {
        let ico = super::windows::ico(&rounded_white_master()).unwrap();
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        assert!(count > 1);
        for entry in 0..count {
            let at = 6 + entry * 16;
            let word = |from: usize| u32::from_le_bytes([ico[at + from], ico[at + from + 1], ico[at + from + 2], ico[at + from + 3]]) as usize;
            let (size, offset) = (word(8), word(12));
            let frame = image::load_from_memory_with_format(&ico[offset..offset + size], image::ImageFormat::Png).unwrap().to_rgba8();
            let darkest = darkest_visible(&frame);
            assert!(darkest >= 250, "a {} px frame has a visible pixel of colour {darkest}, a dark ring", frame.width());
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[test]
    fn the_theme_pngs_have_no_dark_ring_at_small_sizes() {
        let source = decoded(&rounded_white_master()).unwrap();
        for size in [16, 24, 32, 48] {
            let small = image::load_from_memory(&super::png_of(&source, size).unwrap()).unwrap().to_rgba8();
            let darkest = darkest_visible(&small);
            assert!(darkest >= 250, "a {size} px icon has a visible pixel of colour {darkest}, a dark ring");
        }
    }
}
