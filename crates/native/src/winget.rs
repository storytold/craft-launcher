//! WinGet as the Windows install channel (docs/winget-spec.md; decisions D1–D10 in
//! storytold/craft-libs#565): whether WinGet is usable, the exact command line for one app, and
//! what each exit code means for that app. Nothing here parses WinGet's output.
//!
//! lean: finding `winget.exe` in the App Installer package and checking its Microsoft signature
//! (D1) come with the signed helper (storytold/craft-launcher#1080), which owns the signature check.

/// The oldest WinGet the launcher drives: `--skip-dependencies` first appears in 1.6, and 1.5 rejects
/// it as an unknown argument (D4 says 1.5; the flag sets the floor).
const MIN_VERSION: (u32, u32) = (1, 6);

/// Why WinGet can't be used on this machine. A new or fallback-owned copy then runs our MSI; a copy
/// already handed to WinGet never falls back (D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// No App Installer, or its `winget.exe` doesn't start.
    Missing,
    /// Older than 1.6.
    TooOld,
    /// Group Policy turns off WinGet, its command line or the community source machine-wide.
    DisabledByPolicy,
}

/// Whether WinGet is usable, from its file version (`None` when not found) and the machine policy.
pub fn availability(version: Option<&str>, disabled_by_policy: bool) -> Result<(), Unavailable> {
    if disabled_by_policy {
        return Err(Unavailable::DisabledByPolicy);
    }
    let version = version.ok_or(Unavailable::Missing)?;
    let mut parts = version.trim_start_matches('v').split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= MIN_VERSION => Ok(()),
        (Some(Ok(_)), Some(Ok(_))) => Err(Unavailable::TooOld),
        _ => Err(Unavailable::Missing),
    }
}

/// Reads the App Installer policies under `HKLM\SOFTWARE\Policies\Microsoft\Windows\AppInstaller`:
/// any of them set to 0 turns WinGet, its command line or the community source off for the
/// whole machine.
#[cfg(windows)]
pub fn disabled_by_policy() -> bool {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"SOFTWARE\Policies\Microsoft\Windows\AppInstaller") else {
        return false;
    };
    ["EnableAppInstaller", "EnableWindowsPackageManagerCommandLineInterfaces", "EnableDefaultSource"]
        .iter()
        .any(|name| matches!(key.get_value::<u32, _>(name), Ok(0)))
}

/// What to do to one app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Install,
    Upgrade,
    /// Go back to this older version: check the source has it, uninstall, then install it. WinGet's
    /// install and upgrade never move an installed package to an older version. Never `--force`,
    /// never unpinned (D2).
    Downgrade(String),
}

/// Where the copy lives. Machine scope runs in the elevated helper; user scope never does (D6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Machine,
    User,
}

/// A package ID or version that could be read as a WinGet option, or holds anything outside
/// letters, digits, `.`, `-`, `_` and `+`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadArgument(pub String);

/// The `winget.exe` command lines for one app, by exact ID (D1), from the community source only,
/// with no dependencies and no prompts. They run in order, and a failure skips the rest: one call,
/// or for a downgrade a `show` of the older version (so nothing is removed when the source lacks
/// it), an uninstall, and an install of that version. `show` proves the version exists, not that
/// it has an installer for this scope: that rare case still leaves the app uninstalled.
pub fn commands(id: &str, operation: &Operation, scope: Scope) -> Result<Vec<Vec<String>>, BadArgument> {
    let package = [
        "--id",
        plain(id)?,
        "--exact",
        "--source",
        "winget",
        "--scope",
        match scope {
            Scope::Machine => "machine",
            Scope::User => "user",
        },
    ];
    let install = |verb: &'static str, version: Option<&str>| {
        let mut args = vec![verb];
        args.extend(package);
        if let Some(version) = version {
            args.extend(["--version", version]);
        }
        args.extend(["--skip-dependencies", "--silent", "--accept-package-agreements", "--accept-source-agreements"]);
        owned(args)
    };
    Ok(match operation {
        Operation::Install => vec![install("install", None)],
        Operation::Upgrade => vec![install("upgrade", None)],
        Operation::Downgrade(version) => {
            let version = plain(version)?;
            // `show` and `uninstall` take neither `--skip-dependencies` nor
            // `--accept-package-agreements`, and `show` has no `--silent`.
            let mut show = vec!["show"];
            show.extend(package);
            show.extend(["--version", version, "--accept-source-agreements"]);
            let mut uninstall = vec!["uninstall"];
            uninstall.extend(package);
            uninstall.extend(["--silent", "--accept-source-agreements"]);
            vec![owned(show), owned(uninstall), install("install", Some(version))]
        }
    })
}

fn owned(args: Vec<&str>) -> Vec<String> {
    args.into_iter().map(String::from).collect()
}

fn plain(value: &str) -> Result<&str, BadArgument> {
    let ok = !value.is_empty() && !value.starts_with('-') && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    if ok { Ok(value) } else { Err(BadArgument(value.to_owned())) }
}

/// Who manages the copy being changed (D3, D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Not installed yet.
    New,
    /// Installed and updated by our own MSI route.
    Fallback,
    /// Handed to WinGet; it never falls back (D4, D7).
    WinGet,
}

/// Why an operation stopped; reported per app, never retried through our MSI (D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// A policy blocks this install.
    Policy,
    /// A hash, signature or security check failed.
    Security,
    /// The user cancelled, the UAC prompt included.
    Cancelled,
    /// The installer or WinGet failed with this exit code.
    Failed(u32),
}

/// What one WinGet exit code means for one app (D4's table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// No update, or the package is pinned.
    Skip,
    /// The source or package isn't reachable: run our MSI instead.
    Fallback,
    /// The same, for a copy WinGet owns: show the release as pending until WinGet has it (D7).
    Wait,
    Stop(Stop),
}

/// Maps a `winget.exe` exit code, as the `u32` Windows reports, for a copy with this owner.
pub fn outcome(code: u32, owner: Owner) -> Outcome {
    match code {
        0 => Outcome::Done,
        0x8A15_002B | 0x8A15_0068 => Outcome::Skip,
        0x8A15_000F | 0x8A15_0045 | 0x8A15_004B | 0x8A15_0014 => match owner {
            Owner::WinGet => Outcome::Wait,
            Owner::New | Owner::Fallback => Outcome::Fallback,
        },
        0x8A15_003A | 0x8A15_010F => Outcome::Stop(Stop::Policy),
        0x8A15_0011 | 0x8A15_002D | 0x8A15_003F | 0x8A15_005E => Outcome::Stop(Stop::Security),
        0x8A15_0005 | 0x8A15_010C | 0x8007_04C7 => Outcome::Stop(Stop::Cancelled),
        other => Outcome::Stop(Stop::Failed(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_needs_winget_1_6_and_no_policy_block() {
        assert_eq!(availability(Some("1.29.380.0"), false), Ok(()));
        assert_eq!(availability(Some("v1.6.2771"), false), Ok(()));
        assert_eq!(availability(Some("1.5.1881"), false), Err(Unavailable::TooOld));
        assert_eq!(availability(None, false), Err(Unavailable::Missing));
        assert_eq!(availability(Some("unknown"), false), Err(Unavailable::Missing));
        assert_eq!(availability(Some("1.29.380.0"), true), Err(Unavailable::DisabledByPolicy));
    }

    #[test]
    fn downgrade_checks_the_version_then_uninstalls_and_installs_it_without_forcing() {
        let lines = commands("ArtCraft.PdfCraft", &Operation::Downgrade("0.22.0".into()), Scope::Machine).unwrap_or_default();
        let verbs: Vec<_> = lines.iter().filter_map(|l| l.first().map(String::as_str)).collect();
        assert_eq!(verbs, ["show", "uninstall", "install"], "{lines:?}");
        for checked in [&lines[0], &lines[2]] {
            assert!(checked.windows(2).any(|w| w == ["--version", "0.22.0"]), "{lines:?}");
        }
        for not_install in &lines[..2] {
            assert!(!not_install.iter().any(|a| a == "--skip-dependencies" || a == "--accept-package-agreements"), "{lines:?}");
        }
        for line in &lines {
            assert!(line.windows(2).any(|w| w == ["--id", "ArtCraft.PdfCraft"]) && line.contains(&"--exact".to_owned()));
            assert!(!line.iter().any(|a| a == "--force" || a.contains("pin")), "{line:?}");
        }
    }

    #[test]
    fn user_scope_and_upgrade_change_only_their_arguments() {
        let machine = commands("ArtCraft.FilmCraft", &Operation::Install, Scope::Machine).unwrap_or_default();
        let user = commands("ArtCraft.FilmCraft", &Operation::Upgrade, Scope::User).unwrap_or_default();
        let (machine, user) = (machine.concat(), user.concat());
        let changed: Vec<_> = machine.iter().zip(&user).filter(|(m, u)| m != u).collect();
        let (install, upgrade, m, u) = (&"install".to_owned(), &"upgrade".to_owned(), &"machine".to_owned(), &"user".to_owned());
        assert_eq!(changed, [(install, upgrade), (m, u)], "{machine:?} {user:?}");
        assert_eq!(machine.len(), user.len());
    }

    #[test]
    fn an_argument_that_could_be_an_option_is_refused() {
        for bad in ["--force", "", "ArtCraft.X --force", "ArtCraft.X\"", "-v"] {
            assert!(commands(bad, &Operation::Install, Scope::Machine).is_err(), "{bad:?}");
            assert!(commands("ArtCraft.X", &Operation::Downgrade(bad.into()), Scope::Machine).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_copy_winget_owns_waits_instead_of_falling_back() {
        for code in [0x8A15_000F, 0x8A15_0045, 0x8A15_004B, 0x8A15_0014] {
            assert_eq!(outcome(code, Owner::WinGet), Outcome::Wait);
            assert_eq!(outcome(code, Owner::New), Outcome::Fallback);
            assert_eq!(outcome(code, Owner::Fallback), Outcome::Fallback);
        }
    }

    #[test]
    fn unknown_and_installer_failures_stop_with_their_code() {
        assert_eq!(outcome(0x8A15_0049, Owner::New), Outcome::Stop(Stop::Failed(0x8A15_0049)));
        assert_eq!(outcome(1603, Owner::Fallback), Outcome::Stop(Stop::Failed(1603)));
        assert_eq!(outcome(0x8007_04C7, Owner::WinGet), Outcome::Stop(Stop::Cancelled));
    }
}
