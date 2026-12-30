//! Going back to an older version of an app installed with the Windows Installer.
//!
//! The app packages refuse to go over a newer copy (their upgrade rule stops with "A newer
//! version of … is already installed"), so the older version only goes in once the newer one is
//! gone. The person asked for this version by name; going back is never offered on its own.
//!
//! Before anything changes, both packages are downloaded and checked against their published
//! checksums: the chosen one, and the installed version's own, to put back (or, for a copy whose
//! version has no release of its own, the pre-release with its numbers that the person agreed to).
//! A copy whose release was withdrawn has nothing to put back: it goes back only once the person
//! agreed to that, and a failure after a registration was removed can leave the app uninstalled. Then:
//! 1. The installed copy is removed. If that fails, nothing has changed.
//! 2. The chosen version is installed in the same folder and context. If that fails, the
//!    installed version goes back in from its package.
//!
//! An all-users copy needs Windows' permission, and the three steps run under ONE prompt, in an
//! elevated run of the launcher's installer helper ([`elevated`](super::elevated)), which calls [`run`]
//! there. Saying no changes nothing, and once it is yes, putting the old version back needs no
//! second answer. Separate prompts proved fragile: they look identical, so a refused install was
//! followed by a refused put-back, read as a retry, leaving no app at all.
//!
//! A per-user copy needs no permission, so its steps run one after another ([`run`]), all in one
//! turn of the installer queue: once the copy is removed, nothing queued can stop the put-back.

#![cfg_attr(not(windows), allow(dead_code))]

use artcraft_launcher_core::protocol::CANCELLED;

/// The three Windows Installer steps of a downgrade, and the names the messages use.
pub(super) struct Steps<'a> {
    pub app: &'a str,
    /// The version going in, and the one installed now (put back on failure).
    pub chosen: &'a str,
    pub previous: &'a str,
    pub remove: &'a mut dyn FnMut() -> Result<(), Removal>,
    pub install_chosen: &'a mut dyn FnMut() -> Result<(), String>,
    /// `None` when `previous` isn't published any more and the person agreed to go back anyway.
    pub reinstall_previous: Option<&'a mut dyn FnMut() -> Result<(), String>>,
}

/// A removal that stopped: its error, and whether an earlier registration was already removed (an
/// app can be registered more than once), in which case the app is partly gone.
#[derive(Debug)]
pub(super) struct Removal {
    pub error: String,
    pub partly: bool,
}

/// A downgrade that didn't finish: what to tell the person, and what happened to the previous
/// package. Which registration the put-back is worked out by the caller, only after a completed
/// removal, from the registrations Windows Installer lists afterwards ([`put_back_registration`]).
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Failed {
    pub error: String,
    pub put_back: PutBack,
}

/// Whether a failed downgrade put the previous package back, and whether the removal step got
/// through every registration it covers before that: only the second kind of put-back can be
/// recorded, because a removal that stopped partway leaves registrations behind that cannot be
/// told apart from the restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum PutBack {
    /// The previous package was not put back (nothing needed it, or putting it back failed too),
    /// so no registration was created that could be recorded.
    Not,
    /// The removal step removed every registration it covers, and the checked previous package
    /// then went back in. Windows Installer gives a package the same product code every time, so
    /// the restore can carry a code the machine already listed before the downgrade. What the step
    /// covers depends on the route: an all-users downgrade removes the machine-wide records and
    /// deliberately leaves the account's own per-user record out, so that one can sit beside the
    /// restore.
    AfterRemoval,
    /// A removal failed after another registration was already gone, so the app was only partly
    /// removed. What is still registered cannot be told apart from the restore — a registration
    /// that appeared since the snapshot can carry the previous numbers just as the restore does —
    /// so nothing is recorded and the person is told the app is still installed.
    AfterPartialRemoval,
}

impl From<String> for Failed {
    fn from(error: String) -> Self {
        Self::without_put_back(error)
    }
}

impl Failed {
    fn without_put_back(error: String) -> Self {
        Self { error, put_back: PutBack::Not }
    }

    /// The previous package is back after the removal step removed every registration it covers.
    fn completed_removal_put_back(error: String) -> Self {
        Self { error, put_back: PutBack::AfterRemoval }
    }

    /// The previous package is back after a removal that stopped once part of the app was gone: the
    /// app is partly gone too, and nothing is recorded for it.
    fn partial_removal_put_back(error: String) -> Self {
        Self { error, put_back: PutBack::AfterPartialRemoval }
    }
}

/// Removes the installed copy, installs the chosen version, and puts the previous one back if
/// that install does not finish, one step after another. A removal that stops after removing
/// something also puts the previous version back.
pub(super) fn run(steps: Steps<'_>) -> Result<(), Failed> {
    let Steps { app, chosen, previous, remove, install_chosen, reinstall_previous } = steps;
    if let Err(Removal { error, partly }) = remove() {
        if !partly {
            return Err(Failed::without_put_back(error));
        }
        let why = reason(&error);
        let Some(reinstall_previous) = reinstall_previous else {
            return Err(Failed::without_put_back(partly_removed_nothing_to_put_back(app, previous, &why)));
        };
        return match reinstall_previous() {
            Ok(()) => Err(Failed::partial_removal_put_back(partly_removed_put_back(app, previous, &why))),
            Err(again) => Err(Failed::without_put_back(partly_removed_not_put_back(app, previous, &why, &reason(&again)))),
        };
    }
    let why = match install_chosen() {
        Ok(()) => return Ok(()),
        Err(e) => reason(&e),
    };
    let Some(reinstall_previous) = reinstall_previous else {
        return Err(Failed::without_put_back(nothing_to_put_back(app, chosen, previous, &why)));
    };
    match reinstall_previous() {
        Ok(()) => Err(Failed::completed_removal_put_back(put_back(app, chosen, previous, &why))),
        Err(again) => Err(Failed::without_put_back(not_put_back(app, chosen, previous, &why, &reason(&again)))),
    }
}

fn put_back(app: &str, chosen: &str, previous: &str, why: &str) -> String {
    format!("{app} {chosen} couldn't be installed ({why}). {app} {previous} was put back.")
}

fn not_put_back(app: &str, chosen: &str, previous: &str, why: &str, again: &str) -> String {
    format!("{app} {chosen} couldn't be installed ({why}), and putting {previous} back failed too ({again}). Install {app} again from the launcher.")
}

fn partly_removed_put_back(app: &str, previous: &str, why: &str) -> String {
    format!("{app} {previous} couldn't be fully removed ({why}). It was put back, so {app} {previous} is still installed.")
}

fn partly_removed_not_put_back(app: &str, previous: &str, why: &str, again: &str) -> String {
    format!("{app} {previous} couldn't be fully removed ({why}), and putting it back failed too ({again}). Install {app} again from the launcher.")
}

fn nothing_to_put_back(app: &str, chosen: &str, previous: &str, why: &str) -> String {
    format!(
        "{app} {chosen} couldn't be installed ({why}), and {previous} isn't published any more, so it couldn't be put back. Install {app} again from the launcher."
    )
}

fn partly_removed_nothing_to_put_back(app: &str, previous: &str, why: &str) -> String {
    format!(
        "{app} {previous} couldn't be fully removed ({why}), and it isn't published any more, so it couldn't be put back. Install {app} again from the launcher."
    )
}

/// A refused permission prompt reads as what happened, not as the cancel code.
fn reason(error: &str) -> String {
    if error == CANCELLED { "permission wasn't given".to_string() } else { error.to_string() }
}

/// The registration a put-back is, from the registrations Windows Installer lists now (`after`),
/// each with the version it reports, and what the downgrade said about the removal ([`PutBack`]).
/// Windows Installer keeps only the numbers, so they are compared without any pre-release part.
///
/// Only a put-back after a completed removal ([`PutBack::AfterRemoval`]) is recorded: every
/// registration the removal step covers is gone, so the one registration carrying `previous`'s
/// numbers is the package that just went back in — whether or not Windows Installer reused a
/// product code the machine already had, and even when a registration the step never covers (such
/// as an account's own per-user record) sits beside it with other numbers.
///
/// A partial removal ([`PutBack::AfterPartialRemoval`]) records nothing: the registrations it left
/// behind cannot be told apart from the restore, and a registration that appeared since the
/// snapshot can carry the previous numbers just as the restore does. Neither does [`PutBack::Not`].
///
/// `None` unless there is exactly one registration with `previous`'s numbers: nothing is ever
/// guessed from rows.
pub(super) fn put_back_registration(
    put_back: PutBack,
    after: &[(String, Option<super::version::Version>)],
    previous: Option<&super::version::Version>,
) -> Option<String> {
    let previous = previous?;
    if put_back != PutBack::AfterRemoval {
        return None;
    }
    let mut restored = after
        .iter()
        .filter(|(_, numbers)| numbers.as_ref().is_some_and(|n| (n.major, n.minor, n.patch) == (previous.major, previous.minor, previous.patch)));
    let (code, _) = restored.next()?;
    restored.next().is_none().then(|| code.clone())
}

#[cfg(test)]
#[path = "msi_downgrade_tests.rs"]
mod tests;
