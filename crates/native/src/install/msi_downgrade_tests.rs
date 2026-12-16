use std::cell::RefCell;

use super::*;

/// Runs a step-by-step downgrade whose steps answer `remove` (an error, and whether something was
/// removed before it), `chosen` and `back`, and returns its result with the steps that ran, in order.
fn downgrade(remove: Result<(), (&str, bool)>, chosen: Result<(), &str>, back: Result<(), &str>) -> (Result<(), Failed>, Vec<&'static str>) {
    downgrade_to(remove, chosen, Some(back))
}

/// [`downgrade`], with no package to put back when `back` is `None`.
fn downgrade_to(
    remove: Result<(), (&str, bool)>,
    chosen: Result<(), &str>,
    back: Option<Result<(), &str>>,
) -> (Result<(), Failed>, Vec<&'static str>) {
    let ran = RefCell::new(Vec::new());
    let mut reinstall = back.map(|back| {
        let ran = &ran;
        move || {
            ran.borrow_mut().push("put back");
            back.map_err(str::to_string)
        }
    });
    let result = run(Steps {
        app: "FilmCraft",
        chosen: "0.13.0",
        previous: "0.14.0",
        remove: &mut || {
            ran.borrow_mut().push("remove");
            remove.map_err(|(error, partly)| Removal { error: error.to_string(), partly })
        },
        install_chosen: &mut || {
            ran.borrow_mut().push("install chosen");
            chosen.map_err(str::to_string)
        },
        reinstall_previous: reinstall.as_mut().map(|r| r as &mut dyn FnMut() -> Result<(), String>),
    });
    (result, ran.into_inner())
}

/// A copy whose release was withdrawn goes back with nothing to put back, as the person agreed:
/// a failure says the app has to be installed again, never that something was put back.
#[test]
fn going_back_without_a_package_to_put_back_says_the_app_must_be_installed_again() {
    let (result, ran) = downgrade_to(Ok(()), Ok(()), None);
    assert_eq!((result, ran), (Ok(()), vec!["remove", "install chosen"]));
    let (result, ran) = downgrade_to(Ok(()), Err("error 1603"), None);
    assert_eq!(ran, ["remove", "install chosen"]);
    let failed = result.unwrap_err();
    assert!(
        failed.error.contains("isn't published any more") && failed.error.contains("Install FilmCraft again from the launcher"),
        "{}",
        failed.error
    );
    assert_eq!(failed.put_back, PutBack::Not);
    let (result, ran) = downgrade_to(Err(("error 1603", true)), Ok(()), None);
    assert_eq!(ran, ["remove"]);
    let failed = result.unwrap_err();
    assert!(
        failed.error.contains("couldn't be fully removed") && failed.error.contains("Install FilmCraft again from the launcher"),
        "{}",
        failed.error
    );
    assert_eq!(failed.put_back, PutBack::Not);
}

#[test]
fn the_newer_copy_goes_before_the_chosen_version_and_nothing_is_put_back_on_success() {
    let (result, ran) = downgrade(Ok(()), Ok(()), Ok(()));
    assert_eq!(result, Ok(()));
    assert_eq!(ran, ["remove", "install chosen"]);
}

#[test]
fn a_failed_removal_changes_nothing_and_installs_nothing() {
    let (result, ran) = downgrade(Err(("the Windows Installer stopped with error 1603", false)), Ok(()), Ok(()));
    assert_eq!(result, Err(Failed::without_put_back("the Windows Installer stopped with error 1603".to_string())));
    assert_eq!(ran, ["remove"]);
}

/// An app registered twice (say per-user and all-users): the first copy is gone when removing the
/// second fails, so the previous version goes back in, and nothing claims nothing changed.
#[test]
fn a_removal_that_fails_after_removing_one_copy_puts_the_previous_version_back() {
    let (result, ran) = downgrade(Err(("the Windows Installer stopped with error 1603", true)), Ok(()), Ok(()));
    assert_eq!(ran, ["remove", "put back"]);
    let failed = result.unwrap_err();
    let message = &failed.error;
    assert!(message.contains("FilmCraft 0.14.0 couldn't be fully removed") && message.contains("still installed"), "{message}");
    assert!(!message.contains("nothing was changed"), "{message}");
    assert_eq!(failed.put_back, PutBack::AfterPartialRemoval, "part of the app may be left, so only a new code is the restore");
    let (result, _) = downgrade(Err(("error 1603", true)), Ok(()), Err("error 1603"));
    let failed = result.unwrap_err();
    let message = &failed.error;
    assert!(message.contains("putting it back failed too") && message.contains("Install FilmCraft again from the launcher"), "{message}");
    assert_eq!(failed.put_back, PutBack::Not, "nothing was put back, so there is no registration to record");
}

#[test]
fn a_failed_install_puts_the_previous_version_back_and_says_so() {
    let (result, ran) = downgrade(Ok(()), Err("the Windows Installer stopped with error 1603"), Ok(()));
    assert_eq!(ran, ["remove", "install chosen", "put back"]);
    let failed = result.unwrap_err();
    let message = &failed.error;
    assert!(message.contains("FilmCraft 0.13.0 couldn't be installed"), "{message}");
    assert!(message.contains("FilmCraft 0.14.0 was put back"), "{message}");
    assert_eq!(failed.put_back, PutBack::AfterRemoval, "every registration the removal step covers is gone, so a same-code restore is recorded too");
}

#[test]
fn a_refused_prompt_also_puts_the_previous_version_back() {
    let (result, ran) = downgrade(Ok(()), Err(CANCELLED), Ok(()));
    assert_eq!(ran, ["remove", "install chosen", "put back"]);
    let message = result.unwrap_err().error;
    assert!(message.contains("permission wasn't given"), "{message}");
    assert!(!message.contains(CANCELLED), "{message}");
}

#[test]
fn when_putting_back_fails_too_the_person_is_told_how_to_recover() {
    let (result, _) = downgrade(Ok(()), Err("error 1603"), Err(CANCELLED));
    let failed = result.unwrap_err();
    let message = &failed.error;
    assert!(message.contains("putting 0.14.0 back failed too (permission wasn't given)"), "{message}");
    assert!(message.contains("Install FilmCraft again from the launcher"), "{message}");
    assert_eq!(failed.put_back, PutBack::Not);
}
/// Once the removal step removed every registration it covers, the checked previous package goes
/// back in, and Windows Installer gives it the same product code the removed copy had: that same
/// code is the restore, as the one registration carrying the previous release's numbers. Anything
/// but exactly one such registration proves nothing.
#[test]
fn a_same_code_restore_after_a_completed_removal_is_the_put_back() {
    let previous = super::super::version::parse("0.25.0-rc.1").unwrap();
    let install = |code: &str, v: &str| (code.to_string(), super::super::version::parse(v));
    let (rc, second, other) = (
        "{3D425FF2-3EB2-4950-9833-95B01B102845}".to_string(),
        "{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}".to_string(),
        "{A1B2C3D4-E5F6-4A5B-8C9D-0E1F2A3B4C5D}".to_string(),
    );
    // An unrecorded RC whose registrations the removal step covered, put back from its own
    // package: Windows Installer reinstalled it under the very product code the machine had.
    assert_eq!(put_back_registration(PutBack::AfterRemoval, &[install(&rc, "0.25.0")], Some(&previous)), Some(rc.clone()));
    // A registration the removal step never covers — an account's own per-user record, say — sits
    // beside the restore without becoming a second candidate of its own.
    assert_eq!(put_back_registration(PutBack::AfterRemoval, &[install(&rc, "0.25.0"), install(&other, "0.24.0")], Some(&previous)), Some(rc.clone()));
    // Two registrations with the previous numbers record nothing, even beside one with other
    // numbers; nor does none at all, or one carrying other numbers.
    assert_eq!(
        put_back_registration(
            PutBack::AfterRemoval,
            &[install(&rc, "0.25.0"), install(&second, "0.25.0"), install(&other, "0.24.0")],
            Some(&previous)
        ),
        None
    );
    assert_eq!(put_back_registration(PutBack::AfterRemoval, &[], Some(&previous)), None);
    assert_eq!(put_back_registration(PutBack::AfterRemoval, &[install(&rc, "0.24.0")], Some(&previous)), None);
    // Without the previous release's version there is nothing to match against, and nothing is
    // recorded when no put-back ran.
    assert_eq!(put_back_registration(PutBack::AfterRemoval, &[install(&rc, "0.25.0")], None), None);
    assert_eq!(put_back_registration(PutBack::Not, &[install(&rc, "0.25.0")], Some(&previous)), None);
}

/// A removal that stopped with part of the app gone leaves registrations behind that cannot be
/// told apart from the restore — a registration that appeared since the snapshot can carry the
/// previous numbers just as the restore does, even when the put-back reused a code the app already
/// had. Such a put-back records nothing, whatever the registrations look like.
#[test]
fn a_partial_removal_records_nothing() {
    let previous = super::super::version::parse("0.25.0-rc.1").unwrap();
    let install = |code: &str, v: &str| (code.to_string(), super::super::version::parse(v));
    let (reused, appeared, newer) = (
        "{3D425FF2-3EB2-4950-9833-95B01B102845}".to_string(),
        "{6B1C1C1E-0E0B-4B6B-9C59-2C1D2E3F4A5B}".to_string(),
        "{A1B2C3D4-E5F6-4A5B-8C9D-0E1F2A3B4C5D}".to_string(),
    );
    // The case that matters: the put-back went back in under a code the app already had, and a
    // registration that appeared after the snapshot carries the previous numbers too. The one
    // "new" code would have been taken for the restore; nothing is recorded instead.
    assert_eq!(
        put_back_registration(PutBack::AfterPartialRemoval, &[install(&reused, "0.25.0"), install(&appeared, "0.25.0")], Some(&previous)),
        None
    );
    // Even alone, a registration with the previous numbers is not the restore after a partial
    // removal: it may be one the removal step left behind.
    assert_eq!(put_back_registration(PutBack::AfterPartialRemoval, &[install(&appeared, "0.25.0")], Some(&previous)), None);
    assert_eq!(put_back_registration(PutBack::AfterPartialRemoval, &[install(&reused, "0.25.0")], Some(&previous)), None);
    assert_eq!(
        put_back_registration(PutBack::AfterPartialRemoval, &[install(&newer, "0.26.0"), install(&appeared, "0.25.0")], Some(&previous)),
        None
    );
    assert_eq!(put_back_registration(PutBack::AfterPartialRemoval, &[], Some(&previous)), None);
}
