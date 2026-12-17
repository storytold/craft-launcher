//! What the launcher does from a shell, without opening its window: `--help`, and `agents`, the
//! Settings > AI agents switches for someone (or an agent) with no desktop to click in.
//!
//! A command is the first argument only. The desktop hands the launcher arguments of its own
//! (`-psn_0_…` from Finder, a dropped file, an old login entry's leftovers) and those must keep
//! starting the window, so any other first argument is not a command.
//!
//! The text is English and does not go through the translation system: it is read by scripts as
//! much as by people, like the `--version` line and the errors `agents` returns.

use std::io::Write;
use std::process::ExitCode;

use artcraft_launcher_core::protocol::{McpAgents, McpClient};
use artcraft_launcher_core::{CraftApp, Installed, SUITE};
use artcraft_launcher_native::agents;
use serde_json::json;

const AGENTS: &str = "agents";

/// The command failed; the reason is on stderr.
const FAILED: u8 = 1;
/// The arguments name no command the launcher has.
const USAGE: u8 = 2;

const HELP: &str = "\
Usage: artcraft-launcher [OPTIONS]
       artcraft-launcher agents <COMMAND> [--json]

With no command, opens the launcher window.

Options:
  -h, --help       Print this help
  -V, --version    Print the version
      --hidden     Start in the tray, without showing the window

Agent commands (Settings > AI agents, without the window):
  agents status           Show the switch, the MCP clients, and each Craft app: whether it is
                          installed and whether it ships a command agents can use
  agents on               Let agents use the installed Craft apps
  agents off              Stop that, and remove the launcher's entry from every client
  agents add <CLIENT>     Add the Craft gateway to a client's MCP servers (needs `agents on`)
  agents remove <CLIENT>  Remove it from that client

  CLIENT is one of: claude-desktop, claude-code, cursor, lm-studio
  --json prints the status as one JSON object. Every agent command prints the status it leaves.

Exit status: 0 done, 1 failed (the reason is on stderr), 2 unknown command.

On macOS the program is \"/Applications/ArtCraft Launcher.app/Contents/MacOS/ArtCraft Launcher\".
On Windows the launcher has no console: read its output through a pipe or a file.
";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Status,
    Switch(bool),
    Client(McpClient, bool),
}

#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    /// Not a command: start the window, as before.
    Window,
    Help,
    Agents {
        action: Action,
        json: bool,
    },
    Unknown(String),
}

fn client_id(client: McpClient) -> &'static str {
    match client {
        McpClient::ClaudeDesktop => "claude-desktop",
        McpClient::ClaudeCode => "claude-code",
        McpClient::Cursor => "cursor",
        McpClient::LmStudio => "lm-studio",
    }
}

fn parse(args: &[String]) -> Parsed {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        return Parsed::Help;
    }
    if args.first().map(String::as_str) != Some(AGENTS) {
        return Parsed::Window;
    }
    let json = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args.iter().skip(1).map(String::as_str).filter(|a| *a != "--json").collect();
    let client = |name: &str| agents::CLIENTS.into_iter().find(|c| client_id(*c) == name);
    let action = match words.as_slice() {
        ["status"] => Action::Status,
        ["on"] => Action::Switch(true),
        ["off"] => Action::Switch(false),
        [verb @ ("add" | "remove"), name] => match client(name) {
            Some(client) => Action::Client(client, *verb == "add"),
            None => return Parsed::Unknown(format!("unknown client \"{name}\"")),
        },
        [verb @ ("add" | "remove")] => return Parsed::Unknown(format!("\"agents {verb}\" needs a client")),
        [] => return Parsed::Unknown("\"agents\" needs a command".to_owned()),
        other => return Parsed::Unknown(format!("unknown agents command \"{}\"", other.join(" "))),
    };
    Parsed::Agents { action, json }
}

/// Runs the command `args` name, or `None` when they name none and the window should open.
pub fn run(args: &[String]) -> Option<ExitCode> {
    Some(match parse(args) {
        Parsed::Window => return None,
        Parsed::Help => {
            say(std::io::stdout(), HELP);
            ExitCode::SUCCESS
        }
        Parsed::Unknown(what) => {
            say(std::io::stderr(), &format!("artcraft-launcher: {what}; see --help\n"));
            ExitCode::from(USAGE)
        }
        Parsed::Agents { action, json } => agents_command(&action, json),
    })
}

/// A reader that went away (`| head`) is not an error, and `println!` would panic on it.
fn say(mut to: impl Write, text: &str) {
    let _ = to.write_all(text.as_bytes());
    let _ = to.flush();
}

fn warn(text: &str) {
    say(std::io::stderr(), &format!("artcraft-launcher: {text}\n"));
}

/// Every app of the suite with the copy found on this computer, as Settings detects them.
fn detect_suite() -> Vec<(&'static CraftApp, Option<Installed>)> {
    use artcraft_launcher_native::{detect, manifest::Manifest, paths::Paths};
    let manifest = Paths::new().map(|paths| Manifest::load(&paths.manifest())).unwrap_or_default();
    let snapshot = detect::Snapshot::take();
    SUITE.iter().map(|app| (app, detect::detect(app, &manifest, &snapshot))).collect()
}

fn agents_command(action: &Action, json: bool) -> ExitCode {
    // The open window may change the same files; never write without the lock it also takes.
    agents::require_file_lock();
    let suite = detect_suite();
    let services = agents::installed_apps(|app| suite.iter().find(|(known, _)| known.id == app.id).and_then(|(_, found)| found.clone()));
    let result = match *action {
        Action::Status => Ok(()),
        Action::Switch(on) => agents::set_enabled(on, &services),
        Action::Client(client, true) if !installed(client, &services) => {
            Err(format!("{} does not look installed for this account", agents::client_name(client)))
        }
        Action::Client(client, added) => agents::set_client(client, added),
    };
    // Read again after the change: this is what is on disk now, whatever the call returned.
    let state = agents::state(&services);
    let result = result.and_then(|()| confirm(action, &state));
    let reachable = reachable(&state);
    say(std::io::stdout(), &if json { status_json(&state, &suite, reachable) } else { status_text(&state, &suite, reachable) });
    match result {
        Err(reason) => {
            warn(&reason);
            ExitCode::from(FAILED)
        }
        Ok(()) => {
            if state.enabled && reachable == 0 && *action != Action::Status {
                warn("agents are on, but no installed Craft app has a command agents can use, so they can reach no app yet");
            }
            ExitCode::SUCCESS
        }
    }
}

fn installed(client: McpClient, services: &[agents::AppEntry]) -> bool {
    agents::state(services).clients.iter().any(|c| c.client == client && c.installed)
}

/// Whether `state` shows what `action` asked for. A running launcher refreshes the same files, so
/// a change can be undone between the call and this look; saying "done" then would be untrue.
fn confirm(action: &Action, state: &McpAgents) -> Result<(), String> {
    let (done, wanted) = match *action {
        Action::Status => return Ok(()),
        Action::Switch(on) => (state.enabled == on, if on { "agents are still off" } else { "agents are still on" }),
        Action::Client(client, added) => (
            state.clients.iter().any(|c| c.client == client && c.added == added),
            if added { "the client still has no ArtCraft entry" } else { "the client still has an ArtCraft entry" },
        ),
    };
    if done { Ok(()) } else { Err(format!("{wanted}; if the launcher window is open, change this in Settings > AI agents")) }
}

/// How many apps agents can use right now: none while the switch is off.
fn reachable(state: &McpAgents) -> usize {
    if state.enabled { state.apps } else { 0 }
}

/// One app's row: installed version (if read), whether it ships an agent command, whether the
/// person's App access choice allows it.
struct Row<'a> {
    app: &'a CraftApp,
    installed: bool,
    version: Option<String>,
    agent_command: bool,
    allowed: bool,
}

fn rows<'a>(state: &McpAgents, suite: &'a [(&'static CraftApp, Option<Installed>)]) -> Vec<Row<'a>> {
    suite
        .iter()
        .map(|(app, found)| {
            let access = state.access.apps.iter().find(|a| a.id == app.id);
            Row {
                app,
                installed: found.is_some(),
                version: found.as_ref().and_then(|f| f.version.as_ref()).map(ToString::to_string),
                agent_command: access.is_some(),
                allowed: access.is_some_and(|a| a.allowed),
            }
        })
        .collect()
}

fn status_json(state: &McpAgents, suite: &[(&'static CraftApp, Option<Installed>)], reachable: usize) -> String {
    let clients: Vec<_> =
        state.clients.iter().map(|c| json!({"id": client_id(c.client), "name": c.name, "installed": c.installed, "added": c.added})).collect();
    let apps: Vec<_> = rows(state, suite)
        .iter()
        .map(|r| {
            json!({"id": r.app.id, "name": r.app.name, "installed": r.installed, "version": r.version,
                   "agent_command": r.agent_command, "allowed": r.allowed})
        })
        .collect();
    let status = json!({
        "enabled": state.enabled,
        "flag_on": state.flag_on,
        "gateway_found": state.gateway_found,
        "gateway": state.gateway,
        "reachable": reachable,
        "clients": clients,
        "apps": apps,
    });
    format!("{status:#}\n")
}

fn status_text(state: &McpAgents, suite: &[(&'static CraftApp, Option<Installed>)], reachable: usize) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "Agents: {}", if state.enabled { "on" } else { "off" });
    if !state.flag_on {
        let _ = writeln!(out, "The AI-MCP feature flag is off (ArtCraft/flags.toml or CRAFT_FLAGS).");
    }
    match &state.gateway {
        Some(path) => {
            let _ = writeln!(out, "Gateway: {path}");
        }
        None if !state.gateway_found => {
            let _ = writeln!(out, "Gateway: craft-ai-mcp is not beside the launcher");
        }
        None => {}
    }
    let _ = writeln!(out, "Apps agents can reach: {reachable}");
    let _ = writeln!(out, "\nClients:");
    for c in &state.clients {
        let what = match (c.added, c.installed) {
            (true, _) => "added",
            (false, true) => "installed, not added",
            (false, false) => "not installed",
        };
        let _ = writeln!(out, "  {:<16}{what}", client_id(c.client));
    }
    let _ = writeln!(out, "\nApps:");
    for r in rows(state, suite) {
        let copy = match (&r.version, r.installed) {
            (Some(version), _) => version.clone(),
            (None, true) => "installed".to_owned(),
            (None, false) => "not installed".to_owned(),
        };
        let agents = match (r.installed, r.agent_command, r.allowed) {
            (false, ..) => "",
            (true, false, _) => "no agent command",
            (true, true, false) => "agent command, not allowed in App access",
            (true, true, true) => "agent command",
        };
        let _ = writeln!(out, "{}", format!("  {:<18}{copy:<16}{agents}", r.app.id).trim_end());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// The desktop's own arguments must keep opening the window: only a first argument of
    /// `agents` is a command, also when a later one happens to read like one.
    #[test]
    fn what_the_desktop_adds_is_not_a_command() {
        for start in [&[][..], &["-psn_0_1234567"], &["/tmp/agents"], &["--hidden"], &["/tmp/a file.png", "agents", "off"]] {
            assert_eq!(parse(&args(start)), Parsed::Window, "{start:?}");
        }
    }

    #[test]
    fn an_agents_command_that_does_not_exist_is_refused_not_guessed() {
        for bad in [&["agents"][..], &["agents", "enable"], &["agents", "add"], &["agents", "add", "vscode"], &["agents", "on", "now"]] {
            assert!(matches!(parse(&args(bad)), Parsed::Unknown(_)), "{bad:?}");
        }
        assert_eq!(
            parse(&args(&["agents", "--json", "remove", "lm-studio"])),
            Parsed::Agents { action: Action::Client(McpClient::LmStudio, false), json: true }
        );
    }
}
