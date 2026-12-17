//! The arguments the launcher is started with.
//!
//! It reads `--version`/`-V`, `--help`/`-h`, `--hidden` and the `agents` commands (`cli.rs`), and
//! ignores everything else, because a desktop start-up brings along what it brings along:
//! `-psn_0_…` from Finder when a bundle is opened, a file dropped on the icon, an old login
//! entry's leftovers. An argument the launcher cannot read is ignored in the same way, rather
//! than ending the start-up before the window.
//!
//! None of those open a window, so a test can ask for them from here. The packaging scripts use
//! `--version` as their smoke test (`packaging/linux/package.sh` runs it on the staged binary,
//! under an emulator for a foreign architecture).

use std::process::Command;

fn launcher() -> Command {
    Command::new(env!("CARGO_BIN_EXE_artcraft-launcher"))
}

const VERSION_LINE: &str = concat!("artcraft-launcher ", env!("CARGO_PKG_VERSION"), "\n");

#[test]
fn the_version_is_printed_with_arguments_the_desktop_adds() {
    for extra in [vec![], vec!["-psn_0_1234567"], vec!["/tmp/a file.png"]] {
        for flag in ["--version", "-V"] {
            let mut args = extra.clone();
            args.push(flag);
            let out = launcher().args(&args).output().unwrap_or_else(|e| panic!("{args:?}: {e}"));
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(0), "{args:?}: {err}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), VERSION_LINE, "{args:?}");
        }
    }
}

/// `std::env::args` panics on an argument that is not UTF-8, which a Latin-1 file name on Linux
/// or macOS is, and the panic came before the flags were looked at: every start-up with such an
/// argument ended in `internal error: panicked at library/std/src/env.rs` and exit 101, the
/// launcher's own panic report (photocraft#1108 is the same bug in that CLI).
#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_ignored_like_any_other() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let out = launcher().arg(OsStr::from_bytes(b"/tmp/caf\xe9.png")).arg("--version").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "an ignored argument, not a panic (101): {err}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), VERSION_LINE);
    assert!(!err.contains("panicked"), "{err}");
}

/// `--help` used to be one more ignored argument: the window opened and the shell that asked
/// waited on it for good.
#[test]
fn help_is_printed_instead_of_opening_the_window() {
    for args in [vec!["--help"], vec!["-psn_0_1234567", "-h"], vec!["agents", "--help"]] {
        let out = launcher().args(&args).output().unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("agents on") && text.contains("--version"), "{args:?}: {text}");
    }
}

#[test]
fn an_agents_command_the_launcher_does_not_have_is_a_usage_error() {
    let out = launcher().args(["agents", "enable"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains("--help"));
}

/// The `agents` commands against a home folder of their own. Unix only: Windows finds the home
/// and configuration folders through the shell, not the environment.
#[cfg(unix)]
mod agents {
    use std::path::Path;

    use serde_json::Value;

    /// A home with Claude Code in it (and no other client), whose configuration already holds
    /// someone's own server.
    struct Home {
        dir: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join(".claude")).unwrap();
            std::fs::write(dir.path().join(".claude.json"), r#"{"theme": "dark", "mcpServers": {"mine": {"command": "mine"}}}"#).unwrap();
            std::fs::write(dir.path().join("craft-ai-mcp"), b"gateway").unwrap();
            Self { dir }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn mcp(&self) -> std::path::PathBuf {
            self.path().join("mcp")
        }

        fn run_with_gateway<S: AsRef<std::ffi::OsStr> + std::fmt::Debug>(&self, gateway: &str, args: &[S]) -> (Option<i32>, String, String) {
            let out = super::launcher()
                .args(args)
                .env("HOME", self.path())
                .env("CRAFT_MCP_DIR", self.mcp())
                .env("ARTCRAFT_LAUNCHER_GATEWAY_PATH", self.path().join(gateway))
                .env_remove("CRAFT_FLAGS")
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("XDG_DATA_HOME")
                .env_remove("XDG_CACHE_HOME")
                .output()
                .unwrap_or_else(|e| panic!("{args:?}: {e}"));
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
        }

        fn run<S: AsRef<std::ffi::OsStr> + std::fmt::Debug>(&self, args: &[S]) -> (Option<i32>, String, String) {
            self.run_with_gateway("craft-ai-mcp", args)
        }

        fn status(&self) -> Value {
            let (code, out, err) = self.run(&["agents", "status", "--json"]);
            assert_eq!(code, Some(0), "{err}");
            serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
        }

        fn claude_servers(&self) -> Value {
            let config: Value = serde_json::from_slice(&std::fs::read(self.path().join(".claude.json")).unwrap()).unwrap();
            assert_eq!(config["theme"], "dark", "the rest of the client's configuration is kept");
            config["mcpServers"].clone()
        }
    }

    fn client<'a>(status: &'a Value, id: &str) -> &'a Value {
        status["clients"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("no client {id} in {status}"))
    }

    /// What Settings > AI agents does with its switch and a client's Add and Remove, from a shell:
    /// each step is on disk and in the status the next command reads, and someone's own server
    /// in the client's configuration is still there at the end.
    #[test]
    fn the_switch_and_a_client_are_set_and_read_back_without_a_window() {
        let home = Home::new();
        assert_eq!(home.status()["enabled"], false);

        let (code, _, err) = home.run(&["agents", "add", "claude-code"]);
        assert_eq!(code, Some(1), "adding a client needs agents on: {err}");
        assert!(home.claude_servers().get("ArtCraft").is_none());

        let (code, _, err) = home.run(&["agents", "on"]);
        assert_eq!(code, Some(0), "{err}");
        let (code, out, err) = home.run(&["agents", "add", "claude-code", "--json"]);
        assert_eq!(code, Some(0), "{err}");
        let after_add: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(after_add, home.status(), "a command prints the status it leaves");
        assert_eq!(after_add["enabled"], true);
        assert_eq!(client(&after_add, "claude-code")["added"], true);
        let gateway = after_add["gateway"].as_str().unwrap();
        assert!(Path::new(gateway).starts_with(home.mcp()) && Path::new(gateway).is_file(), "{gateway}");
        assert_eq!(home.claude_servers()["ArtCraft"]["command"], gateway);

        let (code, _, err) = home.run(&["agents", "off"]);
        assert_eq!(code, Some(0), "{err}");
        let off = home.status();
        assert_eq!(off["enabled"], false);
        assert_eq!(off["reachable"], 0);
        assert_eq!(client(&off, "claude-code")["added"], false);
        let servers = home.claude_servers();
        assert!(servers.get("ArtCraft").is_none() && servers["mine"]["command"] == "mine", "{servers}");
    }

    /// The status names every app, so a reader learns which ones agents cannot use: an app
    /// counts as having an agent command only when a copy of it is installed.
    #[test]
    fn the_status_lists_every_app_and_only_an_installed_one_has_an_agent_command() {
        let status = Home::new().status();
        let apps = status["apps"].as_array().unwrap();
        for app in artcraft_launcher_core::SUITE.iter() {
            assert!(apps.iter().any(|listed| listed["id"] == app.id), "{} is missing", app.id);
        }
        for app in apps {
            assert!(app["installed"] == true || app["agent_command"] == false, "{app}");
        }
    }

    /// A step that did not happen is not reported as done, and leaves nothing half-written.
    #[test]
    fn a_step_that_cannot_be_done_fails_and_writes_nothing() {
        let home = Home::new();
        let (code, _, err) = home.run_with_gateway("no-such-gateway", &["agents", "on"]);
        assert_eq!(code, Some(1), "{err}");
        assert!(err.contains("craft-ai-mcp"), "{err}");
        assert_eq!(home.status()["enabled"], false);

        assert_eq!(home.run(&["agents", "on"]).0, Some(0));
        let (code, _, err) = home.run(&["agents", "add", "cursor"]);
        assert_eq!(code, Some(1), "Cursor is not installed in this home: {err}");
        assert!(!home.path().join(".cursor").exists());
    }

    /// An argument that is not UTF-8 keeps its place (CodeRabbit on #1905): the `agents` words
    /// are read by position, and dropping it turned `agents on <it>` into `agents on`.
    #[test]
    fn an_argument_that_is_not_utf8_is_not_dropped_from_an_agents_command() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let home = Home::new();
        let (code, _, err) = home.run(&[OsStr::new("agents"), OsStr::new("on"), OsStr::from_bytes(b"caf\xe9")]);
        assert_eq!(code, Some(2), "an unknown command, not `agents on`: {err}");
        assert_eq!(home.status()["enabled"], false);
    }
}
