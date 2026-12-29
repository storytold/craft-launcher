//! Moving an app installed for everyone (an all-users Windows Installer copy) to this account.
//!
//! The copy for this account goes in first, started by this account: over-the-shoulder elevation
//! runs as the administrator, so an elevated helper would install it for the wrong account. Only
//! once it is in is the copy for everyone removed, and that removal is the one step that asks for
//! administrator permission. So:
//! 1. If the install for this account fails (say, a managed account whose policy blocks per-user
//!    installs), the launcher never attempts shared removal; inventory determines what can be reported.
//! 2. After the removal attempt, re-read Windows Installer registrations and executable paths. The
//!    next update stops on two copies, so only a verified pair gets instructions on how to
//!    remove the shared one.
//!
//! Nothing is ever put back, so there is no second permission prompt (see
//! [`msi_downgrade`](super::msi_downgrade) on why separate prompts are avoided).
//!
//! The two copies must be different Windows Installer products: one product can't be registered
//! for this account while it is registered for everyone. A package with the installed copy's
//! product code ([`same_product`]) is not migrated.

#![cfg_attr(not(windows), allow(dead_code))]

use artcraft_launcher_core::protocol::CANCELLED;
use artcraft_launcher_core::version::Version;

/// The two Windows Installer steps of a migration, and the names the messages use.
pub(super) struct Steps<'a> {
    pub app: &'a str,
    /// The version going in for this account, and the one installed for everyone now.
    pub chosen: &'a str,
    pub previous: &'a str,
    pub install_for_user: &'a mut dyn FnMut() -> Result<Completion, String>,
    pub inventory: &'a mut dyn FnMut() -> Copies,
    pub can_remove: &'a mut dyn FnMut() -> Result<(), String>,
    pub remove_shared: &'a mut dyn FnMut() -> Result<Completion, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Completion {
    Settled,
    RestartRequired,
    RestartInitiated,
}

impl Completion {
    pub(super) fn after_success(code: Option<i32>) -> Self {
        match code {
            Some(3010) => Self::RestartRequired,
            Some(1641) => Self::RestartInitiated,
            _ => Self::Settled,
        }
    }

    fn pending(self) -> Option<&'static str> {
        match self {
            Self::RestartRequired => Some("Windows requires a restart (3010)"),
            Self::RestartInitiated => Some("Windows has initiated a restart (1641)"),
            Self::Settled => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Copies {
    Shared,
    User,
    Both,
    Unknown,
}

pub(super) fn inventory<T>(rows: &[T], shared: impl Fn(&T) -> bool, user: impl Fn(&T) -> bool) -> Copies {
    match rows {
        [one] if shared(one) => Copies::Shared,
        [one] if user(one) => Copies::User,
        [a, b] if (shared(a) && user(b)) || (shared(b) && user(a)) => Copies::Both,
        _ => Copies::Unknown,
    }
}

#[cfg(windows)]
pub(super) fn observe(
    app: &artcraft_launcher_core::CraftApp,
    installed: &crate::detect::windows::MsiInstall,
    user_code: &str,
    version: &Version,
    destination: &std::path::Path,
) -> Copies {
    use super::MsiScope;
    use std::path::Path;
    let current = crate::detect::windows::msi_installs(app);
    let shared = crate::msi_context::registered_scope(&installed.product_code);
    let user = crate::msi_context::registered_scope(user_code);
    let copies = inventory(
        &current,
        |entry| {
            entry.confirmed
                && entry.scope == MsiScope::PerMachine
                && entry.product_code.eq_ignore_ascii_case(&installed.product_code)
                && entry.version == installed.version
                && entry.exe == installed.exe
                && entry.exe.as_deref().is_some_and(Path::is_file)
        },
        |entry| {
            entry.confirmed
                && entry.scope == MsiScope::PerUser
                && entry.product_code.eq_ignore_ascii_case(user_code)
                && entry.version.as_ref().is_some_and(|found| registered_as(found, version))
                && entry
                    .exe
                    .as_deref()
                    .is_some_and(|exe| exe.is_file() && exe.ancestors().skip(1).any(|dir| crate::portable::same_windows_path(dir, destination)))
        },
    );
    match (copies, shared, user) {
        (Copies::Both, Ok(Some(MsiScope::PerMachine)), Ok(Some(MsiScope::PerUser)))
        | (Copies::Shared, Ok(Some(MsiScope::PerMachine)), Ok(None))
        | (Copies::User, Ok(None), Ok(Some(MsiScope::PerUser))) => copies,
        _ => Copies::Unknown,
    }
}

pub(super) fn run(steps: Steps<'_>) -> Result<(), String> {
    let Steps { app, chosen, previous, install_for_user, inventory, can_remove, remove_shared } = steps;
    let check = || format!("Check both installations of {app} in Windows Settings before trying again.");
    match install_for_user() {
        Ok(done) => {
            if let Some(why) = done.pending() {
                return Err(format!(
                    "{why}. The launcher did not request removal of the shared copy of {app}. After Windows restarts, check both installations before continuing."
                ));
            }
        }
        Err(e) => {
            return Err(if inventory() == Copies::Shared {
                not_installed(app, chosen, previous, &reason(&e))
            } else {
                format!("{app} {chosen} installer reported {}. The launcher did not request removal of the shared copy. {}", reason(&e), check())
            });
        }
    }
    if inventory() != Copies::Both {
        return Err(format!("The installer finished, but it was not safe to remove the shared copy of {app}. {}", check()));
    }
    can_remove()?;
    let result = remove_shared();
    if let Ok(done) = &result
        && let Some(why) = done.pending()
    {
        return Err(format!(
            "{why}. Removal of the shared copy of {app} is not yet verified. After Windows restarts, check both installations before continuing."
        ));
    }
    let after = inventory();
    match (result, after) {
        (Ok(_), Copies::User) => Ok(()),
        (Err(e), Copies::Both) => Err(not_removed(app, chosen, previous, &reason(&e))),
        (Ok(_), Copies::Both) => Err(not_removed(app, chosen, previous, "Windows still lists both copies")),
        (Err(e), _) => Err(format!("Removing the shared copy of {app} reported {}. {}", reason(&e), check())),
        (Ok(_), _) => Err(format!("The installer finished, but migration of {app} could not be verified. {}", check())),
    }
}

/// Whether the package is the installed product itself. An unknown installed product code counts
/// as the same, so nothing is migrated on a guess.
pub(super) fn same_product(installed: Option<&str>, package: &str) -> bool {
    installed.is_none_or(|code| code.eq_ignore_ascii_case(package))
}

pub(super) fn registered_as(found: &Version, release: &Version) -> bool {
    (found.major, found.minor, found.patch) == (release.major, release.minor, release.patch) && (found.pre.is_empty() || found.pre == release.pre)
}

fn not_installed(app: &str, chosen: &str, previous: &str, why: &str) -> String {
    format!("{app} {chosen} couldn't be installed for this account ({why}). {app} {previous} is still installed for everyone; nothing was removed.")
}

fn not_removed(app: &str, chosen: &str, previous: &str, why: &str) -> String {
    format!(
        "{app} {chosen} is installed for this account, but {app} {previous} for everyone couldn't be removed ({why}). Both copies are installed now. \
         Remove the one for everyone in Windows Settings > Apps (this needs an administrator) before the next update of {app}."
    )
}

/// A refused permission prompt reads as what happened, not as the cancel code.
fn reason(error: &str) -> String {
    if error == CANCELLED { "permission wasn't given".to_string() } else { error.to_string() }
}

#[cfg(test)]
#[path = "msi_migration_tests.rs"]
mod tests;
