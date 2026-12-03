use serde_json::{Value, json};

use super::*;

fn app(id: &str) -> &'static CraftApp {
    artcraft_launcher_core::SUITE.iter().find(|app| app.id == id).unwrap()
}

fn read(p: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

#[test]
fn the_app_list_has_every_app_with_a_cli_started_as_plain_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let cli = |name: &str| dir.path().join(name);
    std::fs::write(cli("photocraft-cli.exe"), []).unwrap();
    std::fs::write(cli("vectorcraft-cli.exe"), []).unwrap();
    let apps: Vec<_> =
        ["photocraft", "vectorcraft", "wordcraft"].into_iter().filter_map(|id| native_entry(app(id), cli(id).to_str().unwrap())).collect();
    assert_eq!(apps.len(), 2, "apps without a CLI are left out");
    assert_eq!((apps[0].id.as_str(), apps[0].name.as_str()), ("photocraft", "PhotoCraft"));
    assert_eq!(apps[0].command, cli("photocraft-cli.exe"));
    // Every app's plain `mcp` works in its open window when it may: no per-app arguments.
    assert!(apps.iter().all(|a| a.args == ["mcp"]), "{apps:?}");
    // Written in the gateway's format, which the gateway reads back the same.
    let list = dir.path().join("list");
    write_apps(&list, &apps).unwrap();
    let (back, skipped) = craft_ai_agents::load(&list).unwrap().unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(back, apps);
    let v = read(&list.join(APPS_FILE));
    assert_eq!(v["version"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_apps_use_the_bundled_cli_in_the_detected_installation() {
    use artcraft_launcher_core::{InstallSource, Installed};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let flatpak = dir.path().join("flatpak");
    std::fs::write(
        &flatpak,
        r#"#!/bin/sh
if [ "$*" = 'info --installation=extra --show-location ai.storyteller.photocraft' ]; then
    printf '%s\n' "${0%/*}/deployed app"
else
    exit 1
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&flatpak, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bin = dir.path().join("deployed app/files/bin");
    std::fs::create_dir_all(&bin).unwrap();

    let app = app("photocraft");
    let installed = Installed {
        version: None,
        source: InstallSource::Flatpak,
        location: "ai.storyteller.photocraft".into(),
        package: Some("ai.storyteller.photocraft".into()),
        externally_managed: false,
        origin: None,
        installation: Some("extra".into()),
    };
    let probe = |cmd| crate::process::run_command(cmd, "flatpak", std::time::Duration::from_secs(3));
    assert!(flatpak_entry(app, &installed, flatpak.clone(), Vec::new(), None, probe).is_none(), "a GUI-only package is left out");

    std::fs::write(bin.join("photocraft-cli"), []).unwrap();
    let entry = flatpak_entry(app, &installed, flatpak.clone(), Vec::new(), None, probe).unwrap();
    let list = dir.path().join("list");
    write_apps(&list, &[entry]).unwrap();
    let (apps, skipped) = craft_ai_agents::load(&list).unwrap().unwrap();
    assert!(skipped.is_empty());
    let entry = &apps[0];
    assert_eq!(entry.id, "photocraft");
    assert_eq!(entry.command, flatpak);
    assert_eq!(entry.args, ["run", "--installation=extra", "--command=photocraft-cli", "ai.storyteller.photocraft", "mcp"]);

    let fail = |_| Err("flatpak timed out".into());
    let current_args = vec!["--env=CRAFT_FLAGS=AI-MCP,AI-MODELS".into()];
    let retried = flatpak_entry(app, &installed, flatpak.clone(), current_args.clone(), Some(entry), fail).unwrap();
    assert_eq!(retried.args[..3], entry.args[..3]);
    assert_eq!(retried.args[3..4], current_args);
    assert_eq!(retried.args[4..], entry.args[3..]);

    let other_installation = Installed { installation: Some("user".into()), ..installed.clone() };
    assert!(flatpak_entry(app, &other_installation, flatpak.clone(), Vec::new(), Some(entry), fail).is_none());
    std::fs::remove_file(bin.join("photocraft-cli")).unwrap();
    assert!(flatpak_entry(app, &installed, flatpak, Vec::new(), Some(entry), probe).is_none(), "a successful probe proves the CLI is gone");
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_launches_read_the_live_registry_without_write_access() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("XDG config");
    let dir = config.join("ArtCraft/mcp");
    let args = flatpak_consent_args(&config, &dir, None).unwrap();
    let canonical = dir.canonicalize().unwrap();
    let path = canonical.to_str().unwrap();
    assert_eq!(args, [format!("--filesystem={path}:ro"), format!("--env={DIR_ENV}={path}"), "--env=CRAFT_FLAGS=AI-MCP".into()]);
    assert!(dir.is_dir(), "the directory can be mounted before the switch is turned on");
    assert!(!enabled(&dir), "mounting the directory does not grant consent");
    write_apps(&dir, &[]).unwrap();
    assert!(enabled(&dir));
    remove_apps(&dir).unwrap();
    assert!(!enabled(&dir), "the same mount sees consent removed");
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_agent_args_preserve_ordinary_feature_overrides() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path();
    let dir = config.join("ArtCraft/mcp");
    let models = craft_flags::AI_MODELS.id;
    let mcp = craft_flags::AI_MCP.id;
    let prefix = format!("--env={}=", craft_flags::ENV);
    for (inherited, expected) in [(models.to_owned(), true), (format!("-{models}"), false), (format!("{mcp},-{models}"), false)] {
        let args = flatpak_consent_args(config, &dir, Some(&inherited)).unwrap();
        let value = args.iter().find_map(|arg| arg.strip_prefix(&prefix)).unwrap();
        let flags = craft_flags::Flags::from_parts(None, Some(value));
        assert!(flags.enabled(&craft_flags::AI_MCP));
        assert_eq!(flags.forced(models), Some(expected));
    }
    assert!(!enabled(&dir));
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_does_not_share_an_overridden_registry() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let dir = temp.path().join("other/ArtCraft/mcp");
    assert!(flatpak_consent_args(&config, &dir, None).is_none());
    assert!(flatpak_registry_args(&config, &dir, None).unwrap_err().contains(DIR_ENV));
    assert!(!dir.exists(), "the override is left alone");
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_does_not_follow_symlinks_below_the_config_root() {
    use std::os::unix::fs::symlink;

    for component in ["ArtCraft", "ArtCraft/mcp"] {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        let outside = temp.path().join("outside");
        let link = config.join(component);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside, &link).unwrap();

        let result = flatpak_registry_args(&config, &config.join("ArtCraft/mcp"), None);
        assert_eq!(result, Err(FLATPAK_REGISTRY_SETUP_FAILED), "{component} points outside the registry");
        assert_eq!(std::fs::read_dir(outside).unwrap().count(), 0, "the target is left alone");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_can_share_the_registry_under_a_relocated_config_root() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let target = temp.path().join("settings");
    std::fs::create_dir(&target).unwrap();
    symlink(&target, &config).unwrap();

    let args = flatpak_consent_args(&config, &config.join("ArtCraft/mcp"), None).unwrap();
    let registry = target.join("ArtCraft/mcp").canonicalize().unwrap();
    assert!(args.contains(&format!("--filesystem={}:ro", registry.display())));
}

#[test]
fn claude_desktop_from_the_microsoft_store_is_found_in_its_package() {
    let dir = tempfile::tempdir().unwrap();
    let (config, local) = (dir.path().join("Roaming"), dir.path().join("Local"));
    assert_eq!(claude_desktop_dir(config.clone(), Some(&local)), config.join("Claude"), "nothing installed: the usual place");
    let packaged = local.join("Packages").join("Claude_pzs8sxrjxfjjc").join("LocalCache").join("Roaming").join("Claude");
    std::fs::create_dir_all(&packaged).unwrap();
    std::fs::create_dir_all(local.join("Packages").join("Other_123")).unwrap();
    assert_eq!(claude_desktop_dir(config.clone(), Some(&local)), packaged, "only an older Store package");
    std::fs::create_dir_all(config.join("Claude")).unwrap();
    assert_eq!(claude_desktop_dir(config.clone(), Some(&local)), config.join("Claude"), "the classic install wins over the package");
    assert_eq!(claude_desktop_dir(config.clone(), None), config.join("Claude"));
}

/// Current Windows versions keep their data in `%LOCALAPPDATA%\Claude-Data\<install>` and leave a
/// marker in the package folder they moved out of: the config there is no longer read.
#[test]
fn claude_desktop_data_moved_to_claude_data_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let (config, local) = (dir.path().join("Roaming"), dir.path().join("Local"));
    let packaged = local.join("Packages").join("Claude_pzs8sxrjxfjjc").join("LocalCache").join("Roaming").join("Claude");
    std::fs::create_dir_all(&packaged).unwrap();
    std::fs::write(packaged.join(".user-data-left.claude_pzs8sxrjxfjjc"), "{}").unwrap();
    assert_eq!(claude_desktop_dir(config.clone(), Some(&local)), config.join("Claude"), "a package folder the data left is skipped");
    std::fs::create_dir_all(config.join("Claude")).unwrap();
    let data = local.join("Claude-Data").join("claude_pzs8sxrjxfjjc");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(local.join("Claude-Data").join("README.txt"), "x").unwrap();
    assert_eq!(claude_desktop_dir(config.clone(), Some(&local)), data, "Claude-Data wins, its README is no install");
}

#[test]
fn switching_on_and_off() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!enabled(dir.path()));
    write_apps(dir.path(), &[]).unwrap();
    assert!(enabled(dir.path()));
    remove_apps(dir.path()).unwrap();
    assert!(!enabled(dir.path()));
    remove_apps(dir.path()).unwrap();
}

#[test]
fn a_broken_app_list_does_not_grant_agents_access() {
    let dir = tempfile::tempdir().unwrap();
    write_apps(dir.path(), &[]).unwrap();
    assert!(enabled(dir.path()));
    std::fs::write(dir.path().join(APPS_FILE), b"not json").unwrap();
    assert!(!enabled(dir.path()));
    std::fs::write(dir.path().join(APPS_FILE), br#"{"version":999,"apps":[]}"#).unwrap();
    assert!(!enabled(dir.path()));
}

#[test]
fn register_creates_a_config_and_keeps_other_servers_and_keys() {
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("new").join("mcp.json");
    let gw = dir.path().join(format!("craft-ai-mcp{}", std::env::consts::EXE_SUFFIX));
    register(&fresh, &gw).unwrap();
    assert_eq!(read(&fresh)["mcpServers"][SERVER_KEY]["args"], json!(["--stdio"]));
    assert!(registered(&fresh, &gw));

    let existing = dir.path().join("claude.json");
    std::fs::write(&existing, r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#).unwrap();
    register(&existing, &gw).unwrap();
    let v = read(&existing);
    assert_eq!(v["theme"], "dark");
    assert_eq!(v["mcpServers"]["other"]["command"], "x");
    assert_eq!(v["mcpServers"][SERVER_KEY]["command"], gw.to_string_lossy().as_ref());

    unregister(&existing, &gw).unwrap();
    let v = read(&existing);
    assert!(v["mcpServers"].get(SERVER_KEY).is_none());
    assert_eq!(v["mcpServers"]["other"]["command"], "x");
    assert!(!registered(&existing, &gw));
}

#[test]
fn a_broken_config_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let gw = dir.path().join("craft-ai-mcp");
    for (name, text) in [("bad.json", "{ not json"), ("array.json", "[1,2]"), ("servers.json", r#"{"mcpServers":[1]}"#)] {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        assert!(register(&p, &gw).is_err(), "{name}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "{name} changed");
    }
    let bad = dir.path().join("bad.json");
    assert!(unregister(&bad, &gw).is_err());
    assert!(!registered(&bad, &gw));
}

#[test]
fn an_empty_config_counts_as_fresh_and_a_missing_one_needs_no_unregister() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("empty.json");
    std::fs::write(&p, "  \n").unwrap();
    let gw = gateway_copy(dir.path());
    register(&p, &gw).unwrap();
    assert!(registered(&p, &gw));
    unregister(&dir.path().join("missing.json"), &gw).unwrap();
    assert!(!dir.path().join("missing.json").exists());
}

#[test]
fn unregister_leaves_a_file_without_our_entry_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let gw = gateway_copy(dir.path());
    let p = dir.path().join("c.json");
    let text = "{\"mcpServers\": {\"other\": {}}}";
    std::fs::write(&p, text).unwrap();
    unregister(&p, &gw).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
}

/// A person's own `ArtCraft` entry (another command, other arguments, its own environment) is
/// never replaced by Add, and neither Remove nor turning agents off deletes it.
#[test]
fn an_artcraft_entry_the_launcher_did_not_write_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let gw = dir.path().join(format!("craft-ai-mcp{}", std::env::consts::EXE_SUFFIX));
    let theirs = [
        json!({"command": "node", "args": ["my-artcraft.js"]}),
        json!({"url": "http://localhost:9000/mcp"}),
        json!({"command": gw.to_string_lossy(), "args": ["--stdio", "--verbose"]}),
        json!({"command": gw.to_string_lossy(), "args": ["--stdio"], "env": {"TOKEN": "x"}}),
        json!({"command": dir.path().join("elsewhere").join(gw.file_name().unwrap()), "args": ["--stdio"]}),
        json!({"command": gw.to_string_lossy(), "args": ["--stdio"], "cwd": "/custom"}),
        json!({"command": gw.to_string_lossy(), "args": ["--stdio"], "disabled": true}),
        json!({"command": gw.to_string_lossy(), "args": ["--stdio"], "timeout": 42}),
        json!("not an object"),
    ];
    for (i, entry) in theirs.iter().enumerate() {
        let p = dir.path().join(format!("c{i}.json"));
        let text = serde_json::to_string_pretty(&json!({"mcpServers": {SERVER_KEY: entry}})).unwrap();
        std::fs::write(&p, &text).unwrap();
        assert!(!registered(&p, &gw), "{entry}");
        assert!(register(&p, &gw).is_err(), "{entry}");
        unregister(&p, &gw).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "{entry} changed");
    }

    // The exact stable gateway entry, with an empty environment a client may add, is ours.
    let p = dir.path().join("ours.json");
    std::fs::write(&p, json!({"mcpServers": {SERVER_KEY: {"command": gw.to_string_lossy(), "args": ["--stdio"], "env": {}}}}).to_string()).unwrap();
    assert!(registered(&p, &gw));
    register(&p, &gw).unwrap();
    assert_eq!(read(&p)["mcpServers"][SERVER_KEY]["command"], gw.to_string_lossy().as_ref());
    unregister(&p, &gw).unwrap();
    assert!(read(&p)["mcpServers"].get(SERVER_KEY).is_none());
}

#[test]
fn a_folder_in_place_of_the_config_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("mcp.json");
    std::fs::create_dir(&p).unwrap();
    assert!(register(&p, &dir.path().join("gw")).is_err());
}

#[test]
fn every_client_has_a_name_and_paths() {
    for c in CLIENTS {
        assert!(!client_name(c).is_empty());
        if let Some((config, folder)) = client_paths(c) {
            assert!(config.is_absolute() && folder.is_absolute());
        }
    }
}

#[test]
fn the_gateway_is_copied_once_and_refreshed_when_it_changes() {
    let src_dir = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("craft-ai-mcp");
    std::fs::write(&src, b"v1").unwrap();
    let copy = install_gateway(&src, dir.path()).unwrap();
    assert_eq!(copy, gateway_copy(dir.path()));
    assert!(copy.starts_with(dir.path()), "clients get a path in the launcher's folder, not the shipped one");
    assert_eq!(std::fs::read(&copy).unwrap(), b"v1");
    // Unchanged: kept as is.
    let before = std::fs::metadata(&copy).unwrap().modified().unwrap();
    install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::metadata(&copy).unwrap().modified().unwrap(), before);
    // An update of another size replaces it.
    std::fs::write(&src, b"version 2").unwrap();
    install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"version 2");
    // No source: an error, not a panic.
    assert!(install_gateway(&src_dir.path().join("missing"), dir.path()).is_err());
}

#[cfg(unix)]
#[test]
fn the_gateway_copy_is_executable() {
    use std::os::unix::fs::PermissionsExt;
    let src_dir = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("craft-ai-mcp");
    std::fs::write(&src, b"#!/bin/sh\n").unwrap();
    let copy = install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o111, 0o111);
    // A copy with the right bytes that lost its execute bit gets it back instead of being reused
    // as it is: clients couldn't start it.
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();
    let again = install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::metadata(again).unwrap().permissions().mode() & 0o111, 0o111);
}

#[test]
fn a_gateway_of_the_same_size_but_other_bytes_replaces_the_copy() {
    let src_dir = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("craft-ai-mcp");
    std::fs::write(&src, b"aaaa").unwrap();
    let copy = install_gateway(&src, dir.path()).unwrap();
    // A new build of the same size whose timestamp is older than the copy.
    std::fs::write(&src, b"bbbb").unwrap();
    let old = std::fs::File::options().write(true).open(&src).unwrap();
    old.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
    drop(old);
    install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"bbbb");
}

thread_local! {
    /// Stands in for the `AI-MCP` flag in [`flag_on`] on this test's thread.
    pub(crate) static FLAG: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Makes [`refresh`] fail on this test's thread.
    pub(crate) static REFRESH_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Makes replacing the gateway copy fail on this test's thread, as a client running it does
    /// on Windows.
    pub(crate) static GATEWAY_BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The app list entry for VectorCraft, with its CLI in the temporary folder.
fn vectorcraft() -> AppEntry {
    AppEntry { id: "vectorcraft".into(), name: "VectorCraft".into(), command: std::env::temp_dir().join("vectorcraft-cli"), args: vec!["mcp".into()] }
}

/// A gateway copy a client keeps busy is still used when turning agents on, but a refresh fails,
/// so the caller tries again and replaces it once the client lets it go.
#[test]
fn a_refresh_that_cannot_replace_a_busy_gateway_copy_fails() {
    let src_dir = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("craft-ai-mcp");
    std::fs::write(&src, b"v1").unwrap();
    let copy = install_gateway(&src, dir.path()).unwrap();
    std::fs::write(&src, b"version 2").unwrap();
    GATEWAY_BUSY.set(true);
    assert_eq!(install_gateway(&src, dir.path()).unwrap(), copy);
    let result = refresh_gateway(&src, dir.path());
    GATEWAY_BUSY.set(false);
    assert!(result.is_err(), "{result:?}");
    assert_eq!(std::fs::read(&copy).unwrap(), b"v1");
    refresh_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"version 2");
}

#[test]
fn with_the_flag_off_no_client_configuration_is_read() {
    FLAG.set(Some(false));
    let agents = state(&[vectorcraft()]);
    FLAG.set(None);
    assert!(!agents.flag_on && !agents.enabled);
    // Each client's row comes from reading its configuration, so no row means no read.
    assert!(agents.clients.is_empty(), "{:?}", agents.clients);
    assert!(agents.gateway.is_none());
}

#[test]
fn the_state_writes_nothing_and_a_refresh_writes_the_app_list() {
    let dir = tempfile::tempdir().unwrap();
    write_apps(dir.path(), &[]).unwrap();
    let list = dir.path().join(APPS_FILE);
    let before = std::fs::read(&list).unwrap();
    let apps = [vectorcraft()];

    let agents = state_in(Some(dir.path()), &apps);
    assert!(agents.enabled);
    assert_eq!(std::fs::read(&list).unwrap(), before, "the state rewrote the app list");

    FLAG.set(Some(false));
    refresh(&apps).unwrap();
    FLAG.set(None);
    assert_eq!(std::fs::read(&list).unwrap(), before, "a refresh with the flag off wrote the app list");

    refresh_in(Some(dir.path()), &apps).unwrap();
    let (written, _) = craft_ai_agents::load(dir.path()).unwrap().unwrap();
    assert_eq!(written, apps);
}

#[test]
fn a_refresh_while_agents_are_off_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    refresh_in(Some(dir.path()), &[vectorcraft()]).unwrap();
    assert!(!enabled(dir.path()));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// A refresh that can't write the app list says so, so the caller tries again later.
/// A folder in place of the temporary file stops the write for every user, root included.
#[test]
fn a_refresh_that_cannot_write_the_app_list_fails() {
    let dir = tempfile::tempdir().unwrap();
    write_apps(dir.path(), &[]).unwrap();
    std::fs::create_dir(dir.path().join(format!("{}.{}.tmp", craft_ai_agents::APPS_FILE, std::process::id()))).unwrap();
    let result = refresh_in(Some(dir.path()), &[vectorcraft()]);
    assert!(result.is_err(), "{result:?}");
}

/// A refresh that can't read the app list says so, so the caller tries again later instead of
/// treating agents as off until the installed apps change. A file in place of the folder makes
/// reading the list fail with an I/O error other than "not found" for every user, root included.
#[cfg(unix)]
#[test]
fn a_refresh_that_cannot_read_the_app_list_fails() {
    let dir = tempfile::tempdir().unwrap();
    let not_a_folder = dir.path().join("agents");
    std::fs::write(&not_a_folder, b"").unwrap();
    let result = refresh_in(Some(&not_a_folder), &[vectorcraft()]);
    assert!(result.is_err(), "{result:?}");
}

/// A broken app list counts as off: a refresh leaves it alone and succeeds, so it is not retried
/// on every pass.
#[test]
fn a_refresh_with_a_broken_app_list_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join(craft_ai_agents::APPS_FILE);
    std::fs::write(&list, b"not json").unwrap();
    refresh_in(Some(dir.path()), &[vectorcraft()]).unwrap();
    assert_eq!(std::fs::read(&list).unwrap(), b"not json");
}
