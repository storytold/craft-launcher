use serde_json::{Value, json};

use artcraft_launcher_core::InstallSource;

use super::*;

fn app(id: &str) -> &'static CraftApp {
    artcraft_launcher_core::SUITE.iter().find(|app| app.id == id).unwrap()
}

fn read(p: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

fn detected_copy(location: &Path, source: InstallSource) -> artcraft_launcher_core::Installed {
    artcraft_launcher_core::Installed {
        version: None,
        source,
        location: location.to_str().unwrap().into(),
        package: None,
        externally_managed: false,
        origin: None,
        installation: None,
    }
}

/// Gives the file at `path` execute permission for the user running the test, where the system
/// has one. Nobody else needs to run a test fixture.
fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[test]
fn the_app_list_has_every_app_with_a_cli_started_as_plain_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let cli = |name: &str| dir.path().join(name);
    std::fs::write(cli("photocraft-cli.exe"), []).unwrap();
    std::fs::write(cli("vectorcraft-cli.exe"), []).unwrap();
    let apps: Vec<_> = ["photocraft", "vectorcraft", "wordcraft"]
        .into_iter()
        .filter_map(|id| native_entry(app(id), &detected_copy(&cli(id), InstallSource::Msi)))
        .collect();
    assert_eq!(apps.len(), 2, "apps without a CLI are left out");
    assert_eq!((apps[0].id.as_str(), apps[0].name.as_str()), ("photocraft", "PhotoCraft"));
    assert_eq!(apps[0].command, cli("photocraft-cli.exe"));
    // The same command for every app; the list adds the workspace folder (`agents_workspace`).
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
    let services: Vec<_> =
        ["photocraft", "vectorcraft"].into_iter().filter_map(|id| native_entry(app(id), &detected_copy(&cli(id), InstallSource::Msi))).collect();
    let list = dir.path().join("list");
    let workspace = Workspace { folder: Some(dir.path().join("work")), per_app: true };
    let only_vectorcraft = crate::agents_access::Access::new(false, vec!["vectorcraft".into()]);
    write_allowed(&list, &only_vectorcraft, &workspace, &services).unwrap();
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
    write_allowed(&stale, &only_vectorcraft, &workspace, &services[1..]).unwrap();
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
fn streaming_gateway_comparison_handles_multi_chunk_and_short_reads() {
    struct Chunked<'a> {
        bytes: &'a [u8],
        step: usize,
    }
    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.bytes.len().min(buf.len()).min(self.step);
            buf[..n].copy_from_slice(&self.bytes[..n]);
            self.bytes = &self.bytes[n..];
            Ok(n)
        }
    }

    let data: Vec<u8> = (0..(COMPARE_BUF_SIZE * 2 + 137)).map(|i| (i % 251) as u8).collect();
    let mut tail_diff = data.clone();
    *tail_diff.last_mut().unwrap() ^= 0xff;
    let mut head_diff = data.clone();
    head_diff[0] ^= 0xff;

    assert!(readers_equal(Chunked { bytes: &[], step: 7 }, Chunked { bytes: &[], step: 19 }).unwrap());
    assert!(readers_equal(Chunked { bytes: &data, step: 7 }, Chunked { bytes: &data, step: 19 }).unwrap());
    assert!(!readers_equal(Chunked { bytes: &data, step: 7 }, Chunked { bytes: &tail_diff, step: 19 }).unwrap());
    assert!(!readers_equal(Chunked { bytes: &data, step: 7 }, Chunked { bytes: &head_diff, step: 19 }).unwrap());
    assert!(!readers_equal(Chunked { bytes: &data, step: 7 }, Chunked { bytes: &data[..data.len() - 1], step: 19 }).unwrap());
    assert!(!readers_equal(Chunked { bytes: &data[..data.len() - 1], step: 7 }, Chunked { bytes: &data, step: 19 }).unwrap());

    let src_dir = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("craft-ai-mcp");
    std::fs::write(&src, &data).unwrap();
    let copy = install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), data);
    // Change only the last byte past two 64 KiB chunks: detected and refreshed.
    std::fs::write(&src, &tail_diff).unwrap();
    install_gateway(&src, dir.path()).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), tail_diff);
}

#[test]
fn ai_agents_are_off_by_default_and_respect_the_flag() {
    let default_flags = craft_flags::Flags::from_parts(None, None);
    assert!(!flag_on_in(&default_flags), "AI agents stay hidden without flags.toml");

    let file_on = craft_flags::Flags::from_parts(Some("[flags]\nAI-MCP = true\n"), None);
    assert!(flag_on_in(&file_on), "AI-MCP = true shows AI agents");

    let env_off = craft_flags::Flags::from_parts(Some("[flags]\nAI-MCP = true\n"), Some("-AI-MCP"));
    assert!(!flag_on_in(&env_off), "CRAFT_FLAGS=-AI-MCP overrides the file");

    let env_re_enables = craft_flags::Flags::from_parts(Some("[flags]\nAI-MCP = false\n"), Some("AI-MCP"));
    assert!(flag_on_in(&env_re_enables), "CRAFT_FLAGS=AI-MCP overrides file opt-out");
}

#[test]
fn a_macos_bundle_contributes_its_bundled_cli_to_the_app_list() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("PhotoCraft.app");
    let bin = bundle.join("Contents").join("MacOS");
    std::fs::create_dir_all(&bin).unwrap();
    let cli = bin.join("photocraft-cli");
    std::fs::write(&cli, []).unwrap();
    make_executable(&cli);

    let entries = installed_apps(|app| (app.id == "photocraft").then(|| detected_copy(&bundle, InstallSource::MacApp)));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].command, cli);
}

#[cfg(unix)]
#[test]
fn a_bundled_cli_that_cannot_run_is_passed_over() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("PhotoCraft.app");
    let bin = bundle.join("Contents").join("MacOS");
    std::fs::create_dir_all(&bin).unwrap();
    let app = CraftApp { former_ids: &["oldcraft"], ..*app("photocraft") };
    let copy = detected_copy(&bundle, InstallSource::MacApp);
    let (current, former) = (bin.join("photocraft-cli"), bin.join("oldcraft-cli"));
    std::fs::write(&current, []).unwrap();
    assert_eq!(cli_path_for(&copy, &app), None, "the only CLI can't run");
    std::fs::write(&former, []).unwrap();
    make_executable(&former);
    assert_eq!(cli_path_for(&copy, &app), Some(former.clone()), "it doesn't hide one that can");
    // others may run it, its owner (this user) may not, unless it is root with the right to
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o611)).unwrap();
    let may_run = rustix::fs::access(&current, rustix::fs::Access::EXEC_OK).is_ok();
    let expected = if may_run { &current } else { &former };
    assert_eq!(cli_path_for(&copy, &app).as_ref(), Some(expected), "nor does one only another user can run");
    make_executable(&current);
    assert_eq!(cli_path_for(&copy, &app), Some(current), "the current name comes first");
}

#[test]
fn a_cli_beside_a_macos_bundle_is_not_its_cli() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("PhotoCraft.app");
    std::fs::create_dir_all(bundle.join("Contents").join("MacOS")).unwrap();
    std::fs::write(dir.path().join("photocraft-cli"), []).unwrap();

    let entries = installed_apps(|app| (app.id == "photocraft").then(|| detected_copy(&bundle, InstallSource::MacApp)));
    assert!(entries.is_empty(), "the CLI must belong to the detected app bundle: {entries:?}");
}

#[test]
fn a_non_bundle_install_still_uses_its_sibling_cli() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("photocraft.exe");
    let cli = dir.path().join("photocraft-cli.exe");
    std::fs::write(&exe, []).unwrap();
    std::fs::write(&cli, []).unwrap();

    let entries = installed_apps(|app| (app.id == "photocraft").then(|| detected_copy(&exe, InstallSource::Msi)));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].command, cli);
}

#[cfg(target_os = "linux")]
#[test]
fn a_cli_beside_an_unrecorded_appimage_in_a_chosen_folder_is_not_offered() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("photocraft-cli"), b"").unwrap();
    let appimage = dir.path().join("photocraft.appimage");
    assert!(native_entry(app("photocraft"), &detected_copy(&appimage, InstallSource::AppImage)).is_none());
    assert!(native_entry(app("photocraft"), &detected_copy(&appimage, InstallSource::Launcher)).is_some());
}
