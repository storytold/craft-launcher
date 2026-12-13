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

/// The list agents read leaves out an app that is not allowed, but discovery must still find
/// what was written for it: a Flatpak app's last known CLI is read back from there.
#[test]
fn an_app_left_out_of_the_list_is_still_remembered_as_found() {
    let dir = tempfile::tempdir().unwrap();
    let cli = |name: &str| dir.path().join(name);
    std::fs::write(cli("photocraft-cli.exe"), []).unwrap();
    std::fs::write(cli("vectorcraft-cli.exe"), []).unwrap();
    let services: Vec<_> = ["photocraft", "vectorcraft"].into_iter().filter_map(|id| native_entry(app(id), cli(id).to_str().unwrap())).collect();
    let list = dir.path().join("list");
    let only_vectorcraft = crate::agents_access::Access::new(false, vec!["vectorcraft".into()]);
    write_allowed(&list, &only_vectorcraft, &services).unwrap();
    let (listed, _) = craft_ai_agents::load(&list).unwrap().unwrap();
    assert!(listed.iter().all(|entry| entry.id != "photocraft"), "an app left out is not in the list agents read: {listed:?}");
    let ids = |apps: Vec<AppEntry>| apps.into_iter().map(|entry| entry.id).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids(found_before(&list)), ids(services.clone()), "every app found is remembered");
    // A folder written before the launcher kept this: the list is all there is.
    let older = dir.path().join("older");
    write_apps(&older, &services).unwrap();
    assert_eq!(ids(found_before(&older)), ids(services.clone()));
    // The found apps could not be written while the list was: what the list names is still known.
    let stale = dir.path().join("stale");
    write_allowed(&stale, &only_vectorcraft, &services[1..]).unwrap();
    write_apps(&stale, &services).unwrap();
    assert_eq!(ids(found_before(&stale)), ids(services));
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
    assert!(flatpak_entry(app, &installed, flatpak.clone(), Vec::new(), &[], probe).is_none(), "a GUI-only package is left out");

    std::fs::write(bin.join("photocraft-cli"), []).unwrap();
    let entry = flatpak_entry(app, &installed, flatpak.clone(), Vec::new(), &[], probe).unwrap();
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
    let retried = flatpak_entry(app, &installed, flatpak.clone(), current_args.clone(), &[entry], fail).unwrap();
    assert_eq!(retried.args[..3], entry.args[..3]);
    assert_eq!(retried.args[3..4], current_args);
    assert_eq!(retried.args[4..], entry.args[3..]);

    let other_installation = Installed { installation: Some("user".into()), ..installed.clone() };
    assert!(flatpak_entry(app, &other_installation, flatpak.clone(), Vec::new(), &[entry], fail).is_none());
    // Two remembered entries for the app, the first from another installation: the one that
    // matches today's installation is used, wherever it stands.
    let mut elsewhere = entry.clone();
    elsewhere.args[1] = "--installation=elsewhere".into();
    let matched = flatpak_entry(app, &installed, flatpak.clone(), Vec::new(), &[&elsewhere, entry], fail).unwrap();
    assert_eq!(matched.args, entry.args);
    std::fs::remove_file(bin.join("photocraft-cli")).unwrap();
    assert!(flatpak_entry(app, &installed, flatpak, Vec::new(), &[entry], probe).is_none(), "a successful probe proves the CLI is gone");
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

#[test]
fn ai_agents_are_on_by_default_and_respect_explicit_opt_out() {
    let default_flags = craft_flags::Flags::from_parts(None, None);
    assert!(flag_on_in(&default_flags), "AI agents stay visible on Stable without flags.toml (#1654)");

    let file_off = craft_flags::Flags::from_parts(Some("[flags]\nAI-MCP = false\n"), None);
    assert!(!flag_on_in(&file_off), "explicit AI-MCP = false hides AI agents");

    let env_off = craft_flags::Flags::from_parts(None, Some("-AI-MCP"));
    assert!(!flag_on_in(&env_off), "CRAFT_FLAGS=-AI-MCP hides AI agents");

    let env_re_enables = craft_flags::Flags::from_parts(Some("[flags]\nAI-MCP = false\n"), Some("AI-MCP"));
    assert!(flag_on_in(&env_re_enables), "CRAFT_FLAGS=AI-MCP overrides file opt-out");
}

#[cfg(target_os = "linux")]
#[test]
fn launcher_managed_appimages_use_the_embedded_cli() {
    let dir = tempfile::tempdir().unwrap();
    let installed_image = Installed {
        version: artcraft_launcher_core::version::parse("0.21.0"),
        source: InstallSource::Launcher,
        location: dir.path().join("soundcraft-0.21.0-linux-x86_64.AppImage").display().to_string(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    };
    assert!(is_appimage_install(&installed_image));

    let installed_binary = Installed { location: dir.path().join("soundcraft").display().to_string(), ..installed_image.clone() };
    assert!(!is_appimage_install(&installed_binary));

    let external_image = Installed { source: InstallSource::AppImage, ..installed_binary };
    assert!(is_appimage_install(&external_image));
}

#[cfg(target_os = "linux")]
#[test]
fn an_appimage_contributes_the_cli_we_extract_from_its_image() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("photocraft-0.1.0-linux-x86_64.AppImage");
    std::fs::write(&image, b"image").unwrap();
    let installed = Installed {
        version: artcraft_launcher_core::version::parse("0.1.0"),
        source: InstallSource::Launcher,
        location: image.display().to_string(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    };
    let extract = |app: &CraftApp, found_image: &Path, slot: &Path| {
        assert_eq!(app.id, "photocraft");
        assert_eq!(found_image, image);
        Some(slot.join("photocraft-cli"))
    };
    let cache = dir.path().join("cache");
    let entry = appimage_entry(app("photocraft"), &installed, &cache, extract).unwrap();
    assert_eq!(entry.id, "photocraft");
    assert_eq!(entry.name, "PhotoCraft");
    assert!(entry.command.is_absolute(), "the gateway must get a host path it can spawn: {entry:?}");
    assert!(entry.command.ends_with("photocraft-cli"));
    assert_eq!(entry.args, ["mcp"]);

    let external = Installed { source: InstallSource::AppImage, ..installed.clone() };
    assert!(appimage_entry(app("photocraft"), &external, &cache, |_, _, _| panic!("external image must not be executed")).is_none());

    let upgraded = Installed { version: artcraft_launcher_core::version::parse("0.2.0"), ..installed };
    let next = appimage_entry(app("photocraft"), &upgraded, &cache, |_, _, slot| Some(slot.join("photocraft-cli"))).unwrap();
    assert_eq!(next.command, entry.command, "an app update should replace its cached CLI in place");
}

#[cfg(target_os = "linux")]
#[test]
fn the_appimage_cli_is_unpacked_once_and_replaced_when_the_image_changes() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("photocraft.AppImage");
    let runs = dir.path().join("runs");
    let script = format!(
        "#!/bin/sh\nprintf x >> '{}'\n[ \"$1\" = --appimage-extract ] || exit 1\n[ \"$2\" = usr/bin/photocraft-cli ] || exit 1\nmkdir -p squashfs-root/usr/bin\nprintf '#!/bin/sh\\n' > squashfs-root/usr/bin/photocraft-cli\nchmod +x squashfs-root/usr/bin/photocraft-cli\n",
        runs.display()
    );
    std::fs::write(&image, &script).unwrap();
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).unwrap();
    let slot = dir.path().join("slot");

    let cli = extract_appimage_cli(app("photocraft"), &image, &slot).unwrap();
    assert!(cli.ends_with("photocraft-cli"));
    assert_eq!(std::fs::metadata(&cli).unwrap().permissions().mode() & 0o111, 0o111, "the gateway must be able to run it");
    assert_eq!(std::fs::read(&runs).unwrap(), b"x");
    // The image is unchanged: no second unpack, even though the registry is refreshed again.
    assert_eq!(extract_appimage_cli(app("photocraft"), &image, &slot).unwrap(), cli);
    assert_eq!(std::fs::read(&runs).unwrap(), b"x");

    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    let file = std::fs::File::options().write(true).open(&image).unwrap();
    file.set_modified(later).unwrap();
    drop(file);
    assert_eq!(extract_appimage_cli(app("photocraft"), &image, &slot).unwrap(), cli);
    assert_eq!(std::fs::read(&runs).unwrap(), b"xx", "a new image must replace the cached CLI");
}

/// While agents are off, a refresh never runs the image: it lists a CLI already unpacked from the
/// same image, else the path one will be unpacked to, so the app stays in App access.
#[cfg(target_os = "linux")]
#[test]
fn without_extraction_the_app_is_listed_without_running_its_image() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("photocraft.AppImage");
    let runs = dir.path().join("runs");
    let script = format!(
        "#!/bin/sh\nprintf x >> '{}'\nmkdir -p squashfs-root/usr/bin\nprintf '#!/bin/sh\\n' > squashfs-root/usr/bin/photocraft-cli\nchmod +x squashfs-root/usr/bin/photocraft-cli\n",
        runs.display()
    );
    std::fs::write(&image, &script).unwrap();
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).unwrap();
    let slot = dir.path().join("slot");

    assert!(cached_appimage_cli(app("photocraft"), &image, &slot).is_none(), "nothing has been unpacked yet");
    let listed = listed_appimage_cli(app("photocraft"), &image, &slot).unwrap();
    assert!(listed.starts_with(&slot) && !listed.exists(), "an app not yet unpacked is still listed: {listed:?}");
    assert!(!runs.exists(), "listing the app must not run the image");

    let cli = extract_appimage_cli(app("photocraft"), &image, &slot).unwrap();
    assert_eq!(cached_appimage_cli(app("photocraft"), &image, &slot), Some(cli.clone()));
    assert_eq!(listed_appimage_cli(app("photocraft"), &image, &slot), Some(cli));

    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    let file = std::fs::File::options().write(true).open(&image).unwrap();
    file.set_modified(later).unwrap();
    drop(file);
    assert!(cached_appimage_cli(app("photocraft"), &image, &slot).is_none(), "a CLI from an older image is not reused");
    assert_eq!(std::fs::read(&runs).unwrap(), b"x", "only the explicit extraction ran the image");
}
