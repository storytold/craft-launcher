//! AI agents and the Craft apps: one switch in Settings, and one entry in each MCP client.
//!
//! With the switch on, the launcher writes the installed apps and their CLIs into
//! `ArtCraft/mcp/apps.json` (the list the `craft-ai-mcp` gateway reads, see
//! `docs/CRAFT-AI-MCP.md` in storytold/craft-ai-integrations), and can add one stdio entry,
//! `ArtCraft` → `craft-ai-mcp --stdio`, to Claude Desktop, Claude Code, Cursor and LM Studio.
//! Through that one entry an agent reaches every installed app, without one entry per app.
//!
//! Turning the switch off removes the list and the entries this module added. A client
//! configuration that does not parse is never overwritten, and entries other than ours are kept.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use artcraft_launcher_core::protocol::{McpAccess, McpAgents, McpAppAccess, McpClient, McpClientState};
use serde_json::{Map, Value, json};

#[cfg(target_os = "linux")]
use artcraft_launcher_core::InstallSource;
use artcraft_launcher_core::{CraftApp, Installed};

/// The key our entry has in a client's `mcpServers`.
pub use artcraft_launcher_core::mcp_config::SERVER_KEY;
/// The app list and its folder override, from `craft-ai-agents` (the one place that reads and
/// writes them, for the launcher, the gateway and every app).
pub use craft_ai_agents::{APPS_FILE, AppEntry, DIR_ENV};
/// Largest client configuration read; anything bigger is not a configuration file.
const MAX_CONFIG_BYTES: u64 = 64 << 20;

/// The app list's folder: [`DIR_ENV`], otherwise `ArtCraft/mcp` in the per-user local
/// configuration folder (beside the AI layer's `ArtCraft/ai`).
pub fn mcp_dir() -> Option<PathBuf> {
    craft_ai_agents::agents_dir()
}

/// Whether agents are on: the app list exists in `dir`.
pub fn enabled(dir: &Path) -> bool {
    craft_ai_agents::switched_on_in(dir)
}

/// Whether agents are on now: the feature flag allows them and the app list exists.
pub fn agents_on() -> bool {
    flag_on() && mcp_dir().is_some_and(|dir| enabled(&dir))
}

/// Write (or refresh) the app list in `dir`.
pub fn write_apps(dir: &Path, services: &[AppEntry]) -> Result<(), String> {
    craft_ai_agents::write(dir, services)
}

/// The folder, inside the one that holds the app list, where the launcher keeps every app it
/// last found.
const FOUND_DIR: &str = "found";

/// Write the app list agents read: the apps `access` allows, and no others. Every app found is
/// written beside it first ([`found_before`]), because the list no longer names an app that is
/// left out, and discovery reads a Flatpak app's last known CLI back from what was written.
fn write_allowed(dir: &Path, access: &crate::agents_access::Access, services: &[AppEntry]) -> Result<(), String> {
    // Only Linux reads it back. A failed write costs that fallback and nothing else.
    if cfg!(any(test, target_os = "linux")) {
        let _ = craft_ai_agents::write(&dir.join(FOUND_DIR), services);
    }
    write_apps(dir, &access.filter(services))
}

/// Every entry last written for an app, allowed or not: those of the list agents read, then those
/// of the found apps. An app can be in both, and either write can have failed, so neither is
/// taken as the newer one here: [`flatpak_entry`] uses the first that matches the installation
/// it detects today.
#[cfg(any(test, target_os = "linux"))]
fn found_before(dir: &Path) -> Vec<AppEntry> {
    let read = |from: &Path| craft_ai_agents::load(from).ok().flatten().map(|(apps, _)| apps).unwrap_or_default();
    let mut apps = read(dir);
    apps.extend(read(&dir.join(FOUND_DIR)));
    apps
}

/// Remove the app list in `dir`. A missing list is fine.
pub fn remove_apps(dir: &Path) -> Result<(), String> {
    craft_ai_agents::remove(dir)
}

/// Every client the launcher can add the entry to.
pub const CLIENTS: [McpClient; 4] = [McpClient::ClaudeDesktop, McpClient::ClaudeCode, McpClient::Cursor, McpClient::LmStudio];

/// Where `client` keeps its MCP servers on this machine, and the folder whose presence shows the
/// client is installed.
pub fn client_paths(client: McpClient) -> Option<(PathBuf, PathBuf)> {
    let home = dirs::home_dir()?;
    Some(match client {
        McpClient::ClaudeDesktop => {
            let dir = claude_desktop_dir(dirs::config_dir()?, std::env::var_os("LOCALAPPDATA").map(PathBuf::from).as_deref());
            (dir.join("claude_desktop_config.json"), dir)
        }
        McpClient::ClaudeCode => (home.join(".claude.json"), home.join(".claude")),
        McpClient::Cursor => (home.join(".cursor").join("mcp.json"), home.join(".cursor")),
        McpClient::LmStudio => (home.join(".lmstudio").join("mcp.json"), home.join(".lmstudio")),
    })
}

/// Claude Desktop's settings folder, where it reads `claude_desktop_config.json`, best first:
/// 1. `%LOCALAPPDATA%\Claude-Data\<install>` (newest first): current Windows versions keep their
///    data there, outside the Microsoft Store package, and say so in that folder's README.
/// 2. `<config>/Claude` (`%APPDATA%\Claude`): the classic installer, and every other platform.
/// 3. `%LOCALAPPDATA%\Packages\Claude_<id>\LocalCache\Roaming\Claude`: older Store versions, where
///    Windows redirects the package's `%APPDATA%`. A folder whose data has moved on holds a
///    `.user-data-left.*` marker and is skipped.
///
/// `local_appdata` is `None` outside Windows. With nothing found, the classic folder (not installed).
fn claude_desktop_dir(config: PathBuf, local_appdata: Option<&Path>) -> PathBuf {
    let subdirs = |dir: PathBuf| -> Vec<PathBuf> {
        std::fs::read_dir(dir).map(|it| it.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default()
    };
    if let Some(local) = local_appdata {
        let mut data = subdirs(local.join("Claude-Data"));
        // Newest first; the name breaks ties so the choice is stable.
        data.sort_by_key(|d| (std::cmp::Reverse(std::fs::metadata(d).and_then(|m| m.modified()).ok()), d.clone()));
        if let Some(d) = data.into_iter().next() {
            return d;
        }
    }
    let classic = config.join("Claude");
    if classic.is_dir() {
        return classic;
    }
    let moved = |d: &Path| {
        std::fs::read_dir(d).map(|it| it.flatten().any(|e| e.file_name().to_string_lossy().starts_with(".user-data-left."))).unwrap_or(false)
    };
    let mut packaged: Vec<PathBuf> = local_appdata
        .map(|local| subdirs(local.join("Packages")))
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Claude_")))
        .map(|p| p.join("LocalCache").join("Roaming").join("Claude"))
        .filter(|d| d.is_dir() && !moved(d))
        .collect();
    packaged.sort();
    packaged.into_iter().next().unwrap_or(classic)
}

/// A client's display name.
pub fn client_name(client: McpClient) -> &'static str {
    match client {
        McpClient::ClaudeDesktop => "Claude Desktop",
        McpClient::ClaudeCode => "Claude Code",
        McpClient::Cursor => "Cursor",
        McpClient::LmStudio => "LM Studio",
    }
}

/// Read a client configuration: `Ok(None)` when it does not exist yet. A file that is not a JSON
/// object is an error, so it is never replaced.
fn read_config(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("couldn't read {} ({e})", path.display())),
    };
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Err(format!("{} is not a configuration file the launcher can change", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?;
    // An empty file is a fresh configuration.
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Some(Map::new()));
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(Some(m)),
        Ok(_) | Err(_) => Err(format!("{} is not valid JSON; the launcher leaves it unchanged", path.display())),
    }
}

/// Whether this is the uncustomized entry for the launcher's stable gateway copy.
/// A matching filename alone is not ownership: preserve other paths and client options.
fn ours(entry: &Value, gateway: &Path) -> bool {
    let Value::Object(e) = entry else {
        return false;
    };
    let command_is_gateway = e.get("command").and_then(Value::as_str).is_some_and(|c| Path::new(c).is_absolute() && Path::new(c) == gateway);
    let no_env = match e.get("env") {
        None => true,
        Some(Value::Object(env)) => env.is_empty(),
        Some(_) => false,
    };
    let no_custom_options = e.keys().all(|k| matches!(k.as_str(), "command" | "args" | "env"));
    command_is_gateway && e.get("args") == Some(&json!(["--stdio"])) && no_env && no_custom_options
}

/// Whether `config` holds our entry (not merely some entry named [`SERVER_KEY`]).
pub fn registered(config: &Path, gateway: &Path) -> bool {
    matches!(read_config(config), Ok(Some(m)) if m.get("mcpServers").and_then(|s| s.get(SERVER_KEY)).is_some_and(|e| ours(e, gateway)))
}

/// Add (or update) our entry in the client configuration at `config`, starting `gateway`.
/// Everything else in the file is kept. An entry named [`SERVER_KEY`] that the launcher did not
/// write is an error, so a person's own configuration is never replaced.
pub fn register(config: &Path, gateway: &Path) -> Result<(), String> {
    let mut root = read_config(config)?.unwrap_or_default();
    let servers = root.entry("mcpServers").or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(servers) = servers else {
        return Err(format!("`mcpServers` in {} is not an object; the launcher leaves it unchanged", config.display()));
    };
    if servers.get(SERVER_KEY).is_some_and(|e| !ours(e, gateway)) {
        return Err(format!(
            "{} already has its own `{SERVER_KEY}` entry; the launcher leaves it unchanged. Rename or remove it to add the launcher's",
            config.display()
        ));
    }
    servers.insert(SERVER_KEY.to_string(), json!({"command": gateway.to_string_lossy(), "args": ["--stdio"]}));
    let text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    crate::paths::write_atomic(config, text.as_bytes())
}

/// Remove our entry from the client configuration at `config`. Nothing to do when the file or
/// our entry is missing; an entry named [`SERVER_KEY`] the launcher did not write is kept.
pub fn unregister(config: &Path, gateway: &Path) -> Result<(), String> {
    let Some(mut root) = read_config(config)? else {
        return Ok(());
    };
    let removed = match root.get_mut("mcpServers") {
        Some(Value::Object(servers)) if servers.get(SERVER_KEY).is_some_and(|e| ours(e, gateway)) => servers.remove(SERVER_KEY).is_some(),
        _ => false,
    };
    if !removed {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    crate::paths::write_atomic(config, text.as_bytes())
}

/// Every installed Craft app with a usable MCP command, in suite order.
/// The backend supplies detection so tests can substitute their own installed copies.
///
/// `extract` allows unpacking a launcher AppImage's CLI, which runs the image and can take up to
/// a minute. Without it the app is still listed, with a CLI already unpacked from the same image or
/// the path one will be unpacked to, so a caller that only shows the state while agents are off
/// never runs an image.
pub fn installed_apps(detect: impl Fn(&CraftApp) -> Option<Installed>, extract: bool) -> Vec<AppEntry> {
    // Only AppImages are unpacked.
    #[cfg(not(target_os = "linux"))]
    let _ = extract;
    #[cfg(target_os = "linux")]
    let previous = mcp_dir().map(|dir| found_before(&dir)).unwrap_or_default();
    // An AppImage keeps its CLI inside the image. Extract it once into the launcher's cache: the
    // gateway starts on the host and needs a real executable path it can spawn.
    #[cfg(target_os = "linux")]
    let cli_cache = appimage_cli_cache();
    artcraft_launcher_core::SUITE
        .iter()
        .filter_map(|app| {
            let installed = detect(app)?;
            #[cfg(target_os = "linux")]
            if installed.source == InstallSource::Flatpak {
                // The MCP gateway starts on the host and needs an absolute host path.
                if crate::process::in_sandbox() {
                    return None;
                }
                let prior: Vec<&AppEntry> = previous.iter().filter(|entry| entry.id == app.id).collect();
                return flatpak_entry(app, &installed, crate::process::which("flatpak")?, flatpak_agent_args(app).ok()?, &prior, |info| {
                    crate::process::run_command(info, "flatpak", std::time::Duration::from_secs(3))
                });
            }
            #[cfg(target_os = "linux")]
            if is_appimage_install(&installed) {
                let cache = cli_cache.as_deref()?;
                return if extract {
                    appimage_entry(app, &installed, cache, extract_appimage_cli)
                } else {
                    appimage_entry(app, &installed, cache, listed_appimage_cli)
                };
            }
            native_entry(app, &installed.location)
        })
        .collect()
}

fn native_entry(app: &CraftApp, location: &str) -> Option<AppEntry> {
    let command = cli_path_for(location, app).filter(|path| path.is_absolute())?;
    Some(AppEntry { id: app.id.into(), name: app.name.into(), command, args: vec!["mcp".into()] })
}

/// Where the CLIs unpacked from AppImages are kept, one folder per app.
#[cfg(target_os = "linux")]
fn appimage_cli_cache() -> Option<PathBuf> {
    crate::paths::Paths::new().ok().map(|paths| paths.cache.join("mcp-cli"))
}

/// Removes the CLI unpacked from `app`'s AppImage once the launcher has removed the image: nothing
/// should still be able to run a removed app through it. A missing folder is fine.
#[cfg(target_os = "linux")]
pub fn forget_appimage_cli(app: &CraftApp) {
    let Some(slot) = appimage_cli_cache().map(|cache| cache.join(app.id)) else {
        return;
    };
    if let Err(error) = std::fs::remove_dir_all(&slot)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("couldn't remove the CLI unpacked for {} at {} ({error})", app.id, slot.display());
    }
}

#[cfg(target_os = "linux")]
fn is_appimage_install(installed: &Installed) -> bool {
    installed.source == InstallSource::AppImage
        || (installed.source == InstallSource::Launcher
            && Path::new(&installed.location).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("appimage")))
}

/// An AppImage has no CLI beside it: the CLI lives at `usr/bin/<stem>-cli` inside the image.
/// `extract` supplies that path, so the registry names a binary the host can spawn, and tests can
/// stand in for the AppImage runtime.
#[cfg(target_os = "linux")]
fn appimage_entry(
    app: &CraftApp,
    installed: &Installed,
    cache: &Path,
    extract: impl FnOnce(&CraftApp, &Path, &Path) -> Option<PathBuf>,
) -> Option<AppEntry> {
    // External AppImages need an explicit trust decision before they can be run.
    if installed.source != InstallSource::Launcher {
        return None;
    }
    // The gateway runs on the host; a sandbox can neither see the image nor the extracted CLI.
    if crate::process::in_sandbox() {
        return None;
    }
    // Keep one CLI per app. `extract_appimage_cli` refreshes it when the image stamp changes.
    // Including the version here would leave a full old CLI behind after every update.
    let slot = cache.join(app.id);
    let command = extract(app, Path::new(&installed.location), &slot)?;
    command.is_absolute().then(|| AppEntry { id: app.id.into(), name: app.name.into(), command, args: vec!["mcp".into()] })
}

/// Unpack the CLI from the image into `slot` once, and reuse it while the image is unchanged.
#[cfg(target_os = "linux")]
fn extract_appimage_cli(app: &CraftApp, image: &Path, slot: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let stamp = image_stamp(image)?;
    let marker = slot.join("source.txt");
    if let Some(cached) = cached_cli(app, slot, &stamp) {
        return Some(cached);
    }

    let temp = tempfile::tempdir().ok()?;
    for stem in app.stems() {
        let mut info = crate::process::command(image);
        info.current_dir(temp.path()).arg("--appimage-extract").arg(format!("usr/bin/{stem}-cli"));
        let program = image.to_str()?;
        let unpacked = temp.path().join("squashfs-root/usr/bin").join(format!("{stem}-cli"));
        if crate::process::run_command(info, program, Duration::from_secs(60)).is_err() || !runnable(&unpacked) {
            continue;
        }
        let destination = slot.join(format!("{stem}-cli"));
        let bytes = std::fs::read(&unpacked).ok()?;
        std::fs::create_dir_all(slot).ok()?;
        let mut staged = tempfile::NamedTempFile::new_in(slot).ok()?;
        std::io::Write::write_all(&mut staged, &bytes).ok()?;
        std::fs::set_permissions(staged.path(), std::fs::Permissions::from_mode(0o755)).ok()?;
        staged.persist(&destination).ok()?;
        if let Err(error) = crate::paths::write_atomic(&marker, format!("{stamp}\n{stem}").as_bytes()) {
            log::warn!("couldn't cache AppImage source marker {} ({error})", marker.display());
        }
        return Some(destination);
    }
    log::warn!("no CLI inside {} for {}", image.display(), app.id);
    None
}

/// The CLI listed while agents are off: the one already unpacked from this image, else where it
/// will be unpacked once they are on. Only the app's name is shown then and no app list is written,
/// so the app stays in App access without running its image.
#[cfg(target_os = "linux")]
fn listed_appimage_cli(app: &CraftApp, image: &Path, slot: &Path) -> Option<PathBuf> {
    Some(cached_appimage_cli(app, image, slot).unwrap_or_else(|| slot.join(format!("{}-cli", app.id))))
}

/// The CLI already unpacked from `image` into `slot`, while the image is unchanged. Never runs
/// the image.
#[cfg(target_os = "linux")]
fn cached_appimage_cli(app: &CraftApp, image: &Path, slot: &Path) -> Option<PathBuf> {
    cached_cli(app, slot, &image_stamp(image)?)
}

/// The CLI in `slot`, if its marker records `stamp` and one of the app's stems.
#[cfg(target_os = "linux")]
fn cached_cli(app: &CraftApp, slot: &Path, stamp: &str) -> Option<PathBuf> {
    let saved = std::fs::read_to_string(slot.join("source.txt")).ok()?;
    let (saved_stamp, stem) = saved.trim().split_once('\n')?;
    if saved_stamp != stamp || !app.stems().any(|candidate| candidate == stem) {
        return None;
    }
    let cached = slot.join(format!("{stem}-cli"));
    runnable(&cached).then_some(cached)
}

/// A change to the image (path, size or modification time) invalidates the extracted CLI.
#[cfg(target_os = "linux")]
fn image_stamp(image: &Path) -> Option<String> {
    let meta = std::fs::metadata(image).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}|{}|{}", image.display(), modified.as_nanos(), meta.len()))
}

#[cfg(target_os = "linux")]
fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(target_os = "linux")]
fn flatpak_entry(
    app: &CraftApp,
    installed: &artcraft_launcher_core::Installed,
    flatpak: PathBuf,
    agent_args: Vec<String>,
    previous: &[&AppEntry],
    probe: impl FnOnce(std::process::Command) -> Result<String, String>,
) -> Option<AppEntry> {
    let id = installed.package.as_deref()?;
    let scope = crate::packages::flatpak_scope(installed.installation.as_deref());
    let mut info = crate::process::command(&flatpak);
    info.args(["info", &scope, "--show-location", id]);
    let command = match probe(info) {
        Ok(location) if Path::new(location.trim()).is_absolute() => {
            let bin = Path::new(location.trim()).join("files/bin");
            let cli = app.stems().map(|stem| format!("{stem}-cli")).find(|name| bin.join(name).is_file())?;
            format!("--command={cli}")
        }
        // Detection still found this installation. A failed location probe alone doesn't
        // invalidate its last known CLI. Rebuild the arguments with today's registry settings.
        _ => {
            let prior = previous.iter().find(|entry| {
                entry.command == flatpak && entry.args.starts_with(&["run".into(), scope.clone()]) && entry.args.ends_with(&[id.into(), "mcp".into()])
            })?;
            let command = prior.args.get(2)?;
            app.stems().any(|stem| *command == format!("--command={stem}-cli")).then(|| command.clone())?
        }
    };
    let mut args = vec!["run".into(), scope, command];
    args.extend(agent_args);
    args.extend([id.into(), "mcp".into()]);
    Some(AppEntry { id: app.id.into(), name: app.name.into(), command: flatpak, args })
}

#[cfg(target_os = "linux")]
const FLATPAK_REGISTRY_OVERRIDE: &str = "MCP connections are unavailable for this Flatpak app because CRAFT_MCP_DIR points to a custom registry.";
#[cfg(target_os = "linux")]
const FLATPAK_REGISTRY_SETUP_FAILED: &str = "MCP connections are unavailable for this Flatpak app because the shared registry could not be prepared.";

/// Share the same agent consent with the Flatpak window and the CLI that talks to it. Flatpak
/// uses a private XDG config directory, so expose only the registry directory, read-only.
#[cfg(target_os = "linux")]
pub(crate) fn flatpak_agent_args(app: &CraftApp) -> Result<Vec<String>, &'static str> {
    if crate::process::in_sandbox() || craft_ai_agents::known_name(app.id).is_none() || !flag_on() {
        return Ok(Vec::new());
    }
    let dir = mcp_dir().ok_or(FLATPAK_REGISTRY_SETUP_FAILED)?;
    let config = dirs::config_local_dir().ok_or(FLATPAK_REGISTRY_SETUP_FAILED)?;
    let flags = std::env::var(craft_flags::ENV).ok();
    flatpak_registry_args(&config, &dir, flags.as_deref())
}

#[cfg(target_os = "linux")]
fn flatpak_registry_args(config: &Path, dir: &Path, flags: Option<&str>) -> Result<Vec<String>, &'static str> {
    if dir != config.join("ArtCraft/mcp") {
        return Err(FLATPAK_REGISTRY_OVERRIDE);
    }
    flatpak_consent_args(config, dir, flags).ok_or(FLATPAK_REGISTRY_SETUP_FAILED)
}

#[cfg(target_os = "linux")]
fn flatpak_consent_args(config: &Path, dir: &Path, inherited_flags: Option<&str>) -> Option<Vec<String>> {
    // CRAFT_MCP_DIR can name an arbitrary folder. Only the dedicated default registry is shared.
    if !config.is_absolute() || dir != config.join("ArtCraft/mcp") {
        return None;
    }
    // Mount the directory even before consent is on. The launcher creates, replaces and removes
    // apps.json while the sandbox is running, so mounting just that file would miss updates.
    std::fs::create_dir_all(config).ok()?;
    let mut registry = config.canonicalize().ok()?;
    for name in ["ArtCraft", "mcp"] {
        registry.push(name);
        match std::fs::create_dir(&registry) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                log::warn!("couldn't share the agent registry with Flatpak at {} ({e})", registry.display());
                return None;
            }
        }
        // Allow a relocated XDG config root, but reject aliases within it.
        if !registry.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }
    let path = registry.to_str()?;
    // Flatpak replaces this environment variable wholesale. Keep the existing per-run overrides.
    // The caller has already checked that they do not disable AI-MCP.
    let mcp = &craft_flags::AI_MCP;
    let flags = match inherited_flags.filter(|flags| !flags.is_empty()) {
        Some(flags) if craft_flags::Flags::from_parts(None, Some(flags)).enabled(mcp) => flags.to_owned(),
        Some(flags) => format!("{},{flags}", mcp.id),
        None => mcp.id.to_owned(),
    };
    Some(vec![format!("--filesystem={path}:ro"), format!("--env={DIR_ENV}={path}"), format!("--env={}={flags}", craft_flags::ENV)])
}

/// The `-cli` binary beside a detected main executable, under any name the app has shipped as
/// (current first), with or without `.exe`.
fn cli_path_for(location: &str, app: &CraftApp) -> Option<PathBuf> {
    let dir = Path::new(location).parent()?;
    for stem in app.stems() {
        for ext in ["", ".exe"] {
            let candidate = dir.join(format!("{stem}-cli{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Names another `craft-ai-mcp` than the one beside the launcher (development, tests).
pub const GATEWAY_PATH_ENV: &str = "ARTCRAFT_LAUNCHER_GATEWAY_PATH";

/// The `craft-ai-mcp` gateway the launcher ships beside itself, or [`GATEWAY_PATH_ENV`].
pub fn locate_gateway() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(GATEWAY_PATH_ENV).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    ["craft-ai-mcp.exe", "craft-ai-mcp"].into_iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// The folder in [`mcp_dir`] that holds the gateway copy clients start.
pub const GATEWAY_DIR: &str = "bin";

/// Where the gateway copy lives in `dir`.
pub fn gateway_copy(dir: &Path) -> PathBuf {
    dir.join(GATEWAY_DIR).join(format!("craft-ai-mcp{}", std::env::consts::EXE_SUFFIX))
}

/// Copy the shipped gateway `src` into `dir`, so client configurations name a path that stays
/// valid: not one inside an AppImage mount that goes away when the launcher quits, a Flatpak
/// sandbox path host clients can't run, or a folder an update or a move replaces. An existing
/// copy of the same size that is not older than `src` is kept. A copy a client is running can't
/// be replaced on Windows; then the existing copy is used and refreshed later.
pub fn install_gateway(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let dest = gateway_copy(dir);
    let current = match (std::fs::metadata(src), std::fs::metadata(&dest)) {
        // Same size: compare the bytes (a shipped build can keep an older timestamp).
        (Ok(a), Ok(b)) => a.len() == b.len() && matches!((std::fs::read(src), std::fs::read(&dest)), (Ok(x), Ok(y)) if x == y),
        (Err(e), _) => return Err(format!("couldn't read the Craft gateway at {} ({e})", src.display())),
        _ => false,
    };
    if !current {
        let bytes = std::fs::read(src).map_err(|e| format!("couldn't read the Craft gateway at {} ({e})", src.display()))?;
        match crate::paths::write_atomic(&dest, &bytes) {
            Ok(()) => {}
            // A client still running the old copy keeps it busy on Windows: keep using it.
            Err(_) if dest.is_file() => {}
            Err(e) => return Err(e),
        }
    }
    // Also for a copy with the right bytes: one that lost its execute bit couldn't be started.
    make_executable(&dest)?;
    Ok(dest)
}

/// Make the gateway copy executable for everyone who may run it (`0755`) when it isn't already.
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).map_err(|e| format!("couldn't read {} ({e})", path.display()))?.permissions().mode();
    if mode & 0o111 == 0o111 {
        return Ok(());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("couldn't make {} executable ({e})", path.display()))
}

/// Windows has no execute bit.
#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Serialises every change to the app list and the gateway copy. Detection refreshes them on a
/// background thread while Settings may be turning agents off; without this, a refresh that
/// read "on" just before the switch could write the list back after it was removed.
static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Settings shows. While agents are on, the app list and the gateway copy are refreshed
/// first, so an app installed (or a gateway updated) since then is used too; a failed refresh
/// keeps the previous ones.
///
/// `unpacked` says `services` was found with every AppImage CLI unpacked ([`installed_apps`]).
/// Without it the list is only shown, never written: it can name a CLI that is not there yet.
/// That happens when agents are turned on elsewhere (an app or the gateway) after the caller
/// checked; the next refresh writes the list.
pub fn state(services: &[AppEntry], unpacked: bool) -> McpAgents {
    let flag_on = flag_on();
    let dir = mcp_dir();
    let (on, access) = {
        let _guard = lock();
        // Read under the lock: a choice `set_access` is saving must not be written over here
        // with the one from before it.
        let access = dir.as_deref().map(crate::agents_access::load).unwrap_or_default();
        let on = flag_on && dir.as_deref().is_some_and(enabled);
        if on && let Some(d) = &dir {
            if unpacked {
                let _ = write_allowed(d, &access, services);
            }
            if let Some(src) = locate_gateway() {
                let _ = install_gateway(&src, d);
            }
        }
        (on, access)
    };
    let clients = CLIENTS
        .iter()
        .map(|c| {
            let paths = client_paths(*c);
            McpClientState {
                client: *c,
                name: client_name(*c).to_string(),
                installed: paths.as_ref().is_some_and(|(config, folder)| folder.is_dir() || config.is_file()),
                added: paths.as_ref().is_some_and(|(config, _)| dir.as_deref().is_some_and(|d| registered(config, &gateway_copy(d)))),
                restartable: restartable(*c),
            }
        })
        .collect();
    let gateway = dir.as_deref().filter(|_| on).map(gateway_copy).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned());
    let apps = services.iter().map(|app| McpAppAccess { id: app.id.clone(), name: app.name.clone(), allowed: access.allows(&app.id) }).collect();
    let access = McpAccess { all: access.all, apps, editable: ACCESS_EDITABLE };
    McpAgents {
        flag_on,
        gateway_found: locate_gateway().is_some(),
        enabled: on,
        gateway,
        apps: access.apps.iter().filter(|a| a.allowed).count(),
        access,
        clients,
    }
}

/// AI agents are visible and usable by default in the launcher (`#1654`, `INV-12`), while still
/// honouring an explicit `AI-MCP = false` in `ArtCraft/flags.toml` or `CRAFT_FLAGS=-AI-MCP`.
const LAUNCHER_AI_MCP: craft_flags::Flag = craft_flags::Flag { default: true, ..craft_flags::AI_MCP };

/// Evaluate [`flag_on`] against an already-loaded [`craft_flags::Flags`].
pub(crate) fn flag_on_in(flags: &craft_flags::Flags) -> bool {
    flags.enabled(&LAUNCHER_AI_MCP)
}

/// Whether AI agents are enabled in the launcher (`AI-MCP` defaults on unless explicitly turned off
/// in `ArtCraft/flags.toml` or `CRAFT_FLAGS`).
pub fn flag_on() -> bool {
    flag_on_in(&craft_flags::load())
}

const NO_FLAG: &str = "the AI-MCP feature flag is off (ArtCraft/flags.toml or CRAFT_FLAGS)";

const NO_GATEWAY: &str = "the Craft gateway (craft-ai-mcp) is not installed beside the launcher";

/// Turn agents on (copy the gateway, write the app list) or off (remove the list, every client
/// entry this module added, and the copy). All clients are tried; the first error is returned.
pub fn set_enabled(on: bool, services: &[AppEntry]) -> Result<(), String> {
    let dir = mcp_dir().ok_or("couldn't find the per-user configuration folder")?;
    let _guard = lock();
    if on {
        if !flag_on() {
            return Err(NO_FLAG.into());
        }
        let src = locate_gateway().ok_or(NO_GATEWAY)?;
        install_gateway(&src, &dir)?;
        return write_allowed(&dir, &crate::agents_access::load(&dir), services);
    }
    let mut first_error = remove_apps(&dir).err();
    for c in CLIENTS {
        if let Some((config, _)) = client_paths(c)
            && let Err(e) = unregister(&config, &gateway_copy(&dir))
        {
            first_error.get_or_insert(e);
        }
    }
    // A client still running the copy keeps it busy on Windows; it goes next time.
    let _ = std::fs::remove_file(gateway_copy(&dir));
    first_error.map_or(Ok(()), Err)
}

/// Whether App access can be changed. Off until the gateway (storytold/craft-ai-integrations)
/// checks the app list on each call: today a running gateway keeps the apps it started with, so
/// taking an app away would not reach it. The saved choice is still read and shown.
pub const ACCESS_EDITABLE: bool = false;

/// Save which installed apps agents can use, and, while agents are on, write the app list again.
/// A gateway reads that list when it starts, so one already running keeps the apps it started
/// with until its client connects again (storytold/craft-ai-integrations would have to check the
/// list on each call to change that). The App access dialog says so.
pub fn set_access(all: bool, apps: Vec<String>, services: &[AppEntry]) -> Result<(), String> {
    let dir = mcp_dir().ok_or("couldn't find the per-user configuration folder")?;
    let _guard = lock();
    let access = crate::agents_access::Access::new(all, apps);
    crate::agents_access::save(&dir, &access)?;
    if flag_on() && enabled(&dir) {
        return write_allowed(&dir, &access, services);
    }
    Ok(())
}

/// Add the gateway entry to `client`, or remove it. Adding needs agents on; the entry names the
/// gateway copy in [`mcp_dir`].
pub fn set_client(client: McpClient, added: bool) -> Result<(), String> {
    let (config, _) = client_paths(client).ok_or("couldn't find the home folder")?;
    let dir = mcp_dir().ok_or("couldn't find the per-user configuration folder")?;
    if !added {
        return unregister(&config, &gateway_copy(&dir));
    }
    if !flag_on() {
        return Err(NO_FLAG.into());
    }
    let _guard = lock();
    if !enabled(&dir) {
        return Err("turn on \"Allow MCP connections to Craft apps\" first".into());
    }
    let copy = gateway_copy(&dir);
    let gateway = match locate_gateway() {
        Some(src) => install_gateway(&src, &dir)?,
        None if copy.is_file() => copy,
        None => return Err(NO_GATEWAY.into()),
    };
    register(&config, &gateway)
}

/// Whether the launcher can restart `client` here: Claude Desktop on Windows and macOS. The other
/// clients are left to the person (Claude Code runs in their terminal sessions).
pub fn restartable(client: McpClient) -> bool {
    client == McpClient::ClaudeDesktop && (cfg!(windows) || cfg!(target_os = "macos"))
}

/// Quit `client` and start it again, so it loads the entry just added.
pub fn restart_client(client: McpClient) -> Result<(), String> {
    if !restartable(client) {
        return Err(format!("the launcher can't restart {} here; restart it yourself", client_name(client)));
    }
    crate::process::restart_claude_desktop()
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
