use super::super::new_run;
use super::super::tests::{SHA_A, SHA_B, split};
use super::*;

fn member(app: &str, sha256: &str) -> Member {
    let file = PathBuf::from(format!(r"C:\Users\Jo O'Neil\downloads\{app}-0.13.0.msi"));
    Member { app: app.into(), package: Package { file, sha256: sha256.into(), version: "0.13.0".into() }, replacing: None }
}

/// A window opened while the batch waited stops only its own app, also after the queue has passed
/// the member on as text.
#[test]
fn an_app_opened_during_the_wait_leaves_the_batch() {
    let waiting = Member { replacing: Some(PathBuf::from("installed.exe")), ..member("filmcraft", &"a".repeat(64)) };
    let waited = super::member(&target(&waiting).unwrap()).unwrap();
    let now = |found: Result<usize, String>| still_free(&waited, &move |_| found.clone());
    assert_eq!(now(Ok(0)), Ok(()));
    assert_eq!(now(Err("it is open".into())), Err("it is open".into()));
    assert_eq!(now(Ok(2)), Err(ALONE.into()), "its idle servers are looked at again when it installs by itself");
    let new = member("filmcraft", &"a".repeat(64));
    assert_eq!(still_free(&new, &|_| Err("nothing is replaced".into())), Ok(()));
}

fn copy(folder: Option<&str>) -> Copy {
    Copy { product_code: "{FCC27CE8-9613-4A6D-9FCE-282D055B404A}".into(), confirmed: true, folder: folder.map(PathBuf::from) }
}

#[test]
fn a_batch_round_trips_on_the_command_line() {
    let run = new_run().unwrap();
    let members = vec![member("filmcraft", SHA_A), member("photocraft", SHA_B)];
    let args = split(&parameters(&run, &members).unwrap());
    assert_eq!(parse_args(&args), Some(Ok((run, members))));
    assert_eq!(super::super::parse_args(&args), None, "a batch is never read as a downgrade");
}

#[test]
fn the_helper_checks_every_part_of_a_batch_again() {
    let run = new_run().unwrap();
    let args = split(&parameters(&run, &[member("filmcraft", SHA_A), member("photocraft", SHA_B)]).unwrap());
    let refused = |args: &[OsString]| matches!(parse_args(args), Some(Err(_)));
    for (at, bad) in [(1, r"..\x"), (2, "Film Craft"), (3, "0.13.0;"), (4, "ab"), (5, ""), (6, r"..\photocraft"), (6, "filmcraft")] {
        let mut changed = args.clone();
        changed[at] = bad.into();
        assert!(refused(&changed), "{at}: {bad}");
    }
    assert!(refused(&args[..2]), "no members");
    assert!(refused(&args[..args.len() - 1]), "an incomplete member");
    assert!(parse_args(&[]).is_none());
}

#[test]
fn a_member_that_could_break_out_of_its_quotes_or_overflow_the_line_installs_alone() {
    let mut quoted = member("photocraft", SHA_A);
    quoted.package.file = PathBuf::from("C:\\a\"b.msi");
    let members = vec![(0, member("filmcraft", SHA_A)), (1, quoted), (2, member("wordcraft", SHA_B))];
    let (fit, alone) = fitting(members.clone(), MAX_LINE);
    assert_eq!(fit.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(alone, [1]);

    let run = new_run().unwrap();
    let both: Vec<Member> = fit.into_iter().map(|(_, m)| m).collect();
    let exact = parameters(&run, &both).unwrap().len();
    assert!(fitting(members.clone(), exact).0.len() == 2 && fitting(members, exact - 1).0.len() == 1, "the limit covers the whole line");
}

/// #2079: the folder comes from the machine's registrations or not at all.
#[test]
fn the_folder_is_the_one_every_all_users_copy_is_in() {
    let film = r"C:\Program Files\ArtCraft\FilmCraft";
    assert_eq!(folder_of(&[]), None, "no all-users copy, so no folder");
    assert_eq!(folder_of(&[copy(Some(film)), copy(Some(&film.to_uppercase()))]), Some(Path::new(film)));
    let unconfirmed = Copy { confirmed: false, ..copy(Some(film)) };
    for unsettled in [vec![copy(None)], vec![copy(Some(film)), copy(Some(r"D:\FilmCraft"))], vec![copy(Some(film)), copy(None)], vec![unconfirmed]] {
        assert_eq!(folder_of(&unsettled), None, "{unsettled:?}");
    }
}

#[test]
fn an_app_joins_only_when_the_helper_would_use_the_same_folder() {
    let film = r"C:\Program Files\ArtCraft\FilmCraft";
    let here = Some(Path::new(film));
    assert!(!agrees(&[], None) && !agrees(&[], here), "a new install goes by itself");
    assert!(agrees(&[copy(Some(film))], here));
    assert!(!agrees(&[copy(Some(r"D:\FilmCraft"))], here));
    assert!(!agrees(&[copy(Some(film))], None), "an update must keep its folder");
    assert!(!agrees(&[copy(None)], None));
}

#[test]
fn one_failure_does_not_stop_the_rest_and_each_outcome_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let members = [member("filmcraft", SHA_A), member("photocraft", SHA_A), member("wordcraft", SHA_A)];
    let mut ran = Vec::new();
    install_all(dir.path(), &members, &mut |m| {
        ran.push(m.app.clone());
        match m.app.as_str() {
            "filmcraft" => Err("stopped with error 1603".into()),
            "photocraft" => Ok(Outcome::Alone),
            _ => Ok(Outcome::Installed),
        }
    });
    assert_eq!(ran, ["filmcraft", "photocraft", "wordcraft"]);
    let read = |id: &str| read_outcome(dir.path(), CraftApp::by_id(id).unwrap());
    assert_eq!(read("filmcraft"), Outcome::Failed("stopped with error 1603".into()));
    assert_eq!(read("photocraft"), Outcome::Alone);
    assert_eq!(read("wordcraft"), Outcome::Installed);
}

/// A helper stopped part way: what it hadn't recorded is an error, never a success or a retry.
#[test]
fn a_missing_or_incomplete_outcome_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let film = CraftApp::by_id("filmcraft").unwrap();
    for data in [None, Some(""), Some("\"Install")] {
        if let Some(data) = data {
            std::fs::write(dir.path().join(result_name(film.id)), data).unwrap();
        }
        assert!(matches!(read_outcome(dir.path(), film), Outcome::Failed(e) if e.contains("Check which version of FilmCraft is installed")));
    }
}

#[test]
fn an_old_batch_run_is_cleared_and_other_files_are_not() {
    for name in ["filmcraft.msi", "filmcraft.log", "filmcraft.result"] {
        assert!(is_run_file(name), "{name}");
    }
    for name in ["not ours.txt", "Film Craft.msi", ".msi", "filmcraft", "filmcraft.exe"] {
        assert!(!is_run_file(name), "{name}");
    }
}

/// The helper refuses a job before it makes any folder, so this is safe to run anywhere.
#[cfg(windows)]
#[test]
fn an_unsigned_launcher_never_starts_a_batch() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("filmcraft.msi");
    std::fs::write(&file, b"not a signed package").unwrap();
    let sha256 = crate::http::sha256_file(&file).unwrap();
    let member = Member { app: "filmcraft".into(), package: Package { file, sha256, version: "0.13.0".into() }, replacing: None };
    let outcomes = call(&command(), &[target(&member).unwrap(), "not a member".into()]);
    assert!(outcomes.iter().all(Result::is_err), "{outcomes:?}");
    assert_eq!(outcomes.get(1), Some(&Err(ALONE.to_string())));
}
