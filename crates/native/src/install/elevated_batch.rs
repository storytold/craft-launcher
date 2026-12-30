//! An install batch: "update all" for all-users apps, run by the installer helper under one
//! permission prompt.
//!
//! The members meet in one call of the installer queue ([`call`]). It starts the helper once, with
//! every member on its command line ([`parameters`]): the app, and its package's version, checksum
//! and file. A member carries no folder. The command line is written by a program running as the
//! person, so a folder on it could send an administrator's install anywhere; the helper asks the
//! machine's registry instead ([`folder_of`]). So only updates join: an app with no all-users copy has
//! no folder there, and nothing to prove that a package is really its own.
//!
//! The helper ([`install_all`]) takes one member at a time: copies its package into the run folder,
//! makes the checks a downgrade makes, runs `msiexec`, and records that member's outcome before the
//! next. So one member's failure never stops the rest, and a helper stopped part way still leaves
//! the outcomes it reached. A member without one is reported as an error and never tried again
//! here: nobody can say how far it got.
//!
//! What can't go in a batch installs by itself, where `msiexec` asks for permission and its prompt
//! names the package's publisher.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use artcraft_launcher_core::catalog::CraftApp;

#[cfg(windows)]
use super::{AppKind, LOCK, NotStarted, Staged, new_run, run_dir, runs_base, signed_like, stage, start, wait};
use super::{HELPER, Package, package, quoted_path, same_folder, valid_app, valid_run, valid_sha256, valid_version, write_new_json};

/// The first argument of the helper for a batch, followed by the run id and the members.
const BATCH_FLAG: &str = "--elevated-windows-installer-batch";

/// The longest command line a batch may take. `CreateProcess` allows 32,767 characters with the
/// program's own path; members past this install by themselves.
const MAX_LINE: usize = 30_000;

/// How long the helper may take to start once permission is given. A behavioural antivirus may hold
/// it up for minutes.
#[cfg(windows)]
const STARTED_WITHIN: std::time::Duration = std::time::Duration::from_secs(300);

/// What a member hears when the batch can't install it: install it by itself. Never shown to anyone.
pub(in crate::install) const ALONE: &str = "install this one by itself";

/// One app of the batch and its downloaded package.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::install) struct Member {
    pub app: String,
    pub package: Package,
    /// The installed program an update replaces. Only the launcher looks at it, before the prompt;
    /// it doesn't go to the helper.
    pub replacing: Option<PathBuf>,
}

/// How a member ended, as the helper records it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Outcome {
    Installed,
    /// `msiexec` never ran, and installing the member by itself is safe.
    Alone,
    Failed(String),
}

/// The helper's command line for `members`.
fn parameters(run: &str, members: &[Member]) -> Result<String, String> {
    let mut line = format!("{BATCH_FLAG} {run}");
    for member in members {
        line.push(' ');
        line.push_str(&argument(member)?);
    }
    Ok(line)
}

/// One member's part of the command line.
fn argument(Member { app, package, .. }: &Member) -> Result<String, String> {
    if !valid_app(app) || !valid_version(&package.version) || !valid_sha256(package.sha256.trim()) {
        return Err(format!("couldn't prepare the installer helper for {app}"));
    }
    Ok(format!("{app} {} {} {}", package.version, package.sha256.trim(), quoted_path(&package.file)?))
}

/// Reads [`parameters`] back, checking each part again. `None` when the helper wasn't started for a
/// batch. An app may be in it only once: its files in the run folder carry its name.
pub(super) fn parse_args(args: &[OsString]) -> Option<Result<(String, Vec<Member>), String>> {
    if args.first()? != BATCH_FLAG {
        return None;
    }
    let parsed = || {
        let text: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
        let [_, run, rest @ ..] = text.as_slice() else { return None };
        let mut members: Vec<Member> = Vec::new();
        for part in rest.chunks(4) {
            let [app, version, sha256, file] = part else { return None };
            if !valid_app(app) || members.iter().any(|m| m.app == *app) {
                return None;
            }
            members.push(Member { app: (*app).to_string(), package: package(version, sha256, file)?, replacing: None });
        }
        (valid_run(run) && !members.is_empty()).then(|| ((*run).to_string(), members))
    };
    Some(parsed().ok_or_else(|| "the installer helper's arguments are incomplete".to_string()))
}

/// An all-users copy of an app, as the machine's registry (never the account's) records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Copy {
    pub product_code: String,
    /// Whether Windows Installer itself says this copy is for all users.
    pub confirmed: bool,
    pub folder: Option<PathBuf>,
}

/// Where a batch updates an app: the one folder all of its `copies` are in. `None` when it has no
/// all-users copy or the registry doesn't settle the folder: it then installs by itself.
fn folder_of(copies: &[Copy]) -> Option<&Path> {
    let folder = copies.first()?.folder.as_deref()?;
    copies.iter().all(|c| c.confirmed && c.folder.as_deref().is_some_and(|f| same_folder(f, folder))).then_some(folder)
}

/// Whether the helper would install into `wanted`, the folder a single install would use (`None`
/// for the package's default).
fn agrees(copies: &[Copy], wanted: Option<&Path>) -> bool {
    folder_of(copies).zip(wanted).is_some_and(|(folder, wanted)| same_folder(folder, wanted))
}

/// Whether `app` can join a batch: signed by our publisher, and going where the helper will put it.
#[cfg(windows)]
pub(in crate::install) fn joins(app: &CraftApp, wanted: Option<&Path>) -> bool {
    app.kind == AppKind::Official && agrees(&crate::detect::windows::all_users_copies(app), wanted)
}

/// The command every member waits under: the installer queue's key for the one call they share.
pub(in crate::install) fn command() -> Vec<OsString> {
    vec![OsString::from(HELPER)]
}

/// A member as the installer queue's target.
pub(in crate::install) fn target(member: &Member) -> Result<OsString, String> {
    serde_json::to_string(member).map(OsString::from).map_err(|e| format!("couldn't describe the package for a shared prompt ({e})"))
}

fn member(target: &std::ffi::OsStr) -> Option<Member> {
    serde_json::from_str(target.to_str()?).ok()
}

/// Which `members` fit on one command line; the others install by themselves.
fn fitting(members: Vec<(usize, Member)>, max: usize) -> (Vec<(usize, Member)>, Vec<usize>) {
    let mut length = BATCH_FLAG.len() + 1 + 32;
    let (mut fit, mut alone) = (Vec::new(), Vec::new());
    for (at, member) in members {
        match argument(&member) {
            Ok(text) if length + 1 + text.len() <= max => {
                length += 1 + text.len();
                fit.push((at, member));
            }
            _ => alone.push(at),
        }
    }
    (fit, alone)
}

/// Whether `member` can still go in the batch, now that its wait is over. `idle_servers` is
/// `in_use::check`. An app that is open or at work is refused. One with idle MCP servers installs by
/// itself, where they are looked at right before its own `msiexec`.
#[cfg_attr(not(windows), allow(dead_code))]
fn still_free(member: &Member, idle_servers: &dyn Fn(&Path) -> Result<usize, String>) -> Result<(), String> {
    match member.replacing.as_deref().map_or(Ok(0), idle_servers)? {
        0 => Ok(()),
        _ => Err(ALONE.into()),
    }
}

/// The one call the batch shares. Every target is a [`target`]; every member hears its own
/// outcome, [`ALONE`] when it is to install by itself.
#[cfg(windows)]
pub(in crate::install) fn call(_command: &[OsString], targets: &[OsString]) -> Vec<Result<(), String>> {
    use artcraft_launcher_core::protocol::CANCELLED;

    let alone = || Err(ALONE.to_string());
    let mut outcomes: Vec<Result<(), String>> = targets.iter().map(|_| alone()).collect();
    let mut set = |at: usize, outcome| {
        if let Some(slot) = outcomes.get_mut(at) {
            *slot = outcome;
        }
    };
    let members = targets.iter().enumerate().filter_map(|(at, t)| Some((at, member(t)?))).collect();
    let (members, _) = fitting(members, MAX_LINE);
    // Checked here for a member's own error before the prompt, and because only this side may fetch
    // revocation lists. Held so nobody swaps a package while the helper gets to it.
    let mut held = Vec::new();
    let mut joined = Vec::new();
    for (at, member) in members {
        let Some(app) = CraftApp::by_id(&member.app) else { continue };
        let package = &member.package;
        match held_checked(app, package) {
            Ok(file) => {
                held.push(file);
                joined.push((at, app, member));
            }
            Err(e) => set(at, Err(e)),
        }
    }
    // Last, since the wait and the checks above may take minutes.
    joined.retain(|(at, app, member)| match still_free(member, &|installed| crate::install::in_use::check(app, installed)) {
        Ok(()) => true,
        Err(e) => {
            set(*at, Err(e));
            false
        }
    });
    let asked: Vec<Member> = joined.iter().map(|(_, _, member)| member.clone()).collect();
    if asked.is_empty() {
        return outcomes;
    }
    log::info!("asking once for permission to install {} apps together", asked.len());
    let started = new_run().and_then(|run| Ok((parameters(&run, &asked)?, run)));
    let started = started.map_err(NotStarted::Failed).and_then(|(line, run)| Ok((start(&line)?, run)));
    let (_helper, run) = match started {
        Ok(started) => started,
        Err(NotStarted::Declined) => {
            for (at, ..) in &joined {
                set(*at, Err(CANCELLED.to_string()));
            }
            return outcomes;
        }
        Err(NotStarted::Failed(e)) => {
            log::warn!("the installer helper could not start ({e}); installing one by one");
            return outcomes;
        }
    };
    // From here the helper may be installing, so no member is told to install by itself unless the
    // helper says so.
    let dir = runs_base().map(|base| run_dir(&base, &run));
    let done = dir.and_then(|dir| wait(&dir.join(LOCK), STARTED_WITHIN).map(|()| dir));
    for (at, app, _) in &joined {
        let outcome = match &done {
            Ok(dir) => match read_outcome(dir, app) {
                Outcome::Installed => Ok(()),
                Outcome::Alone => alone(),
                Outcome::Failed(e) => Err(e),
            },
            Err(e) => Err(e.clone()),
        };
        set(*at, outcome);
    }
    outcomes
}

/// `package` held unchanged, with its checksum, publisher and revocation checked.
#[cfg(windows)]
fn held_checked(app: &CraftApp, package: &Package) -> Result<crate::install::held::Held, String> {
    use crate::install::held;
    let file = held::hold(&package.file, &package.sha256)?;
    held::check_publisher(app, &package.file, true)?;
    Ok(file)
}

fn result_name(app: &str) -> String {
    format!("{app}.result")
}

/// Whether `name` is a file a batch leaves in its run folder: `<app>.msi`, `.log` or `.result`.
pub(super) fn is_run_file(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(app, kind)| valid_app(app) && matches!(kind, "msi" | "log" | "result"))
}

/// A missing or incomplete outcome means the helper stopped before the member finished.
fn read_outcome(dir: &Path, app: &CraftApp) -> Outcome {
    let read = std::fs::File::open(dir.join(result_name(app.id))).ok().and_then(|file| serde_json::from_reader(file).ok());
    read.unwrap_or_else(|| Outcome::Failed(format!("the installer helper stopped unexpectedly. Check which version of {} is installed.", app.name)))
}

/// The helper's work on a batch: `install` for each member in turn, its outcome recorded in `dir`
/// before the next one starts.
pub(super) fn install_all(dir: &Path, members: &[Member], install: &mut dyn FnMut(&Member) -> Result<Outcome, String>) {
    for member in members {
        let outcome = install(member).unwrap_or_else(Outcome::Failed);
        log::info!("installer helper: {} {}: {outcome:?}", member.app, member.package.version);
        if let Err(e) = write_new_json(&dir.join(result_name(&member.app)), &outcome) {
            log::warn!("couldn't record {}'s outcome ({e})", member.app);
        }
    }
}

/// One member in the helper: finds its folder, stages and checks its package, and installs it.
#[cfg(windows)]
pub(super) fn install_one(dir: &Path, member: &Member, facts: &dyn crate::install::identity::PackageFacts) -> Result<Outcome, String> {
    use crate::install::{MsiScope, identity, revocation, windows};

    // An app added to the online catalogue since this build: the helper knows only its own.
    let Some(app) = CraftApp::by_id(&member.app) else { return Ok(Outcome::Alone) };
    let copies = crate::detect::windows::all_users_copies(app);
    // The launcher saw a clear folder, but another administrator's account may have its own copy of
    // the app that makes it unclear here. Nothing has run yet, so the app installs by itself.
    let Some(folder) = folder_of(&copies) else { return Ok(Outcome::Alone) };
    let me = std::env::current_exe().map_err(|e| format!("couldn't find this program ({e})"))?;
    // Removed when this returns, so a batch never needs room for every package at once.
    let name = format!("{}.msi", app.id);
    let _staged = Staged(vec![dir.join(&name)]);
    let package = stage(&member.package, dir, &name)?;
    signed_like(&me, &package)?;
    // Windows keeps revocation answers per account. When another administrator approved the prompt,
    // the launcher's online answer isn't in this account's cache, and that says nothing about the
    // package: it installs by itself, after the launcher's own check.
    if revocation::unanswered_from_cache(&package)? {
        return Ok(Outcome::Alone);
    }
    let products: Vec<String> = copies.iter().map(|c| c.product_code.clone()).collect();
    identity::check(facts, &package, app.name, &products, identity::linked_upgrade_code)?;
    windows::run_direct(&package, Some(folder), Some(MsiScope::PerMachine)).map(|()| Outcome::Installed)
}

#[cfg(test)]
#[path = "elevated_batch_tests.rs"]
mod tests;
