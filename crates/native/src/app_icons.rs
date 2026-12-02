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
//! - **Windows**: the icon of the app's shortcuts (Start menu, desktop, taskbar pin), through
//!   PowerShell's `WScript.Shell`. The exe's own embedded icon is never touched.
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
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let _ = (installed, paths);
        return theme::apply(app, style);
    }
    #[cfg(target_os = "macos")]
    {
        return macos::apply(app, style, installed, paths);
    }
    #[cfg(windows)]
    return windows::apply(app, style, installed, paths);
    #[allow(unreachable_code)]
    {
        let _ = (app, style, installed, paths);
        Err("changing an app's icon isn't supported here".into())
    }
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
    let small = image::imageops::resize(source, size, size, image::imageops::FilterType::Lanczos3);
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
                None => remove_if_present(&path)?,
            }
        }
        let scalable = scalable_file(data, app);
        // Only a bundled pack has an SVG; an imported one is PNG only, so a stale one goes.
        match art.as_ref().and_then(|art| art.svg) {
            Some(svg) => crate::paths::write_atomic(&scalable, svg.as_bytes())?,
            None => remove_if_present(&scalable)?,
        }
        refresh(data);
        Ok(())
    }

    /// Removes `path`. A file that is not there is the goal already; any other error is reported,
    /// because a stale icon the theme still reads would hide the change.
    fn remove_if_present(path: &Path) -> Result<(), String> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("couldn't remove {} ({e})", path.display())),
            _ => Ok(()),
        }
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
        if !changed {
            return Err(format!("macOS wouldn't change the icon of {}", bundle.display()));
        }
        if png.is_some() {
            return crate::paths::write_atomic(&marker, b"");
        }
        match std::fs::remove_file(&marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("couldn't remove {} ({e})", marker.display())),
            _ => Ok(()),
        }
    }
}

/// Windows: the icon of the app's shortcuts.
///
/// Windows takes a window's taskbar icon from its exe, so the exe is never touched; what changes is
/// the icon each `.lnk` points at — the Start menu entry, a desktop shortcut, a taskbar pin. The
/// work goes through PowerShell's `WScript.Shell`, because reading and writing a `.lnk` needs COM
/// and the workspace forbids `unsafe`.
///
/// Going back to [`IconStyle::Default`] points the shortcuts at the exe again, which is where a
/// Craft App's own installer puts them in the first place, so nothing has to be remembered.
#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use artcraft_launcher_core::{CraftApp, IconStyle, Installed};

    use super::{artwork, decoded};

    /// The sizes a Windows `.ico` carries. 256 px is the largest an icon entry may be.
    const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

    pub fn apply(app: &CraftApp, style: &IconStyle, installed: Option<&Installed>, paths: &crate::paths::Paths) -> Result<(), String> {
        let Some(recorded) = installed.map(|i| PathBuf::from(&i.location)) else { return Ok(()) };
        // Detection records the exe on Windows and the folder for a portable copy; take either.
        let (exe, folder) = if recorded.is_dir() {
            (recorded.join(format!("{}.exe", app.id)), recorded.clone())
        } else {
            (recorded.clone(), recorded.parent().map_or_else(|| recorded.clone(), Path::to_path_buf))
        };
        if !folder.is_dir() {
            return Ok(());
        }
        let ours = paths.data.join("icons").join(format!("{}.ico", app.id));
        let icon = match artwork(app, style) {
            Some(art) => {
                crate::paths::write_atomic(&ours, &ico(art.png.as_ref())?)?;
                ours.clone()
            }
            // No shortcut was ever pointed at an icon of ours, so they all still show the exe's
            // own: nothing to put back, and no script host starts on an ordinary install or update
            // (docs/incident-2026-10-windows-antivirus.md).
            None if !ours.is_file() => return Ok(()),
            // Back to the exe's own embedded icon, where the app's installer points the shortcuts.
            None => exe.clone(),
        };
        let script = script(&exe, &folder, &icon, &shortcut_roots());
        let output = crate::process::run("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script], Duration::from_secs(180))?;
        let failed = failed_count(&output);
        if icon == exe && failed == 0 {
            // Every shortcut shows the exe's icon again: ours is no longer pointed at. When one
            // could not be reset it still points at ours, so the file stays.
            let _ = std::fs::remove_file(&ours);
        }
        // The shell holds shortcut icons in memory; this makes it read them again now rather than
        // at the next sign-in. Best effort.
        let _ = crate::process::capture("ie4uinit.exe", &["-show"], Duration::from_secs(30));
        if failed > 0 {
            return Err(format!("{failed} shortcuts could not be changed"));
        }
        Ok(())
    }

    /// The count the script prints as its last `failed=<n>` line; 0 when the line is missing.
    pub(super) fn failed_count(output: &str) -> usize {
        output.lines().rev().find_map(|l| l.trim().strip_prefix("failed=")?.trim().parse().ok()).unwrap_or(0)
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
    fn ico(png: &[u8]) -> Result<Vec<u8>, String> {
        let source = decoded(png)?;
        let frames = ICO_SIZES
            .iter()
            .map(|size| {
                let small = image::imageops::resize(&source, *size, *size, image::imageops::FilterType::Lanczos3);
                image::codecs::ico::IcoFrame::as_png(small.as_raw(), *size, *size, image::ExtendedColorType::Rgba8)
                    .map_err(|e| format!("couldn't build the {size} px icon ({e})"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::new();
        image::codecs::ico::IcoEncoder::new(&mut out).encode_images(&frames).map_err(|e| format!("couldn't write the .ico ({e})"))?;
        Ok(out)
    }

    /// `path` as a PowerShell single-quoted string. PowerShell treats the typographic apostrophes
    /// as quotes too, so each of them is doubled along with `'`.
    pub(super) fn quote(path: &Path) -> String {
        let mut out = String::from("'");
        for c in path.display().to_string().chars() {
            out.push(c);
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                out.push(c);
            }
        }
        out.push('\'');
        out
    }

    /// The PowerShell run that points every shortcut of the app at `icon`. A shortcut counts as the
    /// app's when it starts the app's exe or anything else inside its install folder.
    pub(super) fn script(exe: &Path, folder: &Path, icon: &Path, roots: &[PathBuf]) -> String {
        let roots: Vec<String> = roots.iter().map(|p| quote(p)).collect();
        format!(
            "$ErrorActionPreference = 'SilentlyContinue'\n\
             $shell = New-Object -ComObject WScript.Shell\n\
             $exe = {exe}\n\
             $dir = {dir}\n\
             $icon = {icon}\n\
             $failed = 0\n\
             foreach ($root in @({roots})) {{\n\
             \x20 if (-not (Test-Path -LiteralPath $root)) {{ continue }}\n\
             \x20 foreach ($file in Get-ChildItem -LiteralPath $root -Filter *.lnk -Recurse) {{\n\
             \x20   try {{\n\
             \x20     $shortcut = $shell.CreateShortcut($file.FullName)\n\
             \x20     $target = $shortcut.TargetPath\n\
             \x20     if ($target -and ($target -ieq $exe -or $target.StartsWith($dir, [StringComparison]::OrdinalIgnoreCase))) {{\n\
             \x20       $shortcut.IconLocation = $icon + ',0'\n\
             \x20       $shortcut.Save()\n\
             \x20     }}\n\
             \x20   }} catch {{ $failed++ }}\n\
             \x20 }}\n\
             }}\n\
             Write-Output \"failed=$failed\"\n",
            exe = quote(exe),
            // The trailing separator keeps `C:\Apps\Photo` from claiming `C:\Apps\Photo2`.
            dir = quote(&folder.join("")),
            icon = quote(icon),
            roots = roots.join(", "),
        )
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

        /// PowerShell ends a single-quoted string at any of five apostrophe-like characters; each
        /// is doubled, so a path never leaves its string.
        #[test]
        fn every_quote_character_stays_inside_the_string() {
            for c in ['\'', '\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'] {
                let quoted = windows::quote(std::path::Path::new(&format!("C:\\Users\\Alice{c}s Apps")));
                assert!(quoted.starts_with('\'') && quoted.ends_with('\''), "{quoted}");
                assert!(quoted.contains(&format!("{c}{c}s Apps")), "{quoted}");
            }
        }

        /// A folder `C:\Apps\PhotoCraft` must not claim a shortcut into `C:\Apps\PhotoCraft2`: the
        /// folder test ends at a separator.
        #[test]
        fn the_script_matches_targets_at_a_folder_boundary() {
            use std::path::{Path, PathBuf};
            let script = windows::script(
                Path::new("C:\\Apps\\PhotoCraft\\photocraft.exe"),
                Path::new("C:\\Apps\\PhotoCraft"),
                Path::new("C:\\icons\\photocraft.ico"),
                &[PathBuf::from("C:\\Roots")],
            );
            assert!(script.contains("$dir = 'C:\\Apps\\PhotoCraft\\'\n"), "{script}");
            assert!(script.contains("StartsWith($dir"), "{script}");
            assert!(!script.contains("PhotoCraft'\n"), "{script}");
        }

        /// A shortcut that can't be saved (read-only, locked) is counted and reported, not hidden.
        #[test]
        fn the_script_reports_the_shortcuts_it_could_not_change() {
            use std::path::{Path, PathBuf};
            let script = windows::script(Path::new("C:\\A\\a.exe"), Path::new("C:\\A"), Path::new("C:\\i.ico"), &[PathBuf::from("C:\\R")]);
            assert!(script.contains("catch"), "{script}");
            assert!(script.trim_end().lines().last().is_some_and(|l| l.contains("failed=")), "{script}");
            assert_eq!(windows::failed_count("noise\nfailed=2\n"), 2);
            assert_eq!(windows::failed_count("failed=0\r\n"), 0);
            assert_eq!(windows::failed_count(""), 0);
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
