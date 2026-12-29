use std::cell::RefCell;

use super::*;

/// Runs a migration whose steps answer `install` and `remove`, and returns its result with the
/// steps that ran, in order.
fn migrate(install: Result<(), &str>, remove: Result<(), &str>) -> (Result<(), String>, Vec<&'static str>) {
    let after_install = if install.is_ok() { Copies::Both } else { Copies::Shared };
    let after_remove = if remove.is_ok() { Copies::User } else { Copies::Both };
    scenario(install, remove, after_install, after_remove, Ok(()))
}

fn scenario(
    install: Result<(), &str>,
    remove: Result<(), &str>,
    first: Copies,
    last: Copies,
    permit: Result<(), &str>,
) -> (Result<(), String>, Vec<&'static str>) {
    let ran = RefCell::new(Vec::new());
    let mut states = [first, last].into_iter();
    let result = run(Steps {
        app: "PhotoCraft",
        chosen: "0.15.0",
        previous: "0.14.0",
        install_for_user: &mut || {
            ran.borrow_mut().push("install for this account");
            install.map(|()| Completion::Settled).map_err(str::to_string)
        },
        inventory: &mut || states.next().expect("at most two inventory reads"),
        can_remove: &mut || permit.map_err(str::to_string),
        remove_shared: &mut || {
            ran.borrow_mut().push("remove for everyone");
            remove.map(|()| Completion::Settled).map_err(str::to_string)
        },
    });
    (result, ran.into_inner())
}

#[test]
fn the_copy_for_this_account_goes_in_before_the_shared_copy_is_removed() {
    let (result, ran) = migrate(Ok(()), Ok(()));
    assert_eq!(result, Ok(()));
    assert_eq!(ran, ["install for this account", "remove for everyone"]);
}

/// A managed account whose policy blocks per-user installs: the shared copy is never touched, so
/// the person keeps a working app and needs no administrator.
#[test]
fn a_failed_install_for_this_account_removes_nothing() {
    let (result, ran) = migrate(Err("the Windows Installer stopped with error 1625"), Ok(()));
    assert_eq!(ran, ["install for this account"]);
    let message = result.unwrap_err();
    assert!(
        message.contains("PhotoCraft 0.15.0 couldn't be installed for this account (the Windows Installer stopped with error 1625)"),
        "{message}"
    );
    assert!(message.contains("PhotoCraft 0.14.0 is still installed for everyone; nothing was removed"), "{message}");
}

/// The removal is the only permission prompt. Refusing it leaves both copies, and nothing asks again.
#[test]
fn a_refused_removal_leaves_both_copies_and_asks_nothing_more() {
    let (result, ran) = migrate(Ok(()), Err(CANCELLED));
    assert_eq!(ran, ["install for this account", "remove for everyone"]);
    let message = result.unwrap_err();
    assert!(message.contains("PhotoCraft 0.15.0 is installed for this account"), "{message}");
    assert!(message.contains("permission wasn't given") && !message.contains(CANCELLED), "{message}");
    assert!(message.contains("Both copies are installed now"), "{message}");
}

#[test]
fn a_failed_removal_says_how_to_remove_the_shared_copy() {
    let (result, _) = migrate(Ok(()), Err("the Windows Installer stopped with error 1603"));
    let message = result.unwrap_err();
    assert!(message.contains("couldn't be removed (the Windows Installer stopped with error 1603)"), "{message}");
    assert!(message.contains("Windows Settings > Apps"), "{message}");
}

/// The same product can't be registered for this account and for everyone at once, so a package
/// with the installed copy's product code is never migrated, whatever the case of its letters.
#[test]
fn a_package_of_the_installed_product_is_not_migrated() {
    let installed = "{12345678-1234-1234-1234-123456789ABC}";
    assert!(same_product(Some(installed), installed));
    assert!(same_product(Some(installed), &installed.to_ascii_lowercase()));
    assert!(!same_product(Some(installed), "{12345678-1234-1234-1234-123456789ABD}"));
    // Without the installed copy's code there is no telling, so nothing is migrated.
    assert!(same_product(None, installed));
}

#[test]
fn an_unverified_install_never_triggers_shared_removal() {
    let mut removed = false;
    let result = run(Steps {
        app: "PhotoCraft",
        chosen: "0.15.0",
        previous: "0.14.0",
        install_for_user: &mut || Ok(Completion::Settled),
        inventory: &mut || Copies::Unknown,
        can_remove: &mut || Ok(()),
        remove_shared: &mut || {
            removed = true;
            Ok(Completion::Settled)
        },
    });
    assert!(result.unwrap_err().contains("Check both installations"));
    assert!(!removed);
}

#[test]
fn installer_success_requires_only_the_expected_user_copy_after_removal() {
    for after in [Copies::Shared, Copies::Both, Copies::Unknown] {
        let (r, ran) = scenario(Ok(()), Ok(()), Copies::Both, after, Ok(()));
        assert!(r.is_err(), "reported success for {after:?}");
        assert_eq!(ran, ["install for this account", "remove for everyone"]);
    }
}

#[test]
fn a_failed_or_partial_transaction_only_reports_both_if_verified() {
    for after in [Copies::User, Copies::Shared, Copies::Unknown] {
        let (r, ran) = scenario(Ok(()), Err("1603; see MSI log"), Copies::Both, after, Ok(()));
        let why = r.unwrap_err();
        assert!(why.contains("1603") && why.contains("Check both installations") && !why.contains("Both copies are installed"));
        assert_eq!(ran.len(), 2);
    }
    for after in [Copies::User, Copies::Both, Copies::Unknown] {
        let (r, ran) = scenario(Err("1603 (1704 in log)"), Ok(()), after, Copies::Unknown, Ok(()));
        let why = r.unwrap_err();
        assert!(why.contains("1704") && !why.contains("is still installed for everyone"));
        assert_eq!(ran, ["install for this account"]);
    }
}

#[test]
fn cancellation_or_a_running_app_after_install_preserves_both() {
    for why in ["cancelled before removal", "app running"] {
        let (r, ran) = scenario(Ok(()), Ok(()), Copies::Both, Copies::User, Err(why));
        assert_eq!(r.unwrap_err(), why);
        assert_eq!(ran, ["install for this account"]);
    }
}

#[test]
fn extra_or_unrecognized_registrations_do_not_authorize_removal() {
    let read = |rows: &[u8]| inventory(rows, |entry| *entry == 1, |entry| *entry == 2);
    assert_eq!(read(&[1, 2]), Copies::Both);
    assert_eq!(read(&[2, 1]), Copies::Both);
    assert_eq!(read(&[1]), Copies::Shared);
    assert_eq!(read(&[2]), Copies::User);
    for rows in [&[][..], &[1, 1], &[2, 2], &[1, 2, 3], &[3, 2], &[1, 3]] {
        assert_eq!(read(rows), Copies::Unknown);
        let (r, ran) = scenario(Ok(()), Ok(()), read(rows), Copies::User, Ok(()));
        assert!(r.is_err());
        assert_eq!(ran, ["install for this account"]);
    }
}

#[test]
fn a_restart_during_install_never_requests_shared_removal() {
    check_restart(true);
}

#[test]
fn a_restart_during_removal_never_confirms_completion_or_retries() {
    check_restart(false);
}

fn check_restart(during_install: bool) {
    for code in [3010, 1641] {
        let mut removed = 0;
        let mut observed = 0;
        let result = run(Steps {
            app: "PhotoCraft",
            chosen: "2",
            previous: "1",
            install_for_user: &mut || Ok(Completion::after_success(Some(if during_install { code } else { 0 }))),
            inventory: &mut || {
                observed += 1;
                assert!(!during_install && observed == 1);
                Copies::Both
            },
            can_remove: &mut || Ok(()),
            remove_shared: &mut || {
                removed += 1;
                Ok(Completion::after_success(Some(if during_install { 0 } else { code })))
            },
        });
        let why = result.unwrap_err();
        assert_eq!(removed, usize::from(!during_install));
        assert_eq!(observed, removed);
        assert!(why.contains(&code.to_string()) && why.contains("After Windows restarts"), "{why}");
        assert!(!why.contains("Both copies are installed") && !why.contains("Windows Settings > Apps"));
    }
}

#[test]
fn a_pre_release_registered_by_its_numbers_is_the_chosen_release() {
    let version = |text| artcraft_launcher_core::version::parse(text).unwrap();
    assert!(registered_as(&version("0.24.0"), &version("0.24.0-rc.1")));
    assert!(registered_as(&version("0.24.0-rc.1"), &version("0.24.0-rc.1")));
    assert!(!registered_as(&version("0.24.0-rc.2"), &version("0.24.0-rc.1")));
    assert!(!registered_as(&version("0.24.1"), &version("0.24.0-rc.1")));
}
